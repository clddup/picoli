//! One natural-frequency pass, fixed top8 move shortlist. Evaluate the complete
//! accumulated Q14/current-Jacobian field before each commit, including cross
//! terms. This is exact only within that approximate model, not actual JPEG RGB.
use super::{
    model::Model,
    projection::{self, basis::BASIS},
    solver::{Point, Solution, Total},
};
use crate::{Error, analysis::Analysis};
use image::RgbImage;
use serde::Serialize;
use zune_jpeg::QuantizedCoefficients;
#[cfg(test)]
const Q: i128 = 256 * (1 << 14);
const SHORTLIST: usize = 8;

#[inline(always)]
fn mul_i64_i32(x: i64, y: i32) -> i128 {
    // Exact for every (i64, i32) without 128-bit software multiply (__multi3):
    // `x == (hi << 32) + lo` with `lo in 0..2^32`, `hi in -2^31..2^31`.
    let y64 = i64::from(y);
    let lo = i64::from(x as u32);
    let hi = x >> 32;
    (i128::from(hi * y64) << 32) + i128::from(lo * y64)
}
#[derive(Default, Serialize)]
pub struct Info {
    pub trials: usize,
    pub rejected: usize,
    pub accepted: usize,
}
#[derive(Clone, Copy, Debug)]
struct Change {
    first: (usize, usize),
    second: Option<(usize, usize)>,
}
type Key = (i64, i128, i128, i128, usize, usize, usize);
struct Move {
    key: Key,
    change: Change,
    total: Total,
}
fn exchange(t: Total, old: Point, new: Point) -> Total {
    Total {
        pixel: t.pixel + new.pixel - old.pixel,
        edge: t.edge + new.edge - old.edge,
        tile: t.tile + new.tile - old.tile,
        rate: t.rate + new.rate - old.rate,
    }
}
fn feasible(t: Total) -> bool {
    t.pixel <= 0 && t.edge <= 0 && t.tile <= 0
}
fn offer(moves: &mut Vec<Move>, candidate: Move) {
    if moves.len() == SHORTLIST && candidate.key >= moves[SHORTLIST - 1].key {
        return;
    }
    let i = moves
        .binary_search_by(|m| m.key.cmp(&candidate.key))
        .unwrap_or_else(|i| i);
    moves.insert(i, candidate);
    if moves.len() > SHORTLIST {
        moves.pop();
    }
}
fn search(
    curves: &[Vec<Point>],
    paired: bool,
    mut guard: impl FnMut(&[usize], Change) -> bool,
) -> (Solution, Info) {
    let mut choices = vec![0; curves.len()];
    let mut total = Total::default();
    let mut info = Info::default();
    for f in 1..curves.len() {
        let mut moves = Vec::with_capacity(SHORTLIST + 1);
        for (a, &point) in curves[f].iter().enumerate() {
            if a == choices[f] {
                continue;
            }
            let base = exchange(total, curves[f][choices[f]], point);
            if feasible(base) && base.rate < total.rate {
                offer(
                    &mut moves,
                    Move {
                        key: (
                            base.rate,
                            base.pixel,
                            base.edge,
                            base.tile,
                            usize::MAX,
                            a,
                            0,
                        ),
                        change: Change {
                            first: (f, a),
                            second: None,
                        },
                        total: base,
                    },
                );
            }
            if !paired {
                continue;
            }
            for g in 1..curves.len() {
                if g == f {
                    continue;
                }
                for (b, &other) in curves[g].iter().enumerate() {
                    if b == choices[g] {
                        continue;
                    }
                    let candidate = exchange(base, curves[g][choices[g]], other);
                    if feasible(candidate) && candidate.rate < total.rate {
                        offer(
                            &mut moves,
                            Move {
                                key: (
                                    candidate.rate,
                                    candidate.pixel,
                                    candidate.edge,
                                    candidate.tile,
                                    g,
                                    a,
                                    b,
                                ),
                                change: Change {
                                    first: (f, a),
                                    second: Some((g, b)),
                                },
                                total: candidate,
                            },
                        );
                    }
                }
            }
        }
        for candidate in moves {
            info.trials += 1;
            if guard(&choices, candidate.change) {
                choices[f] = candidate.change.first.1;
                if let Some((g, b)) = candidate.change.second {
                    choices[g] = b;
                }
                total = candidate.total;
                info.accepted += 1;
                break;
            }
            info.rejected += 1;
        }
    }
    (
        Solution {
            choices,
            total,
            exchanges: info.accepted,
        },
        info,
    )
}
struct State<'a> {
    model: &'a Model,
    #[cfg(test)]
    frame: &'a QuantizedCoefficients,
    #[cfg(test)]
    width: usize,
    #[cfg(test)]
    height: usize,
    #[cfg(test)]
    cols: usize,
    // Contiguous 8x8 blocks avoid per-pixel divisions and row-strided indexing;
    // out-of-bounds pixels in odd edge blocks hold [0, 0] factors.
    block_factors: Vec<[[i32; 2]; 64]>,
    block_field: Vec<[i64; 64]>,
    block_critical: Vec<bool>,
    base_dequant: Vec<[i32; 64]>,
    cur_dequant: Vec<[i32; 64]>,
    scratch_steps: Vec<(i64, i64)>,
    pixel: i128,
    tile: i128,
}
impl<'a> State<'a> {
    fn new(
        model: &'a Model,
        frame: &'a QuantizedCoefficients,
        analysis: &Analysis,
        current: &RgbImage,
    ) -> Result<Self, Error> {
        let (width, height) = (current.width() as usize, current.height() as usize);
        let cols = width.div_ceil(8);
        let blocks = model.raw.len();
        if frame.components.is_empty() || model.curves.len() < 64 {
            return Err(Error::Argument("coupled model missing frame or curves"));
        }
        for curve in &model.curves {
            for point in curve {
                if !(1..=255).contains(&point.quantizer) {
                    return Err(Error::Argument("coupled quantizer invalid"));
                }
            }
        }
        let mut block_factors = Vec::new();
        block_factors
            .try_reserve_exact(blocks)
            .map_err(|_| Error::Limit("coupled factors allocation failed"))?;
        let mut block_critical = Vec::new();
        block_critical
            .try_reserve_exact(blocks)
            .map_err(|_| Error::Limit("coupled critical mask allocation failed"))?;
        let mut base_dequant = Vec::new();
        base_dequant
            .try_reserve_exact(blocks)
            .map_err(|_| Error::Limit("coupled dequant cache allocation failed"))?;
        let mut scratch_steps = Vec::new();
        scratch_steps
            .try_reserve_exact(blocks)
            .map_err(|_| Error::Limit("coupled step cache allocation failed"))?;

        let block_stride = frame.components[0].block_width;
        let q_table = &frame.components[0].quantization_table;
        let coeffs = &frame.components[0].coefficients;
        let current_raw = current.as_raw();
        let all_ref = analysis.colors.slice();

        for index in 0..blocks {
            let (bx, by) = (index % cols, index / cols);
            let first = (by * block_stride + bx) * 64;
            let block_coeffs = coeffs
                .get(first..first + 64)
                .ok_or(Error::Argument("coupled frame coefficients truncated"))?;
            base_dequant.push(core::array::from_fn(|f| {
                i32::from(q_table[f]) * i32::from(block_coeffs[f])
            }));
            block_critical.push(model.critical_tile == (bx / 2, by / 2));

            let mut bf = [[0i32; 2]; 64];
            for y_in in 0..8usize {
                let y = by * 8 + y_in;
                if y >= height {
                    break;
                }
                for x_in in 0..8usize {
                    let x = bx * 8 + x_in;
                    if x >= width {
                        break;
                    }
                    let i = y * width + x;
                    let px = i * 3;
                    let rgb = [current_raw[px], current_raw[px + 1], current_raw[px + 2]];
                    let (a, b) =
                        projection::factors(all_ref[i].map(i32::from), rgb, analysis.weights[i]);
                    bf[y_in * 8 + x_in] = [
                        i32::try_from(a)
                            .map_err(|_| Error::Limit("coupled quadratic factor overflow"))?,
                        i32::try_from(b)
                            .map_err(|_| Error::Limit("coupled linear factor overflow"))?,
                    ];
                }
            }
            block_factors.push(bf);
        }

        let mut block_field = Vec::new();
        block_field
            .try_reserve_exact(blocks)
            .map_err(|_| Error::Limit("coupled field allocation failed"))?;
        block_field.resize(blocks, [0i64; 64]);

        let mut cur_dequant = Vec::new();
        cur_dequant
            .try_reserve_exact(blocks)
            .map_err(|_| Error::Limit("coupled dequant cache allocation failed"))?;
        cur_dequant.extend_from_slice(&base_dequant);

        Ok(Self {
            model,
            #[cfg(test)]
            frame,
            #[cfg(test)]
            width,
            #[cfg(test)]
            height,
            #[cfg(test)]
            cols,
            block_factors,
            block_field,
            block_critical,
            base_dequant,
            cur_dequant,
            scratch_steps,
            pixel: 0,
            tile: 0,
        })
    }

