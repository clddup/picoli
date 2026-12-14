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
    cols: usize,
    // Contiguous 8x8 blocks avoid per-pixel divisions and row-strided indexing;
    // out-of-bounds pixels in odd edge blocks hold [0, 0] factors.
    block_factors: Vec<[[i32; 2]; 64]>,
    block_field: Vec<[i64; 64]>,
    base_dequant: Vec<[i32; 64]>,
    cur_dequant: Vec<[i32; 64]>,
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
        let mut base_dequant = Vec::new();
        base_dequant
            .try_reserve_exact(blocks)
            .map_err(|_| Error::Limit("coupled dequant cache allocation failed"))?;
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
            cols,
            block_factors,
            block_field,
            base_dequant,
            cur_dequant,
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

    // Keep the low and high limbs separate for the whole block, so the WASM
    // inner loop needs only i64 arithmetic. Signed hi and unsigned lo reconstruct
    // the exact quadratic term, including negative changes to the field.
    #[inline(always)]
    fn block_cost(
        bf: &[[i32; 2]; 64],
        field: &[i64; 64],
        basis_f: &[i16; 64],
        basis_g: Option<&[i16; 64]>,
        a: i64,
        b: i64,
    ) -> i128 {
        let (mut lo, mut hi, mut linear) = (0i64, 0i64, 0i64);
        for t in 0..64 {
            let step = a * i64::from(basis_f[t]) + basis_g.map_or(0, |bg| b * i64::from(bg[t]));
            let [fa, fb] = bf[t];
            let old = field[t];
            // |q| < 2^57, each limb sum < 64 * 2^32 * 2^24, and
            // |linear| < 64 * 2^25 * 2^31. Fall back for the entire block.
            if old.unsigned_abs() >= 1 << 30
                || step.unsigned_abs() >= 1 << 25
                || fa.unsigned_abs() >= 1 << 24
            {
                return Self::wide_block_cost(bf, field, basis_f, basis_g, a, b);
            }
            let q = (2 * old + step) * step;
            lo += i64::from(q as u32) * i64::from(fa);
            hi += (q >> 32) * i64::from(fa);
            linear += step * i64::from(fb);
        }
        (i128::from(hi) << 32) + i128::from(lo) - (i128::from(linear) << 23)
    }

    #[cold]
    fn wide_block_cost(
        bf: &[[i32; 2]; 64],
        field: &[i64; 64],
        basis_f: &[i16; 64],
        basis_g: Option<&[i16; 64]>,
        a: i64,
        b: i64,
    ) -> i128 {
        (0..64)
            .map(|t| {
                let d = i128::from(
                    a * i64::from(basis_f[t]) + basis_g.map_or(0, |bg| b * i64::from(bg[t])),
                );
                let [fa, fb] = bf[t].map(i128::from);
                d * ((2 * i128::from(field[t]) + d) * fa - (fb << 23))
            })
            .sum()
    }

    // The critical 16x16 tile covers at most four 8x8 blocks. Its exact
    // constraint is independent of the full-frame sum, so check it first.
    fn tile_cost(&self, change: Change) -> i128 {
        let (tx, ty) = self.model.critical_tile;
        let mut cost = 0;
        for y in 2 * ty..2 * ty + 2 {
            for x in 2 * tx..(2 * tx + 2).min(self.cols) {
                let index = y * self.cols + x;
                if index >= self.model.raw.len() {
                    break;
                }
                let (a, b) = self.step(index, change);
                if a != 0 || b != 0 {
                    cost += Self::block_cost(
                        &self.block_factors[index],
                        &self.block_field[index],
                        &BASIS[change.first.0],
                        change.second.map(|(g, _)| &BASIS[g]),
                        a,
                        b,
                    );
                }
            }
        }
        cost
    }

    fn pixel_cost(&self, change: Change) -> i128 {
        let mut cost = 0;
        let basis_f = &BASIS[change.first.0];
        let basis_g = change.second.map(|(g, _)| &BASIS[g]);
        for index in 0..self.model.raw.len() {
            let (a, b) = self.step(index, change);
            if a != 0 || b != 0 {
                cost += Self::block_cost(
                    &self.block_factors[index],
                    &self.block_field[index],
                    basis_f,
                    basis_g,
                    a,
                    b,
                );
            }
        }
        cost
    }

    fn try_move(&mut self, change: Change) -> bool {
        let tile = self.tile_cost(change);
        if self.tile + tile > 0 {
            return false;
        }
        let pixel = self.pixel_cost(change);
        if self.pixel + pixel > 0 {
            return false;
        }
        let f = change.first.0;
        for index in 0..self.model.raw.len() {
            let (a, b) = self.step(index, change);
            if a == 0 && b == 0 {
                continue;
            }
            self.cur_dequant[index][f] += a as i32;
            let field = &mut self.block_field[index];
            if let Some((g, _)) = change.second {
                self.cur_dequant[index][g] += b as i32;
                for t in 0..64 {
                    field[t] += a * i64::from(BASIS[f][t]) + b * i64::from(BASIS[g][t]);
                }
            } else {
                for (v, &basis) in field.iter_mut().zip(&BASIS[f]) {
                    *v += a * i64::from(basis);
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
    let (mut solution, info) = search(&model.curves, paired, |_, change| state.try_move(change));
    // Expose the complete joint-model deltas, not the linear shortlist estimates.
    solution.total.pixel = state.pixel;
    solution.total.tile = state.tile;
    Ok((solution, info))
}
#[cfg(test)]
mod tests;
