//! Reorder opaque 8-bit palettes by neighbor co-occurrence, then choose
//! a reversible filter per row. Leave the original stream untouched unless
//! a fast compression probe shows enough benefit to justify the change.
use super::{paeth, unfilter_scanlines};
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
    Some(q)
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

pub(crate) fn adapt(
    filtered: &mut [u8],
    w: usize,
    h: usize,
    plte: &[u8],
) -> Option<(Vec<u8>, i32)> {
    if !(128..=4096).contains(&w)
        || !(128..=4096).contains(&h)
        || !(128 * 1024..=512 * 1024).contains(&filtered.len())
        || !(192..=768).contains(&plte.len())
        || !plte.len().is_multiple_of(3)
    {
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
    // Smaller planes need a stronger signal; sparse streams keep level 11.
    let required = if filtered.len() < 256 * 1024 {
        970
    } else {
        985
    };
    if size * 1000 > before * required {
        return None;
    }
    let mut palette = Vec::new();
    palette.try_reserve_exact(plte.len()).ok()?;
    for i in q {
        palette.extend_from_slice(&plte[i * 3..i * 3 + 3]);
    }
    filtered.copy_from_slice(&trial);
    Some((
        palette,
        if size * 1000 <= before * 970 && filtered.len() >= 256 * 1024 && 3 * size >= filtered.len()
        {
            10
        } else {
            11
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_rows_or_palette_indices_never_change_the_input() {
        let mut filtered = vec![0; 513 * 320];
        for (i, v) in [(0, 5), (1, 64)] {
            filtered[i] = v;
            let original = filtered.clone();
            assert!(adapt(&mut filtered, 512, 320, &[0; 192]).is_none());
            assert_eq!(filtered, original);
            filtered[i] = 0;
        }
        assert!(adapt(&mut filtered, 512, 321, &[0; 192]).is_none());
    }
}
