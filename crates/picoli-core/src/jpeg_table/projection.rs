//! Actual-current RGB error and spatial-weight proposal moments. The fixed IDCT
//! basis/interior clipping Jacobian ignore integer rounding, clipping crossings,
//! cross-frequency terms and block-edge gradients. Actual full RGB still decides.
pub(super) mod basis;
use super::{
    model::{self, Model},
    solver::{self, Point},
};
use crate::{
    Error, Reference,
    analysis::{Analysis, color, distance},
};
use basis::BASIS;
use image::RgbImage;
use jpeg_encoder::CoefficientRateModel;
use std::collections::BTreeMap;
use zune_jpeg::QuantizedCoefficients;
#[cfg(test)]
const Q: i128 = 256 * (1 << 14);
const EIGEN: [i128; 8] = [0, 9977, 38390, 80913, 131072, 181231, 223754, 252167];
#[derive(Default)]
struct Entry {
    weight: u64,
    pixel_a: i128,
    pixel_b: i128,
    tile_a: i128,
    tile_b: i128,
    rate: [i64; 11],
}
pub(super) fn factors(source: [i32; 3], current: [u8; 3], weight: u8) -> (i64, i64) {
    let m = current.map(|c| i64::from(c > 0 && c < 255));
    let jac = [
        77 * m[0] + 150 * m[1] + 29 * m[2],
        256 * (m[0] - m[2]),
        256 * m[1] - 128 * (m[0] + m[2]),
    ];
    let actual = color(current);
    let e = core::array::from_fn::<_, 3, _>(|i| i64::from(source[i] - actual[i]));
    let a = 4 * jac[0] * jac[0] + jac[1] * jac[1] + jac[2] * jac[2];
    let b = 4 * e[0] * jac[0] + e[1] * jac[1] + e[2] * jac[2];
    (i64::from(weight) * a, i64::from(weight) * b)
}

// Mirroring an IDCT basis changes only the sign on odd frequencies.
// Fold four quadrants before projecting the 63 AC frequencies. Squaring
// erases both signs, so the quadratic moment shares a single folded plane.
struct Moments {
    square: [i64; 16],
    linear: [[i64; 16]; 4],
}
impl Moments {
    fn fold(a: &[i64; 64], b: &[i64; 64]) -> Self {
        let mut result = Self {
            square: [0; 16],
            linear: [[0; 16]; 4],
        };
        for i in 0..16 {
            let top = i / 4 * 8 + i % 4;
            let ids = [top, top ^ 7, top ^ 56, top ^ 63];
            result.square[i] = ids.map(|j| a[j]).into_iter().sum();
            let [l, r, u, v] = ids.map(|j| b[j]);
            result.linear[0][i] = l + r + u + v;
            result.linear[1][i] = l - r + u - v;
            result.linear[2][i] = l + r - u - v;
            result.linear[3][i] = l - r - u + v;
        }
        result
    }
    fn dot(&self, f: usize) -> (i64, i64) {
        let linear = &self.linear[(f & 1) + 2 * ((f / 8) & 1)];
        let (mut pa, mut pb) = (0, 0);
        for (i, &value) in linear.iter().enumerate() {
            let basis = i64::from(BASIS[f][i / 4 * 8 + i % 4]);
            pa += basis * basis * self.square[i];
            pb += basis * value;
        }
        (pa, pb)
    }
}

/// Keep the frozen research entry point and its assertions in source tests.
#[cfg(test)]
pub fn build(
    reference: &Reference,
    analysis: &Analysis,
    current: &RgbImage,
    frame: &QuantizedCoefficients,
    scans: u8,
    allowance: usize,
) -> Result<Model, Error> {
    build_bounded(reference, analysis, current, frame, scans, allowance)?
        .ok_or(Error::Limit("projected histogram admission exhausted"))
}

