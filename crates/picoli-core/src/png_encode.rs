//! Fast PNG chunk serialization and scanline filtering backed by `libdeflater`.
//! Replaces `png`/`miniz_oxide` deflate overhead while producing standard RFC 2083 PNGs.

pub(crate) mod lattice;

use crate::Error;
use crc32fast::Hasher;
use libdeflater::{CompressionLvl, Compressor};

pub(crate) type IndexedData<'a> = Option<(&'a [u8], &'a [u8])>;

#[derive(Clone, Copy)]
pub(crate) struct PngLayout<'a> {
    pub width: u32,
    pub height: u32,
    pub depth: png::BitDepth,
    pub color_type: png::ColorType,
    pub indexed: IndexedData<'a>,
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let mut crc = Hasher::new();
    crc.update(kind);
    crc.update(payload);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

#[inline(always)]
pub(crate) fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = i16::from(a);
    let b = i16::from(b);
    let c = i16::from(c);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

pub(crate) fn filter_row_fixed(
    filter_type: u8,
    row: &[u8],
    prev: &[u8],
    bpp: usize,
    dst: &mut [u8],
    has_prev: bool,
) {
    dst[0] = filter_type;
    let body = &mut dst[1..];
    match filter_type {
        0 => body.copy_from_slice(row),
        1 => {
            body[..bpp].copy_from_slice(&row[..bpp]);
            for i in bpp..row.len() {
                body[i] = row[i].wrapping_sub(row[i - bpp]);
            }
        }
        2 => {
            if has_prev {
                for (d, (&cur, &up)) in body.iter_mut().zip(row.iter().zip(prev.iter())) {
                    *d = cur.wrapping_sub(up);
                }
            } else {
                body.copy_from_slice(row);
            }
        }
        3 => {
            if has_prev {
                for i in 0..bpp {
                    body[i] = row[i].wrapping_sub(prev[i] >> 1);
                }
                for i in bpp..row.len() {
                    let avg = ((u16::from(row[i - bpp]) + u16::from(prev[i])) >> 1) as u8;
                    body[i] = row[i].wrapping_sub(avg);
                }
            } else {
                body[..bpp].copy_from_slice(&row[..bpp]);
                for i in bpp..row.len() {
                    body[i] = row[i].wrapping_sub(row[i - bpp] >> 1);
                }
            }
        }
        4 => {
            if has_prev {
                for i in 0..bpp {
                    body[i] = row[i].wrapping_sub(prev[i]);
                }
                for i in bpp..row.len() {
                    body[i] = row[i].wrapping_sub(paeth(row[i - bpp], prev[i], prev[i - bpp]));
                }
            } else {
                body[..bpp].copy_from_slice(&row[..bpp]);
                for i in bpp..row.len() {
                    body[i] = row[i].wrapping_sub(row[i - bpp]);
                }
            }
        }
        _ => unreachable!(),
    }
}

