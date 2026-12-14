//! Pick filters for large truecolor PNGs without a second full DEFLATE pass.
use super::{filtered_rows_into, unfilter_scanlines};
use libdeflater::{CompressionLvl, Compressor};
use std::ops::Range;

const STRIP: usize = 64 * 1024;
const SAMPLE: usize = 12 * 1024;
const KEEP: u8 = 5; // internal sentinel, never written as a PNG filter

struct Probe {
    compressor: Compressor,
    compressed: Vec<u8>,
    trial: Vec<u8>,
    raw: Vec<u8>,
    stride: usize,
    bpp: usize,
}

impl Probe {
    fn price(&mut self, original: &[u8], rows: Range<usize>, filter: u8) -> Option<u64> {
        let line = self.stride + 1;
        let data = if filter == KEEP {
            &original[rows.start * line..rows.end * line]
        } else {
            filtered_rows_into(
                &self.raw,
                original,
                self.stride,
                self.bpp,
                rows,
                filter,
                &mut self.trial,
            );
            &self.trial[..]
        };
        self.compressor
            .zlib_compress(data, &mut self.compressed)
            .ok()
            .map(|n| n as u64)
    }
}

// Require 1.2% across both the training and the disjoint validation samples.
// Pricing is a heuristic; final admission still compares actual stream sizes.
fn improves((before, after): (u64, u64)) -> bool {
    before != 0 && after * 1000 <= before * 988
}

pub(crate) fn refilter(filtered: &mut [u8], width: usize, height: usize, bpp: usize) -> Option<()> {
    let pixels = width.checked_mul(height)?;
    if !(300_001..=2_000_000).contains(&pixels) || !matches!(bpp, 3 | 4) {
        return None;
    }
    let stride = width * bpp;
    let line = stride + 1;
    if line > SAMPLE || filtered.len() != line * height {
        return None;
    }
    let rows = STRIP / line;
    let sample = SAMPLE / line;
    let raw = unfilter_scanlines(filtered, stride, height, bpp).ok()?;
    let mut compressor = Compressor::try_new(CompressionLvl::new(1).ok()?)?;
    let mut probe = Probe {
        compressed: vec![0; compressor.zlib_compress_bound(SAMPLE)],
        compressor,
        trial: Vec::with_capacity(STRIP),
        raw,
        stride,
        bpp,
    };
    let mut plan = Vec::with_capacity(height.div_ceil(rows));
    let mut training = (0, 0);
    for start in (0..height).step_by(rows) {
        let end = height.min(start + rows);
        let mid = start + (end - start).saturating_sub(sample) / 2;
        let range = mid..end.min(mid + sample);
        let original = probe.price(filtered, range.clone(), KEEP)?;
        let mut best = (original, KEEP);
        for filter in [1, 2, 4, 0] {
            if range.clone().all(|y| filtered[y * line] == filter) {
                continue;
            }
            let cost = probe.price(filtered, range.clone(), filter)?;
            if cost < best.0 {
                best = (cost, filter);
            }
        }
        training.0 += original;
        training.1 += best.0;
        plan.push((start..end, best.1));
    }
    if !improves(training) {
        return None;
    }
    // A middle-only estimate overfits local texture. Validate the selected
    // filters on the leading rows, excluding an overlapping partial tail.
    let mut validation = (0, 0);
    for (strip, filter) in &plan {
        if strip.len() < 3 * sample {
            continue;
        }
        let range = strip.start..strip.start + sample;
        let original = probe.price(filtered, range.clone(), KEEP)?;
        validation.0 += original;
        validation.1 += if *filter == KEEP {
            original
        } else {
            probe.price(filtered, range, *filter)?
        };
    }
    if !improves(validation) {
        return None;
    }
    // No mutation before all fallible operations succeed. Always reference
    // raw rows across strip boundaries, not the preceding filtered bytes.
    for (strip, filter) in plan {
        if filter != KEEP {
            filtered_rows_into(
                &probe.raw,
                filtered,
                stride,
                bpp,
                strip.clone(),
                filter,
                &mut probe.trial,
            );
            filtered[strip.start * line..strip.end * line].copy_from_slice(&probe.trial);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(bpp: usize, misleading: bool) -> Vec<u8> {
        let line = 512 * bpp + 1;
        let mut data = vec![0; line * 601];
        let mut state = 17u32;
        for (y, row) in data.chunks_exact_mut(line).enumerate() {
            // The middle of each strip benefits from Sub. Optionally give
            // the held-out rows a flat, already compressible signal instead.
            if misleading && y % (STRIP / line) < SAMPLE / line {
                continue;
            }
            for i in 1..line {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let left = if i > bpp { row[i - bpp] } else { 0u8 };
                row[i] = left.wrapping_add((state >> 30) as u8);
            }
        }
        data
    }

    #[test]
    fn validated_strips_preserve_every_rgb_and_alpha_sample_including_partial_tail() {
        for bpp in [3, 4] {
            let mut data = fixture(bpp, false);
            let raw = unfilter_scanlines(&data, 512 * bpp, 601, bpp).unwrap();
            assert!(refilter(&mut data, 512, 601, bpp).is_some());
            assert_ne!(data[0], 0);
            assert_eq!(unfilter_scanlines(&data, 512 * bpp, 601, bpp).unwrap(), raw);
        }
    }

    #[test]
    fn failed_validation_leaves_the_entire_input_intact() {
        let mut data = fixture(3, true);
        let original = data.clone();
        assert!(refilter(&mut data, 512, 601, 3).is_none());
        assert_eq!(data, original);
        assert!(refilter(&mut data, usize::MAX, 601, 3).is_none());
        assert!(refilter(&mut data, 512, 601, 4).is_none());
        assert_eq!(data, original);
    }
}