/// Dynamic estimated576B/entry allowance is checked before any new-key
/// allocation. Exhaustion returns no model, never partial curves or an error
/// that would abort otherwise valid full compression.
pub fn build_bounded(
    reference: &Reference,
    analysis: &Analysis,
    current: &RgbImage,
    frame: &QuantizedCoefficients,
    scans: u8,
    allowance: usize,
) -> Result<Option<Model>, Error> {
    if reference.alpha.is_some()
        || current.dimensions() != reference.pixels.dimensions()
        || frame.components.is_empty()
    {
        return Err(Error::Argument("invalid projected quantizer source"));
    }
    let raw = model::raw_luma(reference)?;
    let critical_tile = model::critical(analysis, current);
    let rate =
        CoefficientRateModel::new(scans).ok_or(Error::Argument("projection scans must be2/4"))?;
    let cols = frame.width.div_ceil(8);
    let stride = frame.components[0].block_width;
    let mut hist: Vec<BTreeMap<(i16, i32), Entry>> = (0..64).map(|_| BTreeMap::new()).collect();
    let mut baseline_edge = [0i128; 64];
    let mut count = 0usize;
    let (mut base_pixel, mut base_tile) = (0i128, 0i128);
    for (index, source) in raw.iter().enumerate() {
        let (bx, by) = (index % cols, index / cols);
        let start = (by * stride + bx) * 64;
        let old: [i16; 64] = frame.components[0]
            .coefficients
            .get(start..start + 64)
            .ok_or(Error::Argument("projection frame truncated"))?
            .try_into()
            .map_err(|_| Error::Argument("projection block length"))?;
        let deltas = rate
            .category_replacement_deltas(&old, false)
            .ok_or(Error::Argument("projection invalid AC categories"))?;
        let critical = critical_tile == (bx / 2, by / 2);
        let mut a = [0i64; 64];
        let mut b = [0i64; 64];
        let mut block_weight = 0u64;
        for t in 0..64 {
            let (x, y) = (bx * 8 + t % 8, by * 8 + t / 8);
            if x >= frame.width || y >= frame.height {
                continue;
            }
            let i = y * frame.width + x;
            let w = analysis.weights[i];
            let p = current.get_pixel(x as u32, y as u32).0;
            (a[t], b[t]) = factors(analysis.colors.at(i), p, w);
            let error = i128::from(u64::from(w) * distance(analysis.colors.at(i), color(p))) << 44;
            base_pixel += error;
            if critical {
                base_tile += error;
            }
            block_weight += u64::from(w);
        }
        let moments = Moments::fold(&a, &b);
        for natural in 1..64 {
            let old_dequant = i32::from(frame.components[0].quantization_table[natural])
                * i32::from(old[natural]);
            let source_error = i32::from(source[natural]) - 8 * old_dequant;
            let err_abs = u64::from(source_error.unsigned_abs());
            baseline_edge[natural] += i128::from(block_weight * (err_abs * err_abs));
            // The two local dot products fit i64 for 8-bit RGB/weights1..8;
            // scale linear moments only after summing, then use wide curve math.
            let (pa, pb) = moments.dot(natural);
            let key = (source[natural], old_dequant);
            let entry = match hist[natural].entry(key) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    if count == allowance {
                        return Ok(None);
                    }
                    count += 1;
                    e.insert(Entry::default())
                }
            };
            entry.weight += block_weight;
            entry.pixel_a += i128::from(pa);
            entry.pixel_b -= i128::from(pb) << 23;
            if critical {
                entry.tile_a += i128::from(pa);
                entry.tile_b -= i128::from(pb) << 23;
            }
            for (total, &delta) in entry.rate.iter_mut().zip(&deltas[natural]) {
                *total += i64::from(delta);
            }
        }
    }
    let mut curves = Vec::new();
    let mut base_edge = 0i128;
    for natural in 0..64 {
        let mut points = vec![Point::keep(frame.components[0].quantization_table[natural])];
        if natural > 0 {
            let eigen = EIGEN[natural / 8] + EIGEN[natural % 8];
            base_edge += baseline_edge[natural] * eigen;
            let mut curve = model::Curve::new();
            for (&(source, old), entry) in &hist[natural] {
                curve.record(source.unsigned_abs(), |magnitude, category| {
                    let new = if source < 0 { -magnitude } else { magnitude };
                    let d = i128::from(new - old);
                    let error = i64::from(source) - 8 * i64::from(new);
                    solver::Total {
                        pixel: (entry.pixel_a * d + entry.pixel_b) * d,
                        tile: (entry.tile_a * d + entry.tile_b) * d,
                        edge: i128::from(entry.weight * (error * error) as u64),
                        rate: entry.rate[category],
                    }
                });
            }
            points.extend(curve.points().map(|mut point| {
                point.edge = (point.edge - baseline_edge[natural]) * eigen;
                point
            }));
        }
        curves.push(solver::pareto(&points));
    }
    Ok(Some(Model {
        raw,
        curves,
        histogram_entries: count,
        critical_tile,
        base_pixel,
        base_edge,
        base_tile,
    }))
}
#[cfg(test)]
mod tests;
