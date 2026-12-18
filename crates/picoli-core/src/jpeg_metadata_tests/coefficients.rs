use super::*;

#[test]
fn coefficient_refinement_preserves_display_metadata() {
    let mut source = metadata_source();
    assert_eq!(&source[2..4], &[0xff, 0xe1]);
    // Install a nondefault, nonsquare JFIF density as well as split ICC/EXIF.
    let jfif_offset = source.windows(5).position(|w| w == b"JFIF\0").unwrap();
    source[jfif_offset + 7] = 1;
    source[jfif_offset + 8..jfif_offset + 10].copy_from_slice(&144u16.to_be_bytes());
    source[jfif_offset + 10..jfif_offset + 12].copy_from_slice(&72u16.to_be_bytes());
    let snapshot = source.clone();
    let reference = decode_baseline(&source).unwrap();
    let analysis = Analysis::for_reference(&reference, resources::DEFAULT_MEMORY_BYTES).unwrap();
    let metadata = reference.jpeg_metadata.attach(plain()).unwrap();
    for sampling in [444, 422, 420] {
        for scans in [2, 4] {
            let options = jpeg::Encoding {
                shape: Shape::Standard,
                sampling,
                scale: 60,
                scans,
                entropy: jpeg::Entropy::ScanHuffman,
                q_percent: 100,
                rdo_lambda: 0,
                weighted_sampling: false,
            };
            let control = jpeg::encode_entropy(
                &reference,
                &analysis,
                Shape::Standard,
                sampling,
                60,
                scans,
                jpeg::Entropy::ScanHuffman,
            )
            .unwrap();
            assert_eq!(
                jpeg::encode_config(&reference, &analysis, options).unwrap(),
                control
            );
            check_requantization(&reference, &analysis, options, &metadata);
        }
    }
    check_repacking(&source, &reference, &metadata);
    assert_eq!(source, snapshot);
}

fn check_repacking(source: &[u8], reference: &Reference, metadata: &[u8]) {
    let zero = quality::compress(source, Strength::new(0).unwrap()).unwrap();
    assert!(zero.bytes < source.len());
    let decoded = decode_baseline(&zero.data).unwrap();
    assert_eq!(decoded.pixels, reference.pixels);
    assert_eq!(decoded.jpeg_metadata.attach(plain()).unwrap(), metadata);
}

fn check_requantization(
    reference: &Reference,
    analysis: &Analysis,
    options: jpeg::Encoding,
    metadata: &[u8],
) {
    for (q_percent, rdo_lambda, weighted_sampling) in
        [(95, 256, false), (90, 1024, false), (95, 256, true)]
    {
        let data = jpeg::encode_config(
            reference,
            analysis,
            jpeg::Encoding {
                q_percent,
                rdo_lambda,
                weighted_sampling,
                ..options
            },
        )
        .unwrap();
        let decoded = decode_baseline(&data).unwrap();
        assert_eq!(decoded.pixels.dimensions(), reference.pixels.dimensions());
        assert_eq!(decoded.alpha, reference.alpha);
        assert_eq!(decoded.jpeg_metadata.attach(plain()).unwrap(), metadata);
    }
    for q_percent in [0, 101] {
        assert!(
            jpeg::encode_config(
                reference,
                analysis,
                jpeg::Encoding {
                    q_percent,
                    ..options
                }
            )
            .is_err()
        );
    }
}

#[test]
fn zero_strength_repacks_jpeg_without_changing_a_single_pixel() {
    let reference = Reference {
        pixels: image::RgbImage::from_fn(321, 241, |x, y| {
            image::Rgb([(x / 3) as u8, (y / 2) as u8, (x / 5 + y / 3) as u8])
        }),
        alpha: None,
        source_format: "jpeg",
        jpeg_metadata: Default::default(),
    };
    let input = crate::encode_jpeg_baseline(&reference, 90).unwrap();
    let before = crate::decode_baseline(&input).unwrap();
    let result = quality::compress(&input, Strength::new(0).unwrap()).unwrap();
    assert!(result.bytes < input.len());
    assert_eq!(result.format(), "jpeg");
    assert_eq!(result.score.loss, 0.);
    assert_eq!(
        crate::decode_baseline(&result.data).unwrap().pixels,
        before.pixels
    );
}

#[test]
fn unsupported_source_sampling_keeps_the_original() {
    let mut source = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut source, 82);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_0);
    let pixels = RgbImage::from_fn(79, 63, |x, y| {
        image::Rgb([(x * 3) as u8, (y * 4) as u8, (x * y) as u8])
    });
    encoder
        .encode(pixels.as_raw(), 79, 63, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    let result = quality::compress(&source, Strength::new(0).unwrap()).unwrap();
    assert_eq!(result.data, source);
}
