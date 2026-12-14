//! Separable luma quantizer proposal curves from the actual source FDCT.
//! Conditioned independent-AC rates and within-block DCT errors are proposal
//! models, never replacements for complete JPEG size/decoded RGB constraints.
use super::solver::{self, Point};
use crate::{
    Error, Reference,
    analysis::{Analysis, color, distance},
};
use image::RgbImage;
use jpeg_encoder::{AlignedBlock, CoefficientRateModel, fdct, rgb_to_ycbcr};
use std::collections::BTreeMap;
use zune_jpeg::QuantizedCoefficients;
const EIGEN: [i128; 8] = [0, 9977, 38390, 80913, 131072, 181231, 223754, 252167];
#[derive(Default)]
struct Entry {
    weight: u64,
    critical: u64,
    rate: [i64; 11],
}
pub struct Model {
    pub raw: Vec<[i16; 64]>,
    pub curves: Vec<Vec<Point>>,
    pub histogram_entries: usize,
    pub critical_tile: (usize, usize),
    pub base_pixel: i128,
    pub base_edge: i128,
    pub base_tile: i128,
}
/// Shared codec scalar FDCT and integer color converter; only the luma block
/// extraction is performed here, with the same last-pixel edge clamping.
pub fn raw_luma(reference: &Reference) -> Result<Vec<[i16; 64]>, Error> {
    let (width, height) = reference.pixels.dimensions();
    if width == 0 || height == 0 {
        return Err(Error::Argument("zero luma model dimensions"));
    }
    let cols = (width as usize).div_ceil(8);
    let rows = (height as usize).div_ceil(8);
    let mut result = Vec::new();
    result
        .try_reserve_exact(
            cols.checked_mul(rows)
                .ok_or(Error::Limit("FDCT block count overflow"))?,
        )
        .map_err(|_| Error::Limit("FDCT model allocation failed"))?;
    for by in 0..rows {
        for bx in 0..cols {
            let mut block = AlignedBlock {
                data: core::array::from_fn(|i| {
                    let x = (bx * 8 + i % 8).min(width as usize - 1);
                    let y = (by * 8 + i / 8).min(height as usize - 1);
                    let p = reference.pixels.get_pixel(x as u32, y as u32);
                    let (luma, _, _) = rgb_to_ycbcr(p[0], p[1], p[2]);
                    i16::from(luma) - 128
                }),
            };
            fdct(&mut block);
            result.push(block.data);
        }
    }
    Ok(result)
}
pub fn quantize(value: i16, q: u16) -> Option<i16> {
    if !(1..=255).contains(&q) {
        return None;
    }
    let step = 8 * i32::from(q);
    let magnitude = (i32::from(value).abs() + step / 2) / step;
    i16::try_from(if value < 0 { -magnitude } else { magnitude }).ok()
}
/// All q > |source| / 4 round this FDCT coefficient to zero. Charge that
/// common tail once, then correct only quantizers with a nonzero coefficient.
/// Working per histogram entry also avoids 255 traversals of the same map.
pub(super) struct Curve {
    zero: solver::Total,
    corrections: Vec<solver::Total>,
    invalid_through: usize,
}
impl Curve {
    pub(super) fn new() -> Self {
        Self {
            corrections: vec![solver::Total::default(); 256],
            zero: solver::Total::default(),
            invalid_through: 0,
        }
    }

    // `cost` takes the dequantized magnitude and its encoded category.
    pub(super) fn record(&mut self, source: u16, cost: impl Fn(i32, usize) -> solver::Total) {
        let zero = cost(0, 0);
        self.zero.pixel += zero.pixel;
        self.zero.edge += zero.edge;
        self.zero.tile += zero.tile;
        self.zero.rate += zero.rate;
        let last = usize::from(source / 4).min(255);
        for q in self.invalid_through + 1..=last {
            let step = 8 * q as i32;
            let magnitude = (i32::from(source) + step / 2) / step;
            // Magnitudes decrease monotonically: illegal AC values exclude
            // this quantizer and all finer ones, for the entire frequency.
            if magnitude > 1023 {
                self.invalid_through = q;
                continue;
            }
            let category = (32 - magnitude.leading_zeros()) as usize;
            let actual = cost(q as i32 * magnitude, category);
            let d = &mut self.corrections[q];
            d.pixel += actual.pixel - zero.pixel;
            d.edge += actual.edge - zero.edge;
            d.tile += actual.tile - zero.tile;
            d.rate += actual.rate - zero.rate;
        }
    }

