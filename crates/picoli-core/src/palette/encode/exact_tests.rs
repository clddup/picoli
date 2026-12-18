use super::*;

#[test]
fn rgb_filter_preview_keeps_full_dimensions_and_exact_pixels() {
    let reference = Reference {
        pixels: RgbImage::from_fn(273, 197, |x, y| {
            image::Rgb([(x * 7) as u8, (y * 11) as u8, (x + y * 13) as u8])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let (data, _) = encode_truecolor(&reference, &reference.pixels).unwrap();
    let decoded = crate::decode_baseline(&data).unwrap();
    assert_eq!(decoded.pixels, reference.pixels);
    assert!(decoded.alpha.is_none());
}

#[test]
fn exhaustive_indexed_filters_keep_odd_width_packed_rows_exact() {
    let palette = [[11, 33, 77], [220, 180, 60], [40, 210, 90]];
    let (width, height) = (1025, 257);
    let indices: Vec<_> = (0..width * height)
        .map(|i| ((i * 71 + i / width) % 3) as u8)
        .collect();
    let (data, _) = encode(&indices, &palette, width, height).unwrap();
    let decoded = crate::decode_baseline(&data).unwrap();
    assert_eq!(decoded.pixels.dimensions(), (width, height));
    for (p, index) in decoded.pixels.pixels().zip(indices) {
        assert_eq!(p.0, palette[usize::from(index)]);
    }
}

#[test]
fn exhaustive_rgba_filters_keep_dimensions_and_every_sample_exact() {
    let reference = Reference {
        pixels: RgbImage::from_fn(273, 197, |x, y| {
            image::Rgb([(x * 7) as u8, (y * 11) as u8, (x + y * 13) as u8])
        }),
        alpha: Some(image::GrayImage::from_fn(273, 197, |x, y| {
            image::Luma([(x + y * 273) as u8])
        })),
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let (data, _) = encode_truecolor(&reference, &reference.pixels).unwrap();
    assert_eq!(
        crate::decode_baseline(&data).unwrap().rgba().unwrap(),
        reference.rgba().unwrap()
    );
}

#[test]
fn all_gray_levels_survive_exact_representation_optimization() {
    let reference = Reference {
        pixels: RgbImage::from_fn(256, 64, |x, y| {
            let mut n = (x + y * 256)
                .wrapping_mul(747796405)
                .wrapping_add(2891336453);
            n ^= n >> 16;
            image::Rgb([n as u8; 3])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let data = crate::encode_png_lossless(&reference).unwrap();
    let decoded = crate::decode_baseline(&data).unwrap();
    assert_eq!(decoded.pixels, reference.pixels);
    assert!(decoded.alpha.is_none());
    assert!(
        data.len()
            < encode_truecolor(&reference, &reference.pixels)
                .unwrap()
                .0
                .len()
    );
    assert_eq!(
        data[25], 0,
        "full-range gray data needs no RGB or palette overhead"
    );
}

#[test]
fn close_sparse_colors_and_alpha_are_not_merged_by_histogram_cells() {
    let colors = [[11, 12, 13], [12, 13, 14], [13, 14, 15], [14, 15, 16]];
    let reference = Reference {
        pixels: RgbImage::from_fn(65, 33, |x, y| {
            image::Rgb(colors[((x + y * 65) % 4) as usize])
        }),
        alpha: Some(image::GrayImage::from_fn(65, 33, |x, y| {
            image::Luma([((x + y) % 7 * 40) as u8])
        })),
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let data = crate::encode_png_lossless(&reference).unwrap();
    let decoded = crate::decode_baseline(&data).unwrap();
    assert_eq!(decoded.rgba().unwrap(), reference.rgba().unwrap());
}

#[test]
fn mask_preserves_sparse_full_and_packed_alpha_as_well_as_hidden_rgb() {
    for levels in [1, 2, 4, 13, 17, 128, 256] {
        let alpha = image::GrayImage::from_fn(263, 75, |x, y| {
            image::Luma([(((x + y) * 53 % levels) * 255 / (levels - 1).max(1)) as u8])
        });
        let pixels = RgbImage::from_fn(263, 75, |x, y| {
            image::Rgb(if alpha.get_pixel(x, y)[0] == 0 {
                [9, 8, 7]
            } else {
                [11, 170, 246]
            })
        });
        let reference = Reference {
            pixels,
            alpha: Some(alpha),
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let bytes = encode_mask(&reference).unwrap().unwrap().data;
        let decoded = crate::decode_baseline(&bytes).unwrap();
        assert_eq!(decoded.alpha, reference.alpha);
        assert_eq!(decoded.pixels, reference.pixels);
    }
}

#[test]
fn mask_falls_back_even_for_one_changed_hidden_or_visible_channel() {
    for x in [0, 1, 2] {
        let mut pixels = RgbImage::new(33, 33);
        pixels.get_pixel_mut(x, 27)[2] = 1;
        let reference = Reference {
            pixels,
            alpha: Some(image::GrayImage::from_fn(33, 33, |x, _| {
                image::Luma([[0, 1, 255][x as usize % 3]])
            })),
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        assert!(encode_mask(&reference).unwrap().is_none());
    }
}
