use crate::{
    Reference,
    analysis::{Analysis, color, distance},
};
mod training;

pub(crate) use training::{train, train_from_histogram};
#[derive(Clone)]
struct Bin {
    rgb: [u8; 3],
    value: [i32; 3],
    weight: u64,
    seed_weight: u64,
}

pub(super) fn key(rgb: [u8; 3]) -> usize {
    ((usize::from(rgb[0]) >> 3) << 10)
        | ((usize::from(rgb[1]) >> 3) << 5)
        | (usize::from(rgb[2]) >> 3)
}

// Detect dense low-contrast detail using at most 4096 samples. This deliberately
// examines pixels, not filenames or document identity, and leaves real Alpha on
// its existing path. Jitter avoids aliasing periodic lines on power-of-two pages.
fn light_detail(reference: &Reference, analysis: &Analysis) -> bool {
    if reference.alpha.is_some() {
        return false;
    }
    let width = reference.pixels.width() as usize;
    let pixels = analysis.colors.len();
    let raw = reference.pixels.as_raw();
    let bright = |i: usize| {
        let p = i * 3;
        let low = raw[p].min(raw[p + 1]).min(raw[p + 2]);
        let high = raw[p].max(raw[p + 1]).max(raw[p + 2]);
        low >= 208 && high - low <= 48
    };
    let (mut samples, mut lights, mut faint, mut flat) = (0usize, 0usize, 0usize, 0usize);
    let stride = pixels.div_ceil(4096).max(1);
    let mut jitter = 0x5049434fu32;
    for start in (0..pixels).step_by(stride) {
        jitter ^= jitter << 13;
        jitter ^= jitter >> 17;
        jitter ^= jitter << 5;
        let i = start + jitter as usize % stride.min(pixels - start);
        samples += 1;
        if !bright(i) {
            continue;
        }
        lights += 1;
        let p = i * 3;
        if !i.is_multiple_of(width)
            && i >= width
            && raw[p..p + 3] == raw[p - 3..p]
            && raw[p..p + 3] == raw[p - width * 3..p - width * 3 + 3]
        {
            flat += 1;
        }
        let y = analysis.colors.at(i)[0];
        let mut detail = false;
        if !i.is_multiple_of(width) && bright(i - 1) {
            detail |= (2..=16).contains(&(y - analysis.colors.at(i - 1)[0]).abs());
        }
        if i >= width && bright(i - width) {
            detail |= (2..=16).contains(&(y - analysis.colors.at(i - width)[0]).abs());
        }
        faint += usize::from(detail);
    }
    samples > 0 && lights * 2 >= samples && faint * 20 >= samples && flat * 5 >= samples
}

fn training_key(rgb: [u8; 3], protect: bool) -> usize {
    if protect && rgb.iter().all(|&channel| channel >= 224) {
        {
            let [y, co, cg] = color(rgb);
            let d = 255 - y;
            let band = if d <= 2 {
                0
            } else if d <= 7 {
                1
            } else if d <= 15 {
                2
            } else {
                3
            };
            32768 + band * 9 + ((co + 48) as usize / 32) * 3 + ((cg + 48) as usize / 32)
        }
    } else {
        key(rgb)
    }
}

pub(crate) struct Histogram {
    bins: Vec<Bin>,
    pub(super) seen: Vec<u16>,
    pub(super) cache_has_reuse: bool,
    seeds_256: std::sync::OnceLock<Vec<[u8; 3]>>,
    pub(super) protect_light_detail: bool,
}

impl Histogram {
    pub(crate) fn protects_light_detail(&self) -> bool {
        self.protect_light_detail
    }

    pub(crate) fn bin_count(&self) -> usize {
        self.bins.len()
    }

    pub(crate) fn new(reference: &Reference, analysis: &Analysis) -> Self {
        let protect_light_detail = light_detail(reference, analysis);
        let mut buckets = vec![[0u64; 4]; 32768 + if protect_light_detail { 36 } else { 0 }];
        let mut seen = Vec::new();
        let mut visited = vec![false; 32768];
        let raw = reference.pixels.as_raw();
        let alpha = reference.alpha.as_ref().map(|a| a.as_raw().as_slice());
        for (i, &w) in analysis.weights.iter().enumerate() {
            let px = i * 3;
            let rgb = [raw[px], raw[px + 1], raw[px + 2]];
            let k = key(rgb);
            if !visited[k] {
                visited[k] = true;
                seen.push(k as u16);
            }
            let protect_weight =
                if protect_light_detail && w <= 2 && rgb.iter().all(|&channel| channel >= 224) {
                    4
                } else {
                    1
                };
            let weight = u64::from(w) * alpha.map_or(1, |a| u64::from(a[i])) * protect_weight;
            let bucket = &mut buckets[training_key(rgb, protect_light_detail && w <= 2)];
            bucket[3] += weight;
            bucket[0] += u64::from(rgb[0]) * weight;
            bucket[1] += u64::from(rgb[1]) * weight;
            bucket[2] += u64::from(rgb[2]) * weight;
        }
        let bins = buckets
            .into_iter()
            .filter(|b| b[3] != 0)
            .map(|b| {
                let rgb = std::array::from_fn(|c| ((b[c] + b[3] / 2) / b[3]) as u8);
                Bin {
                    rgb,
                    value: color(rgb),
                    weight: b[3],
                    seed_weight: b[3].isqrt().max(1),
                }
            })
            .collect();
        let cache_has_reuse = reference.alpha.is_none() && cache_has_reuse(reference);
        Self {
            bins,
            seen,
            cache_has_reuse,
            seeds_256: std::sync::OnceLock::new(),
            protect_light_detail,
        }
    }
}

pub(super) fn cache_has_reuse(reference: &Reference) -> bool {
    let count = reference.pixels.width() as usize * reference.pixels.height() as usize;
    let stride = count.div_ceil(4096).max(1);
    let mut keys = vec![u32::MAX; 65536];
    let (mut hits, mut samples) = (0usize, 0usize);
    for p in reference.pixels.pixels().step_by(stride) {
        let key = u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]);
        let slot = (key.wrapping_mul(0x9e3779b1) >> 16) as usize;
        hits += usize::from(keys[slot] == key);
        samples += 1;
        keys[slot] = key;
    }
    samples > 0 && hits * 4 >= samples
}

#[cfg(test)]
mod light_detail_tests;

#[cfg(test)]
mod seed_reuse_tests;
