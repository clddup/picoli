use super::*;
use crate::palette::encode_for_reference;
use image::RgbImage;

fn random_rgb(n: u32) -> [u8; 3] {
    let mut n = n.wrapping_mul(747796405).wrapping_add(2891336453);
    n ^= n >> 16;
    [n as u8, (n >> 8) as u8, (n >> 16) as u8]
}

#[test]
fn cache_admission_follows_color_reuse_not_image_identity_or_pixel_limit() {
    let mut reference = Reference {
        pixels: RgbImage::from_pixel(129, 65, image::Rgb([70, 110, 190])),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    assert!(cache_has_reuse(&reference));
    reference.pixels = RgbImage::from_fn(129, 65, |x, y| image::Rgb(random_rgb(x + y * 129)));
    assert!(!cache_has_reuse(&reference));
}

#[test]
fn nearest_cache_hash_collisions_do_not_reuse_another_colors_index() {
    let second = (1..1u32 << 24)
        .find(|key| key.wrapping_mul(0x9e3779b1) >> 16 == 0)
        .unwrap();
    let colors = [
        [0, 0, 0],
        [(second >> 16) as u8, (second >> 8) as u8, second as u8],
    ];
    let reference = Reference {
        pixels: RgbImage::from_fn(257, 17, |x, y| image::Rgb(colors[((x + y) % 2) as usize])),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis = Analysis::new(&reference.pixels).unwrap();
    for palette in [colors, [colors[1], colors[0]]] {
        let mut mapper = Mapper::new(&reference, &palette, true);
        mapper.nearest_cache = vec![0u64; 65536];
        for _ in 0..2 {
            let (_, mapped) = mapper.map(&reference, &analysis, 0);
            assert_eq!(mapped, reference.pixels);
        }
    }
}

#[test]
fn exact_cell_search_keeps_a_third_color_missed_by_center_guesses() {
    let reference = Reference {
        pixels: RgbImage::from_pixel(1, 1, image::Rgb([128; 3])),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis = Analysis::new(&reference.pixels).unwrap();
    let palette = [[128; 3], [132; 3], [134, 132, 132]];
    let (_, approximate) = Mapper::new(&reference, &palette, false).map(&reference, &analysis, 0);
    assert_ne!(approximate, reference.pixels);
    let (_, exact) = Mapper::new(&reference, &palette, true).map(&reference, &analysis, 0);
    assert_eq!(exact, reference.pixels);
}

#[test]
fn interval_pruning_matches_exhaustive_search_including_coherence_and_ties() {
    let reference = Reference {
        pixels: RgbImage::from_fn(37, 19, |x, y| image::Rgb(random_rgb(x + y * 37))),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis = Analysis::new(&reference.pixels).unwrap();
    for count in [1, 2, 3, 16, 64, 128, 256] {
        let palette: Vec<_> = (0..count).map(|n| random_rgb(n + 1111)).collect();
        let values: Vec<_> = palette.iter().copied().map(color).collect();
        let mut mapper = Mapper::new(&reference, &palette, true);
        mapper.nearest_cache.clear();
        let mut cached_mapper = Mapper::new(&reference, &palette, true);
        cached_mapper.nearest_cache = vec![0u64; 65536];
        for coherence in [0u32, 64, 8192] {
            let (indices, _) = mapper.map(&reference, &analysis, coherence);
            let mut expected: Vec<u8> = Vec::new();
            for (i, original) in analysis.colors.iter().enumerate() {
                let left = if i % 37 > 0 { expected[i - 1] } else { 0 };
                let up = if i >= 37 { expected[i - 37] } else { 0 };
                let chosen = values
                    .iter()
                    .enumerate()
                    .min_by_key(|&(index, &v)| {
                        let transitions = u64::from(i % 37 > 0 && index != usize::from(left))
                            + u64::from(i >= 37 && index != usize::from(up));
                        (
                            distance(v, original) * u64::from(analysis.weights[i])
                                + u64::from(coherence) * transitions,
                            index,
                        )
                    })
                    .unwrap()
                    .0 as u8;
                expected.push(chosen);
            }
            assert_eq!(indices, expected, "palette={count}, coherence={coherence}");
            let (cached_indices, _) = cached_mapper.map(&reference, &analysis, coherence);
            assert_eq!(
                cached_indices, expected,
                "cached palette={count}, coherence={coherence}"
            );
        }
    }
}

#[test]
fn exact_mapping_preserves_alpha_and_hidden_rgb_after_encoding() {
    let reference = Reference {
        pixels: RgbImage::from_fn(37, 19, |x, y| image::Rgb(random_rgb(x + y * 37))),
        alpha: Some(image::GrayImage::from_fn(37, 19, |x, y| {
            image::Luma([((x + y * 37) % 256) as u8])
        })),
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    let palette: Vec<_> = (0..256).map(|n| random_rgb(n + 1111)).collect();
    let (indices, mapped) = Mapper::new(&reference, &palette, true).map(&reference, &analysis, 64);
    let (data, _) = encode_for_reference(&reference, &indices, &palette, &mapped).unwrap();
    let decoded = crate::decode_baseline(&data).unwrap();
    assert_eq!(decoded.alpha, reference.alpha);
    assert_eq!(decoded.pixels, mapped);
    crate::quality::verify_transparency(&reference, &data, crate::resources::DEFAULT_MEMORY_BYTES)
        .unwrap();
}

#[test]
fn on_demand_exact_mapping_preserves_ties_and_single_axis_boundaries() {
    let palette = [[0; 3], [128; 3], [128; 3], [255; 3]];
    for (width, height) in [(1, 1), (1, 19), (37, 1), (37, 19)] {
        let reference = Reference {
            pixels: RgbImage::from_fn(width, height, |x, y| {
                image::Rgb([[0; 3], [127; 3], [129; 3], [255; 3]][((x + y) % 4) as usize])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis = Analysis::new(&reference.pixels).unwrap();
        let context = crate::analysis::opaque::OpaqueContext::new(
            &analysis,
            crate::quality::Limits {
                pixel: 1e12,
                edge: 1e12,
                tile: 1e12,
            },
        )
        .unwrap();
        for coherence in [0, 64, 384, 8192] {
            let (expected, _) =
                Mapper::new(&reference, &palette, true).map(&reference, &analysis, coherence);
            for cached in [false, true] {
                let mut mapper = Mapper::new(&reference, &palette, true);
                mapper.nearest_cache = if cached {
                    vec![0u64; 65536]
                } else {
                    Vec::new()
                };
                let (actual, _) = mapper
                    .map_scored_indices(&reference, &analysis, coherence, None, &context)
                    .unwrap();
                assert_eq!(actual, expected);
                assert!(
                    !actual.contains(&2),
                    "duplicate color must lose the index tie"
                );
            }
        }
    }
}

#[test]
fn scored_indices_with_reused_nearest_match_full_map_and_score() {
    let reference = Reference {
        pixels: RgbImage::from_fn(37, 19, |x, y| image::Rgb(random_rgb(x + y * 37))),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis = Analysis::new(&reference.pixels).unwrap();
    let high_limits = crate::quality::Limits {
        pixel: 1e12,
        edge: 1e12,
        tile: 1e12,
    };
    let strict_limits = crate::quality::Limits {
        pixel: 1.0,
        edge: 1.0,
        tile: 1.0,
    };
    let high_ctx = crate::analysis::opaque::OpaqueContext::new(&analysis, high_limits).unwrap();
    let strict_ctx = crate::analysis::opaque::OpaqueContext::new(&analysis, strict_limits).unwrap();
    for count in [1, 64, 256] {
        let palette: Vec<_> = (0..count).map(|n| random_rgb(n + 2222)).collect();
        let (nearest, nearest_score) = Mapper::new(&reference, &palette, true)
            .map_scored_indices(&reference, &analysis, 0, None, &high_ctx)
            .unwrap();
        let (expected_zero, expected_rgb) =
            Mapper::new(&reference, &palette, true).map(&reference, &analysis, 0);
        assert_eq!(nearest, expected_zero);
        assert_eq!(
            nearest_score.weighted_pixel_error.to_bits(),
            analysis
                .score(&expected_rgb)
                .unwrap()
                .weighted_pixel_error
                .to_bits()
        );

        for coherence in [0u32, 64, 256, 1024, 2048, 4096, 8192] {
            let (actual_indices, actual_score) = Mapper::new(&reference, &palette, true)
                .map_scored_indices(&reference, &analysis, coherence, Some(&nearest), &high_ctx)
                .unwrap();
            let (expected_indices, expected_rgb) =
                Mapper::new(&reference, &palette, true).map(&reference, &analysis, coherence);
            let expected_score = analysis.score(&expected_rgb).unwrap();
            assert_eq!(
                actual_indices, expected_indices,
                "palette={count}, coherence={coherence}"
            );
            assert_eq!(
                actual_score.weighted_pixel_error.to_bits(),
                expected_score.weighted_pixel_error.to_bits()
            );
            assert_eq!(
                actual_score.weighted_edge_error.to_bits(),
                expected_score.weighted_edge_error.to_bits()
            );
            assert_eq!(
                actual_score.worst_tile_error.to_bits(),
                expected_score.worst_tile_error.to_bits()
            );

            // On-demand nearest must match the original full mask search,
            // with and without the RGB cache, including streaming rejection.
            for cached in [false, true] {
                let mut direct = Mapper::new(&reference, &palette, true);
                direct.nearest_cache = if cached {
                    vec![0u64; 65536]
                } else {
                    Vec::new()
                };
                let (direct_indices, direct_score) = direct
                    .map_scored_indices(&reference, &analysis, coherence, None, &high_ctx)
                    .unwrap();
                assert_eq!(direct_indices, expected_indices);
                assert_eq!(
                    direct_score.weighted_pixel_error.to_bits(),
                    expected_score.weighted_pixel_error.to_bits()
                );
                assert_eq!(
                    direct_score.weighted_edge_error.to_bits(),
                    expected_score.weighted_edge_error.to_bits()
                );
                assert_eq!(
                    direct_score.worst_tile_error.to_bits(),
                    expected_score.worst_tile_error.to_bits()
                );
                assert_eq!(
                    direct
                        .map_scored_indices(&reference, &analysis, coherence, None, &strict_ctx)
                        .is_some(),
                    analysis
                        .score_with_limits(&expected_rgb, strict_limits)
                        .unwrap()
                        .is_some()
                );
            }

            let strict_actual = Mapper::new(&reference, &palette, true)
                .map_scored_indices(
                    &reference,
                    &analysis,
                    coherence,
                    Some(&nearest),
                    &strict_ctx,
                )
                .map(|(_, s)| s);
            let strict_expected = analysis
                .score_with_limits(&expected_rgb, strict_limits)
                .unwrap();
            assert_eq!(strict_actual.is_some(), strict_expected.is_some());

            // Also verify non-exact `two_nearest` direct path matches full `map`.
            let (approx_actual, approx_score) = Mapper::new(&reference, &palette, false)
                .map_scored_indices(&reference, &analysis, coherence, None, &high_ctx)
                .unwrap();
            let (approx_expected, approx_rgb) =
                Mapper::new(&reference, &palette, false).map(&reference, &analysis, coherence);
            let approx_expected_score = analysis.score(&approx_rgb).unwrap();
            assert_eq!(
                approx_actual, approx_expected,
                "approx palette={count}, coherence={coherence}"
            );
            assert_eq!(
                approx_score.weighted_pixel_error.to_bits(),
                approx_expected_score.weighted_pixel_error.to_bits()
            );
            assert_eq!(
                approx_score.weighted_edge_error.to_bits(),
                approx_expected_score.weighted_edge_error.to_bits()
            );
            assert_eq!(
                approx_score.worst_tile_error.to_bits(),
                approx_expected_score.worst_tile_error.to_bits()
            );
        }
    }
}
