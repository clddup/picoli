use super::{
    Analysis, Candidate, Error, Parameters, Reference, Strength, best, preserve_png_density,
};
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

/// Budget-admitted libdeflate PNG recompression starting at level 12. Preserve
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
    // Graph ordering discards all incoming filters. Avoid a full prefix
    // search for opaque palettes that will be priced again by the graph.
    let skip_prefix = best(candidates.iter(), strength).is_some_and(|winner| {
        // Both direct lattice and alpha-mask encoding already priced filters.
        if matches!(
            winner.parameters,
            Parameters::PngDeflatePacked {
                policy: crate::png_encode::lattice::POLICY,
                ..
            } | Parameters::Png {
                mapping: crate::palette::MASK_MAPPING,
                ..
            }
        ) {
            return true;
        }
        let Parameters::Png { colors, .. } = winner.parameters else {
            return false;
        };
        let (w, h) = reference.pixels.dimensions();
        reference.alpha.is_none()
            && crate::png_rate::graph::eligible(w as usize, h as usize, colors)
    });
    if pixels <= 300_000 && !skip_prefix {
        refine_png_rate_candidates(source, reference, analysis, candidates, strength)?;
    }
    refine_png_deflate_fast(source, reference, analysis, candidates, strength)
}
