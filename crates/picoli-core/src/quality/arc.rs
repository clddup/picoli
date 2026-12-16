use super::{Analysis, FastTrial, Limits, Reference};
use crate::analysis::{color, distance};
pub(super) fn polish(
    trial: &mut FastTrial,
    nearest: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    colors: &[[u8; 3]],
    limits: Limits,
) -> Option<()> {
    let w = reference.pixels.width() as usize;
    let n = nearest.len();
    let src = analysis.colors.slice();
    let init;
    let colors = if trial.coherence == 0 {
        init = refit(nearest, analysis, reference.pixels.as_raw(), colors, w);
        &init[..]
    } else {
        colors
    };
    let pal = colors.iter().copied().map(color).collect::<Vec<_>>();
    let weak = trial.coherence == 0;
    let raw = reference.pixels.as_raw();
    let (edge, corr) = if weak { (28, 1) } else { (24, 1) };
    // Count the exact change in the number of equal 4-connected pairs as we sweep.
    let mut gain = 0i32;
    let mut out = Vec::new();
    out.try_reserve_exact(n).ok()?;
    out.extend_from_slice(&trial.indices);
    {
        for i in (w..n - w).rev() {
            if i % w == 0 || i % w == w - 1 {
                continue;
            }
            let nb = [i - 1, i + 1, i - w, i + w];
            let old = out[i];
            let near = nearest[i];
            if old == near && nb.iter().all(|&k| out[k] == near) {
                continue;
            }
            if nb.iter().any(|&k| src[i] == src[k]) {
                continue;
            }
            let s = src[i].map(i32::from);
            let wt = i32::from(analysis.weights[i]);
            let mut es = [0; 3];
            for k in nb {
                for a in 0..3 {
                    es[a] += pal[out[k] as usize][a] - i32::from(src[k][a])
                }
            }
            let mut best = i32::MAX;
            let mut win = old;
            let cand = [near, old, out[i - 1], out[i + 1], out[i - w], out[i + w]];
            for (a, &q) in cand.iter().enumerate() {
                if cand[..a].contains(&q) {
                    continue;
                }
                let v = pal[q as usize];
                let d = distance(v, s) as i32;
                if q != near && d * wt > 448 {
                    continue;
                }
                let [y, u, b] = [0, 1, 2].map(|a| v[a] - s[a]);
                let k = nb.iter().filter(|&&k| q == out[k]).count() as i32;
                let rgb = colors[q as usize];
                let sse = (0..3)
                    .map(|k| (i32::from(raw[3 * i + k]) - i32::from(rgb[k])).pow(2))
                    .sum::<i32>();
                let lambda = if weak {
                    [0, 170, 465, 760, 1050, 1350, 1500, 1700, 1900][wt as usize]
                } else {
                    [0, 610, 1010, 1360, 1600, 1800, 2000, 2200, 2400][wt as usize]
                };
                let cost = 5 * sse
                    + wt * (4 * d + edge * (2 * y * y - y * es[0])
                        - corr * (u * es[1] + b * es[2]))
                    - lambda * k;
                if cost < best {
                    best = cost;
                    win = q;
                }
            }
            if win != old {
                for k in nb {
                    gain += i32::from(win == out[k]) - i32::from(old == out[k]);
                }
            }
            out[i] = win;
        }
    }

    if gain * 100 < n as i32 {
        return None;
    }
    let fitted = refit(&out, analysis, reference.pixels.as_raw(), colors, w);
    let values = fitted.iter().copied().map(color).collect::<Vec<_>>();
    let ctx = crate::analysis::opaque::OpaqueContext::new(analysis, limits)?;
    let mut scorer = ctx.start();
    for (i, &label) in out.iter().enumerate() {
        if !scorer.push(i, values[label as usize]) {
            return None;
        }
    }
    let score = scorer.finish();
    if !limits.accepts(&score)
        || score.loss > trial.score.loss
        || score.weighted_edge_error > trial.score.weighted_edge_error
    {
        return None;
    }
    trial.indices = out;
    trial.ordered_palette = Some(fitted);
    trial.score = score;
    trial.id.push_str("-arc");
    Some(())
}
// For each label accumulate weighted YCoCg, RGB and incident edge residuals.
// Evaluate the quadratic change for nearby colors without rescanning the image.
fn refit(
    indices: &[u8],
    analysis: &Analysis,
    rgb: &[u8],
    colors: &[[u8; 3]],
    w: usize,
) -> Vec<[u8; 3]> {
    let pal = colors.iter().copied().map(color).collect::<Vec<_>>();
    let mut bins = vec![[0i64; 10]; colors.len()];
    let src = analysis.colors.slice();
    for (i, &j) in indices.iter().enumerate() {
        let n = j as usize;
        let a = &mut bins[n];
        let wt = i64::from(analysis.weights[i]);
        a[0] += wt;
        a[7] += 1;
        for k in 0..3 {
            a[1 + k] += wt * i64::from(src[i][k]);
            a[4 + k] += i64::from(rgb[i * 3 + k]);
        }
        for h in [
            if i % w > 0 { i - 1 } else { i },
            if i >= w { i - w } else { i },
        ] {
            let m = indices[h] as usize;
            if n == m {
                continue;
            }
            let dy = i64::from(pal[n][0] - pal[m][0] - i32::from(src[i][0] - src[h][0]));
            bins[n][8] += wt;
            bins[n][9] += wt * dy;
            bins[m][8] += wt;
            bins[m][9] -= wt * dy;
        }
    }
    let mut fitted = colors.to_vec();
    for (i, &p) in colors.iter().enumerate() {
        let a = bins[i];
        if a[7] < 40 || p == [0; 3] || p == [255; 3] {
            continue;
        }
        let mut best = 0;
        for dr in -2..=2 {
            for dg in -2..=2 {
                for db in -2..=2 {
                    let q = [0, 1, 2].map(|k| (p[k] as i32 + [dr, dg, db][k]).clamp(0, 255) as u8);
                    let v = color(q);
                    let dy = i64::from(v[0] - pal[i][0]);
                    let mut cost = 3 * (a[8] * dy * dy + 2 * a[9] * dy);
                    for k in 0..3 {
                        let d = i64::from(v[k] - pal[i][k]);
                        let r = i64::from(q[k]) - i64::from(p[k]);
                        cost += if k == 0 { 4 } else { 1 }
                            * d
                            * (a[0] * (i64::from(v[k]) + i64::from(pal[i][k])) - 2 * a[k + 1]);
                        cost += 3 * r * (a[7] * (i64::from(p[k]) + i64::from(q[k])) - 2 * a[k + 4]);
                    }
                    if cost < best {
                        best = cost;
                        fitted[i] = q;
                    }
                }
            }
        }
    }
    fitted
}
