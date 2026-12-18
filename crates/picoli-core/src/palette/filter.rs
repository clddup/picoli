use crate::Error;
use image::RgbImage;

type IndexedData<'a> = Option<(&'a [u8], &'a [u8])>;
const FILTERS: [(png::Filter, &str); 5] = [
    (png::Filter::NoFilter, "none"),
    (png::Filter::Up, "up"),
    (png::Filter::Sub, "sub"),
    (png::Filter::Paeth, "paeth"),
    (png::Filter::Adaptive, "adaptive"),
];

#[derive(Clone, Copy)]
struct PngLayout<'a> {
    width: u32,
    height: u32,
    depth: png::BitDepth,
    color_type: png::ColorType,
    indexed: IndexedData<'a>,
}

fn encode_with_filter(
    data: &[u8],
    layout: PngLayout<'_>,
    filter: png::Filter,
    level: u8,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, layout.width, layout.height);
        encoder.set_depth(layout.depth);
        encoder.set_color(layout.color_type);
        if let Some((colors, transparencies)) = layout.indexed {
            encoder.set_palette(colors);
            if !transparencies.is_empty() {
                encoder.set_trns(transparencies);
            }
        }
        encoder.set_deflate_compression(png::DeflateCompression::Level(level));
        encoder.set_filter(filter);
        let mut writer = encoder
            .write_header()
            .map_err(|e| Error::Encoding(e.to_string()))?;
        writer
            .write_image_data(data)
            .map_err(|e| Error::Encoding(e.to_string()))?;
        writer
            .finish()
            .map_err(|e| Error::Encoding(e.to_string()))?;
    }
    Ok(bytes)
}

