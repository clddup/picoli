//! Optional post-selection palette correction. Index data and luma never change.
use crate::{
    Error, Reference,
    analysis::{Analysis, Score, color},
    optimize::Candidate,
    quality::Limits,
};

#[derive(Clone, Copy, Default)]
struct Bin {
    weight: i64,
    co: i64,
    cg: i64,
    dark: [i64; 4],
    aa: [i64; 4],
}

pub(crate) struct Statistics {
    bins: Vec<Bin>,
    tiles: Vec<(u64, u64)>,
}
impl Statistics {
    pub(crate) fn set_tiles(&mut self, tiles: Vec<(u64, u64)>) {
        self.tiles = tiles;
    }
    fn changed_tile_score(
        &self,
        indices: &[u8],
        colors: &[[u8; 3]],
        fitted: &[[u8; 3]],
        analysis: &Analysis,
        limits: Limits,
        before: &Score,
    ) -> Option<Score> {
        let width = analysis.dimensions.0 as usize;
        let height = analysis.dimensions.1 as usize;
        let columns = width.div_ceil(16);
        let rows = height.div_ceil(16);
        if self.tiles.len() != columns * rows {
            return None;
        }
        // With Y fixed, the exact per-pixel SSE difference is affine in source
        // Co/Cg. Visit index bytes once and load source features only for labels
        // whose color changed; unchanged pixels and all edge scores are reused.
        let coefficients: Vec<_> = colors
            .iter()
            .enumerate()
            .map(|(i, old)| {
                fitted
                    .get(i)
                    .filter(|new| *new != old)
                    .map(|new| chroma_delta(color(*old), color(*new)))
            })
            .collect();
        let mut delta = vec![0i64; self.tiles.len()];
        for (y, row) in indices.chunks_exact(width).enumerate() {
            let band = (y >> 4) * columns;
            for (x, &label) in row.iter().enumerate() {
                if let Some([base, co, cg]) = coefficients[usize::from(label)] {
                    let i = y * width + x;
                    let value = analysis.colors.at(i);
                    delta[band + (x >> 4)] += i64::from(analysis.weights[i])
                        * (base - co * i64::from(value[1]) - cg * i64::from(value[2]));
                }
            }
        }
        let mut error = 0u64;
        let mut weight = 0u64;
        let mut worst = 0.0f64;
        for ((old_error, tile_weight), change) in self.tiles.iter().copied().zip(delta) {
            let updated = old_error as i64 + change;
            if updated < 0 {
                return None;
            }
            let tile_error = updated as u64;
            let mean = tile_error as f64 / tile_weight.max(1) as f64;
            if mean > limits.tile {
                return None;
            }
            worst = worst.max(mean);
            error += tile_error;
            weight += tile_weight;
        }
        let pixel = error as f64 / weight.max(1) as f64;
        if pixel > limits.pixel || before.weighted_edge_error > limits.edge {
            return None;
        }
        Some(Score {
            weighted_pixel_error: pixel,
            weighted_edge_error: before.weighted_edge_error,
            worst_tile_error: worst,
            loss: pixel + 2.0 * before.weighted_edge_error + 0.1 * worst,
        })
    }