    #[cfg(test)]
    fn flat_field(&self) -> Vec<i64> {
        let mut out = vec![0i64; self.width * self.height];
        for (index, field) in self.block_field.iter().enumerate() {
            let (bx, by) = (index % self.cols, index / self.cols);
            for (t, &v) in field.iter().enumerate() {
                let (x, y) = (bx * 8 + t % 8, by * 8 + t / 8);
                if x < self.width && y < self.height {
                    out[y * self.width + x] = v;
                }
            }
        }
        out
    }

    #[cfg(test)]
    fn pixel_factor(&self, i: usize) -> [i32; 2] {
        let (x, y) = (i % self.width, i / self.width);
        let index = (y / 8) * self.cols + (x / 8);
        self.block_factors[index][(y % 8) * 8 + (x % 8)]
    }

    #[inline(always)]
    fn delta(&self, index: usize, f: usize, choice: usize) -> i64 {
        let point = self.model.curves[f][choice];
        if point.retain {
            return i64::from(self.base_dequant[index][f] - self.cur_dequant[index][f]);
        }
        let q = point.quantizer;
        let step = 8 * i32::from(q);
        let value = i32::from(self.model.raw[index][f]);
        let magnitude = (value.abs() + step / 2) / step;
        let coefficient = if value < 0 { -magnitude } else { magnitude };
        i64::from(i32::from(q) * coefficient - self.cur_dequant[index][f])
    }

