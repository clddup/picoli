//! Plan adjacent strips while the quantized RGB plane is still available.
use super::{Deflate, Error, PngLayout, encode_filtered};
use crate::png_rate::filtered_rows_into;
use image::RgbImage;
use libdeflater::{CompressionLvl, Compressor};

pub(crate) const POLICY: &str = "libdeflate10_twin12_strips_v3";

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
    encode_filtered(filtered, layout, Deflate::Residual(10))
}

fn scratch(len: usize) -> Result<Vec<u8>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(len)
        .map_err(|_| Error::Limit("PNG strip allocation failed"))?;
    v.resize(len, 0);
    Ok(v)
}

const FILTERS: [u8; 4] = [1, 2, 4, 0];
const RAW: usize = 3;
const SKIP: usize = usize::MAX;

// An isolated strip doesn't see the previous 32 KiB of DEFLATE history.
// Charge 1% for breaking continuity, but let a sustained win pay it back.
#[derive(Default)]
struct Plan {
    costs: [usize; 4],
    parents: Vec<[usize; 4]>,
}

impl Plan {
    fn best(&self) -> usize {
        (0..4).min_by_key(|&k| self.costs[k]).unwrap()
    }

    fn push(&mut self, prices: [usize; 4]) {
        let best = self.best();
        let switch = self.costs[best] + prices.iter().min().unwrap() / 100;
        let parents = std::array::from_fn(|k| if self.costs[k] <= switch { k } else { best });
        self.costs = std::array::from_fn(|k| prices[k].saturating_add(self.costs[k].min(switch)));
        self.parents.push(parents);
    }

    fn reverse_filters(self) -> impl Iterator<Item = u8> {
        let mut k = self.best();
        self.parents.into_iter().rev().map(move |parents| {
            let filter = FILTERS[k];
            k = parents[k];
            filter
        })
    }
}

// Raw RGB can dominate entire photos. Keep full probes for those,
// otherwise recheck an uncompetitive raw filter every eight strips.
#[derive(Default)]
struct Sampling {
    full: bool,
    skip_raw: bool,
}

impl Sampling {
    fn observe(&mut self, index: usize, prices: [usize; 4]) {
        let best = *prices.iter().min().unwrap();
        if index == 0 {
            self.full = prices[RAW] == best;
        }
        if !self.full && prices[RAW] != SKIP {
            self.skip_raw = prices[RAW] * 100 > best * 105;
        }
    }
}

fn filter_strips(image: &RgbImage) -> Result<Vec<u8>, Error> {
    let height = image.height() as usize;
    let stride = image.width() as usize * 3;
    let line = stride + 1;
    let rows = (32 * 1024 / line).max(1);
    let level =
        CompressionLvl::new(1).map_err(|e| Error::Encoding(format!("PNG probe level: {e:?}")))?;
    let mut probe =
        Compressor::try_new(level).ok_or(Error::Limit("PNG probe allocation failed"))?;
    let mut compressed = scratch(probe.zlib_compress_bound(rows * line))?;
    let mut trial = scratch(rows * line)?;
    let mut plan = Plan::default();
    plan.parents
        .try_reserve_exact(height.div_ceil(rows))
        .map_err(|_| Error::Limit("PNG strip plan allocation failed"))?;
    let mut sampling = Sampling::default();
    for (i, start) in (0..height).step_by(rows).enumerate() {
        let end = height.min(start + rows);
        let edge = start == 0 || end == height;
        let sample = if edge || sampling.full {
            end - start
        } else {
            (16 * 1024 / line).max(1)
        };
        let mid = start + (end - start - sample) / 2;
        let mut prices = [SKIP; 4];
        for (k, ty) in FILTERS.into_iter().enumerate() {
            if !edge && (ty == 4 || (k == RAW && sampling.skip_raw && i % 8 != 0)) {
                continue;
            }
            filtered_rows_into(image, &[], stride, 3, mid..mid + sample, ty, &mut trial);
            let n = probe
                .zlib_compress(&trial, &mut compressed)
                .map_err(|e| Error::Encoding(format!("PNG strip probe failed: {e:?}")))?;
            prices[k] = n * (end - start) / sample;
        }
        sampling.observe(i, prices);
        plan.push(prices);
    }
    render(image, plan, rows, &mut trial)
}

fn render(
    image: &RgbImage,
    plan: Plan,
    rows: usize,
    trial: &mut Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let height = image.height() as usize;
    let stride = image.width() as usize * 3;
    let line = stride + 1;
    let mut filtered = scratch(height * line)?;
    for (start, ty) in (0..height).step_by(rows).rev().zip(plan.reverse_filters()) {
        let end = height.min(start + rows);
        filtered_rows_into(image, &[], stride, 3, start..end, ty, trial);
        filtered[start * line..end * line].copy_from_slice(trial);
    }
    Ok(filtered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuity_rejects_a_blip_but_accepts_sustained_savings() {
        let mut plan = Plan::default();
        for up in [SKIP, 995, SKIP, 994, 994] {
            plan.push([1000, up, SKIP, SKIP]);
        }
        assert_eq!(plan.reverse_filters().collect::<Vec<_>>(), [2, 2, 1, 1, 1]);
    }

    #[test]
    fn raw_filter_can_reenter_after_a_skipped_probe() {
        let mut sampling = Sampling::default();
        sampling.observe(0, [100, 110, 120, 106]);
        sampling.observe(1, [100, 110, SKIP, SKIP]);
        assert!(sampling.skip_raw);
        sampling.observe(8, [100, 110, SKIP, 99]);
        assert!(!sampling.skip_raw);
    }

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