    pub(crate) fn new(count: usize) -> Self {
        Self {
            bins: vec![Bin::default(); count],
            tiles: Vec::new(),
        }
    }
    pub(crate) fn record(
        &mut self,
        label: u8,
        i: usize,
        reference: &Reference,
        analysis: &Analysis,
    ) {
        let value = analysis.colors.at(i);
        let weight = i64::from(analysis.weights[i]);
        let bin = &mut self.bins[usize::from(label)];
        bin.weight += weight;
        bin.co += weight * i64::from(value[1]);
        bin.cg += weight * i64::from(value[2]);
        let dark = value[0] < 208;
        let aa = if (16..=239).contains(&value[0]) {
            let w = analysis.dimensions.0 as usize;
            let h = analysis.dimensions.1 as usize;
            let x = i % w;
            let y = i / w;
            [
                x.checked_sub(1).map(|_| i - 1),
                (x + 1 < w).then_some(i + 1),
                y.checked_sub(1).map(|_| i - w),
                (y + 1 < h).then_some(i + w),
            ]
            .into_iter()
            .flatten()
            .any(|j| (value[0] - analysis.colors.at(j)[0]).abs() >= 24)
        } else {
            false
        };
        if dark || aa {
            let raw = reference.pixels.as_raw();
            for (enabled, sum) in [(dark, &mut bin.dark), (aa, &mut bin.aa)] {
                if enabled {
                    sum[0] += 1;
                    for c in 0..3 {
                        sum[c + 1] += i64::from(raw[i * 3 + c]);
                    }
                }
            }
        }
    }
    fn fit(&self, colors: &[[u8; 3]]) -> Option<(Vec<[u8; 3]>, bool)> {
        let mut fitted = colors.to_vec();
        let mut changed = false;
        for (i, &original) in colors.iter().enumerate() {
            let bin = self.bins[i];
            if bin.weight == 0 {
                continue;
            }
            let y = color(original)[0];
            let objective = |rgb: [u8; 3]| {
                let v = color(rgb).map(i64::from);
                bin.weight * (v[1] * v[1] + v[2] * v[2]) - 2 * (v[1] * bin.co + v[2] * bin.cg)
            };
            let dark_limit = rgb_cost(original, bin.dark);
            let aa_limit = rgb_cost(original, bin.aa);
            let mut best = (objective(original), 0u32, original);
            for r in original[0].saturating_sub(3)..=original[0].saturating_add(3) {
                for g in original[1].saturating_sub(3)..=original[1].saturating_add(3) {
                    for b in original[2].saturating_sub(3)..=original[2].saturating_add(3) {
                        let rgb = [r, g, b];
                        if color(rgb)[0] != y
                            || rgb_cost(rgb, bin.dark) > dark_limit
                            || rgb_cost(rgb, bin.aa) > aa_limit
                        {
                            continue;
                        }
                        let change = (0..3)
                            .map(|c| u32::from(rgb[c].abs_diff(original[c])))
                            .sum();
                        best = best.min((objective(rgb), change, rgb));
                    }
                }
            }
            fitted[i] = best.2;
            changed |= best.2 != original;
        }
        let used = self.bins.iter().rposition(|bin| bin.weight > 0)? + 1;
        fitted.truncate(used);
        (changed || used < colors.len()).then_some((fitted, changed))
    }
}
fn chroma_delta(old: [i32; 3], new: [i32; 3]) -> [i64; 3] {
    debug_assert_eq!(old[0], new[0]);
    let old = old.map(i64::from);
    let new = new.map(i64::from);
    [
        new[1] * new[1] + new[2] * new[2] - old[1] * old[1] - old[2] * old[2],
        2 * (new[1] - old[1]),
        2 * (new[2] - old[2]),
    ]
}

fn rgb_cost(rgb: [u8; 3], s: [i64; 4]) -> i64 {
    let v = rgb.map(i64::from);
    s[0] * v.iter().map(|&x| x * x).sum::<i64>() - 2 * (0..3).map(|c| v[c] * s[c + 1]).sum::<i64>()
}

