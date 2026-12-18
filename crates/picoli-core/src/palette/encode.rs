use super::filter::{encode_data, encode_data_with};
use crate::{Error, Reference};
use image::RgbImage;

#[cfg(test)]
pub(crate) fn encode(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_indexed(indices, palette, &[], width, height)
}

pub(crate) fn encode_for_reference(
    reference: &Reference,
    indices: &[u8],
    palette: &[[u8; 3]],
    mapped: &RgbImage,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_for_reference_with(reference, indices, palette, Some(mapped), false)
}

pub(crate) fn encode_for_reference_with(
    reference: &Reference,
    indices: &[u8],
    palette: &[[u8; 3]],
    mapped: Option<&RgbImage>,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    let Some(alpha) = &reference.alpha else {
        return encode_indexed_with(
            indices,
            palette,
            &[],
            reference.pixels.width(),
            reference.pixels.height(),
            fast,
        );
    };
    let mapped = mapped.ok_or(Error::Argument("missing mapped RGB for transparent PNG"))?;
    let rgba = mapped_rgba(reference, mapped, alpha)?;
    let mut best = encode_data_with(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
        png::BitDepth::Eight,
        png::ColorType::Rgba,
        None,
        fast,
    )?;
    if let Some(indexed) = try_indexed_rgba(
        rgba.pixels().map(|p| p.0),
        rgba.width(),
        rgba.height(),
        fast,
        indices.len(),
    )? && indexed.0.len() < best.0.len()
    {
        best = indexed;
    }
    Ok(best)
}

pub(crate) const MASK_MAPPING: &str = "exact_alpha";

pub(crate) struct Mask {
    pub data: Vec<u8>,
    pub filter: &'static str,
    pub order: &'static str,
}

/// A single ink with varying opacity needs no RGB training. Order entries by
/// alpha rather than first appearance so PNG predictors see smooth gradients.
pub(crate) fn encode_mask(reference: &Reference) -> Result<Option<Mask>, Error> {
    let Some(alpha) = &reference.alpha else {
        return Ok(None);
    };
    let (width, height) = reference.pixels.dimensions();
    if alpha.dimensions() != (width, height) {
        return Err(Error::Argument("alpha dimensions differ from RGB"));
    }
    let mut colors = [None; 2];
    let mut used = [false; 256];
    let mut first_seen = Vec::new();
    for (rgb, &a) in reference.pixels.pixels().zip(alpha.as_raw()) {
        // Zero alpha can have its own hidden RGB, but never discard variations.
        let color = &mut colors[usize::from(a != 0)];
        if *color.get_or_insert(rgb.0) != rgb.0 {
            return Ok(None);
        }
        if !used[a as usize] {
            first_seen.push(a);
            used[a as usize] = true;
        }
    }
    // Small gradients can cost more in PLTE/tRNS than in RGBA. Keep the
    // general search if the palette alone exceeds 1/16 of the index plane.
    if first_seen.len() > 16 && 16 * 4 * first_seen.len() > alpha.len() {
        return Ok(None);
    }
    let sorted: Vec<_> = (0..=255u8).filter(|&a| used[a as usize]).collect();
    let mut best = mask_layout(alpha, colors, &sorted, "alpha")?;
    // Without prediction, first occurrence can give cheaper DEFLATE literals.
    if best.filter == "none" && first_seen.len() > 16 && first_seen != sorted {
        let alt = mask_layout(alpha, colors, &first_seen, "first_seen")?;
        if alt.data.len() < best.data.len() {
            best = alt;
        }
    }
    Ok(Some(best))
}

fn mask_layout(
    alpha: &image::GrayImage,
    colors: [Option<[u8; 3]>; 2],
    levels: &[u8],
    order: &'static str,
) -> Result<Mask, Error> {
    let mut palette = Vec::with_capacity(levels.len());
    let mut lut = [0; 256];
    for (i, &a) in levels.iter().enumerate() {
        lut[a as usize] = i as u8;
        palette.push(colors[usize::from(a != 0)].expect("observed alpha has a color"));
    }
    let trns = levels.strip_suffix(&[255]).unwrap_or(levels);
    let indices: Vec<_> = alpha.as_raw().iter().map(|&a| lut[a as usize]).collect();
    let (width, height) = alpha.dimensions();
    let (data, filter) = if palette.len() <= 16 {
        encode_indexed(&indices, &palette, trns, width, height)?
    } else {
        super::filter::encode_mask_indices(&indices, &palette, trns, width, height)?
    };
    Ok(Mask {
        data,
        filter,
        order,
    })
}

// Never coarsen alpha or merge hidden colors to fit the 256-entry limit.
fn try_indexed_rgba(
    pixels: impl Iterator<Item = [u8; 4]>,
    width: u32,
    height: u32,
    fast: bool,
    capacity: usize,
) -> Result<Option<(Vec<u8>, &'static str)>, Error> {
    let mut lookup = std::collections::BTreeMap::new();
    let mut colors = Vec::new();
    let mut transparencies = Vec::new();
    let mut indices = Vec::with_capacity(capacity);
    for rgba in pixels {
        let index = if let Some(&index) = lookup.get(&rgba) {
            index
        } else {
            if colors.len() == 256 {
                return Ok(None);
            }
            let index = colors.len() as u8;
            lookup.insert(rgba, index);
            colors.push([rgba[0], rgba[1], rgba[2]]);
            transparencies.push(rgba[3]);
            index
        };
        indices.push(index);
    }
    while transparencies.last() == Some(&255) {
        transparencies.pop();
    }
    encode_indexed_with(&indices, &colors, &transparencies, width, height, fast).map(Some)
}