fn best_filtered_libdeflate(
    data: &[u8],
    layout: PngLayout<'_>,
    selected: [bool; 5],
    level: u8,
) -> Result<(Vec<u8>, &'static str), Error> {
    let encode_layout = crate::png_encode::PngLayout {
        width: layout.width,
        height: layout.height,
        depth: layout.depth,
        color_type: layout.color_type,
        indexed: layout.indexed,
    };
    let mut best: Option<(Vec<u8>, &'static str)> = None;
    for (index, &(filter, name)) in FILTERS.iter().enumerate() {
        if !selected[index] {
            continue;
        }
        let bytes = crate::png_encode::encode_with_filter(data, encode_layout, filter, level)?;
        if best.as_ref().is_none_or(|b| bytes.len() < b.0.len()) {
            best = Some((bytes, name));
        }
    }
    best.ok_or(Error::Encoding("no PNG filter candidates".into()))
}

// Thin outlines and empty margins make a few sampled rows misleading for
// masks. Price the full single-byte plane before the final DEFLATE pass.
pub(super) fn encode_mask_indices(
    indices: &[u8],
    palette: &[[u8; 3]],
    transparencies: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, &'static str), Error> {
    let layout = PngLayout {
        width,
        height,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Indexed,
        indexed: Some((palette.as_flattened(), transparencies)),
    };
    best_filtered_libdeflate(indices, layout, [true, true, true, true, false], 4)
}

fn best_filtered(
    data: &[u8],
    layout: PngLayout<'_>,
    selected: [bool; 5],
    level: u8,
) -> Result<(Vec<u8>, &'static str), Error> {
    let mut best: Option<(Vec<u8>, &'static str)> = None;
    for (index, &(filter, name)) in FILTERS.iter().enumerate() {
        if !selected[index] {
            continue;
        }
        let bytes = encode_with_filter(data, layout, filter, level)?;
        if best.as_ref().is_none_or(|b| bytes.len() < b.0.len()) {
            best = Some((bytes, name));
        }
    }
    best.ok_or(Error::Encoding("no PNG filter candidates".into()))
}

pub(crate) fn encode_data(
    data: &[u8],
    width: u32,
    height: u32,
    depth: png::BitDepth,
    color_type: png::ColorType,
    indexed: IndexedData<'_>,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_data_with(data, width, height, depth, color_type, indexed, false)
}

pub(super) fn encode_data_with(
    data: &[u8],
    width: u32,
    height: u32,
    depth: png::BitDepth,
    color_type: png::ColorType,
    indexed: IndexedData<'_>,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    let layout = PngLayout {
        width,
        height,
        depth,
        color_type,
        indexed,
    };
    let mut selected = [true; 5];
    let use_preview = height >= 192 && data.len() >= 65536;
    if use_preview {
        // Rank filters on first/middle/last row strips. Fast search uses level 1;
        // final candidate generation uses level 4 (followed by libdeflate packing).
        let preview_level = if fast { 1 } else { 4 };
        let stride = data.len() / height as usize;
        let strips = if !fast && u64::from(width) * u64::from(height) >= 1_048_576 {
            8
        } else {
            3
        };
        let mut preview = Vec::with_capacity(stride * 16 * strips);
        for index in 0..strips {
            let start = index * (height as usize - 16) / (strips - 1);
            preview.extend_from_slice(&data[start * stride..(start + 16) * stride]);
        }
        let preview_layout = PngLayout {
            height: (16 * strips) as u32,
            ..layout
        };
        let mut ranked = Vec::with_capacity(FILTERS.len());
        for (index, &(filter, _)) in FILTERS.iter().enumerate() {
            let bytes = encode_with_filter(&preview, preview_layout, filter, preview_level)?;
            ranked.push((bytes.len(), index));
        }
        ranked.sort_unstable();
        selected.fill(false);
        for (rank, &(bytes, index)) in ranked.iter().enumerate() {
            selected[index] = if fast {
                rank == 0
            } else {
                rank == 0 || (rank == 1 && bytes <= ranked[0].0 + ranked[0].0 / 100)
            };
        }
    }
    if fast {
        return best_filtered(data, layout, selected, 1);
    }
    // Rank candidate filters with `png::Encoder` above so filter ranking is
    // unchanged, then encode the chosen 1-2 filters once with libdeflate.
    let level = if data.len() >= 256 * 1024 { 4 } else { 6 };
    if !use_preview && data.len() >= 128 * 1024 {
        let mut ranked = Vec::with_capacity(FILTERS.len());
        for (index, &(filter, _)) in FILTERS.iter().enumerate() {
            let bytes = encode_with_filter(data, layout, filter, 1)?;
            ranked.push((bytes.len(), index));
        }
        ranked.sort_unstable();
        selected.fill(false);
        for (rank, &(bytes, index)) in ranked.iter().enumerate() {
            selected[index] = rank == 0 || (rank == 1 && bytes <= ranked[0].0 + ranked[0].0 / 50);
        }
    }
    best_filtered_libdeflate(data, layout, selected, level)
}

pub(crate) fn strip_price_truecolor(mapped: &RgbImage) -> Result<usize, Error> {
    let width = mapped.width();
    let height = mapped.height() as usize;
    let stride = width as usize * 3;
    let raw = mapped.as_raw();
    let strips = 8usize;
    let mut sample = Vec::with_capacity(stride * 16 * strips);
    for s in 0..strips {
        let start = s * (height - 16) / (strips - 1);
        sample.extend_from_slice(&raw[start * stride..(start + 16) * stride]);
    }
    let layout = PngLayout {
        width,
        height: (16 * strips) as u32,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Rgb,
        indexed: None,
    };
    Ok(best_filtered(&sample, layout, [true; 5], 1)?.0.len())
}

pub(crate) fn strip_price_indexed(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
) -> Result<usize, Error> {
    let (bits, depth) = match palette.len() {
        1..=2 => (1, png::BitDepth::One),
        3..=4 => (2, png::BitDepth::Two),
        5..=16 => (4, png::BitDepth::Four),
        17..=256 => (8, png::BitDepth::Eight),
        _ => return Err(Error::Argument("palette must have 1..=256 entries")),
    };
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    let w = width as usize;
    let h = height as usize;
    let strips = 8usize;
    let sample_h = 16 * strips;
    let sample = if bits == 8 {
        let mut buf = Vec::with_capacity(w * sample_h);
        for s in 0..strips {
            let start = s * (h - 16) / (strips - 1);
            buf.extend_from_slice(&indices[start * w..(start + 16) * w]);
        }
        buf
    } else {
        let stride = (w * bits).div_ceil(8);
        let mut buf = vec![0u8; stride * sample_h];
        let mut out_y = 0usize;
        for s in 0..strips {
            let start = s * (h - 16) / (strips - 1);
            for y in start..start + 16 {
                let row = &indices[y * w..(y + 1) * w];
                let dst = &mut buf[out_y * stride..(out_y + 1) * stride];
                for (x, &index) in row.iter().enumerate() {
                    let bit = x * bits;
                    dst[bit / 8] |= index << (8 - bits - bit % 8);
                }
                out_y += 1;
            }
        }
        buf
    };
    let layout = PngLayout {
        width,
        height: sample_h as u32,
        depth,
        color_type: png::ColorType::Indexed,
        indexed: Some((&colors, &[])),
    };
    Ok(best_filtered(&sample, layout, [true; 5], 1)?.0.len())
}

pub(crate) fn encode_fixed_indexed(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
    filter: &'static str,
) -> Result<(Vec<u8>, &'static str), Error> {
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    let layout = PngLayout {
        width,
        height,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Indexed,
        indexed: Some((&colors, &[])),
    };
    let kind = FILTERS
        .iter()
        .find(|entry| entry.1 == filter)
        .ok_or(Error::Argument("unknown preview filter"))?
        .0;
    Ok((encode_with_filter(indices, layout, kind, 0)?, filter))
}

pub(crate) fn encode_fixed_indexed_libdeflate(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
    filter: &'static str,
    level: u8,
) -> Result<(Vec<u8>, usize), Error> {
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    let layout = crate::png_encode::PngLayout {
        width,
        height,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Indexed,
        indexed: Some((&colors, &[])),
    };
    let kind = FILTERS
        .iter()
        .find(|entry| entry.1 == filter)
        .ok_or(Error::Argument("unknown preview filter"))?
        .0;
    crate::png_encode::encode_with_filter_stats(indices, layout, kind, level)
}

/// Price only a bounded set of rows with the actual large-PNG backend.
pub(crate) fn final_indexed_preview_price(
    indices: &[u8],
    colors: &[[u8; 3]],
    width: u32,
    height: u32,
    budget: u64,
) -> Result<usize, Error> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || w.checked_mul(h) != Some(indices.len()) {
        return Err(Error::Argument("invalid indexed preview dimensions"));
    }
    const SAMPLE_BYTES: usize = 512 * 1024;
    if w > SAMPLE_BYTES {
        return Ok(usize::MAX);
    }
    let strips = (SAMPLE_BYTES / w).clamp(1, 8);
    let rows = (SAMPLE_BYTES / w.saturating_mul(strips).max(1))
        .clamp(1, 16)
        .min(h);
    let mut sample = Vec::with_capacity(w * strips * rows);
    for strip in 0..strips {
        let start = strip * (h - rows) / (strips - 1).max(1);
        sample.extend_from_slice(&indices[start * w..(start + rows) * w]);
    }
    let sample_height = strips * rows;
    if sample.len().saturating_add(sample_height) as u64 > budget / 4 {
        return Ok(usize::MAX);
    }
    let (data, zlib_bytes) =
        encode_fixed_indexed_libdeflate(&sample, colors, width, sample_height as u32, "none", 6)?;
    let overhead = data.len().saturating_sub(zlib_bytes);
    Ok(zlib_bytes
        .saturating_mul(h)
        .div_ceil(sample_height)
        .saturating_add(overhead))
}
