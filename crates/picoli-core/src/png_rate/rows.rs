use crate::png_encode::{filter_row_fixed, paeth};

pub(super) fn unfilter_scanlines(
    filtered: &[u8],
    stride: usize,
    height: usize,
    bpp: usize,
) -> Result<Vec<u8>, String> {
    let len = stride.checked_mul(height).ok_or("PNG plane overflow")?;
    if len.checked_add(height) != Some(filtered.len()) {
        return Err("PNG scanline size mismatch".into());
    }
    let mut raw = Vec::new();
    raw.try_reserve_exact(len)
        .map_err(|_| "PNG plane allocation failed")?;
    raw.resize(len, 0u8);
    for y in 0..height {
        let src = &filtered[y * (stride + 1)..(y + 1) * (stride + 1)];
        let filter = src[0];
        let payload = &src[1..];
        let row_start = y * stride;
        match filter {
            0 => raw[row_start..row_start + stride].copy_from_slice(payload),
            1 => {
                for x in 0..stride {
                    let left = if x >= bpp {
                        raw[row_start + x - bpp]
                    } else {
                        0
                    };
                    raw[row_start + x] = payload[x].wrapping_add(left);
                }
            }
            2 => {
                if y == 0 {
                    raw[row_start..row_start + stride].copy_from_slice(payload);
                } else {
                    let prev_start = (y - 1) * stride;
                    for x in 0..stride {
                        raw[row_start + x] = payload[x].wrapping_add(raw[prev_start + x]);
                    }
                }
            }
            3 => {
                let prev_start = y.saturating_sub(1) * stride;
                for x in 0..stride {
                    let left = if x >= bpp {
                        raw[row_start + x - bpp]
                    } else {
                        0
                    };
                    let up = if y > 0 { raw[prev_start + x] } else { 0 };
                    let avg = ((u16::from(left) + u16::from(up)) / 2) as u8;
                    raw[row_start + x] = payload[x].wrapping_add(avg);
                }
            }
            4 => {
                let prev_start = y.saturating_sub(1) * stride;
                for x in 0..stride {
                    let left = if x >= bpp {
                        raw[row_start + x - bpp]
                    } else {
                        0
                    };
                    let up = if y > 0 { raw[prev_start + x] } else { 0 };
                    let ul = if y > 0 && x >= bpp {
                        raw[prev_start + x - bpp]
                    } else {
                        0
                    };
                    raw[row_start + x] = payload[x].wrapping_add(paeth(left, up, ul));
                }
            }
            _ => return Err("invalid original PNG row filter".into()),
        }
    }
    Ok(raw)
}
pub(crate) fn filtered_rows_into(
    raw: &[u8],
    original: &[u8],
    stride: usize,
    bpp: usize,
    range: std::ops::Range<usize>,
    choice: u8,
    result: &mut Vec<u8>,
) {
    let (start, end) = (range.start, range.end);
    result.clear();
    if choice == 5 {
        result.extend_from_slice(&original[start * (stride + 1)..end * (stride + 1)]);
        return;
    }
    result.resize((end - start) * (stride + 1), 0);
    for (y, dst) in (start..end).zip(result.chunks_exact_mut(stride + 1)) {
        let row = &raw[y * stride..(y + 1) * stride];
        let prev = &raw[y.saturating_sub(1) * stride..y * stride];
        filter_row_fixed(choice, row, prev, bpp, dst, y != 0);
    }
}
