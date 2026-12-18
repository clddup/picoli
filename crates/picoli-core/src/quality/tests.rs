use super::*;

#[test]
fn prepared_palette_encodes_once_without_changing_its_verified_score() {
    let reference = Reference {
        pixels: image::RgbImage::from_fn(131, 97, |x, y| {
            if x < 17 && y < 4 {
                image::Rgb([(x * 13) as u8, (80 + x * 7) as u8, (100 - x * 3) as u8])
            } else {
                image::Rgb([240 + ((x / 4 * 5 + y / 4 * 3) % 15) as u8; 3])
            }
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let budget = crate::resources::DEFAULT_MEMORY_BYTES;
    let analysis = Analysis::for_reference(&reference, budget).unwrap();
    let hist = palette::Histogram::new(&reference, &analysis);
    assert!(hist.protects_light_detail());

    let prepared = png_search::probe(
        &reference,
        &analysis,
        &hist,
        256,
        Strength::default().limits(),
        true,
    )
    .unwrap()
    .expect("expected a deferred opaque palette");
    assert!(prepared.deferred);
    assert!(prepared.estimated_bytes > 0 && prepared.estimated_bytes < usize::MAX);
    let expected = prepared.score().clone();
    let candidate = prepared.encode(&reference, &analysis).unwrap();
    assert!(matches!(
        candidate.parameters,
        Parameters::PngDeflatePacked {
            policy: "libdeflate12_v1",
            ..
        }
    ));
    let actual = crate::decode_with_budget(&candidate.data, budget).unwrap();
    assert_eq!(actual.alpha, reference.alpha);
    assert_eq!(actual.pixels.dimensions(), reference.pixels.dimensions());
    let score = analysis.score(&actual.pixels).unwrap();
    assert!((score.loss - expected.loss).abs() < 1e-9);
    assert!(Strength::default().limits().accepts(&score));
}

#[test]
fn optional_strength_defaults_and_limits_are_monotonic() {
    assert_eq!(Strength::default().percent(), 50);
    assert!(Strength::new(101).is_err());
    for p in 0..100 {
        assert!(
            Strength::new(p).unwrap().limits().pixel
                <= Strength::new(p + 1).unwrap().limits().pixel
        );
    }
}

#[test]
fn zero_strength_reencodes_with_score_limits_and_transparency_protection() {
    let mut reference = Reference {
        pixels: image::RgbImage::from_fn(33, 19, |x, y| {
            image::Rgb([(x * 7) as u8, (y * 11) as u8, ((x + y) * 3) as u8])
        }),
        alpha: None,
        source_format: "test",
        jpeg_metadata: Default::default(),
    };
    let mut inputs = vec![crate::encode_jpeg_baseline(&reference, 80).unwrap()];
    for alpha in [None, Some(0), Some(1), Some(127)] {
        reference.alpha = alpha.map(|value| {
            image::GrayImage::from_fn(33, 19, |x, y| {
                image::Luma([if (x + y) % 7 == 0 { 0 } else { value }])
            })
        });
        let mut data = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut data, 33, 19);
            encoder.set_color(if alpha.is_some() {
                png::ColorType::Rgba
            } else {
                png::ColorType::Rgb
            });
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_deflate_compression(png::DeflateCompression::Level(0));
            let pixels = if alpha.is_some() {
                reference.rgba().unwrap().into_raw()
            } else {
                reference.pixels.as_raw().clone()
            };
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&pixels)
                .unwrap();
        }
        inputs.push(data);
    }
    for data in inputs {
        let before = crate::decode_baseline(&data).unwrap();
        let selected = compress(&data, Strength::new(0).unwrap()).unwrap();
        let after = crate::decode_baseline(&selected.data).unwrap();
        assert_eq!(after.source_format, before.source_format);
        let analysis =
            Analysis::for_reference(&before, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        assert!(
            Strength::new(0)
                .unwrap()
                .limits()
                .accepts(&analysis.score(&after.pixels).unwrap())
        );
        assert_eq!(after.alpha, before.alpha);
        verify_transparency(
            &before,
            &selected.data,
            crate::resources::DEFAULT_MEMORY_BYTES,
        )
        .unwrap();
        assert_eq!(selected.score.loss, 0.0);
        assert!(selected.bytes <= data.len());
        if before.source_format == "png" {
            assert!(selected.bytes < data.len());
            assert!(!matches!(selected.parameters, Parameters::Original { .. }));
        }
    }
}

#[test]
fn zero_strength_uses_scores_not_extra_rgb_identity_for_low_alpha() {
    let reference = Reference {
        pixels: image::RgbImage::from_pixel(17, 13, image::Rgb([10, 20, 30])),
        alpha: Some(image::GrayImage::from_pixel(17, 13, image::Luma([1]))),
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    let mut changed = Reference {
        pixels: image::RgbImage::from_pixel(17, 13, image::Rgb([11, 20, 30])),
        alpha: reference.alpha.clone(),
        source_format: reference.source_format,
        jpeg_metadata: Default::default(),
    };
    let data = crate::encode_png_lossless(&changed).unwrap();
    let score = analysis.score(&changed.pixels).unwrap();
    assert_eq!(
        score.loss, 0.0,
        "visual scores are not an exact sample comparison"
    );
    // The source has deliberately inefficient DEFLATE. A smaller candidate
    // within the same score limits remains eligible at strength zero.
    let mut source = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut source, 17, 13);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_deflate_compression(png::DeflateCompression::Level(0));
        encoder
            .write_header()
            .unwrap()
            .write_image_data(reference.rgba().unwrap().as_raw())
            .unwrap();
    }
    let candidates = [
        original(&reference, &analysis, &source).unwrap(),
        Candidate {
            id: "rounded-score-collision".into(),
            parameters: Parameters::PngLossless,
            bytes: data.len(),
            data,
            score,
        },
    ];
    let strength = Strength::new(0).unwrap();
    assert_eq!(
        best(candidates.iter(), strength).unwrap().id,
        "rounded-score-collision"
    );
    let selected = best(candidates.iter(), strength).unwrap();
    let decoded = crate::decode_baseline(&selected.data).unwrap();
    assert_ne!(decoded.pixels, reference.pixels);
    assert_eq!(decoded.alpha, reference.alpha);
    verify_transparency(
        &reference,
        &selected.data,
        crate::resources::DEFAULT_MEMORY_BYTES,
    )
    .unwrap();
    changed.alpha = Some(image::GrayImage::from_pixel(17, 13, image::Luma([0])));
    let changed_bytes = crate::encode_png_lossless(&changed).unwrap();
    assert!(
        verify_transparency(
            &reference,
            &changed_bytes,
            crate::resources::DEFAULT_MEMORY_BYTES
        )
        .is_err()
    );
}

