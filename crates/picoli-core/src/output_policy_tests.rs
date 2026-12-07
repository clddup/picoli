use crate::{
    analysis::Analysis,
    quality::{self, OutputPolicy, Strength},
    resources::DEFAULT_MEMORY_BYTES,
};
use image::{ImageEncoder, RgbaImage, codecs::png::PngEncoder};

fn textured_png(alpha: u8) -> Vec<u8> {
    let image = RgbaImage::from_fn(192, 160, |x, y| {
        let h = (x.wrapping_mul(0x9e37) ^ y.wrapping_mul(0x85eb)).wrapping_mul(0xc2b2);
        let noise = (h >> 12) as u8 % 9;
        image::Rgba([
            ((x * 230 / 192) as u8).saturating_add(noise),
            ((y * 230 / 160) as u8).saturating_add(noise),
            (((x + y) * 230 / 352) as u8).saturating_add(noise),
            if x == 0 && y == 0 { alpha } else { 255 },
        ])
    });
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    bytes
}
fn run(bytes: &[u8], policy: OutputPolicy) -> crate::optimize::Candidate {
    quality::compress_with_policy(bytes, Strength::default(), DEFAULT_MEMORY_BYTES, policy).unwrap()
}
#[test]
fn preserve_policy_is_default_and_byte_identical_to_existing_api() {
    assert_eq!(OutputPolicy::default(), OutputPolicy::Preserve);
    let png = textured_png(255);
    let before =
        quality::compress_with_budget(&png, Strength::default(), DEFAULT_MEMORY_BYTES).unwrap();
    assert_eq!(before.data, run(&png, OutputPolicy::Preserve).data);
    assert_eq!(before.format(), "png");
}
#[test]
fn opaque_png_chooses_only_smaller_actually_admitted_jpeg() {
    let source = textured_png(255);
    let normal = run(&source, OutputPolicy::Preserve);
    let enhanced = run(&source, OutputPolicy::AllowJpeg);
    assert_eq!(
        enhanced.format(),
        "jpeg",
        "fixture should exercise a real conversion: normal {}, enhanced {}",
        normal.bytes,
        enhanced.bytes
    );
    assert!(enhanced.bytes < normal.bytes);
    assert_eq!(enhanced.bytes, enhanced.data.len());
    let reference = crate::decode_baseline(&source).unwrap();
    let actual = crate::decode_baseline(&enhanced.data).unwrap();
    assert_eq!(actual.pixels.dimensions(), reference.pixels.dimensions());
    assert!(actual.alpha.is_none());
    let analysis = Analysis::for_reference(&reference, DEFAULT_MEMORY_BYTES).unwrap();
    assert!(
        Strength::default()
            .limits()
            .accepts(&analysis.score(&actual.pixels).unwrap())
    );
}
#[test]
fn even_one_nonopaque_pixel_keeps_normal_png_and_hidden_rgb() {
    for alpha in [0, 254] {
        let source = textured_png(alpha);
        let normal = run(&source, OutputPolicy::Preserve);
        let enhanced = run(&source, OutputPolicy::AllowJpeg);
        assert_eq!(enhanced.format(), "png");
        assert_eq!(normal.data, enhanced.data);
        let reference = crate::decode_baseline(&source).unwrap();
        quality::verify_transparency(&reference, &enhanced.data, DEFAULT_MEMORY_BYTES).unwrap();
    }
}
#[test]
fn original_jpeg_has_identical_results_under_both_policies() {
    let reference = crate::decode_baseline(&textured_png(255)).unwrap();
    let jpeg = crate::encode_jpeg_baseline(&reference, 80).unwrap();
    let normal = run(&jpeg, OutputPolicy::Preserve);
    let enhanced = run(&jpeg, OutputPolicy::AllowJpeg);
    assert_eq!(normal.data, enhanced.data);
    assert_eq!(enhanced.format(), "jpeg");
}
#[test]
fn tiny_png_does_not_grow_to_jpeg() {
    let reference = crate::Reference {
        pixels: image::RgbImage::from_pixel(1, 1, image::Rgb([255; 3])),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let source = crate::encode_png_lossless(&reference).unwrap();
    assert_eq!(
        run(&source, OutputPolicy::Preserve).data,
        run(&source, OutputPolicy::AllowJpeg).data
    );
}
#[test]
fn png_wider_than_jpeg_limit_stays_supported() {
    let reference = crate::Reference {
        pixels: image::RgbImage::from_pixel(65536, 1, image::Rgb([255; 3])),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let source = crate::encode_png_lossless(&reference).unwrap();
    assert_eq!(
        run(&source, OutputPolicy::Preserve).data,
        run(&source, OutputPolicy::AllowJpeg).data
    );
}
#[test]
fn strength_zero_uses_existing_limits_not_a_new_conversion_exception() {
    let source = textured_png(255);
    let normal = quality::compress_with_policy(
        &source,
        Strength::new(0).unwrap(),
        DEFAULT_MEMORY_BYTES,
        OutputPolicy::Preserve,
    )
    .unwrap();
    let result = quality::compress_with_policy(
        &source,
        Strength::new(0).unwrap(),
        DEFAULT_MEMORY_BYTES,
        OutputPolicy::AllowJpeg,
    )
    .unwrap();
    assert!(result.bytes <= normal.bytes);
    let reference = crate::decode_baseline(&source).unwrap();
    let decoded = crate::decode_baseline(&result.data).unwrap();
    let analysis = Analysis::for_reference(&reference, DEFAULT_MEMORY_BYTES).unwrap();
    assert!(
        Strength::new(0)
            .unwrap()
            .limits()
            .accepts(&analysis.score(&decoded.pixels).unwrap())
    );
}
