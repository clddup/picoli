//! Price complete strips while the quantized RGB plane is still available.
use super::{Error, PngLayout, encode_filtered};
use crate::png_rate::filtered_rows_into;
use image::RgbImage;
use libdeflater::{CompressionLvl, Compressor};

pub(crate) const POLICY: &str = "libdeflate10_twin12_strips_v1";

pub(crate) fn encode(image: &RgbImage) -> Result<(Vec<u8>, usize), Error> {
    let (width, height) = image.dimensions();
    let layout = PngLayout {
        width,
        height,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Rgb,
        indexed: None,
    };
    let filtered = filter_strips(image)?;
    encode_filtered(filtered, layout, 10)
}

fn scratch(len: usize) -> Result<Vec<u8>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(len)
        .map_err(|_| Error::Limit("PNG strip allocation failed"))?;
    v.resize(len, 0);
    Ok(v)
}

fn filter_strips(image: &RgbImage) -> Result<Vec<u8>, Error> {
    let height = image.height() as usize;
    let stride = image.width() as usize * 3;
    let line = stride + 1;
    // The lattice gate bounds the image to 1 Mpixel. Price one DEFLATE
    // window at a time but keep a single stream and the real preceding row.
    let rows = (32 * 1024 / line).max(1);
    let level =
        CompressionLvl::new(1).map_err(|e| Error::Encoding(format!("PNG probe level: {e:?}")))?;
    let mut probe =
        Compressor::try_new(level).ok_or(Error::Limit("PNG probe allocation failed"))?;
    let mut compressed = scratch(probe.zlib_compress_bound(rows * line))?;
    let mut trial = scratch(rows * line)?;
    let mut filtered = scratch(height * line)?;
    for start in (0..height).step_by(rows) {
        let end = height.min(start + rows);
        let mut best = usize::MAX;
        for ty in [1, 2, 4, 0] {
            filtered_rows_into(image, &[], stride, 3, start..end, ty, &mut trial);
            let n = probe
                .zlib_compress(&trial, &mut compressed)
                .map_err(|e| Error::Encoding(format!("PNG strip probe failed: {e:?}")))?;
            if n < best {
                filtered[start * line..end * line].copy_from_slice(&trial);
                best = n;
            }
        }
    }
    Ok(filtered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_strips_preserve_rgb_across_boundaries_and_partial_tail() {
        let pixels = RgbImage::from_fn(321, 481, |x, y| {
            image::Rgb([(x * 12) as u8, (y * 6) as u8, ((x + y) * 6) as u8])
        });
        let (data, zlib_bytes) = encode(&pixels).unwrap();
        assert_eq!(data.len(), zlib_bytes + 57);
        assert_eq!(image::load_from_memory(&data).unwrap().to_rgb8(), pixels);
    }
}
