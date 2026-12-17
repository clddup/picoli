//! Reorder opaque 8-bit palettes by neighbor co-occurrence, then choose
//! a reversible filter per row. Leave the original stream untouched unless
//! a fast compression probe shows enough benefit to justify the change.
use super::unfilter_scanlines;
use crate::png_encode::paeth;
use libdeflater::{CompressionLvl, Compressor};

fn buffer<T: Default + Clone>(len: usize) -> Option<Vec<T>> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    out.resize(len, T::default());
    Some(out)
}

// Maintain the cost of widening each gap by one. When inserting the new color,
// only edges from that color add to the previous costs of spanning a gap.
fn arrange(raw: &[u8], w: usize, n: usize) -> Option<Vec<usize>> {
    let mut pair = buffer::<i32>(n * n)?;
    let mut freq = [0u32; 256];
    for (y, row) in raw.chunks_exact(w).enumerate() {
        let mut last = None;
        for (col, &b) in row.iter().enumerate() {
            let x = b as usize;
            if x >= n {
                return None;
            }
            freq[x] += 1;
            if y > 0 {
                pair[x * n + raw[(y - 1) * w + col] as usize] += 1;
            }
            if let Some(j) = last {
                pair[x * n + j] += 1;
            }
            last = Some(x);
        }
    }
    for i in 0..n {
        pair[i * n + i] = 0;
        for j in 0..i {
            let v = pair[i * n + j] + pair[j * n + i];
            pair[i * n + j] = v;
            pair[j * n + i] = v;
        }
    }
    let mut q: Vec<usize> = Vec::new();
    q.try_reserve_exact(n).ok()?;
    let mut gap = Vec::new();
    gap.try_reserve_exact(n + 1).ok()?;
    gap.push(0i32);
    let mut scores = [0i32; 256];
    while q.len() < n {
        let x = (0..n).max_by_key(|&i| (scores[i], freq[i]))?;
        let edges = &pair[x * n..(x + 1) * n];
        let mut cost = 0;
        let mut left = 0;
        let total = scores[x];
        let mut best = (0, 0);
        for (p, &i) in q.iter().enumerate() {
            let v = edges[i];
            cost += left - (total - left - v);
            left += v;
            best = best.min((cost + gap[p + 1], p + 1));
        }
        let pos = best.1;
        gap.insert(pos, gap[pos]);
        let mut prefix = 0;
        for (p, &i) in q.iter().enumerate() {
            if p == pos {
                gap[p + 1] += total - prefix;
            }
            prefix += edges[i];
            if p < pos {
                gap[p + 1] += prefix;
            } else {
                gap[p + 2] += total - prefix;
            }
        }
        q.insert(pos, x);
        for (s, &v) in scores.iter_mut().zip(edges) {
            *s += v;
        }
        scores[x] = i32::MIN / 2;
    }
    // On smaller low-color planes, preserve the original permutation and
    // probe margin: sparse streams are poor predictors of the final parse.
    if n == 256 || raw.len() + raw.len() / w >= 256 * 1024 {
        relocate(&mut q, &mut pair, &mut gap);
    }
    Some(q)
}