pub(crate) struct Prepared {
    pub baseline_id: String,
    colors: Vec<[u8; 3]>,
    score: Score,
}
pub(crate) fn prepare(
    stats: Statistics,
    indices: &[u8],
    colors: &[[u8; 3]],
    analysis: &Analysis,
    limits: Limits,
    before: &Score,
) -> Option<Prepared> {
    let (fitted, changed) = stats.fit(colors)?;
    let score = if changed && !stats.tiles.is_empty() {
        let score = stats.changed_tile_score(indices, colors, &fitted, analysis, limits, before)?;
        if score.weighted_pixel_error > before.weighted_pixel_error + 1e-9
            || score.weighted_edge_error > before.weighted_edge_error + 1e-9
        {
            return None;
        }
        score
    } else if changed {
        let context = crate::analysis::opaque::OpaqueContext::new(analysis, limits)?;
        let values: Vec<_> = fitted.iter().copied().map(color).collect();
        let mut scorer = context.start();
        for (i, &label) in indices.iter().enumerate() {
            if !scorer.push(i, values[usize::from(label)]) {
                return None;
            }
        }
        let score = scorer.finish();
        if score.weighted_pixel_error > before.weighted_pixel_error + 1e-9
            || score.weighted_edge_error > before.weighted_edge_error + 1e-9
        {
            return None;
        }
        score
    } else {
        before.clone()
    };
    Some(Prepared {
        baseline_id: String::new(),
        colors: fitted,
        score,
    })
}
impl Prepared {
    pub(crate) fn apply(self, candidate: &mut Candidate) -> Result<bool, Error> {
        if candidate.id != self.baseline_id
            || candidate.data.len() < 33
            || candidate.data[24] != 8
            || candidate.data[25] != 3
        {
            return Ok(false);
        }
        let input = &candidate.data;
        let mut p = 8;
        while p + 12 <= input.len() {
            let n = u32::from_be_bytes(input[p..p + 4].try_into().unwrap()) as usize;
            let Some(end) = p.checked_add(n).and_then(|p| p.checked_add(12)) else {
                return Ok(false);
            };
            if end > input.len() {
                return Ok(false);
            }
            if &input[p + 4..p + 8] == b"PLTE" {
                let bytes: Vec<_> = self.colors.iter().flatten().copied().collect();
                if bytes.len() > n {
                    return Ok(false);
                }
                let mut data = Vec::with_capacity(input.len() - (n - bytes.len()));
                data.extend_from_slice(&input[..p]);
                data.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                data.extend_from_slice(b"PLTE");
                data.extend_from_slice(&bytes);
                let mut crc = crc32fast::Hasher::new();
                crc.update(b"PLTE");
                crc.update(&bytes);
                data.extend_from_slice(&crc.finalize().to_be_bytes());
                data.extend_from_slice(&input[end..]);
                debug_assert!(data.len() <= input.len());
                candidate.data = data;
                candidate.bytes = candidate.data.len();
                candidate.score = self.score;
                candidate.id.push_str("-palette-refit");
                return Ok(true);
            }
            p = end;
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{optimize::Parameters, quality::Strength};
    #[test]
    fn affine_chroma_delta_matches_full_distance_at_extreme_colors() {
        let mut state = 0x5049434fu32;
        for _ in 0..10000 {
            let mut random = || {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            };
            let old = color([random(), random(), random()]);
            let mut new = color([random(), random(), random()]);
            new[0] = old[0];
            let source = color([random(), random(), random()]);
            let [base, co, cg] = chroma_delta(old, new);
            let expected = crate::analysis::distance(source, new) as i64
                - crate::analysis::distance(source, old) as i64;
            assert_eq!(
                base - co * i64::from(source[1]) - cg * i64::from(source[2]),
                expected
            );
        }
    }

    #[test]
    fn correction_preserves_indices_luma_and_text_while_trimming_only_unused_tail() {
        let width = 37;
        let height = 19;
        let colors = [[255; 3], [244, 250, 244], [0; 3], [120, 40, 60]];
        let indices: Vec<u8> = (0..width * height)
            .map(|i| {
                if i % 11 == 0 {
                    2
                } else if i % 3 == 0 && i % width < 32 {
                    1
                } else {
                    0
                }
            })
            .collect();
        let reference = Reference {
            pixels: image::RgbImage::from_fn(width, height, |x, y| {
                image::Rgb(match indices[(y * width + x) as usize] {
                    1 => [242, 250, 242],
                    2 => [0; 3],
                    _ => [255; 3],
                })
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let (data, _) =
            crate::palette::encode_fixed_indexed(&indices, &colors, width, height, "none").unwrap();
        let decoded = crate::decode_baseline(&data).unwrap();
        let before = analysis.score(&decoded.pixels).unwrap();
        let mut stats = Statistics::new(colors.len());
        for (i, &label) in indices.iter().enumerate() {
            stats.record(label, i, &reference, &analysis);
        }
        let context =
            crate::analysis::opaque::OpaqueContext::new(&analysis, Strength::default().limits())
                .unwrap()
                .with_tiles(true);
        let mut scorer = context.start();
        for (i, &label) in indices.iter().enumerate() {
            assert!(scorer.push(i, color(colors[usize::from(label)])));
        }
        let (captured_score, tiles) = scorer.finish_with_tiles();
        assert!((captured_score.loss - before.loss).abs() < 1e-9);
        stats.set_tiles(tiles);
        let mut fit = prepare(
            stats,
            &indices,
            &colors,
            &analysis,
            Strength::default().limits(),
            &before,
        )
        .unwrap();
        fit.baseline_id = "test".into();
        let old_len = data.len();
        let old_idat = chunk_data(&data, b"IDAT");
        let mut candidate = Candidate {
            id: "test".into(),
            parameters: Parameters::PngDeflatePacked {
                policy: "libdeflate10_v1",
                zlib_bytes: old_idat.len(),
            },
            bytes: data.len(),
            data,
            score: before.clone(),
        };
        assert!(fit.apply(&mut candidate).unwrap());
        assert_eq!(candidate.bytes, old_len - 3);
        assert_eq!(chunk_data(&candidate.data, b"IDAT"), old_idat);
        let after = crate::decode_baseline(&candidate.data).unwrap();
        assert_eq!(after.alpha, decoded.alpha);
        assert_eq!(after.pixels.dimensions(), decoded.pixels.dimensions());
        for (a, b) in after.pixels.pixels().zip(decoded.pixels.pixels()) {
            assert_eq!(color(a.0)[0], color(b.0)[0]);
        }
        let actual = analysis.score(&after.pixels).unwrap();
        assert!((actual.loss - candidate.score.loss).abs() < 1e-9);
        assert!(actual.weighted_pixel_error < before.weighted_pixel_error);
        assert_eq!(actual.weighted_edge_error, before.weighted_edge_error);
    }
    fn chunk_data(data: &[u8], kind: &[u8; 4]) -> Vec<u8> {
        let mut p = 8;
        let mut result = Vec::new();
        while p + 12 <= data.len() {
            let n = u32::from_be_bytes(data[p..p + 4].try_into().unwrap()) as usize;
            if &data[p + 4..p + 8] == kind {
                result.extend_from_slice(&data[p + 8..p + 8 + n]);
            }
            p += n + 12;
        }
        result
    }
}