    #[inline(always)]
    fn step(&self, index: usize, change: Change) -> (i64, i64) {
        let (f, a) = change.first;
        let first = self.delta(index, f, a);
        let second = if let Some((g, b)) = change.second {
            self.delta(index, g, b)
        } else {
            0
        };
        (first, second)
    }

    #[inline(always)]
    fn accumulate_block(
        bf: &[[i32; 2]; 64],
        field: &[i64; 64],
        basis_f: &[i16; 64],
        basis_g: Option<&[i16; 64]>,
        a: i64,
        b: i64,
    ) -> (i128, i128) {
        let mut qa = 0i128;
        let mut lb = 0i128;
        if let Some(bg) = basis_g {
            for t in 0..64 {
                let step = a * i64::from(basis_f[t]) + b * i64::from(bg[t]);
                let [fa, fb] = bf[t];
                let old = field[t];
                let quad_term =
                    if old.unsigned_abs() < (1u64 << 30) && step.unsigned_abs() < (1u64 << 30) {
                        mul_i64_i32((2 * old + step) * step, fa)
                    } else {
                        let d = i128::from(step);
                        let old_w = i128::from(old);
                        i128::from(fa) * ((2 * old_w + d) * d)
                    };
                let lin_term = if step.unsigned_abs() < (1u64 << 39) {
                    i128::from(step * i64::from(fb))
                } else {
                    mul_i64_i32(step, fb)
                };
                qa += quad_term;
                lb += lin_term;
            }
        } else {
            for t in 0..64 {
                let step = a * i64::from(basis_f[t]);
                let [fa, fb] = bf[t];
                let old = field[t];
                let quad_term =
                    if old.unsigned_abs() < (1u64 << 30) && step.unsigned_abs() < (1u64 << 30) {
                        mul_i64_i32((2 * old + step) * step, fa)
                    } else {
                        let d = i128::from(step);
                        let old_w = i128::from(old);
                        i128::from(fa) * ((2 * old_w + d) * d)
                    };
                let lin_term = if step.unsigned_abs() < (1u64 << 39) {
                    i128::from(step * i64::from(fb))
                } else {
                    mul_i64_i32(step, fb)
                };
                qa += quad_term;
                lb += lin_term;
            }
        }
        (qa, lb)
    }