// Coordinate descent on weighted distances. gap[k] is the total weight
// crossing the cut before q[k]. Remove one color, price all positions, then
// put it back at the minimum. Only edges of that color change crossing sums.
fn relocate(q: &mut [usize], pair: &mut [i32], gap: &mut [i32]) {
    let n = q.len();
    let mut pos = [0; 256];
    for (i, &x) in q.iter().enumerate() {
        pos[x] = i;
    }
    let mut original = Vec::new();
    if original.try_reserve_exact(pair.len()).is_err() {
        return;
    }
    original.extend_from_slice(pair);
    for pass in 0..5 {
        if pass >= 3 {
            // Inverse-distance reweighting models the higher value of
            // keeping frequent short residuals together. Restart from raw counts.
            gap.fill(0);
            for (i, &a) in q.iter().enumerate() {
                for (j, &b) in q[..i].iter().enumerate() {
                    let f = original[a * n + b] * (8192 / (13 + (i - j) as i32));
                    pair[a * n + b] = f;
                    pair[b * n + a] = f;
                    gap[j + 1] += f;
                    gap[i + 1] -= f;
                }
            }
            for k in 1..=n {
                gap[k] += gap[k - 1];
            }
        }
        for t in 0..n {
            let x = if pass % 2 == 0 { t } else { n - 1 - t };
            let from = pos[x];
            let edge = &pair[x * n..(x + 1) * n];
            let mut left = 0;
            let mut right = 0;
            for i in 0..from {
                left += edge[q[i]];
                gap[i + 1] -= left;
            }
            for i in (from + 1..n).rev() {
                right += edge[q[i]];
                gap[i] -= right;
            }
            // Sum of horizontal + vertical transitions < 2^20. Individual
            // cuts fit in i32 even after reweighting; integrate them in i64.
            let mut best = 0;
            let mut to = from;
            let mut cost = -i64::from(gap[from]);
            let mut diff = left - right;
            for i in from + 1..n {
                let v = edge[q[i]];
                cost += i64::from(diff + v);
                diff += 2 * v;
                let price = cost + i64::from(gap[i + 1]);
                if price < best {
                    best = price;
                    to = i;
                }
            }
            cost = -i64::from(gap[from]);
            diff = right - left;
            for i in (0..from).rev() {
                let v = edge[q[i]];
                cost += i64::from(diff + v);
                diff += 2 * v;
                let price = cost + i64::from(gap[i]);
                if price < best {
                    best = price;
                    to = i;
                }
            }
            if to < from {
                q[to..=from].rotate_right(1);
                gap.copy_within(to..from, to + 1);
            } else if to > from {
                q[from..=to].rotate_left(1);
                gap.copy_within(from + 2..=to + 1, from + 1);
            }
            for i in from.min(to)..=from.max(to) {
                pos[q[i]] = i;
            }
            left = 0;
            right = 0;
            for i in 0..to {
                left += edge[q[i]];
                gap[i + 1] += left;
            }
            for i in (to + 1..n).rev() {
                right += edge[q[i]];
                gap[i] += right;
            }
        }
    }
}

fn transform(raw: &mut [u8], w: usize, q: &[usize], trial: &mut [u8]) -> Option<()> {
    let mut lut = [0; 256];
    for (k, &x) in q.iter().enumerate() {
        lut[x] = k as u8;
    }
    for x in raw.iter_mut() {
        *x = lut[*x as usize];
    }
    // For equal row lengths, minimizing entropy maximizes sum(n * log2(n)).
    let mut log = buffer::<u32>(w + 1)?;
    for (n, value) in log.iter_mut().enumerate().skip(1) {
        *value = (n as f64 * (n as f64).log2() * 256.) as u32;
    }
    let mut scratch = buffer::<u8>(4 * w)?;
    let (zeros, scratch) = scratch.split_at_mut(w);
    let (sub, rest) = scratch.split_at_mut(w);
    let (up, pa) = rest.split_at_mut(w);
    let mut prev = &zeros[..];
    for (src, dst) in raw.chunks_exact(w).zip(trial.chunks_exact_mut(w + 1)) {
        let mut counts = [[0u16; 256]; 3];
        let (mut left, mut ul) = (0, 0);
        for i in 0..w {
            let v = src[i];
            let above = prev[i];
            sub[i] = v.wrapping_sub(left);
            up[i] = v.wrapping_sub(above);
            pa[i] = v.wrapping_sub(paeth(left, above, ul));
            counts[0][sub[i] as usize] += 1;
            counts[1][up[i] as usize] += 1;
            counts[2][pa[i] as usize] += 1;
            left = v;
            ul = above;
        }
        let score = |k: usize| counts[k].iter().map(|&v| log[v as usize]).sum::<u32>();
        let mut best = (score(0), 1, &sub[..]);
        for (k, f, row) in [(1, 2, &up[..]), (2, 4, &pa[..])] {
            let s = score(k);
            if s > best.0 {
                best = (s, f, row);
            }
        }
        dst[0] = best.1;
        dst[1..].copy_from_slice(best.2);
        prev = src;
    }
    Some(())
}

