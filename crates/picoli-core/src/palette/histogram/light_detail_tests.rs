use super::*;
use crate::palette::{Mapper, final_indexed_preview_price};
use image::RgbImage;

#[test]
fn bright_pixel_noise_does_not_enable_the_flat_background_policy() {
    let reference = Reference {
        pixels: RgbImage::from_fn(67, 53, |x, y| {
            image::Rgb([
                224 + ((x * 7 + y * 3) % 32) as u8,
                224 + ((x * 5 + y * 11) % 32) as u8,
                224 + ((x * 13 + y * 7) % 32) as u8,
            ])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let a = Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    assert!(!light_detail(&reference, &a));
}

#[test]
fn indexed_preview_rejects_bad_dimensions_and_bounds_extremely_wide_rows() {
    let colors = [[255; 3]];
    let budget = crate::resources::DEFAULT_MEMORY_BYTES;
    assert!(final_indexed_preview_price(&[], &colors, 0, 0, budget).is_err());
    assert!(final_indexed_preview_price(&[0], &colors, 2, 1, budget).is_err());
    let wide = vec![0; 600_000];
    assert_eq!(
        final_indexed_preview_price(&wide, &colors, 600_000, 1, budget).unwrap(),
        usize::MAX
    );
}
use crate::{analysis::opaque::OpaqueContext, quality::Strength};

fn faint_lines() -> Reference {
    Reference {
        pixels: RgbImage::from_fn(127, 97, |x, _| {
            let shade = if x % 8 == 3 { 250 } else { 254 };
            image::Rgb([shade; 3])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    }
}

#[test]
fn detector_uses_dense_light_structure_not_plain_white_or_transparency() {
    let mut reference = faint_lines();
    let a = Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    assert!(light_detail(&reference, &a));
    let hist = Histogram::new(&reference, &a);
    assert!(hist.protects_light_detail());
    assert_ne!(training_key([250; 3], true), training_key([254; 3], true));
    assert_eq!(training_key([250; 3], false), training_key([254; 3], false));
    reference.alpha = Some(image::GrayImage::from_pixel(127, 97, image::Luma([127])));
    let a = Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    assert!(!light_detail(&reference, &a));
    reference.alpha = None;
    reference.pixels.fill(255);
    let a = Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    assert!(!light_detail(&reference, &a));
}

#[test]
fn sampled_detection_does_not_alias_periodic_faint_lines() {
    for (width, height) in [(512, 128), (1024, 64), (2048, 32)] {
        for phase in 0..8 {
            let reference = Reference {
                pixels: RgbImage::from_fn(width, height, |x, _| {
                    image::Rgb([if x % 8 == phase { 250 } else { 254 }; 3])
                }),
                alpha: None,
                source_format: "png",
                jpeg_metadata: Default::default(),
            };
            let analysis =
                Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES)
                    .unwrap();
            assert!(
                light_detail(&reference, &analysis),
                "{width}x{height} phase={phase}"
            );
        }
    }
}

#[test]
fn protected_mapping_keeps_a_bounded_cache_when_the_reuse_sample_is_cold() {
    let reference = faint_lines();
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    let mut hist = Histogram::new(&reference, &analysis);
    assert!(hist.protects_light_detail());
    hist.cache_has_reuse = false;
    let palette = train_from_histogram(&hist, 32);
    let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
    assert_eq!(mapper.nearest_cache.len(), 65536);
    let context = OpaqueContext::new(&analysis, Strength::default().limits()).unwrap();
    let (_, score) = mapper
        .map_scored_indices(&reference, &analysis, 0, None, &context)
        .unwrap();
    assert_eq!(score.loss, 0.0);
}

#[test]
fn bounded_neighbors_keep_edges_that_legacy_coherence_erases() {
    let reference = Reference {
        pixels: RgbImage::from_fn(127, 97, |x, _| {
            image::Rgb([if x % 24 == 3 { 242 } else { 254 }; 3])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    let hist = Histogram::new(&reference, &analysis);
    assert!(hist.protects_light_detail());
    let palette = train_from_histogram(&hist, 32);
    let limits = Strength::default().limits();
    let mut legacy = Mapper::new(&reference, &palette, true);
    let (_, erased) = legacy.map(&reference, &analysis, 1024);
    assert_ne!(erased, reference.pixels);
    assert!(limits.accepts(&analysis.score(&erased).unwrap()));
    let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
    mapper.set_neighbor_ceiling(limits.pixel * 8.0);
    let expected = mapper.map(&reference, &analysis, 1024);
    assert_eq!(expected.1, reference.pixels);
    let nearest = mapper.map(&reference, &analysis, 0).0;
    let context = OpaqueContext::new(&analysis, limits).unwrap();
    for reused in [None, Some(nearest.as_slice())] {
        let (indices, score) = mapper
            .map_scored_indices(&reference, &analysis, 1024, reused, &context)
            .unwrap();
        assert_eq!(indices, expected.0);
        assert_eq!(score.loss, 0.0);
    }
    let strong = Strength::new(100).unwrap().limits();
    mapper.set_neighbor_ceiling(strong.pixel * 8.0);
    let (_, stronger) = mapper.map(&reference, &analysis, 8192);
    assert_ne!(stronger, reference.pixels);
    assert!(strong.accepts(&analysis.score(&stronger).unwrap()));
}

#[test]
fn compact_light_bins_cover_every_near_white_rgb_without_overflow() {
    for r in 224..=255 {
        for g in 224..=255 {
            for b in 224..=255 {
                assert!((32768..32804).contains(&training_key([r, g, b], true)));
            }
        }
    }
}

#[test]
fn bounded_fast_and_generic_maps_agree_across_color_counts_and_reused_nearest() {
    let reference = Reference {
        pixels: RgbImage::from_fn(67, 53, |x, y| {
            let x = x / 4;
            let y = y / 4;
            image::Rgb([
                224 + ((x * 7 + y * 3) % 32) as u8,
                224 + ((x * 5 + y * 11) % 32) as u8,
                224 + ((x * 13 + y * 7) % 32) as u8,
            ])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    let hist = Histogram::new(&reference, &analysis);
    assert!(hist.protects_light_detail());
    let limits = Strength::default().limits();
    for count in [2, 4, 16, 32, 64, 256] {
        let palette = train_from_histogram(&hist, count);
        let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
        mapper.set_neighbor_ceiling(limits.pixel * 8.0);
        let nearest = mapper.map(&reference, &analysis, 0).0;
        for coherence in [0, 64, 256, 1024, 8192] {
            let expected = mapper.map(&reference, &analysis, coherence);
            let score = analysis.score(&expected.1).unwrap();
            let context = OpaqueContext::new(&analysis, limits).unwrap();
            for reuse in [None, Some(nearest.as_slice())] {
                match mapper.map_scored_indices(&reference, &analysis, coherence, reuse, &context) {
                    Some((indices, actual)) => {
                        assert!(limits.accepts(&score));
                        assert_eq!(indices, expected.0, "count={count}, coherence={coherence}");
                        assert!((actual.loss - score.loss).abs() < 1e-9);
                    }
                    None => assert!(!limits.accepts(&score), "unexpected fast rejection"),
                };
            }
        }
    }
}

#[test]
fn a_tight_neighbor_ceiling_never_excludes_the_nearest_color() {
    let reference = faint_lines();
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    let hist = Histogram::new(&reference, &analysis);
    let palette = [[0; 3], [224; 3]];
    let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
    mapper.set_neighbor_ceiling(0.0);
    let (_, mapped) = mapper.map(&reference, &analysis, 1024);
    assert!(mapped.pixels().all(|p| p.0 == [224; 3]));
}
