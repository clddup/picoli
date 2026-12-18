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
#[derive(Default, serde::Serialize)]
pub(super) struct Info {
    pub trials: usize,
    pub rejected: usize,
    pub accepted: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Change {
    pub first: (usize, usize),
    pub second: Option<(usize, usize)>,
}
type Key = (i64, i128, i128, i128, usize, usize, usize);
struct Move {
    key: Key,
    change: Change,
    total: Total,
}

struct Shortlist<const N: usize> {
    moves: Vec<Move>,
    initial_rate: i64,
}

impl<const N: usize> Shortlist<N> {
    fn collect(
        &mut self,
        curves: &[Vec<Point>],
        partners: &[Partners],
        choices: &[usize],
        total: Total,
        f: usize,
    ) {
        self.moves.clear();
        self.initial_rate = total.rate;
        for (a, &point) in curves[f].iter().enumerate() {
            if a == choices[f] {
                continue;
            }
            let base = total.exchange(curves[f][choices[f]], point);
            self.offer(base, (f, a), None);
            for (g, index) in partners.iter().enumerate().skip(1) {
                if f != g {
                    index.visit(&curves[g], (g, choices[g]), (f, a), base, self);
                }
            }
        }
    }

    fn competitive(&self, rate: i64) -> bool {
        rate < self.initial_rate && (self.moves.len() < N || rate <= self.moves[N - 1].key.0)
    }

    fn offer(&mut self, total: Total, first: (usize, usize), second: Option<(usize, usize)>) {
        if !total.feasible() || !self.competitive(total.rate) {
            return;
        }
        let (g, b) = second.unwrap_or((usize::MAX, 0));
        let key = (
            total.rate,
            total.pixel,
            total.edge,
            total.tile,
            g,
            first.1,
            b,
        );
        let index = self.moves.partition_point(|m| m.key < key);
        if index < N {
            self.moves.insert(
                index,
                Move {
                    key,
                    change: Change { first, second },
                    total,
                },
            );
            self.moves.truncate(N);
        }
    }
}

// Each curve contains retain plus at most 255 JPEG quantizers. Search cheap
// partners first, keeping original indices for the deterministic tie break.
const GROUP: usize = 8;
struct Partners {
    order: Vec<usize>,
    bounds: Vec<Point>,
}

impl Partners {
    fn new(curve: &[Point]) -> Self {
        let mut order: Vec<_> = (0..curve.len()).collect();
        order.sort_unstable_by_key(|&i| curve[i].rate);
        let bounds = order
            .chunks(GROUP)
            .map(|ids| {
                let mut lower = curve[ids[0]];
                for &i in &ids[1..] {
                    lower.pixel = lower.pixel.min(curve[i].pixel);
                    lower.edge = lower.edge.min(curve[i].edge);
                    lower.tile = lower.tile.min(curve[i].tile);
                }
                lower
            })
            .collect();
        Self { order, bounds }
    }

    fn visit<const N: usize>(
        &self,
        curve: &[Point],
        current: (usize, usize),
        first: (usize, usize),
        base: Total,
        list: &mut Shortlist<N>,
    ) {
        let (g, chosen) = current;
        let old = curve[chosen];
        for (&bound, ids) in self.bounds.iter().zip(self.order.chunks(GROUP)) {
            let lower = base.exchange(old, bound);
            if !list.competitive(lower.rate) {
                break;
            }
            // The minima need not come from the same point. Failure on any
            // axis proves the entire group cannot fit the remaining budget.
            if !lower.feasible() {
                continue;
            }
            for &b in ids {
                if b == chosen {
                    continue;
                }
                let total = base.exchange(old, curve[b]);
                if !list.competitive(total.rate) {
                    return;
                }
                list.offer(total, first, Some((g, b)));
            }
        }
    }
}

pub(super) fn search<const N: usize>(
    curves: &[Vec<Point>],
    paired: bool,
    mut guard: impl FnMut(&[usize], Change) -> bool,
) -> (Solution, Info) {
    let partners: Vec<_> = if paired {
        curves.iter().map(|v| Partners::new(v)).collect()
    } else {
        Vec::new()
    };
    let mut choices = vec![0; curves.len()];
    let mut total = Total::default();
    let mut info = Info::default();
    let mut list = Shortlist::<N> {
        moves: Vec::with_capacity(N + 1),
        initial_rate: 0,
    };
    for f in 1..curves.len() {
        list.collect(curves, &partners, &choices, total, f);
        for candidate in &list.moves {
            info.trials += 1;
            if !guard(&choices, candidate.change) {
                info.rejected += 1;
                continue;
            }
            choices[f] = candidate.change.first.1;
            if let Some((g, b)) = candidate.change.second {
                choices[g] = b;
            }
            total = candidate.total;
            info.accepted += 1;
            break;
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

pub fn solve(curves: &[Vec<Point>], paired: bool) -> Solution {
    assert!(curves.iter().all(|v| v.first().is_some_and(|p| p.retain
        && p.pixel == 0
        && p.edge == 0
        && p.tile == 0
        && p.rate == 0)));
    search::<1>(curves, paired, |_, _| true).0
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_search_matches_exhaustive_order_including_wide_costs_and_ties() {
        check_partners::<1>();
        check_partners::<8>();
    }

    fn check_partners<const N: usize>() {
        let mut seed = 73u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            i64::from(seed >> 29) - 4
        };
        for len in [1, GROUP - 1, GROUP, GROUP + 1, 31, 256] {
            let curve: Vec<_> = (0..len)
                .map(|_| Point {
                    pixel: i128::from(next()) << 70,
                    tile: i128::from(next()),
                    edge: i128::from(next()),
                    rate: next(),
                    ..Point::keep(8)
                })
                .collect();
            let index = Partners::new(&curve);
            for chosen in 0..len {
                let base = Total {
                    rate: next(),
                    ..Total::default()
                };
                let mut list = Shortlist::<N> {
                    moves: Vec::new(),
                    initial_rate: 0,
                };
                index.visit(&curve, (2, chosen), (1, 3), base, &mut list);
                let mut expected = Vec::new();
                for (b, &point) in curve.iter().enumerate() {
                    let t = base.exchange(curve[chosen], point);
                    if b != chosen && t.rate < 0 && t.feasible() {
                        expected.push((t.rate, t.pixel, t.edge, t.tile, 2, 3, b));
                    }
                }
                expected.sort_unstable();
                expected.truncate(N);
                assert_eq!(
                    list.moves.iter().map(|m| m.key).collect::<Vec<_>>(),
                    expected
                );
            }
        }
    }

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
