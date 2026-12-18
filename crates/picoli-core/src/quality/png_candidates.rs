//! Collect palette probes in descending color count, then try predictive and lossless PNG.
use super::{
    Analysis, Candidate, Compression, Error, Job, Limits, Parameters, Reference, SearchExecutor,
    palette,
    png_search::{self, PreparedPalette},
    predictive, preserve_png_density,
};
use crate::palette_refit;

pub(super) const PALETTE_SIZES: &[usize] = &[256, 128, 64, 32, 16, 12, 8, 6, 5, 4];

pub(super) fn generate(
    input: &Compression<'_>,
    candidates: &mut Vec<Candidate>,
    rejected: &mut Vec<Job>,
    executor: &impl SearchExecutor,
) -> Result<Option<palette_refit::Prepared>, Error> {
    if let Some(palette::Mask {
        data,
        filter,
        order,
    }) = palette::encode_mask(&input.reference)?
    {
        let mut candidate = Candidate {
            id: "png-lossless-mask".into(),
            parameters: Parameters::Png {
                colors: 1,
                coherence: 0,
                filter,
                mapping: crate::palette::MASK_MAPPING,
                palette_order: order,
            },
            bytes: data.len(),
            data,
            score: input.analysis.self_score(),
        };
        preserve_png_density(input.source, &mut candidate)?;
        candidates.push(candidate);
        return Ok(None);
    }
    let hist = palette::Histogram::new(&input.reference, &input.analysis);
    let mut search = PngSearch {
        source: input.source,
        reference: &input.reference,
        analysis: &input.analysis,
        candidates,
        rejected,
        limits: input.strength.limits(),
        hist,
        best_png_bytes: None,
    };
    let refit = search.palettes(executor)?;
    search.predictive_and_lossless()?;
    Ok(refit)
}

struct PngSearch<'a> {
    source: &'a [u8],
    reference: &'a Reference,
    analysis: &'a Analysis,
    candidates: &'a mut Vec<Candidate>,
    rejected: &'a mut Vec<Job>,
    limits: Limits,
    hist: palette::Histogram,
    // Do not let an already tightly compressed original prune predictive probes.
    best_png_bytes: Option<usize>,
}

impl PngSearch<'_> {
    fn pixels(&self) -> u64 {
        u64::from(self.reference.pixels.width()) * u64::from(self.reference.pixels.height())
    }

    fn add(&mut self, mut candidate: Candidate) -> Result<(), Error> {
        preserve_png_density(self.source, &mut candidate)?;
        self.best_png_bytes = Some(
            self.best_png_bytes
                .map_or(candidate.bytes, |b| b.min(candidate.bytes)),
        );
        self.candidates.push(candidate);
        Ok(())
    }

    fn palettes(
        &mut self,
        executor: &impl SearchExecutor,
    ) -> Result<Option<palette_refit::Prepared>, Error> {
        let pixels = self.pixels();
        let defer = self.hist.protects_light_detail()
            && pixels >= 131_072
            && self.reference.pixels.height() >= 192;

        let sizes: Vec<_> = PALETTE_SIZES
            .iter()
            .copied()
            .filter(|&n| pixels < 2_000_000 || !matches!(n, 5 | 6))
            .filter(|&n| n == 256 || n <= self.hist.bin_count())
            .collect();
        let Some(mut plan) = self.collect_palettes(executor, &sizes, defer)? else {
            return Ok(None);
        };
        let mut refit = plan.refit(self.reference, self.analysis, self.limits);
        let candidate = plan.encode(self.reference, self.analysis)?;
        if let Some(prepared) = &mut refit {
            prepared.baseline_id = candidate.id.clone();
        }
        self.add(candidate)?;
        Ok(refit)
    }

    fn collect_palettes(
        &mut self,
        executor: &impl SearchExecutor,
        sizes: &[usize],
        defer: bool,
    ) -> Result<Option<PreparedPalette>, Error> {
        let mut prepared: Option<PreparedPalette> = None;
        'search: for batch in sizes.chunks(executor.workers().max(1)) {
            let trials = executor.map(batch, |&colors| {
                png_search::probe(
                    self.reference,
                    self.analysis,
                    &self.hist,
                    colors,
                    self.limits,
                    defer,
                )
            });
            if trials.len() != batch.len() {
                return Err(Error::Argument(
                    "executor returned an incomplete palette batch",
                ));
            }
            // Consume only the prefix the serial search would have visited.
            for (&colors, trial) in batch.iter().zip(trials) {
                let Some(plan) = trial? else {
                    self.rejected.push(Job::Png { colors });
                    break 'search;
                };
                if plan.deferred {
                    if prepared
                        .as_ref()
                        .is_none_or(|best| plan.estimated_bytes < best.estimated_bytes)
                    {
                        prepared = Some(plan);
                    }
                } else if self
                    .best_png_bytes
                    .is_none_or(|best| plan.estimated_bytes <= best.saturating_mul(2))
                {
                    self.add(plan.encode(self.reference, self.analysis)?)?;
                }
            }
        }
        Ok(prepared)
    }

    fn predictive_and_lossless(&mut self) -> Result<(), Error> {
        let reference = self.reference;
        let analysis = self.analysis;
        let limits = self.limits;
        let pixels = self.pixels();
        if self.best_png_bytes.is_none()
            && (65_536..=1_048_576).contains(&pixels)
            && self.hist.bin_count() <= 256
            && let Some(c) = predictive::mono(reference, analysis, limits)?
            && c.bytes < self.source.len()
        {
            return self.add(c);
        }
        if let Some(c) = predictive::search_bounded_with_target(
            reference,
            analysis,
            limits,
            self.best_png_bytes,
        )? {
            self.add(c)?;
        } else {
            self.rejected.push(Job::PngPredictive);
        }
        if self.should_try_lossless() {
            let data = crate::encode_png_lossless(reference)?;
            self.add(Candidate {
                id: "png-lossless".into(),
                parameters: Parameters::PngLossless,
                bytes: data.len(),
                data,
                score: analysis.self_score(),
            })?;
        }
        Ok(())
    }

    fn should_try_lossless(&self) -> bool {
        let pixels = self.pixels();
        let reference = self.reference;
        let limits = self.limits;
        let hist = &self.hist;
        let best_png_bytes = self.best_png_bytes;
        let source = self.source;

        // Defer full lossless re-encode unless the image is small, low-color,
        // or lossy candidates did not beat the input file.
        (pixels <= 262_144
            && !(pixels >= 131072
                && hist.bin_count() > 512
                && reference.alpha.is_none()
                && reference.pixels.width() >= 128
                && reference.pixels.height() >= 128
                && best_png_bytes.is_some_and(|b| {
                    b as u64 * 5 > pixels
                        && (b as u64) < pixels
                        && b as u64 * 4 < 3 * source.len() as u64
                })
                && (36.0..=96.0).contains(&limits.pixel)
                && !predictive::has_flat_runs(
                    reference.pixels.as_raw(),
                    reference.pixels.width() as usize,
                )
                && !predictive::grid::has_ramp(&reference.pixels)))
            || hist.bin_count() <= 256
            || best_png_bytes.is_none_or(|b| b >= source.len())
    }
}