    pub(super) fn points(self) -> impl Iterator<Item = Point> {
        self.corrections
            .into_iter()
            .enumerate()
            .skip(self.invalid_through + 1)
            .map(move |(q, d)| Point {
                quantizer: q as u16,
                retain: false,
                pixel: self.zero.pixel + d.pixel,
                edge: self.zero.edge + d.edge,
                tile: self.zero.tile + d.tile,
                rate: self.zero.rate + d.rate,
            })
    }
}

pub(super) fn critical(analysis: &Analysis, current: &RgbImage) -> (usize, usize) {
    let (width, height) = current.dimensions();
    let mut best = (0u64, 1u64, 0usize, 0usize);
    for top in (0..height).step_by(16) {
        for left in (0..width).step_by(16) {
            let (mut error, mut weight) = (0u64, 0u64);
            for y in top..(top + 16).min(height) {
                for x in left..(left + 16).min(width) {
                    let i = y as usize * width as usize + x as usize;
                    let w = u64::from(analysis.weights[i]);
                    error += w * distance(analysis.colors.at(i), color(current.get_pixel(x, y).0));
                    weight += w;
                }
            }
            if u128::from(error) * u128::from(best.1)
                > u128::from(best.0) * u128::from(weight.max(1))
            {
                best = (error, weight.max(1), left as usize / 16, top as usize / 16);
            }
        }
    }
    (best.2, best.3)
}
#[cfg(test)]
pub fn build(
    reference: &Reference,
    analysis: &Analysis,
    current: &RgbImage,
    frame: &QuantizedCoefficients,
    scans: u8,
) -> Result<Model, Error> {
    build_bounded(reference, analysis, current, frame, scans, usize::MAX)?
        .ok_or(Error::Limit("unbounded test histogram exhausted"))
}