fn filter_row_adaptive(
    row: &[u8],
    prev: &[u8],
    bpp: usize,
    dst: &mut [u8],
    scratch: &mut [u8],
    has_prev: bool,
) {
    let stride = row.len();
    // Match `png` crate Adaptive heuristic order: [Up(2), Sub(1), Avg(3), Paeth(4)] with `<=`.
    // On row 0 (`!has_prev`), Up behaves identically to NoFilter(0).
    let mut best_sum = u32::MAX;
    dst[0] = 0;

    for candidate in [2u8, 1, 3, 4] {
        let mut sum = 0u32;
        let mut aborted = false;
        match candidate {
            2 => {
                if has_prev {
                    for (i, (&cur, &up)) in row.iter().zip(prev.iter()).enumerate() {
                        let v = cur.wrapping_sub(up);
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                    }
                } else {
                    for (i, &cur) in row.iter().enumerate() {
                        scratch[i] = cur;
                        sum += u32::from((cur as i8).unsigned_abs());
                    }
                }
            }
            1 => {
                for i in 0..bpp {
                    let v = row[i];
                    scratch[i] = v;
                    sum += u32::from((v as i8).unsigned_abs());
                }
                if sum > best_sum {
                    continue;
                }
                for i in bpp..stride {
                    let v = row[i].wrapping_sub(row[i - bpp]);
                    scratch[i] = v;
                    sum += u32::from((v as i8).unsigned_abs());
                    if sum > best_sum {
                        aborted = true;
                        break;
                    }
                }
            }
            3 => {
                if has_prev {
                    for i in 0..bpp {
                        let v = row[i].wrapping_sub(prev[i] >> 1);
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                    }
                    if sum > best_sum {
                        continue;
                    }
                    for i in bpp..stride {
                        let avg = ((u16::from(row[i - bpp]) + u16::from(prev[i])) >> 1) as u8;
                        let v = row[i].wrapping_sub(avg);
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                        if sum > best_sum {
                            aborted = true;
                            break;
                        }
                    }
                } else {
                    for i in 0..bpp {
                        let v = row[i];
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                    }
                    if sum > best_sum {
                        continue;
                    }
                    for i in bpp..stride {
                        let v = row[i].wrapping_sub(row[i - bpp] >> 1);
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                        if sum > best_sum {
                            aborted = true;
                            break;
                        }
                    }
                }
            }
            4 => {
                if has_prev {
                    for i in 0..bpp {
                        let v = row[i].wrapping_sub(prev[i]);
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                    }
                    if sum > best_sum {
                        continue;
                    }
                    for i in bpp..stride {
                        let v = row[i].wrapping_sub(paeth(row[i - bpp], prev[i], prev[i - bpp]));
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                        if sum > best_sum {
                            aborted = true;
                            break;
                        }
                    }
                } else {
                    for i in 0..bpp {
                        let v = row[i];
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                    }
                    if sum > best_sum {
                        continue;
                    }
                    for i in bpp..stride {
                        let v = row[i].wrapping_sub(row[i - bpp]);
                        scratch[i] = v;
                        sum += u32::from((v as i8).unsigned_abs());
                        if sum > best_sum {
                            aborted = true;
                            break;
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
        if !aborted && sum <= best_sum {
            best_sum = sum;
            dst[0] = candidate;
            dst[1..].copy_from_slice(&scratch[..stride]);
            if best_sum == 0 {
                break;
            }
        }
    }
}

pub(crate) fn encode_with_filter(
    data: &[u8],
    layout: PngLayout<'_>,
    filter: png::Filter,
    level: u8,
) -> Result<Vec<u8>, Error> {
    Ok(encode_with_filter_stats(data, layout, filter, level)?.0)
}

pub(crate) fn encode_with_filter_stats(
    data: &[u8],
    layout: PngLayout<'_>,
    filter: png::Filter,
    level: u8,
) -> Result<(Vec<u8>, usize), Error> {
    if layout.width == 0 || layout.height == 0 {
        return Err(Error::Argument("PNG dimensions must be positive"));
    }
    let samples = match layout.color_type {
        png::ColorType::Grayscale | png::ColorType::Indexed => 1usize,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
    };
    let bit_depth = layout.depth as u8;
    let bits_per_pixel = samples * usize::from(bit_depth);
    let stride = (layout.width as usize)
        .checked_mul(bits_per_pixel)
        .and_then(|b| b.checked_add(7))
        .map(|b| b / 8)
        .ok_or_else(|| Error::Limit("PNG scanline stride overflow"))?;
    let expected_len = stride
        .checked_mul(layout.height as usize)
        .ok_or_else(|| Error::Limit("PNG image byte length overflow"))?;
    if data.len() != expected_len {
        return Err(Error::Encoding("PNG pixel buffer length mismatch".into()));
    }
    let bpp = bits_per_pixel.div_ceil(8);
    let filtered_row = stride
        .checked_add(1)
        .ok_or_else(|| Error::Limit("PNG filtered row overflow"))?;
    let filtered_len = filtered_row
        .checked_mul(layout.height as usize)
        .ok_or_else(|| Error::Limit("PNG filtered payload overflow"))?;

    let mut filtered = Vec::new();
    filtered
        .try_reserve_exact(filtered_len)
        .map_err(|_| Error::Limit("PNG filtered buffer allocation failed"))?;
    filtered.resize(filtered_len, 0);

    let height = layout.height as usize;
    let fixed = match filter {
        png::Filter::NoFilter => Some(0u8),
        png::Filter::Sub => Some(1),
        png::Filter::Up => Some(2),
        png::Filter::Avg => Some(3),
        png::Filter::Paeth => Some(4),
        _ => None,
    };
    let mut scratch = if fixed.is_none() {
        vec![0u8; stride]
    } else {
        Vec::new()
    };
    for y in 0..height {
        let row = &data[y * stride..(y + 1) * stride];
        let prev = if y > 0 {
            &data[(y - 1) * stride..y * stride]
        } else {
            row
        };
        let dst = &mut filtered[y * filtered_row..(y + 1) * filtered_row];
        match fixed {
            Some(kind) => filter_row_fixed(kind, row, prev, bpp, dst, y > 0),
            None => filter_row_adaptive(row, prev, bpp, dst, &mut scratch, y > 0),
        }
    }

    encode_filtered(
        filtered,
        layout,
        Deflate::Standard(i32::from(level.clamp(1, 12))),
    )
}

// The residual model is not suitable for arbitrary lossless RGB streams.
pub(crate) enum Deflate {
    Standard(i32),
    Residual(i32),
}

impl Deflate {
    pub(crate) fn compressor(self) -> Result<Option<Compressor>, Error> {
        let (Self::Standard(level) | Self::Residual(level)) = self;
        let lvl = CompressionLvl::new(level)
            .map_err(|e| Error::Encoding(format!("Invalid libdeflate level: {e:?}")))?;
        let mut compressor = Compressor::try_new(lvl);
        if matches!(self, Self::Residual(_))
            && let Some(c) = &mut compressor
        {
            c.enable_png_residuals();
        }
        Ok(compressor)
    }
}

fn encode_filtered(
    filtered: Vec<u8>,
    layout: PngLayout<'_>,
    profile: Deflate,
) -> Result<(Vec<u8>, usize), Error> {
    let color_byte = match layout.color_type {
        png::ColorType::Grayscale => 0u8,
        png::ColorType::Rgb => 2,
        png::ColorType::Indexed => 3,
        png::ColorType::GrayscaleAlpha => 4,
        png::ColorType::Rgba => 6,
    };

    let mut compressor = profile
        .compressor()?
        .ok_or_else(|| Error::Limit("libdeflate compressor allocation failed"))?;
    let bound = compressor.zlib_compress_bound(filtered.len());
    let mut compressed = Vec::new();
    compressed
        .try_reserve_exact(bound)
        .map_err(|_| Error::Limit("PNG IDAT allocation failed"))?;
    compressed.resize(bound, 0);
    let compressed_len = compressor
        .zlib_compress(&filtered, &mut compressed)
        .map_err(|e| Error::Encoding(format!("PNG deflate compression failed: {e:?}")))?;
    compressed.truncate(compressed_len);
    drop(compressor);
    drop(filtered);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&layout.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&layout.height.to_be_bytes());
    ihdr[8] = layout.depth as u8;
    ihdr[9] = color_byte;

    let extra = match layout.indexed {
        Some((colors, trns)) => {
            12 + colors.len() + if trns.is_empty() { 0 } else { 12 + trns.len() }
        }
        None => 0,
    };
    let mut out = Vec::new();
    out.try_reserve_exact(8 + 25 + extra + 12 + compressed.len() + 12)
        .map_err(|_| Error::Limit("PNG output allocation failed"))?;
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    write_chunk(&mut out, b"IHDR", &ihdr);
    if let Some((colors, trns)) = layout.indexed {
        write_chunk(&mut out, b"PLTE", colors);
        if !trns.is_empty() {
            write_chunk(&mut out, b"tRNS", trns);
        }
    }
    write_chunk(&mut out, b"IDAT", &compressed);
    write_chunk(&mut out, b"IEND", &[]);
    Ok((out, compressed_len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_all_color_types_depths_and_filters_roundtrip_exactly() {
        let width = 35u32;
        let height = 19u32;
        let filters = [
            png::Filter::NoFilter,
            png::Filter::Sub,
            png::Filter::Up,
            png::Filter::Avg,
            png::Filter::Paeth,
            png::Filter::Adaptive,
        ];
        for filter in filters {
            for (color_type, samples) in [
                (png::ColorType::Grayscale, 1usize),
                (png::ColorType::GrayscaleAlpha, 2),
                (png::ColorType::Rgb, 3),
                (png::ColorType::Rgba, 4),
            ] {
                let raw: Vec<u8> = (0..(width as usize * height as usize * samples))
                    .map(|i| ((i * 73) ^ (i >> 3)) as u8)
                    .collect();
                let encoded = encode_with_filter(
                    &raw,
                    PngLayout {
                        width,
                        height,
                        depth: png::BitDepth::Eight,
                        color_type,
                        indexed: None,
                    },
                    filter,
                    6,
                )
                .unwrap();
                let decoder = png::Decoder::new(std::io::Cursor::new(&encoded));
                let mut reader = decoder.read_info().unwrap();
                let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
                reader.next_frame(&mut decoded).unwrap();
                assert_eq!(decoded, raw);
            }
            // Also verify 1/2/4-bit indexed PNG packing.
            let palette = [10u8, 20, 30, 200, 150, 100];
            let trns = [128u8];
            for (depth, bits) in [
                (png::BitDepth::One, 1usize),
                (png::BitDepth::Two, 2),
                (png::BitDepth::Four, 4),
            ] {
                let stride = (width as usize * bits).div_ceil(8);
                let raw: Vec<u8> = (0..stride * height as usize)
                    .map(|i| ((i * 17) as u8) & 0x55)
                    .collect();
                let encoded = encode_with_filter(
                    &raw,
                    PngLayout {
                        width,
                        height,
                        depth,
                        color_type: png::ColorType::Indexed,
                        indexed: Some((&palette, &trns)),
                    },
                    filter,
                    1,
                )
                .unwrap();
                let reader = png::Decoder::new(std::io::Cursor::new(&encoded))
                    .read_info()
                    .unwrap();
                assert_eq!(reader.info().bit_depth, depth);
                assert_eq!(reader.info().color_type, png::ColorType::Indexed);
            }
        }
    }
}
