//! Experimental quality-constrained compression. No target file size is used.

mod jpeg_candidates;
mod jpeg_finish;
mod pipeline;
mod png_candidates;
mod png_finish;
mod png_search;
mod validation;

use crate::{
    Error, Reference,
    analysis::{Analysis, Score},
    jpeg,
    optimize::{Candidate, Job, Parameters},
    palette, predictive,
};
use serde::Serialize;

pub use jpeg_finish::*;
pub use pipeline::{
    Compression, SearchExecutor, SearchResult, compress, compress_with_budget, compress_with_policy,
};
pub use png_finish::*;
pub use validation::{preserve_png_density, verify_transparency};

pub const DEFAULT_STRENGTH: u8 = 50;

/// Explicit format permission. Ordinary compression never changes format.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputPolicy {
    #[default]
    Preserve,
    /// Also evaluate JPEG for opaque PNGs, retaining the smaller admitted result.
    AllowJpeg,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Strength(u8);

impl Default for Strength {
    fn default() -> Self {
        Self(DEFAULT_STRENGTH)
    }
}

impl Strength {
    pub fn new(percent: u8) -> Result<Self, Error> {
        if percent > 100 {
            return Err(Error::Argument("strength must be 0..=100 percent"));
        }
        Ok(Self(percent))
    }

    pub fn percent(self) -> u8 {
        self.0
    }

    pub fn limits(self) -> Limits {
        // Frozen experimental mapping, independent of competitor files. These
        // are proxy-error bounds, not calibrated claims about perceived quality.
        let factor = (f64::from(self.0) / 50.0).powi(4);
        Limits {
            pixel: 64.0 * factor,
            edge: 16.0 * factor,
            tile: 512.0 * factor,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Limits {
    pub pixel: f64,
    pub edge: f64,
    pub tile: f64,
}

impl Limits {
    pub fn accepts(self, score: &Score) -> bool {
        score.weighted_pixel_error <= self.pixel
            && score.weighted_edge_error <= self.edge
            && score.worst_tile_error <= self.tile
    }
}

pub fn best<'a>(
    candidates: impl Iterator<Item = &'a Candidate>,
    strength: Strength,
) -> Option<&'a Candidate> {
    best_entry(candidates, strength).map(|(_, candidate)| candidate)
}

fn best_entry<'a>(
    candidates: impl Iterator<Item = &'a Candidate>,
    strength: Strength,
) -> Option<(usize, &'a Candidate)> {
    let limits = strength.limits();
    candidates
        .enumerate()
        .filter(|(_, c)| limits.accepts(&c.score))
        .min_by(|(_, a), (_, b)| {
            a.bytes
                .cmp(&b.bytes)
                .then(a.score.loss.total_cmp(&b.score.loss))
                .then(a.id.cmp(&b.id))
        })
}

pub fn original(
    reference: &Reference,
    analysis: &Analysis,
    source: &[u8],
) -> Result<Candidate, Error> {
    Ok(original_with_score(
        source,
        reference,
        analysis.score(&reference.pixels)?,
    ))
}

fn original_with_score(source: &[u8], reference: &Reference, score: Score) -> Candidate {
    Candidate {
        id: "original-preserved".into(),
        parameters: Parameters::Original {
            source_format: reference.source_format,
        },
        bytes: source.len(),
        data: source.to_vec(),
        score,
    }
}

/// Evaluate a standalone diagnostic profile, without production pruning or finishing.
pub fn run_job(
    reference: &Reference,
    analysis: &Analysis,
    job: Job,
    strength: Strength,
) -> Result<Option<Candidate>, Error> {
    if !reference.jpeg_metadata.is_empty() && !matches!(job, Job::Jpeg { .. }) {
        return Err(Error::Unsupported(
            "JPEG display metadata cannot be discarded by PNG candidates",
        ));
    }
    if analysis.dimensions != reference.pixels.dimensions() {
        return Err(Error::Argument("analysis and reference dimensions differ"));
    }
    let limits = strength.limits();
    match job {
        Job::Jpeg { shape, sampling } => {
            let mut prepared = jpeg::PreparedSampling::new(reference, sampling)?;
            crate::jpeg_search::run_prepared(
                &mut prepared,
                strength,
                |p, scale| jpeg::score_prepared(p, reference, analysis, shape, scale, limits),
                |p, scale, score| {
                    jpeg::encode_prepared(p, reference, analysis, shape, scale, score)
                },
            )
        }
        Job::PngPredictive => predictive::search_bounded(reference, analysis, limits),
        Job::PngLossless => {
            let data = crate::encode_png_lossless(reference)?;
            Ok(Some(Candidate {
                id: "png-lossless".into(),
                parameters: Parameters::PngLossless,
                bytes: data.len(),
                data,
                score: analysis.score(&reference.pixels)?,
            }))
        }
        Job::Png { colors } => {
            let hist = palette::Histogram::new(reference, analysis);
            png_search::probe(reference, analysis, &hist, colors, limits, false)?
                .map(|plan| plan.encode(reference, analysis))
                .transpose()
        }
    }
}

#[cfg(test)]
mod metadata_tests;

#[cfg(test)]
mod ratio_tests;

#[cfg(test)]
mod tests;