/// None means optional histogram admission exhausted, never a partial model.
/// Arithmetic, curves and iteration order otherwise remain frozen from v80.
pub fn build_bounded(
    reference: &Reference,
    analysis: &Analysis,
    current: &RgbImage,
    frame: &QuantizedCoefficients,
    scans: u8,
    entry_allowance: usize,
) -> Result<Option<Model>, Error> {
    if reference.alpha.is_some()
        || current.dimensions() != reference.pixels.dimensions()
        || frame.components.is_empty()
    {
        return Err(Error::Argument("invalid quantizer model source"));
    }
    let raw = raw_luma(reference)?;
    let critical_tile = critical(analysis, current);
    let rate = CoefficientRateModel::new(scans)
        .ok_or(Error::Argument("quantizer model scans must be2/4"))?;
    let cols = (frame.width).div_ceil(8);
    let stride = frame.components[0].block_width;
    // Direct-indexed flat histogram for small |FDCT| keys (< 1024) plus BTreeMap
    // overflow for rare larger values. Preserves exact key order and entry count.
    const FLAT_LIMIT: usize = 1024;
    let use_flat = entry_allowance >= 4096;
    struct FreqHist {
        flat: Vec<Entry>,
        flat_present: Vec<u16>,
        overflow: BTreeMap<u16, Entry>,
    }
    impl FreqHist {
        fn new() -> Self {
            Self {
                flat: Vec::new(),
                flat_present: Vec::new(),
                overflow: BTreeMap::new(),
            }
        }
    }
    let mut hist: Vec<FreqHist> = (0..64).map(|_| FreqHist::new()).collect();
    let mut baseline = [(0i128, 0i128); 64];
    let mut remaining_entries = entry_allowance;
    for (index, source) in raw.iter().enumerate() {
        let (bx, by) = (index % cols, index / cols);
        let start = (by * stride + bx) * 64;
        let old: [i16; 64] = frame.components[0]
            .coefficients
            .get(start..start + 64)
            .ok_or(Error::Argument("model luma frame truncated"))?
            .try_into()
            .map_err(|_| Error::Argument("model block length"))?;
        let deltas = rate
            .category_replacement_deltas(&old, false)
            .ok_or(Error::Argument("invalid model AC categories"))?;
        let mut block_weight = 0u64;
        for y in by * 8..((by + 1) * 8).min(frame.height) {
            for x in bx * 8..((bx + 1) * 8).min(frame.width) {
                block_weight += u64::from(analysis.weights[y * frame.width + x]);
            }
        }
        let critical = critical_tile == (bx / 2, by / 2);
        for natural in 1..64 {
            let original_error = i32::from(source[natural])
                - 8 * i32::from(frame.components[0].quantization_table[natural])
                    * i32::from(old[natural]);
            let err_abs = u64::from(original_error.unsigned_abs());
            let weighted = i128::from(block_weight * (err_abs * err_abs));
            baseline[natural].0 += weighted;
            if critical {
                baseline[natural].1 += weighted;
            }
            let key = source[natural].unsigned_abs();
            let fh = &mut hist[natural];
            let entry = if use_flat && usize::from(key) < FLAT_LIMIT {
                let k = usize::from(key);
                if fh.flat.is_empty() {
                    let Some(left) = remaining_entries.checked_sub(1) else {
                        return Ok(None);
                    };
                    remaining_entries = left;
                    fh.flat.resize_with(FLAT_LIMIT, Entry::default);
                    fh.flat_present.push(key);
                } else if fh.flat[k].weight == 0 {
                    let Some(left) = remaining_entries.checked_sub(1) else {
                        return Ok(None);
                    };
                    remaining_entries = left;
                    fh.flat_present.push(key);
                }
                &mut fh.flat[k]
            } else {
                // Lookup allocates nothing. Charge BEFORE entry() can allocate a
                // root, split a node or grow the map; fixed map overhead is preflighted.
                if !fh.overflow.contains_key(&key) {
                    let Some(left) = remaining_entries.checked_sub(1) else {
                        return Ok(None);
                    };
                    remaining_entries = left;
                }
                fh.overflow.entry(key).or_default()
            };
            entry.weight += block_weight;
            if critical {
                entry.critical += block_weight;
            }
            for (total, &delta) in entry.rate.iter_mut().zip(&deltas[natural]) {
                *total += i64::from(delta);
            }
        }
    }
    let histogram_entries = hist
        .iter()
        .map(|fh| fh.flat_present.len() + fh.overflow.len())
        .sum();
    let mut curves = Vec::new();
    let (mut base_pixel, mut base_edge, mut base_tile) = (0, 0, 0);
    for natural in 0..64 {
        let mut points = vec![Point::keep(frame.components[0].quantization_table[natural])];
        if natural != 0 {
            let eigen = EIGEN[natural / 8] + EIGEN[natural % 8];
            base_pixel += baseline[natural].0;
            base_edge += baseline[natural].0 * eigen;
            base_tile += baseline[natural].1;
            let fh = &hist[natural];
            let mut curve = Curve::new();
            for (&source, entry) in fh
                .flat_present
                .iter()
                .map(|s| (s, &fh.flat[usize::from(*s)]))
                .chain(&fh.overflow)
            {
                curve.record(source, |new, category| {
                    let error = i64::from(source) - 8 * i64::from(new);
                    let err_sq = (error * error) as u64;
                    solver::Total {
                        pixel: i128::from(entry.weight * err_sq),
                        tile: i128::from(entry.critical * err_sq),
                        edge: 0,
                        rate: entry.rate[category],
                    }
                });
            }
            points.extend(curve.points().map(|mut point| {
                point.pixel -= baseline[natural].0;
                point.edge = point.pixel * eigen;
                point.tile -= baseline[natural].1;
                point
            }));
        }
        curves.push(solver::pareto(&points));
    }
    Ok(Some(Model {
        raw,
        curves,
        histogram_entries,
        critical_tile,
        base_pixel,
        base_edge,
        base_tile,
    }))
}
/// Keep untouched frequencies exactly, including their current RDO decisions.
/// Chosen alternatives use the source FDCT and new literal quantizer directly.
pub fn apply(
    model: &Model,
    solution: &solver::Solution,
    frame: &mut QuantizedCoefficients,
) -> Result<usize, Error> {
    let cols = frame.width.div_ceil(8);
    let stride = frame.components[0].block_width;
    let mut changed = 0;
    for (natural, &choice) in solution.choices.iter().enumerate().skip(1) {
        let point = model.curves[natural][choice];
        if point.retain {
            continue;
        }
        frame.components[0].quantization_table[natural] = point.quantizer;
        changed += 1;
        for (index, source) in model.raw.iter().enumerate() {
            let first = (index / cols * stride + index % cols) * 64;
            frame.components[0].coefficients[first + natural] =
                quantize(source[natural], point.quantizer)
                    .ok_or(Error::Argument("invalid model quantizer"))?;
        }
    }
    Ok(changed)
}
#[cfg(test)]
mod tests;
