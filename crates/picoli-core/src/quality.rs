//! Experimental quality-constrained compression. No target file size is used.
mod arc;
use crate::{
    Error, Reference,
    analysis::{Analysis, Score},
    jpeg,
    optimize::{Candidate, Job, Parameters},
    palette, predictive,
};
use serde::Serialize;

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
    candidates
        .filter(|c| strength.limits().accepts(&c.score))
        .min_by(|a, b| {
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
    Ok(Candidate {
        id: "original-preserved".into(),
        parameters: Parameters::Original {
            source_format: reference.source_format,
        },
        bytes: source.len(),
        data: source.to_vec(),
        score: analysis.score(&reference.pixels)?,
    })
}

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
            Ok(
                match run_png_palette_job(reference, analysis, &hist, colors, limits, None, false)?
                {
                    PaletteOutcome::Candidate(c) => Some(c),
                    PaletteOutcome::Prepared(plan) => {
                        let PreparedPalette { trial, palette, .. } = *plan;
                        Some(encode_png_palette_trial(
                            reference, analysis, trial, &palette,
                        )?)
                    }
                    PaletteOutcome::RejectedQuality | PaletteOutcome::PrunedSize => None,
                },
            )
        }
    }
}

struct FastTrial {
    fast_bytes: usize,
    id: String,
    coherence: u32,
    exact: bool,
    indices: Vec<u8>,
    ordered_palette: Option<Vec<[u8; 3]>>,
    refit_tiles: Vec<(u64, u64)>,
    order: &'static str,
    sample_filter: &'static str,
    reconstructed: Option<image::RgbImage>,
    score: Score,
}

struct PreparedPalette {
    trial: FastTrial,
    palette: Vec<[u8; 3]>,
    estimated_bytes: usize,
}

enum PaletteOutcome {
    Prepared(Box<PreparedPalette>),
    Candidate(Candidate),
    RejectedQuality,
    PrunedSize,
}