    fn preview(&self, choices: &[usize], change: Change) -> (i128, i128) {
        let (mut pixel_a, mut pixel_b, mut tile_a, mut tile_b) = (0i128, 0i128, 0i128, 0i128);
        let (f, f_choice) = change.first;
        let basis_f = &BASIS[f];
        if let Some((g, g_choice)) = change.second {
            let basis_g = &BASIS[g];
            for index in 0..self.model.raw.len() {
                let a = self.delta(index, f, f_choice);
                let b = self.delta(index, g, g_choice);
                if a == 0 && b == 0 {
                    continue;
                }
                let (qa, lb) = Self::accumulate_block(
                    &self.block_factors[index],
                    &self.block_field[index],
                    basis_f,
                    Some(basis_g),
                    a,
                    b,
                );
                pixel_a += qa;
                pixel_b += lb;
                if self.block_critical[index] {
                    tile_a += qa;
                    tile_b += lb;
                }
            }
        } else {
            let point = self.model.curves[f][f_choice];
            if point.retain && self.model.curves[f][choices[f]].retain {
                return (0, 0);
            }
            for index in 0..self.model.raw.len() {
                let a = self.delta(index, f, f_choice);
                if a == 0 {
                    continue;
                }
                let (qa, lb) = Self::accumulate_block(
                    &self.block_factors[index],
                    &self.block_field[index],
                    basis_f,
                    None,
                    a,
                    0,
                );
                pixel_a += qa;
                pixel_b += lb;
                if self.block_critical[index] {
                    tile_a += qa;
                    tile_b += lb;
                }
            }
        }
        // 2 * Q == 2 * 256 * (1 << 14) == (1 << 23).
        (pixel_a - (pixel_b << 23), tile_a - (tile_b << 23))
    }

    fn try_move(&mut self, choices: &[usize], change: Change) -> bool {
        let (pixel, tile) = self.preview(choices, change);
        if self.pixel + pixel > 0 || self.tile + tile > 0 {
            return false;
        }
        self.scratch_steps.clear();
        for index in 0..self.model.raw.len() {
            self.scratch_steps.push(self.step(index, change));
        }
        let f = change.first.0;
        let basis_f = &BASIS[f];
        if let Some((g, _)) = change.second {
            let basis_g = &BASIS[g];
            for (index, &(a, b)) in self.scratch_steps.iter().enumerate() {
                if a == 0 && b == 0 {
                    continue;
                }
                self.cur_dequant[index][f] += a as i32;
                self.cur_dequant[index][g] += b as i32;
                let field = &mut self.block_field[index];
                for t in 0..64 {
                    field[t] += a * i64::from(basis_f[t]) + b * i64::from(basis_g[t]);
                }
            }
        } else {
            for (index, &(a, _)) in self.scratch_steps.iter().enumerate() {
                if a == 0 {
                    continue;
                }
                self.cur_dequant[index][f] += a as i32;
                let field = &mut self.block_field[index];
                for t in 0..64 {
                    field[t] += a * i64::from(basis_f[t]);
                }
            }
        }
        self.pixel += pixel;
        self.tile += tile;
        true
    }
}
pub fn solve(
    model: &Model,
    frame: &QuantizedCoefficients,
    analysis: &Analysis,
    current: &RgbImage,
    paired: bool,
) -> Result<(Solution, Info), Error> {
    let mut state = State::new(model, frame, analysis, current)?;
    let (mut solution, info) = search(&model.curves, paired, |choices, change| {
        state.try_move(choices, change)
    });
    // Expose the complete joint-model deltas, not the linear shortlist estimates.
    solution.total.pixel = state.pixel;
    solution.total.tile = state.tile;
    Ok((solution, info))
}
#[cfg(test)]
mod tests;
