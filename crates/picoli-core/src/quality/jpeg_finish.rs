use super::{Analysis, Candidate, Error, Parameters, Reference, Strength, best, jpeg};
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

pub(super) fn refine_jpeg_scans(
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
    if let Some(winner) = best(candidates.iter(), strength)
        && matches!(winner.parameters, Parameters::Original { .. })
    {
        if let Some(repacked) =
            crate::jpeg_table::repack(source, reference, analysis, candidates, winner)?
        {
            candidates.push(repacked);
        }
        return Ok(());
    }
    crate::jpeg_table::split_luma(source, reference, analysis, candidates, strength)
}
