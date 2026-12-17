use super::*;
use image::RgbImage;

fn original_train_from_histogram(hist: &Histogram, count: usize) -> Vec<[u8; 3]> {
    let bins = &hist.bins;
    if bins.is_empty() {
        return vec![[0, 0, 0]];
    }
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
        for (bin, error) in bins.iter().zip(&mut nearest) {
            *error = (*error).min(distance(bin.value, last));
        }
        let next = bins
            .iter()
            .enumerate()
            .max_by_key(|&(i, bin)| (nearest[i] * bin.weight.isqrt().max(1), std::cmp::Reverse(i)))
            .map_or(0, |(i, _)| i);
        if nearest[next] == 0 {
            break;
        }
        palette.push(bins[next].rgb);
    }
    // Refine on the weighted histogram, not on every pixel for every iteration.
    for _ in 0..5 {
        let values: Vec<_> = palette.iter().copied().map(color).collect();
        let mut sums = vec![[0u64; 4]; palette.len()];
        for bin in bins {
            let chosen = values
                .iter()
                .enumerate()
                .min_by_key(|&(i, &v)| (distance(v, bin.value), i))
                .map_or(0, |(i, _)| i);
            let sum = &mut sums[chosen];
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
    palette.sort_unstable();
    palette.dedup();
    palette
}

#[test]
fn cached_training_matches_original_with_all_seed_counts_and_alpha_weights() {
    for alpha_mode in 0..4 {
        let reference = Reference {
            pixels: RgbImage::from_fn(53, 47, |x, y| {
                image::Rgb([
                    (x * 37 + y * 11) as u8,
                    (y * 19 + x * 7) as u8,
                    (x * 13 + y * 23) as u8,
                ])
            }),
            alpha: (alpha_mode > 0).then(|| {
                image::GrayImage::from_fn(53, 47, |x, y| {
                    image::Luma([match alpha_mode {
                        1 => 0,
                        2 => ((x * 17 + y * 31) % 256) as u8,
                        _ => 255,
                    }])
                })
            }),
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let hist = Histogram::new(&reference, &analysis);
        for count in [16, 256, 128, 64, 32, 16, 12, 8, 6, 5, 4, 2, 1, 0, 256] {
            assert_eq!(
                train_from_histogram(&hist, count),
                original_train_from_histogram(&hist, count),
                "count={count}, alpha={alpha_mode}"
            );
        }
        for bin in &hist.bins {
            assert_eq!(bin.seed_weight, bin.weight.isqrt().max(1));
        }
    }
}
