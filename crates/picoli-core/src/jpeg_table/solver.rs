//! Deterministic single/pair exchange on frozen separable proposal curves.
//! This is a bounded heuristic, not a global knapsack/actual-JPEG optimum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub quantizer: u16,
    pub retain: bool,
    pub pixel: i128,
    pub edge: i128,
    pub tile: i128,
    pub rate: i64,
}
impl Point {
    pub fn keep(quantizer: u16) -> Self {
        Self {
            quantizer,
            retain: true,
            pixel: 0,
            edge: 0,
            tile: 0,
            rate: 0,
        }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Total {
    pub pixel: i128,
    pub edge: i128,
    pub tile: i128,
    pub rate: i64,
}
impl Total {
    fn exchange(self, old: Point, new: Point) -> Self {
        Self {
            pixel: self.pixel + new.pixel - old.pixel,
            edge: self.edge + new.edge - old.edge,
            tile: self.tile + new.tile - old.tile,
            rate: self.rate + new.rate - old.rate,
        }
    }
    fn feasible(self) -> bool {
        self.pixel <= 0 && self.edge <= 0 && self.tile <= 0
    }
}
fn dominates(a: Point, b: Point) -> bool {
    a.rate <= b.rate && a.pixel <= b.pixel && a.edge <= b.edge && a.tile <= b.tile
}
/// Preserve the explicit retain option at index0 even if another point dominates
/// it. Equal model points keep the earlier syntax choice deterministically.
pub fn pareto(points: &[Point]) -> Vec<Point> {
    let mut result = Vec::new();
    for (i, &p) in points.iter().enumerate() {
        if i == 0
            || !points.iter().enumerate().any(|(j, &q)| {
                j != i
                    && dominates(q, p)
                    && (q.rate < p.rate
                        || q.pixel < p.pixel
                        || q.edge < p.edge
                        || q.tile < p.tile
                        || j < i)
            })
        {
            result.push(p);
        }
    }
    result
}
pub struct Solution {
    pub choices: Vec<usize>,
    pub total: Total,
    pub exchanges: usize,
}
/// One natural-frequency pass. Every accepted exchange involves the current
/// frequency, optionally one other frequency, and strictly reduces model rate
/// while respecting all three unchanged model budgets. Curves never change.
pub fn solve(curves: &[Vec<Point>], paired: bool) -> Solution {
    assert!(curves.iter().all(|v| v.first().is_some_and(|p| p.retain
        && p.pixel == 0
        && p.edge == 0
        && p.tile == 0
        && p.rate == 0)));
    if let Some(solution) = solve_i64_if_bounded(curves, paired) {
        return solution;
    }
    let mut choices = vec![0; curves.len()];
    let mut total = Total::default();
    let mut exchanges = 0;
    for f in 1..curves.len() {
        let mut best = None;
        for (a, &point) in curves[f].iter().enumerate() {
            if a == choices[f] {
                continue;
            }
            let base = total.exchange(curves[f][choices[f]], point);
            if base.feasible() && base.rate < total.rate {
                let key = (
                    base.rate,
                    base.pixel,
                    base.edge,
                    base.tile,
                    usize::MAX,
                    a,
                    0,
                );
                if best.as_ref().is_none_or(|(old, _, _, _)| key < *old) {
                    best = Some((key, a, None, base));
                }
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
                    let candidate = base.exchange(curves[g][choices[g]], other);
                    if !candidate.feasible() || candidate.rate >= total.rate {
                        continue;
                    }
                    let key = (
                        candidate.rate,
                        candidate.pixel,
                        candidate.edge,
                        candidate.tile,
                        g,
                        a,
                        b,
                    );
                    if best.as_ref().is_none_or(|(old, _, _, _)| key < *old) {
                        best = Some((key, a, Some((g, b)), candidate));
                    }
                }
            }
        }
        if let Some((_, a, other, new_total)) = best {
            choices[f] = a;
            if let Some((g, b)) = other {
                choices[g] = b;
            }
            total = new_total;
            exchanges += 1;
        }
    }
    Solution {
        choices,
        total,
        exchanges,
    }
}

fn solve_i64_if_bounded(curves: &[Vec<Point>], paired: bool) -> Option<Solution> {
    #[derive(Clone, Copy, Default)]
    struct Point64 {
        pixel: i64,
        edge: i64,
        tile: i64,
        rate: i64,
    }
    let max_sum = curves.iter().try_fold(0i128, |sum, curve| {
        let m = curve
            .iter()
            .filter_map(|p| {
                p.pixel
                    .checked_abs()?
                    .max(p.edge.checked_abs()?)
                    .max(p.tile.checked_abs()?)
                    .into()
            })
            .max()
            .unwrap_or(0);
        // Each curve contributes at most one active point; `exchange` computes
        // `total + new - old` so any intermediate can reach at most `2 * sum`.
        sum.checked_add(m)
    })?;
    if max_sum > i128::from(i64::MAX / 2) {
        return None;
    }
    let curves64: Vec<Vec<Point64>> = curves
        .iter()
        .map(|curve| {
            curve
                .iter()
                .map(|p| Point64 {
                    pixel: p.pixel as i64,
                    edge: p.edge as i64,
                    tile: p.tile as i64,
                    rate: p.rate,
                })
                .collect()
        })
        .collect();
    type Key64 = (i64, i64, i64, i64, usize, usize, usize);
    struct Best64 {
        key: Key64,
        a: usize,
        other: Option<(usize, usize)>,
        total: Point64,
    }
    let mut choices = vec![0; curves64.len()];
    let mut total = Point64::default();
    let mut exchanges = 0;
    for f in 1..curves64.len() {
        let mut best: Option<Best64> = None;
        let old_f = curves64[f][choices[f]];
        for (a, &point) in curves64[f].iter().enumerate() {
            if a == choices[f] {
                continue;
            }
            let base = Point64 {
                pixel: total.pixel + point.pixel - old_f.pixel,
                edge: total.edge + point.edge - old_f.edge,
                tile: total.tile + point.tile - old_f.tile,
                rate: total.rate + point.rate - old_f.rate,
            };
            if base.pixel <= 0 && base.edge <= 0 && base.tile <= 0 && base.rate < total.rate {
                let key = (
                    base.rate,
                    base.pixel,
                    base.edge,
                    base.tile,
                    usize::MAX,
                    a,
                    0,
                );
                if best.as_ref().is_none_or(|old| key < old.key) {
                    best = Some(Best64 {
                        key,
                        a,
                        other: None,
                        total: base,
                    });
                }
            }
            if !paired {
                continue;
            }
            for g in 1..curves64.len() {
                if g == f {
                    continue;
                }
                let old_g = curves64[g][choices[g]];
                for (b, &other) in curves64[g].iter().enumerate() {
                    if b == choices[g] {
                        continue;
                    }
                    let cand = Point64 {
                        pixel: base.pixel + other.pixel - old_g.pixel,
                        edge: base.edge + other.edge - old_g.edge,
                        tile: base.tile + other.tile - old_g.tile,
                        rate: base.rate + other.rate - old_g.rate,
                    };
                    if cand.pixel > 0 || cand.edge > 0 || cand.tile > 0 || cand.rate >= total.rate {
                        continue;
                    }
                    let key = (cand.rate, cand.pixel, cand.edge, cand.tile, g, a, b);
                    if best.as_ref().is_none_or(|old| key < old.key) {
                        best = Some(Best64 {
                            key,
                            a,
                            other: Some((g, b)),
                            total: cand,
                        });
                    }
                }
            }
        }
        if let Some(chosen) = best {
            choices[f] = chosen.a;
            if let Some((g, b)) = chosen.other {
                choices[g] = b;
            }
            total = chosen.total;
            exchanges += 1;
        }
    }
    Some(Solution {
        choices,
        total: Total {
            pixel: i128::from(total.pixel),
            edge: i128::from(total.edge),
            tile: i128::from(total.tile),
            rate: total.rate,
        },
        exchanges,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paired_exchange_crosses_a_barrier_that_no_single_feasible_move_can_cross() {
        let keep = Point::keep(8);
        let credit = Point {
            quantizer: 7,
            retain: false,
            pixel: -10,
            edge: -20,
            tile: -5,
            rate: 3,
        };
        let saving = Point {
            quantizer: 10,
            retain: false,
            pixel: 8,
            edge: 19,
            tile: 4,
            rate: -9,
        };
        let curves = vec![vec![keep], vec![keep, credit], vec![keep, saving]];
        assert_eq!(solve(&curves, false).total, Total::default());
        let paired = solve(&curves, true);
        assert_eq!(paired.choices, vec![0, 1, 1]);
        assert_eq!(
            paired.total,
            Total {
                pixel: -2,
                edge: -1,
                tile: -1,
                rate: -6
            }
        );
        assert_eq!(paired.exchanges, 1);
    }
    #[test]
    fn every_selected_model_point_is_feasible_and_pareto_pruning_keeps_retain_and_ties() {
        let keep = Point::keep(8);
        let good = Point {
            quantizer: 4,
            retain: false,
            pixel: -1,
            edge: -1,
            tile: -1,
            rate: -1,
        };
        let duplicate = Point {
            quantizer: 5,
            ..good
        };
        let bad = Point {
            quantizer: 9,
            retain: false,
            pixel: 10,
            edge: 10,
            tile: 10,
            rate: 10,
        };
        let front = pareto(&[keep, good, duplicate, bad]);
        assert_eq!(front, vec![keep, good]);
        let curves = vec![vec![keep], front.clone(), front];
        let result = solve(&curves, true);
        let mut total = Total::default();
        for (f, &choice) in result.choices.iter().enumerate() {
            let p = curves[f][choice];
            total = total.exchange(keep, p);
        }
        assert_eq!(result.total, total);
        assert!(total.feasible());
        assert!(total.rate < 0);
    }
}