fn mapped_rgba(
    reference: &Reference,
    mapped: &RgbImage,
    alpha: &image::GrayImage,
) -> Result<image::RgbaImage, Error> {
    if alpha.dimensions() != mapped.dimensions()
        || mapped.dimensions() != reference.pixels.dimensions()
    {
        return Err(Error::Argument("alpha dimensions differ from mapped RGB"));
    }
    Ok(image::RgbaImage::from_fn(
        mapped.width(),
        mapped.height(),
        |x, y| {
            let a = alpha.get_pixel(x, y)[0];
            let rgb = if a == 0 {
                reference.pixels.get_pixel(x, y)
            } else {
                mapped.get_pixel(x, y)
            };
            image::Rgba([rgb[0], rgb[1], rgb[2], a])
        },
    ))
}

pub(crate) fn encode_truecolor(
    reference: &Reference,
    mapped: &RgbImage,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_truecolor_with(reference, mapped, false)
}

pub(crate) fn encode_truecolor_with(
    reference: &Reference,
    mapped: &RgbImage,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    if mapped.dimensions() != reference.pixels.dimensions() {
        return Err(Error::Argument("mapped dimensions differ from reference"));
    }
    if let Some(alpha) = &reference.alpha {
        let rgba = mapped_rgba(reference, mapped, alpha)?;
        encode_data_with(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            png::BitDepth::Eight,
            png::ColorType::Rgba,
            None,
            fast,
        )
    } else {
        encode_data_with(
            mapped.as_raw(),
            mapped.width(),
            mapped.height(),
            png::BitDepth::Eight,
            png::ColorType::Rgb,
            None,
            fast,
        )
    }
}

pub(crate) fn encode_indexed(
    indices: &[u8],
    palette: &[[u8; 3]],
    transparencies: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_indexed_with(indices, palette, transparencies, width, height, false)
}

fn encode_indexed_with(
    indices: &[u8],
    palette: &[[u8; 3]],
    transparencies: &[u8],
    width: u32,
    height: u32,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    let (bits, depth) = match palette.len() {
        1..=2 => (1, png::BitDepth::One),
        3..=4 => (2, png::BitDepth::Two),
        5..=16 => (4, png::BitDepth::Four),
        17..=256 => (8, png::BitDepth::Eight),
        _ => return Err(Error::Argument("palette must have 1..=256 entries")),
    };
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    if bits == 8 {
        return encode_data_with(
            indices,
            width,
            height,
            depth,
            png::ColorType::Indexed,
            Some((&colors, transparencies)),
            fast,
        );
    }
    let stride = (width as usize * bits).div_ceil(8);
    let mut packed = vec![0u8; stride * height as usize];
    for (i, &index) in indices.iter().enumerate() {
        let (x, y) = (i % width as usize, i / width as usize);
        packed[y * stride + x * bits / 8] |= index << (8 - bits - (x * bits) % 8);
    }
    encode_data_with(
        &packed,
        width,
        height,
        depth,
        png::ColorType::Indexed,
        Some((&colors, transparencies)),
        fast,
    )
}

/// Exact representation changes only; do not train a coarse histogram here.
pub(crate) fn encode_exact(reference: &Reference) -> Result<Option<Vec<u8>>, Error> {
    let (width, height) = reference.pixels.dimensions();
    if reference
        .alpha
        .as_ref()
        .is_some_and(|a| a.dimensions() != (width, height))
    {
        return Err(Error::Argument("alpha dimensions differ from RGB"));
    }
    let mut best = None;
    if reference
        .pixels
        .pixels()
        .all(|p| p[0] == p[1] && p[1] == p[2])
    {
        let mut data = Vec::with_capacity(
            reference.pixels.len() / 3 * if reference.alpha.is_some() { 2 } else { 1 },
        );
        for (i, p) in reference.pixels.pixels().enumerate() {
            data.push(p[0]);
            if let Some(alpha) = &reference.alpha {
                data.push(alpha.as_raw()[i]);
            }
        }
        let color_type = if reference.alpha.is_some() {
            png::ColorType::GrayscaleAlpha
        } else {
            png::ColorType::Grayscale
        };
        best = Some(encode_data(&data, width, height, png::BitDepth::Eight, color_type, None)?.0);
    }
    let pixels = reference.pixels.pixels().enumerate().map(|(i, p)| {
        let a = reference
            .alpha
            .as_ref()
            .map_or(255, |alpha| alpha.as_raw()[i]);
        [p[0], p[1], p[2], a]
    });
    if let Some((indexed, _)) = try_indexed_rgba(pixels, width, height, false, 0)?
        && best
            .as_ref()
            .is_none_or(|bytes| indexed.len() < bytes.len())
    {
        best = Some(indexed);
    }
    Ok(best)
}

#[cfg(test)]
mod exact_tests;