pub(crate) fn eligible(w: usize, h: usize, colors: usize) -> bool {
    (128..=4096).contains(&w)
        && (128..=4096).contains(&h)
        && (128 * 1024..=512 * 1024).contains(&((w + 1) * h))
        && (64..=256).contains(&colors)
}

pub(crate) struct Reordered {
    pub palette: Vec<u8>,
    pub rows: Vec<u8>,
    pub level: i32,
    pub compare_original: bool,
}

pub(crate) fn adapt(filtered: &[u8], w: usize, h: usize, plte: &[u8]) -> Option<Reordered> {
    if !eligible(w, h, plte.len() / 3) || !plte.len().is_multiple_of(3) {
        return None;
    }
    let mut raw = unfilter_scanlines(filtered, w, h, 1).ok()?;
    let q = arrange(&raw, w, plte.len() / 3)?;
    let mut trial = buffer(filtered.len())?;
    transform(&mut raw, w, &q, &mut trial)?;
    drop(raw);
    let mut z = Compressor::try_new(CompressionLvl::new(1).ok()?)?;
    let mut tmp = buffer(z.zlib_compress_bound(filtered.len()))?;
    let before = z.zlib_compress(filtered, &mut tmp).ok()?;
    let size = z.zlib_compress(&trial, &mut tmp).ok()?;
    if size >= before {
        return None;
    }
    let mut palette = Vec::new();
    palette.try_reserve_exact(plte.len()).ok()?;
    for i in q {
        palette.extend_from_slice(&plte[i * 3..i * 3 + 3]);
    }
    let level = if size * 1000 <= before * 950
        && filtered.len() >= 256 * 1024
        && 3 * size >= filtered.len()
    {
        10
    } else {
        11
    };
    // Small model wins may reverse with a near-optimal DEFLATE parse.
    let margin = if filtered.len() < 256 * 1024 {
        960
    } else {
        985
    };
    Some(Reordered {
        palette,
        rows: trial,
        level,
        compare_original: size * 1000 > before * margin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relocation_preserves_a_permutation_and_exact_cut_weights() {
        // Recompute all cuts from scratch after moving a scrambled chain.
        let n = 64;
        let mut q: Vec<_> = (0..n).map(|i| (i * 17) % n).collect();
        let mut pair = vec![0; n * n];
        for i in 1..n {
            pair[i * n + i - 1] = 8000;
            pair[(i - 1) * n + i] = 8000;
        }
        let cuts = |order: &[usize], edges: &[i32]| -> Vec<i32> {
            (0..=n)
                .map(|k| {
                    let mut weight = 0;
                    for &a in &order[..k] {
                        for &b in &order[k..] {
                            weight += edges[a * n + b];
                        }
                    }
                    weight
                })
                .collect()
        };
        let mut gap = cuts(&q, &pair);
        let original = pair.clone();
        let before: i32 = gap.iter().sum();
        relocate(&mut q, &mut pair, &mut gap);
        assert_eq!(gap, cuts(&q, &pair));
        assert!(cuts(&q, &original).iter().sum::<i32>() < before);
        q.sort_unstable();
        assert!(q.into_iter().eq(0..n));
    }

    #[test]
    fn invalid_rows_or_palette_indices_never_change_the_input() {
        let mut filtered = vec![0; 513 * 320];
        for (i, v) in [(0, 5), (1, 64)] {
            filtered[i] = v;
            let original = filtered.clone();
            assert!(adapt(&filtered, 512, 320, &[0; 192]).is_none());
            assert_eq!(filtered, original);
            filtered[i] = 0;
        }
        assert!(adapt(&filtered, 512, 321, &[0; 192]).is_none());
    }
}