fn run_png_palette_job(
    reference: &Reference,
    analysis: &Analysis,
    hist: &palette::Histogram,
    colors: usize,
    limits: Limits,
    best_png_bytes: Option<usize>,
    defer_encoding: bool,
) -> Result<PaletteOutcome, Error> {
    if !(2..=256).contains(&colors) {
        return Err(Error::Argument("palette size must be 2..=256"));
    }
    let palette = palette::train_from_histogram(hist, colors);
    let opaque = if reference.alpha.is_none() {
        crate::analysis::opaque::OpaqueContext::new(analysis, limits)
            .map(|context| context.with_tiles(defer_encoding && palette.len() >= 17))
    } else {
        None
    };
    let pixels = reference.pixels.width() as usize * reference.pixels.height() as usize;
    let use_strip =
        reference.alpha.is_none() && pixels >= 1_048_576 && reference.pixels.height() >= 192;
    let exact = palette.len() >= 64 || hist.protects_light_detail();
    let mut mapper = palette::Mapper::with_histogram(reference, hist, &palette, exact);
    mapper.set_neighbor_ceiling(limits.pixel * 7.0);
    let mut zero_nearest: Option<(Vec<u8>, Vec<u32>)> = None;
    let mut eval_coherence =
        |coherence: u32, previous: Option<&FastTrial>| -> Result<Option<FastTrial>, Error> {
            let (mut indices, reconstructed, score) = if let Some(context) = &opaque {
                let nearest_ref = if exact && coherence > 0 {
                    zero_nearest
                        .as_ref()
                        .map(|(indices, dists)| (indices.as_slice(), dists.as_slice()))
                } else {
                    None
                };
                let save_zero = exact && coherence == 0 && !hist.protects_light_detail();
                let Some((indices, zero_dists, score)) = mapper.map_scored_indices_cached(
                    reference,
                    analysis,
                    coherence,
                    nearest_ref,
                    save_zero,
                    context,
                ) else {
                    return Ok(None);
                };
                if save_zero && let Some(dists) = zero_dists {
                    zero_nearest = Some((indices.clone(), dists));
                }
                (indices, None, score)
            } else {
                let Some((indices, reconstructed, score)) =
                    mapper.map_transparent_scored(reference, analysis, coherence, limits)
                else {
                    return Ok(None);
                };
                (indices, Some(reconstructed), score)
            };
            let (ordered_palette, order, sample_filter) = if hist.protects_light_detail() {
                let (arranged, order, filter) = crate::reorder::prepare_opaque_order(
                    &mut indices,
                    &palette,
                    reference.pixels.width(),
                    reference.pixels.height(),
                )?;
                (Some(arranged), order, filter)
            } else {
                (None, "as_generated", "auto")
            };
            let refit_tiles = mapper.take_refit_tiles();
            let encoding_palette = ordered_palette.as_deref().unwrap_or(&palette);
            let fast_bytes = if hist.protects_light_detail() {
                0
            } else if let Some(old) = previous.filter(|old| {
                // The palette and source alpha are fixed across coherence probes.
                // For transparent input, hidden RGB is preserved independently of
                // the index, so compare the actual mapped RGB used by both encoders.
                match (&reconstructed, &old.reconstructed) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) => indices == old.indices,
                    _ => false,
                }
            }) {
                old.fast_bytes
            } else if use_strip {
                palette::strip_price_indexed(
                    &indices,
                    encoding_palette,
                    reference.pixels.width(),
                    reference.pixels.height(),
                )?
            } else {
                let (fast_data, _) = palette::encode_for_reference_with(
                    reference,
                    &indices,
                    encoding_palette,
                    reconstructed.as_ref(),
                    true,
                )?;
                fast_data.len()
            };
            let id = if exact {
                format!("png-exact-{colors}-coherence-{coherence}")
            } else {
                format!("png-{colors}-coherence-{coherence}")
            };
            Ok(Some(FastTrial {
                fast_bytes,
                id,
                coherence,
                exact,
                indices,
                ordered_palette,
                refit_tiles,
                order,
                sample_filter,
                reconstructed,
                score,
            }))
        };

    let trial = if hist.protects_light_detail() {
        // A local error ceiling and content-specific index layout share one spatial
        // trial; keep existing global/tile scoring and nearest-only fallback.
        // avoid a separate complete nearest-color mapping/scoring/encoding pass.
        // Retain the nearest-only fallback if a local/global score rejects it.
        let coherence = (limits.pixel * 16.0).min(8192.0) as u32;
        if let Some(trial) = eval_coherence(coherence, None)? {
            trial
        } else if coherence > 0 {
            let Some(trial) = eval_coherence(0, None)? else {
                return Ok(PaletteOutcome::RejectedQuality);
            };
            trial
        } else {
            return Ok(PaletteOutcome::RejectedQuality);
        }
    } else {
        let Some(base_trial) = eval_coherence(0, None)? else {
            return Ok(PaletteOutcome::RejectedQuality);
        };
        let mut best_trial = base_trial;
        if palette.len() > 1 {
            // Existing bounded coarse search is unchanged for other images.
            const GRID: [u32; 6] = [64, 256, 1024, 2048, 4096, 8192];
            let mut low = 0usize;
            let mut high = GRID.len();
            while low < high {
                let mid = (low + high) / 2;
                if let Some(trial) = eval_coherence(GRID[mid], Some(&best_trial))? {
                    if (trial.fast_bytes, &trial.id) < (best_trial.fast_bytes, &best_trial.id) {
                        best_trial = trial;
                    }
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
        }
        if best_trial.fast_bytes > pixels / 5
            && best_png_bytes.is_none()
            && best_trial.coherence <= 64
            && exact
            && colors == 256
            && (131072..=1048576).contains(&pixels)
            && (36.0..=96.0).contains(&limits.pixel)
            && best_trial.score.weighted_edge_error >= 8.0
            && hist.bin_count() > 256
            && reference.alpha.is_none()
            && reference.pixels.width() >= 128
            && reference.pixels.height() >= 128
            && !predictive::has_flat_runs(
                reference.pixels.as_raw(),
                reference.pixels.width() as usize,
            )
            && !predictive::grid::has_ramp(&reference.pixels)
            && let Some((nearest, _)) = zero_nearest.as_ref()
        {
            arc::polish(
                &mut best_trial,
                nearest,
                reference,
                analysis,
                &palette,
                limits,
            );
        }
        best_trial
    };
    if let Some(best_known) = best_png_bytes.filter(|_| !hist.protects_light_detail()) {
        let estimated_fast = if use_strip {
            trial
                .fast_bytes
                .saturating_mul(reference.pixels.height() as usize)
                .div_ceil(128)
        } else {
            trial.fast_bytes
        };
        if estimated_fast > best_known.saturating_mul(2) {
            return Ok(PaletteOutcome::PrunedSize);
        }
    }
    if defer_encoding && trial.sample_filter != "auto" {
        let arranged = trial.ordered_palette.as_deref().unwrap_or(&palette);
        let estimated_bytes = palette::final_indexed_preview_price(
            &trial.indices,
            arranged,
            reference.pixels.width(),
            reference.pixels.height(),
            analysis.memory_budget_bytes,
        )?;
        return Ok(PaletteOutcome::Prepared(Box::new(PreparedPalette {
            trial,
            palette: palette.clone(),
            estimated_bytes,
        })));
    }
    Ok(PaletteOutcome::Candidate(encode_png_palette_trial(
        reference, analysis, trial, &palette,
    )?))
}

fn encode_png_palette_trial(
    reference: &Reference,
    analysis: &Analysis,
    trial: FastTrial,
    palette: &[[u8; 3]],
) -> Result<Candidate, Error> {
    let arc = trial.ordered_palette.is_some() && trial.order == "as_generated";
    let arranged = trial.ordered_palette.as_deref().unwrap_or(palette);
    let mut packed_info = None;
    let (data, filter) = if trial.sample_filter != "auto" {
        let filtered_size = trial
            .indices
            .len()
            .saturating_add(reference.pixels.height() as usize);
        if (filtered_size as u64) <= analysis.memory_budget_bytes / 4 {
            let level = if filtered_size <= 512 * 1024 { 12 } else { 10 };
            let (data, zlib_bytes) = palette::encode_fixed_indexed_libdeflate(
                &trial.indices,
                arranged,
                reference.pixels.width(),
                reference.pixels.height(),
                trial.sample_filter,
                level,
            )?;
            let policy = if level == 10 {
                "libdeflate10_v1"
            } else {
                "libdeflate12_v1"
            };
            packed_info = Some((policy, zlib_bytes));
            (data, trial.sample_filter)
        } else {
            palette::encode_fixed_indexed(
                &trial.indices,
                arranged,
                reference.pixels.width(),
                reference.pixels.height(),
                trial.sample_filter,
            )?
        }
    } else {
        palette::encode_for_reference_with(
            reference,
            &trial.indices,
            arranged,
            trial.reconstructed.as_ref(),
            false,
        )?
    };
    Ok(Candidate {
        id: if packed_info.is_some() {
            format!("{}-direct-packed", trial.id)
        } else {
            trial.id
        },
        parameters: if let Some((policy, zlib_bytes)) = packed_info {
            Parameters::PngDeflatePacked { policy, zlib_bytes }
        } else {
            Parameters::Png {
                colors: palette.len(),
                coherence: trial.coherence,
                filter,
                mapping: if arc {
                    "spatial_refit"
                } else if trial.exact {
                    "exact_cell_bounds"
                } else {
                    "cell_two_nearest"
                },
                palette_order: trial.order,
            }
        },
        bytes: data.len(),
        data,
        score: trial.score,
    })
}

/// Reorder only the winning filtered indexed PNG, retaining its exact pixels.
/// No extra quantization or strength adjustment occurs in this finishing pass.
pub fn refine_png_candidates(
    source: &[u8],
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    let Some(winner) = best(candidates.iter(), strength) else {
        return Ok(());
    };
    let Parameters::Png {
        colors,
        coherence,
        filter,
        mapping,
        palette_order,
    } = winner.parameters
    else {
        return Ok(());
    };
    if filter == "none" || palette_order != "as_generated" {
        return Ok(());
    }
    let Some(crate::reorder::Reordered {
        data,
        filter: new_filter,
        order,
    }) = crate::reorder::candidate(&winner.data)?
    else {
        return Ok(());
    };
    let mut refined = Candidate {
        id: format!("{}-order-{order}", winner.id),
        parameters: Parameters::Png {
            colors,
            coherence,
            filter: new_filter,
            mapping,
            palette_order: order,
        },
        bytes: data.len(),
        data,
        score: winner.score.clone(),
    };
    preserve_png_density(source, &mut refined)?;
    if refined.bytes < winner.bytes {
        candidates.push(refined);
    }
    Ok(())
}

/// Reuse encoder scan layouts without changing quantization, sampling or pixels.
/// This is lossless relative to the selected JPEG, not to the original image.
pub fn refine_jpeg_candidates(
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    let Some(winner) = best(candidates.iter(), strength) else {
        return Ok(());
    };
    let Parameters::Jpeg {
        shape,
        sampling,
        quantization_scale,
        scans_per_component: 4,
        eob_runs: false,
        scan_huffman: false,
        coefficient_rdo_lambda: 0,
        quantization_margin_percent: 100,
        coefficient_rdo_sampling_weights: false,
    } = winner.parameters
    else {
        return Ok(());
    };
    let data =
        crate::jpeg::encode_scans(reference, analysis, shape, sampling, quantization_scale, 2)?;
    if data.len() >= winner.bytes {
        return Ok(());
    }
    let before = crate::decode_with_budget(&winner.data, analysis.memory_budget_bytes)?;
    let decoded = crate::decode_with_budget(&data, analysis.memory_budget_bytes)?;
    if decoded.pixels != before.pixels || decoded.alpha != before.alpha {
        return Err(Error::Encoding(
            "JPEG scan finishing changed decoded pixels".into(),
        ));
    }
    let refined = Candidate {
        id: format!("{}-scans2", winner.id),
        parameters: Parameters::Jpeg {
            shape,
            sampling,
            quantization_scale,
            scans_per_component: 2,
            eob_runs: false,
            scan_huffman: false,
            coefficient_rdo_lambda: 0,
            quantization_margin_percent: 100,
            coefficient_rdo_sampling_weights: false,
        },
        bytes: data.len(),
        data,
        score: winner.score.clone(),
    };
    candidates.push(refined);
    Ok(())
}

/// Compare standard progressive EOB-run coding for the selected JPEG only.
/// Coefficients, scan bands, RGB pixels and metadata must remain unchanged.
pub fn refine_jpeg_eob_candidates(
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    let Some(winner) = best(candidates.iter(), strength) else {
        return Ok(());
    };
    let Parameters::Jpeg {
        shape,
        sampling,
        quantization_scale,
        scans_per_component,
        eob_runs: false,
        scan_huffman: false,
        coefficient_rdo_lambda: 0,
        quantization_margin_percent: 100,
        coefficient_rdo_sampling_weights: false,
    } = winner.parameters
    else {
        return Ok(());
    };
    let data = crate::jpeg::encode_options(
        reference,
        analysis,
        shape,
        sampling,
        quantization_scale,
        scans_per_component,
        true,
    )?;
    if data.len() >= winner.bytes {
        return Ok(());
    }
    let before = crate::decode_with_budget(&winner.data, analysis.memory_budget_bytes)?;
    let after = crate::decode_with_budget(&data, analysis.memory_budget_bytes)?;
    if before.pixels != after.pixels || before.alpha != after.alpha {
        return Err(Error::Encoding(
            "JPEG EOB-run coding changed decoded pixels".into(),
        ));
    }
    let refined = Candidate {
        id: format!("{}-eob-runs", winner.id),
        parameters: Parameters::Jpeg {
            shape,
            sampling,
            quantization_scale,
            scans_per_component,
            eob_runs: true,
            scan_huffman: false,
            coefficient_rdo_lambda: 0,
            quantization_margin_percent: 100,
            coefficient_rdo_sampling_weights: false,
        },
        bytes: data.len(),
        data,
        score: winner.score.clone(),
    };
    candidates.push(refined);
    Ok(())
}

/// Compare per-scan entropy tables jointly with the supported spectral layouts.
/// Quantized coefficients, display metadata and decoded pixels remain unchanged.
pub fn refine_jpeg_scan_huffman_candidates(
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    refine_jpeg_scans(reference, analysis, candidates, strength, None)
}

fn refine_jpeg_scans(
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
    prepared: Option<jpeg::PreparedSampling>,
) -> Result<(), Error> {
    let Some(winner) = best(candidates.iter(), strength) else {
        return Ok(());
    };
    let Parameters::Jpeg {
        shape,
        sampling,
        quantization_scale,
        scan_huffman: false,
        coefficient_rdo_lambda: 0,
        quantization_margin_percent: 100,
        coefficient_rdo_sampling_weights: false,
        ..
    } = winner.parameters
    else {
        return Ok(());
    };
    let mut smallest = winner.bytes;
    let mut refined = None;
    #[cfg(debug_assertions)]
    let mut before = None;
    let mut prepared = match prepared.filter(|p| p.sampling == sampling) {
        Some(p) => p,
        None => jpeg::PreparedSampling::new(reference, sampling)?,
    };
    for scans in [2, 4] {
        let data = crate::jpeg::encode_entropy_prepared(
            &mut prepared,
            reference,
            analysis,
            shape,
            quantization_scale,
            scans,
            crate::jpeg::Entropy::ScanHuffman,
        )?;
        if data.len() >= smallest {
            continue;
        }
        #[cfg(debug_assertions)]
        {
            if before.is_none() {
                before = Some(crate::decode_with_budget(
                    &winner.data,
                    analysis.memory_budget_bytes,
                )?);
            }
            let old = before
                .as_ref()
                .ok_or(Error::Encoding("missing JPEG entropy control".into()))?;
            let decoded = crate::decode_with_budget(&data, analysis.memory_budget_bytes)?;
            if old.pixels != decoded.pixels || old.alpha != decoded.alpha {
                return Err(Error::Encoding(
                    "JPEG per-scan Huffman coding changed decoded pixels".into(),
                ));
            }
        }
        smallest = data.len();
        refined = Some(Candidate {
            id: format!(
                "jpeg-{shape:?}-{sampling}-scale{quantization_scale}-scans{scans}-eob-runs-scan-huffman"
            ),
            parameters: Parameters::Jpeg {
                shape,
                sampling,
                quantization_scale,
                scans_per_component: scans,
                eob_runs: true,
                scan_huffman: true,
                coefficient_rdo_lambda: 0,
                quantization_margin_percent: 100,
                coefficient_rdo_sampling_weights: false,
            },
            bytes: data.len(),
            data,
            score: winner.score.clone(),
        });
    }
    if let Some(candidate) = refined {
        candidates.push(candidate);
    }
    Ok(())
}

/// Preserve the two existing coefficient refinements and, only if neither
/// improves the control, try one complementary sampling-weighted model.
/// Accept only smaller complete JPEGs with no component regression.
pub fn refine_jpeg_coefficient_candidates(
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::jpeg_rdo::refine(reference, analysis, candidates, strength)
}

/// Preserve the frozen v81 global-table pass, then conditionally try one coupled
/// repair only for an actual quality rejection smaller than the post-v81 winner.
/// Each pass is independently budget-admitted and appends at most one candidate;
/// the complete existing/v81 prefix remains byte-for-byte unchanged.
pub fn refine_jpeg_table_candidates(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::jpeg_table::refine(source, reference, analysis, candidates, strength)
}

/// Fast table allocation pass for production compression.
pub fn refine_jpeg_table_fast(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::jpeg_table::refine_fast(source, reference, analysis, candidates, strength)
}

/// Independently budgeted chroma pass after the complete unchanged table prefix.
pub fn refine_jpeg_chroma_candidates(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::jpeg_table::refine_chroma(source, reference, analysis, candidates, strength)
}

/// Fast single-pass paired chroma refinement for production compression.
pub fn refine_jpeg_chroma_fast(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::jpeg_table::refine_chroma_fast(source, reference, analysis, candidates, strength)
}

/// Finish generated JPEGs after uniform per-scan Huffman selection. Only
/// change scan layout after the table and chroma passes have used that control.
pub fn finish_jpeg_candidates(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    if reference.source_format != "jpeg" {
        return Ok(());
    }
    let pixels = u64::from(reference.pixels.width()) * u64::from(reference.pixels.height());
    refine_jpeg_table_fast(source, reference, analysis, candidates, strength)?;
    let winner_sampling = best(candidates.iter(), strength).and_then(|c| match &c.parameters {
        Parameters::Jpeg { sampling, .. } => Some(*sampling),
        Parameters::JpegTableAllocated { control, .. } => match control.as_ref() {
            Parameters::Jpeg { sampling, .. } => Some(*sampling),
            _ => None,
        },
        _ => None,
    });
    if winner_sampling != Some(420) && pixels <= 2_500_000 {
        refine_jpeg_chroma_fast(source, reference, analysis, candidates, strength)?;
    }
    crate::jpeg_table::split_luma(source, reference, analysis, candidates, strength)
}

/// One budget-admitted, exact-pixel PNG rate-filter finisher. No quality budget
/// is spent: complete bytes must shrink and current RGBA must match exactly.
pub fn refine_png_rate_candidates(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::png_rate::refine(source, reference, analysis, candidates, strength)
}

/// One budget-admitted libdeflate level12 PNG recompression attempt. Preserve
/// the current selected pixels/Alpha exactly and accept only a smaller file.
pub fn refine_png_deflate_candidates(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::png_deflate::refine(source, reference, analysis, candidates, strength)
}

/// Adaptive libdeflate PNG recompression (level 12 for small filtered payloads,
/// level 10 otherwise), preserving the selected pixels exactly.
pub fn refine_png_deflate_fast(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    crate::png_deflate::refine_fast(source, reference, analysis, candidates, strength)
}

/// Shared native/WASM PNG finishing with the existing single-winner stage order.
/// No second palette search or extra pass over a losing candidate is performed.
pub fn finish_png_candidates(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    if reference.source_format != "png" {
        return Ok(());
    }
    refine_png_candidates(source, candidates, strength)?;
    let pixels = u64::from(reference.pixels.width()) * u64::from(reference.pixels.height());
    if pixels <= 300_000 {
        refine_png_rate_candidates(source, reference, analysis, candidates, strength)?;
    }
    refine_png_deflate_fast(source, reference, analysis, candidates, strength)
}

/// Preserve input format and fall back to the original rather than lower quality
/// bounds or return a larger file. Strength 0 uses the same score-based selection.
pub fn compress(source: &[u8], strength: Strength) -> Result<Candidate, Error> {
    compress_with_budget(source, strength, crate::resources::DEFAULT_MEMORY_BYTES)
}

fn generate_jpeg_candidates(
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    let limits = strength.limits();
    // Probe 420 first: when 420 passes with comfortable quantization headroom
    // (scale >= 25), wider chroma samplings are much larger and skipped.
    // If 420 passes only at tiny scale (chroma-sensitive edges), skip 422 and
    // also check 444 so quality-constrained photos keep optimal compression.
    let mut skip_422 = false;
    for sampling in [420u16, 422, 444] {
        if sampling == 422 && skip_422 {
            continue;
        }
        let mut prepared = jpeg::PreparedSampling::new(reference, sampling)?;
        let mut max_scale = 0u16;
        let mut sampling_accepted = false;
        let mut detailed = None;
        // At scale 1, all three shapes quantize with identical all-one tables.
        // Reuse the exact admission result within this sampling/reference/limits.
        let mut finest_score: Option<Option<crate::analysis::Score>> = None;
        for shape in [
            crate::optimize::Shape::Detail,
            crate::optimize::Shape::Spectrum,
            crate::optimize::Shape::Standard,
        ] {
            // A different table shape must be competitive with the already
            // accepted detail candidate. Probe the optimistic crossover first.
            let mut crossover_score = None;
            if let Some(scale) = detailed
                && let Some(probe) = jpeg::crossover(&prepared, analysis, shape, scale)
            {
                let Some(score) =
                    jpeg::score_prepared(&mut prepared, reference, analysis, shape, probe, limits)?
                        .filter(|s| limits.accepts(s))
                else {
                    continue;
                };
                crossover_score = Some((probe, score));
            }
            if let Some(c) = crate::jpeg_search::run_prepared(
                &mut prepared,
                strength,
                |p, scale| {
                    if let Some((probe, score)) = &crossover_score
                        && scale == *probe
                    {
                        return Ok(Some(score.clone()));
                    }
                    if scale == 1
                        && let Some(score) = &finest_score
                    {
                        return Ok(score.clone());
                    }
                    let score = jpeg::score_prepared(p, reference, analysis, shape, scale, limits)?;
                    if scale == 1 {
                        finest_score = Some(score.clone());
                    }
                    Ok(score)
                },
                |p, scale, score| {
                    jpeg::encode_prepared(p, reference, analysis, shape, scale, score)
                },
            )? {
                sampling_accepted = true;
                if let Parameters::Jpeg {
                    quantization_scale, ..
                } = c.parameters
                {
                    max_scale = max_scale.max(quantization_scale);
                    if shape == jpeg::Shape::Detail
                        && reference.source_format == "jpeg"
                        && strength.percent() == DEFAULT_STRENGTH
                        && (20..=60).contains(&quantization_scale)
                        && (45000..=1000000).contains(
                            &(u64::from(reference.pixels.width())
                                * u64::from(reference.pixels.height())),
                        )
                    {
                        detailed = Some(quantization_scale)
                    }
                }
                candidates.push(c);
            }
        }
        // Finish while the final sampling's FDCT is still live. If an earlier
        // sampling won, drop this one before preparing the winner instead.
        if sampling == 444 || max_scale >= 25 {
            return refine_jpeg_scans(reference, analysis, candidates, strength, Some(prepared));
        }
        if sampling == 420 && sampling_accepted {
            skip_422 = true;
        }
    }
    unreachable!("444 always terminates JPEG search")
}

pub fn compress_with_budget(
    source: &[u8],
    strength: Strength,
    memory_budget_bytes: u64,
) -> Result<Candidate, Error> {
    compress_with_policy(
        source,
        strength,
        memory_budget_bytes,
        OutputPolicy::Preserve,
    )
}

/// Compress with an explicit output-format permission. JPEG inputs and the
/// preserve policy retain their original behavior; opaque PNG alternatives share
/// the original decode/analysis and never use already-quantized PNG pixels.
pub fn compress_with_policy(
    source: &[u8],
    strength: Strength,
    memory_budget_bytes: u64,
    policy: OutputPolicy,
) -> Result<Candidate, Error> {
    let reference = crate::decode_with_budget(source, memory_budget_bytes)?;
    let analysis = Analysis::for_reference(&reference, memory_budget_bytes)?;
    let pixels = u64::from(reference.pixels.width()) * u64::from(reference.pixels.height());
    let mut candidates = vec![Candidate {
        id: "original-preserved".into(),
        parameters: Parameters::Original {
            source_format: reference.source_format,
        },
        bytes: source.len(),
        data: source.to_vec(),
        score: analysis.self_score(),
    }];
    let mut pending_palette_refit: Option<crate::palette_refit::Prepared> = None;
    if reference.source_format == "jpeg" {
        generate_jpeg_candidates(&reference, &analysis, &mut candidates, strength)?;
    } else {
        let limits = strength.limits();
        let hist = palette::Histogram::new(&reference, &analysis);
        // Track only the best generated lossy PNG (encoded at the same fast/mid
        // level) so a tightly pre-compressed source PNG does not prune level-1
        // predictive probes before final libdeflate packing.
        let mut best_png_bytes: Option<usize> = None;
        let mut covered_all_bins = false;
        let defer_palette =
            hist.protects_light_detail() && pixels >= 131_072 && reference.pixels.height() >= 192;
        let mut prepared_best: Option<Box<PreparedPalette>> = None;
        let palette_sizes: &[usize] = if pixels >= 2_000_000 {
            &[256, 128, 64, 32, 16, 12, 8, 4]
        } else {
            &[256, 128, 64, 32, 16, 12, 8, 6, 5, 4]
        };
        // Probe palettes largest-to-smallest so once a palette size cannot
        // meet quality limits, smaller palettes are pruned immediately.
        for &colors in palette_sizes {
            if colors > hist.bin_count() && covered_all_bins {
                continue;
            }
            if colors >= hist.bin_count() {
                covered_all_bins = true;
            }
            match run_png_palette_job(
                &reference,
                &analysis,
                &hist,
                colors,
                limits,
                best_png_bytes,
                defer_palette,
            )? {
                PaletteOutcome::Candidate(mut c) => {
                    preserve_png_density(source, &mut c)?;
                    best_png_bytes = Some(best_png_bytes.map_or(c.bytes, |b| b.min(c.bytes)));
                    candidates.push(c);
                }
                PaletteOutcome::Prepared(plan) => {
                    if prepared_best
                        .as_ref()
                        .is_none_or(|best| plan.estimated_bytes < best.estimated_bytes)
                    {
                        prepared_best = Some(plan);
                    }
                }
                PaletteOutcome::PrunedSize => {}
                PaletteOutcome::RejectedQuality => break,
            }
        }
        if let Some(plan) = prepared_best {
            let PreparedPalette {
                mut trial, palette, ..
            } = *plan;
            let mut refit = if !trial.refit_tiles.is_empty() {
                let mut stats = crate::palette_refit::Statistics::new(
                    trial.ordered_palette.as_deref().unwrap_or(&palette).len(),
                );
                stats.set_tiles(std::mem::take(&mut trial.refit_tiles));
                for (i, &label) in trial.indices.iter().enumerate() {
                    stats.record(label, i, &reference, &analysis);
                }

                crate::palette_refit::prepare(
                    stats,
                    &trial.indices,
                    trial.ordered_palette.as_deref().unwrap_or(&palette),
                    &analysis,
                    limits,
                    &trial.score,
                )
            } else {
                None
            };
            let mut c = encode_png_palette_trial(&reference, &analysis, trial, &palette)?;
            if let Some(prepared) = &mut refit {
                prepared.baseline_id = c.id.clone();
            }
            pending_palette_refit = refit;
            preserve_png_density(source, &mut c)?;
            best_png_bytes = Some(best_png_bytes.map_or(c.bytes, |b| b.min(c.bytes)));
            candidates.push(c);
        }
        if best_png_bytes.is_none()
            && (65_536..=1_048_576).contains(&pixels)
            && hist.bin_count() <= 256
            && let Some(mut c) = predictive::mono(&reference, &analysis, limits)?
            && c.bytes < source.len()
        {
            preserve_png_density(source, &mut c)?;
            candidates.push(c);
        } else {
            if let Some(mut c) = predictive::search_bounded_with_target(
                &reference,
                &analysis,
                limits,
                best_png_bytes,
            )? {
                preserve_png_density(source, &mut c)?;
                best_png_bytes = Some(best_png_bytes.map_or(c.bytes, |b| b.min(c.bytes)));
                candidates.push(c);
            }
            // Defer full lossless re-encode unless the image is small, low-color,
            // or lossy candidates did not beat the input file.
            if (pixels <= 262_144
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
            {
                let data = crate::encode_png_lossless(&reference)?;
                let mut c = Candidate {
                    id: "png-lossless".into(),
                    parameters: Parameters::PngLossless,
                    bytes: data.len(),
                    data,
                    score: analysis.self_score(),
                };
                preserve_png_density(source, &mut c)?;
                candidates.push(c);
            }
        }
    }
    if reference.source_format == "jpeg" {
        finish_jpeg_candidates(source, &reference, &analysis, &mut candidates, strength)?;
    } else {
        finish_png_candidates(source, &reference, &analysis, &mut candidates, strength)?;
    }
    let winner = best(candidates.iter(), strength)
        .ok_or(Error::Encoding("no quality-safe candidate".into()))?;
    let index = candidates
        .iter()
        .position(|c| std::ptr::eq(c, winner))
        .ok_or(Error::Encoding("missing selected candidate".into()))?;
    let mut selected = candidates.swap_remove(index);
    if let Some(refit) = pending_palette_refit {
        refit.apply(&mut selected)?;
    }
    // Release rejected PNG candidates before preparing the additional JPEG path.
    drop(candidates);
    if policy == OutputPolicy::AllowJpeg
        && reference.source_format == "png"
        && reference.alpha.is_none()
        && reference.pixels.width() <= u32::from(u16::MAX)
        && reference.pixels.height() <= u32::from(u16::MAX)
        // Invalid optional metadata keeps the working PNG result intact.
        && let Ok(Some(metadata)) = crate::png_jpeg_metadata::prepare(source)
    {
        let mut alternatives = Vec::new();
        if generate_jpeg_candidates(&reference, &analysis, &mut alternatives, strength).is_ok() {
            alternatives.sort_by_key(|candidate| candidate.bytes);
            for mut candidate in alternatives {
                if candidate.bytes >= selected.bytes {
                    continue;
                }
                if metadata.apply(&mut candidate).is_err() || candidate.bytes >= selected.bytes {
                    continue;
                }
                // Verify actual encoded pixels against the original, not only
                // the prepared transform model. A failed optional candidate
                // leaves the complete normal PNG compression intact.
                if let Ok(decoded) = crate::decode_with_budget(&candidate.data, memory_budget_bytes)
                    && decoded.pixels.dimensions() == reference.pixels.dimensions()
                    && decoded.alpha.is_none()
                    && let Some(score) =
                        analysis.score_with_limits(&decoded.pixels, strength.limits())?
                {
                    candidate.score = score;
                    selected = candidate;
                }
            }
        }
    }
    verify_transparency(&reference, &selected.data, memory_budget_bytes)?;
    Ok(selected)
}

/// Verify the encoded result, not only the in-memory quantization model.
pub fn verify_transparency(
    reference: &Reference,
    encoded: &[u8],
    memory_budget_bytes: u64,
) -> Result<(), Error> {
    let Some(alpha) = &reference.alpha else {
        return Ok(());
    };
    let decoded = crate::decode_with_budget(encoded, memory_budget_bytes)?;
    if decoded.pixels.dimensions() != reference.pixels.dimensions()
        || decoded.alpha != reference.alpha
    {
        return Err(Error::Encoding(
            "encoded PNG changed per-pixel transparency".into(),
        ));
    }
    for ((before, after), a) in reference
        .pixels
        .pixels()
        .zip(decoded.pixels.pixels())
        .zip(alpha.pixels())
    {
        if a[0] == 0 && before != after {
            return Err(Error::Encoding("encoded PNG changed hidden RGB".into()));
        }
    }
    Ok(())
}

/// Keep validated PNG sRGB intent, its optional standard gamma and pixel density.
/// The historical name is retained for native/WASM callers. Other color metadata
/// still requires color management and is rejected by the input inspector.
pub fn preserve_png_density(source: &[u8], candidate: &mut Candidate) -> Result<(), Error> {
    if candidate.format() != "png" || matches!(&candidate.parameters, Parameters::Original { .. }) {
        return Ok(());
    }
    fn metadata(bytes: &[u8]) -> [Option<&[u8]>; 3] {
        let mut found = [None, None, None];
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return found;
        }
        let mut pos = 8usize;
        let mut seen_palette = false;
        while pos.checked_add(12).is_some_and(|end| end <= bytes.len()) {
            let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            let Some(end) = pos.checked_add(12).and_then(|n| n.checked_add(len)) else {
                break;
            };
            if end > bytes.len() {
                break;
            }
            let slot = match &bytes[pos + 4..pos + 8] {
                b"sRGB" if !seen_palette && len == 1 && bytes[pos + 8] <= 3 => Some(0),
                b"pHYs" if len == 9 && bytes[pos + 16] <= 1 => Some(1),
                b"gAMA" if !seen_palette && bytes[pos + 8..end - 4] == crate::SRGB_GAMMA => Some(2),
                b"PLTE" => {
                    seen_palette = true;
                    None
                }
                b"IDAT" | b"IEND" => break,
                _ => None,
            };
            if let Some(slot) = slot {
                let crc = u32::from_be_bytes(bytes[end - 4..end].try_into().unwrap());
                if found[slot].is_none() && crc32fast::hash(&bytes[pos + 4..end - 4]) == crc {
                    found[slot] = Some(&bytes[pos..end]);
                }
            }
            pos = end;
        }
        // Gamma is meaningful here only with a valid, unambiguous sRGB source.
        // Keep invalid/duplicate/late ancillary data from becoming valid on copy.
        if found[2].is_some() && (found[0].is_none() || crate::inspect_png_chunks(bytes).is_err()) {
            found[2] = None;
        }
        found
    }
    let source_metadata = metadata(source);
    if source_metadata.iter().all(Option::is_none) {
        return Ok(());
    }
    if candidate.data.len() < 33
        || !candidate.data.starts_with(b"\x89PNG\r\n\x1a\n")
        || candidate.data[8..16] != [0, 0, 0, 13, b'I', b'H', b'D', b'R']
    {
        return Err(Error::Encoding("invalid PNG candidate header".into()));
    }
    let mut replacements = Vec::new();
    let mut pos = 33usize;
    while pos < candidate.data.len() {
        let end = pos
            .checked_add(12)
            .filter(|&end| end <= candidate.data.len())
            .and_then(|end| {
                let len = u32::from_be_bytes(candidate.data[pos..pos + 4].try_into().unwrap());
                end.checked_add(len as usize)
            })
            .filter(|&end| end <= candidate.data.len())
            .ok_or_else(|| Error::Encoding("truncated PNG candidate chunk".into()))?;
        let kind = &candidate.data[pos + 4..pos + 8];
        if (source_metadata[0].is_some() && kind == b"sRGB")
            || (source_metadata[1].is_some() && kind == b"pHYs")
            || (source_metadata[2].is_some() && kind == b"gAMA")
        {
            replacements.push(pos..end);
        }
        pos = end;
    }
    // Remove every candidate copy of each source-provided field, then insert
    // after IHDR: sRGB/gAMA precede PLTE and every display field precedes IDAT.
    // Fields absent from the source retain the historical no-op behavior.
    for range in replacements.into_iter().rev() {
        candidate.data.drain(range);
    }
    candidate.data.splice(
        33..33,
        source_metadata.into_iter().flatten().flatten().copied(),
    );
    candidate.bytes = candidate.data.len();
    Ok(())
}

#[cfg(test)]
mod metadata_tests;

#[cfg(test)]
mod ratio_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prepared_palette_encodes_once_without_changing_its_verified_score() {
        let reference = Reference {
            pixels: image::RgbImage::from_fn(131, 97, |x, y| {
                if x < 17 && y < 4 {
                    image::Rgb([(x * 13) as u8, (80 + x * 7) as u8, (100 - x * 3) as u8])
                } else {
                    image::Rgb([240 + ((x / 4 * 5 + y / 4 * 3) % 15) as u8; 3])
                }
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let budget = crate::resources::DEFAULT_MEMORY_BYTES;
        let analysis = Analysis::for_reference(&reference, budget).unwrap();
        let hist = palette::Histogram::new(&reference, &analysis);
        assert!(hist.protects_light_detail());
        let prepared = match run_png_palette_job(
            &reference,
            &analysis,
            &hist,
            256,
            Strength::default().limits(),
            None,
            true,
        )
        .unwrap()
        {
            PaletteOutcome::Prepared(plan) => plan,
            _ => panic!("expected a deferred opaque palette"),
        };
        assert!(prepared.estimated_bytes > 0 && prepared.estimated_bytes < usize::MAX);
        let expected = prepared.trial.score.clone();
        let PreparedPalette { trial, palette, .. } = *prepared;
        let candidate = encode_png_palette_trial(&reference, &analysis, trial, &palette).unwrap();
        assert!(matches!(
            candidate.parameters,
            Parameters::PngDeflatePacked {
                policy: "libdeflate12_v1",
                ..
            }
        ));
        let actual = crate::decode_with_budget(&candidate.data, budget).unwrap();
        assert_eq!(actual.alpha, reference.alpha);
        assert_eq!(actual.pixels.dimensions(), reference.pixels.dimensions());
        let score = analysis.score(&actual.pixels).unwrap();
        assert!((score.loss - expected.loss).abs() < 1e-9);
        assert!(Strength::default().limits().accepts(&score));
    }

    #[test]
    fn optional_strength_defaults_and_limits_are_monotonic() {
        assert_eq!(Strength::default().percent(), 50);
        assert!(Strength::new(101).is_err());
        for p in 0..100 {
            assert!(
                Strength::new(p).unwrap().limits().pixel
                    <= Strength::new(p + 1).unwrap().limits().pixel
            );
        }
    }
    #[test]
    fn zero_strength_reencodes_with_score_limits_and_transparency_protection() {
        let mut reference = Reference {
            pixels: image::RgbImage::from_fn(33, 19, |x, y| {
                image::Rgb([(x * 7) as u8, (y * 11) as u8, ((x + y) * 3) as u8])
            }),
            alpha: None,
            source_format: "test",
            jpeg_metadata: Default::default(),
        };
        let mut inputs = vec![crate::encode_jpeg_baseline(&reference, 80).unwrap()];
        for alpha in [None, Some(0), Some(1), Some(127)] {
            reference.alpha = alpha.map(|value| {
                image::GrayImage::from_fn(33, 19, |x, y| {
                    image::Luma([if (x + y) % 7 == 0 { 0 } else { value }])
                })
            });
            let mut data = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut data, 33, 19);
                encoder.set_color(if alpha.is_some() {
                    png::ColorType::Rgba
                } else {
                    png::ColorType::Rgb
                });
                encoder.set_depth(png::BitDepth::Eight);
                encoder.set_deflate_compression(png::DeflateCompression::Level(0));
                let pixels = if alpha.is_some() {
                    reference.rgba().unwrap().into_raw()
                } else {
                    reference.pixels.as_raw().clone()
                };
                encoder
                    .write_header()
                    .unwrap()
                    .write_image_data(&pixels)
                    .unwrap();
            }
            inputs.push(data);
        }
        for data in inputs {
            let before = crate::decode_baseline(&data).unwrap();
            let selected = compress(&data, Strength::new(0).unwrap()).unwrap();
            let after = crate::decode_baseline(&selected.data).unwrap();
            assert_eq!(after.source_format, before.source_format);
            let analysis =
                Analysis::for_reference(&before, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
            assert!(
                Strength::new(0)
                    .unwrap()
                    .limits()
                    .accepts(&analysis.score(&after.pixels).unwrap())
            );
            assert_eq!(after.alpha, before.alpha);
            verify_transparency(
                &before,
                &selected.data,
                crate::resources::DEFAULT_MEMORY_BYTES,
            )
            .unwrap();
            assert_eq!(selected.score.loss, 0.0);
            assert!(selected.bytes <= data.len());
            if before.source_format == "png" {
                assert!(selected.bytes < data.len());
                assert!(!matches!(selected.parameters, Parameters::Original { .. }));
            }
        }
    }

    #[test]
    fn zero_strength_uses_scores_not_extra_rgb_identity_for_low_alpha() {
        let reference = Reference {
            pixels: image::RgbImage::from_pixel(17, 13, image::Rgb([10, 20, 30])),
            alpha: Some(image::GrayImage::from_pixel(17, 13, image::Luma([1]))),
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let mut changed = Reference {
            pixels: image::RgbImage::from_pixel(17, 13, image::Rgb([11, 20, 30])),
            alpha: reference.alpha.clone(),
            source_format: reference.source_format,
            jpeg_metadata: Default::default(),
        };
        let data = crate::encode_png_lossless(&changed).unwrap();
        let score = analysis.score(&changed.pixels).unwrap();
        assert_eq!(
            score.loss, 0.0,
            "visual scores are not an exact sample comparison"
        );
        // The source has deliberately inefficient DEFLATE. A smaller candidate
        // within the same score limits remains eligible at strength zero.
        let mut source = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut source, 17, 13);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_deflate_compression(png::DeflateCompression::Level(0));
            encoder
                .write_header()
                .unwrap()
                .write_image_data(reference.rgba().unwrap().as_raw())
                .unwrap();
        }
        let candidates = [
            original(&reference, &analysis, &source).unwrap(),
            Candidate {
                id: "rounded-score-collision".into(),
                parameters: Parameters::PngLossless,
                bytes: data.len(),
                data,
                score,
            },
        ];
        let strength = Strength::new(0).unwrap();
        assert_eq!(
            best(candidates.iter(), strength).unwrap().id,
            "rounded-score-collision"
        );
        let selected = best(candidates.iter(), strength).unwrap();
        let decoded = crate::decode_baseline(&selected.data).unwrap();
        assert_ne!(decoded.pixels, reference.pixels);
        assert_eq!(decoded.alpha, reference.alpha);
        verify_transparency(
            &reference,
            &selected.data,
            crate::resources::DEFAULT_MEMORY_BYTES,
        )
        .unwrap();
        changed.alpha = Some(image::GrayImage::from_pixel(17, 13, image::Luma([0])));
        let changed_bytes = crate::encode_png_lossless(&changed).unwrap();
        assert!(
            verify_transparency(
                &reference,
                &changed_bytes,
                crate::resources::DEFAULT_MEMORY_BYTES
            )
            .is_err()
        );
    }
    #[test]
    fn light_detail_spatial_rejection_keeps_the_nearest_only_fallback() {
        let reference = Reference {
            pixels: image::RgbImage::from_fn(127, 97, |x, _| {
                let shade = if x % 8 == 3 {
                    if x < 64 { 250 } else { 246 }
                } else {
                    254
                };
                image::Rgb([shade; 3])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let hist = palette::Histogram::new(&reference, &analysis);
        assert!(hist.protects_light_detail());
        let limits = Limits {
            pixel: 64.0,
            edge: 0.0,
            tile: 512.0,
        };
        let candidate =
            match run_png_palette_job(&reference, &analysis, &hist, 256, limits, None, false)
                .unwrap()
            {
                PaletteOutcome::Candidate(candidate) => candidate,
                _ => panic!("nearest-only exact fallback was lost"),
            };
        assert!(matches!(
            candidate.parameters,
            Parameters::Png { coherence: 0, .. }
        ));
        assert_eq!(
            crate::decode_baseline(&candidate.data).unwrap().pixels,
            reference.pixels
        );
    }

    #[test]
    fn png_density_is_preserved_and_copy_is_idempotent() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_pixel_dims(Some(png::PixelDimensions {
                xppu: 3780,
                yppu: 3780,
                unit: png::Unit::Meter,
            }));
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&[255, 0, 0, 255, 0, 100, 200, 255])
                .unwrap();
            writer.finish().unwrap();
        }
        let reference = crate::decode_baseline(&bytes).unwrap();
        let analysis = Analysis::new(&reference.pixels).unwrap();
        let mut c = run_job(&reference, &analysis, Job::PngLossless, Strength::default())
            .unwrap()
            .unwrap();
        preserve_png_density(&bytes, &mut c).unwrap();
        let once = c.data.clone();
        preserve_png_density(&bytes, &mut c).unwrap();
        assert_eq!(c.data, once);
        let reader = png::Decoder::new(std::io::Cursor::new(&c.data))
            .read_info()
            .unwrap();
        assert_eq!(reader.info().pixel_dims.unwrap().xppu, 3780);
        assert_eq!(
            crate::decode_baseline(&c.data).unwrap().pixels,
            reference.pixels
        );
    }
    #[test]
    fn default_png_cannot_grow_or_exceed_frozen_error_limits() {
        let reference = Reference {
            pixels: image::RgbImage::from_fn(23, 17, |x, y| {
                image::Rgb([(x * 11) as u8, (y * 13) as u8, ((x + y) * 5) as u8])
            }),
            alpha: None,
            source_format: "test",
            jpeg_metadata: Default::default(),
        };
        let source = crate::encode_png_lossless(&reference).unwrap();
        let selected = compress(&source, Strength::default()).unwrap();
        assert!(selected.bytes <= source.len());
        assert!(Strength::default().limits().accepts(&selected.score));
        assert_eq!(selected.format(), "png");
    }
}