#[test]
fn light_detail_spatial_rejection_keeps_the_nearest_only_fallback() {
    let reference = Reference {
        pixels: image::RgbImage::from_fn(127, 97, |x, _| {
            let shade = if x % 8 == 3 {
                if x < 64 { 250 } else { 246 }
            } else {
                254
            };
            image::Rgb([shade; 3])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    let hist = palette::Histogram::new(&reference, &analysis);
    assert!(hist.protects_light_detail());
    let limits = Limits {
        pixel: 64.0,
        edge: 0.0,
        tile: 512.0,
    };

    let candidate = png_search::probe(&reference, &analysis, &hist, 256, limits, false)
        .unwrap()
        .expect("nearest-only exact fallback was lost")
        .encode(&reference, &analysis)
        .unwrap();
    assert!(matches!(
        candidate.parameters,
        Parameters::Png { coherence: 0, .. }
    ));
    assert_eq!(
        crate::decode_baseline(&candidate.data).unwrap().pixels,
        reference.pixels
    );
}

#[test]
fn png_density_is_preserved_and_copy_is_idempotent() {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: 3780,
            yppu: 3780,
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[255, 0, 0, 255, 0, 100, 200, 255])
            .unwrap();
        writer.finish().unwrap();
    }
    let reference = crate::decode_baseline(&bytes).unwrap();
    let analysis = Analysis::new(&reference.pixels).unwrap();
    let mut c = run_job(&reference, &analysis, Job::PngLossless, Strength::default())
        .unwrap()
        .unwrap();
    preserve_png_density(&bytes, &mut c).unwrap();
    let once = c.data.clone();
    preserve_png_density(&bytes, &mut c).unwrap();
    assert_eq!(c.data, once);
    let reader = png::Decoder::new(std::io::Cursor::new(&c.data))
        .read_info()
        .unwrap();
    assert_eq!(reader.info().pixel_dims.unwrap().xppu, 3780);
    assert_eq!(
        crate::decode_baseline(&c.data).unwrap().pixels,
        reference.pixels
    );
}

#[test]
fn transparent_mask_fast_path_preserves_every_sample_including_hidden_rgb() {
    let mut input = Vec::new();
    let mut encoder = png::Encoder::new(&mut input, 319, 157);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_filter(png::Filter::NoFilter);
    encoder.set_compression(png::Compression::Fastest);
    let pixels: Vec<_> = (0..319 * 157)
        .flat_map(|i| {
            let a = (i % 319 + i / 319) as u8;
            if a == 0 {
                [77, 88, 99, 0]
            } else {
                [9, 100, 255, a]
            }
        })
        .collect();
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();
    let result = compress(&input, Strength::default()).unwrap();
    assert!(result.id.starts_with("png-lossless-mask"));
    assert!(result.bytes < input.len());
    assert_eq!(result.score.loss, 0.);
    let decoded = crate::decode_baseline(&result.data).unwrap();
    assert_eq!(decoded.rgba().unwrap().as_raw(), &pixels);
}

#[test]
fn default_png_cannot_grow_or_exceed_frozen_error_limits() {
    let reference = Reference {
        pixels: image::RgbImage::from_fn(23, 17, |x, y| {
            image::Rgb([(x * 11) as u8, (y * 13) as u8, ((x + y) * 5) as u8])
        }),
        alpha: None,
        source_format: "test",
        jpeg_metadata: Default::default(),
    };
    let source = crate::encode_png_lossless(&reference).unwrap();
    let selected = compress(&source, Strength::default()).unwrap();
    assert!(selected.bytes <= source.len());
    assert!(Strength::default().limits().accepts(&selected.score));
    assert_eq!(selected.format(), "png");
}
