use super::{Analysis, Bin, Histogram, Reference, color, distance};
use crate::palette::nearest;
pub(crate) fn train(reference: &Reference, analysis: &Analysis, count: usize) -> Vec<[u8; 3]> {
    let hist = Histogram::new(reference, analysis);
    train_from_histogram(&hist, count)
}

fn farthest_seeds(bins: &[Bin], count: usize) -> Vec<[u8; 3]> {
    // Deterministic farthest-point seeds with tempered population weighting.
    // Pure population medians can spend all small-palette slots on neutrals and
    // merge rare saturated colors (e.g. a red stamp) into the background.
    let first = bins
        .iter()
        .enumerate()
        .max_by_key(|&(i, bin)| (bin.weight, std::cmp::Reverse(i)))
        .map_or(0, |(i, _)| i);
    let mut palette = vec![bins[first].rgb];
    let mut nearest = vec![u64::MAX; bins.len()];
    while palette.len() < count.min(bins.len()) {
        let last = color(palette[palette.len() - 1]);
        let (mut next, mut largest) = (0, 0);
        for (i, (bin, error)) in bins.iter().zip(&mut nearest).enumerate() {
            *error = (*error).min(distance(bin.value, last));
            let priority = *error * bin.seed_weight;
            if priority > largest {
                (next, largest) = (i, priority);
            }
        }
        if largest == 0 {
            break;
        }
        palette.push(bins[next].rgb);
    }
    palette
}

pub(crate) fn train_from_histogram(hist: &Histogram, count: usize) -> Vec<[u8; 3]> {
    let bins = &hist.bins;
    if bins.is_empty() {
        return vec![[0, 0, 0]];
    }
    // The farthest-point sequence does not depend on the requested final count.
    // Production probes 256 first; reuse its seed prefix, never its refined colors.
    let mut palette = if count == 256 {
        hist.seeds_256
            .get_or_init(|| farthest_seeds(bins, count))
            .clone()
    } else if let Some(seeds) = hist
        .seeds_256
        .get()
        .filter(|seeds| seeds.len() >= count.min(bins.len()).max(1))
    {
        seeds[..count.min(bins.len()).max(1)].to_vec()
    } else {
        farthest_seeds(bins, count)
    };
    refine(bins, &mut palette);
    palette.sort_unstable();
    palette.dedup();
    palette
}

fn refine(bins: &[Bin], palette: &mut [[u8; 3]]) {
    let indices: [u8; 256] = std::array::from_fn(|i| i as u8);
    let indices = &indices[..palette.len()];
    // Refine on the weighted histogram, not on every pixel for every iteration.
    for _ in 0..5 {
        let values: Vec<_> = palette
            .iter()
            .map(|&rgb| nearest::pack(color(rgb)))
            .collect();
        let mut sums = vec![[0u64; 4]; palette.len()];
        for bin in bins {
            let (chosen, _) = nearest::closest(bin.value, &values, indices);
            let sum = &mut sums[usize::from(chosen)];
            for (c, channel) in sum[..3].iter_mut().enumerate() {
                *channel += u64::from(bin.rgb[c]) * bin.weight;
            }
            sum[3] += bin.weight;
        }
        let mut changed = false;
        for (center, sum) in palette.iter_mut().zip(sums) {
            if sum[3] > 0 {
                let new = std::array::from_fn(|c| ((sum[c] + sum[3] / 2) / sum[3]) as u8);
                changed |= *center != new;
                *center = new;
            }
        }
        if !changed {
            break;
        }
    }
}
