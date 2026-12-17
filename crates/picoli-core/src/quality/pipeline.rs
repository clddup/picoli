//! Ordered search and selection shared by command-line and WebAssembly callers.
use super::{
    Analysis, Candidate, Error, Job, OutputPolicy, Reference, Strength, best_entry,
    finish_jpeg_candidates, finish_png_candidates, jpeg_candidates, original_with_score,
    png_candidates, verify_transparency,
};

/// A batch may run concurrently but must return one result per job, in input order.
/// Pruning and tie-breaking belong to the core, not the executor.
pub trait SearchExecutor {
    fn workers(&self) -> usize;
    fn map<I: Sync, T: Send>(&self, jobs: &[I], run: impl Fn(&I) -> T + Sync) -> Vec<T>;
}

struct Serial;
impl SearchExecutor for Serial {
    fn workers(&self) -> usize {
        1
    }

    fn map<I: Sync, T: Send>(&self, jobs: &[I], run: impl Fn(&I) -> T + Sync) -> Vec<T> {
        jobs.iter().map(run).collect()
    }
}

pub struct SearchResult {
    candidates: Vec<Candidate>,
    rejected: Vec<Job>,
    selected: usize,
}

impl SearchResult {
    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }

    /// Profiles rejected by the ordered search, excluding unvisited probes.
    pub fn rejected(&self) -> &[Job] {
        &self.rejected
    }

    pub fn selected(&self) -> &Candidate {
        &self.candidates[self.selected]
    }

    fn into_selected(mut self) -> Candidate {
        self.candidates.swap_remove(self.selected)
    }
}

/// Bind the original bytes, decoded pixels and analysis to the same memory budget.
pub struct Compression<'a> {
    pub(super) source: &'a [u8],
    pub(super) reference: Reference,
    pub(super) analysis: Analysis,
    pub(super) strength: Strength,
}

impl<'a> Compression<'a> {
    pub fn new(
        source: &'a [u8],
        strength: Strength,
        memory_budget_bytes: u64,
    ) -> Result<Self, Error> {
        let reference = crate::decode_with_budget(source, memory_budget_bytes)?;
        let analysis = Analysis::for_reference(&reference, memory_budget_bytes)?;
        Ok(Self {
            source,
            reference,
            analysis,
            strength,
        })
    }

    pub fn source(&self) -> &[u8] {
        self.source
    }

    pub fn strength(&self) -> Strength {
        self.strength
    }

    pub fn reference(&self) -> &Reference {
        &self.reference
    }

    pub fn worker_plan(&self, requested: usize) -> Result<crate::resources::Plan, Error> {
        let reference = &self.reference;
        let limit = match reference.source_format {
            "jpeg" => jpeg_candidates::SAMPLINGS.len(),
            "png" => png_candidates::PALETTE_SIZES.len(),
            _ => return Err(Error::Unsupported("format must be jpeg or png")),
        };
        crate::resources::Plan::with_metadata(
            reference.pixels.width(),
            reference.pixels.height(),
            self.source.len(),
            reference.jpeg_metadata.len(),
            self.analysis.memory_budget_bytes,
            requested.min(limit),
        )
    }

    /// Keep the admitted candidates for CLI reporting.
    pub fn search(&self, executor: &impl SearchExecutor) -> Result<SearchResult, Error> {
        let workers = executor.workers();
        if self.worker_plan(workers)?.workers < workers {
            return Err(Error::Limit("executor exceeds the worker plan"));
        }
        let result = self.select(executor)?;
        verify_transparency(
            &self.reference,
            &result.selected().data,
            self.analysis.memory_budget_bytes,
        )?;
        Ok(result)
    }

    fn select(&self, executor: &impl SearchExecutor) -> Result<SearchResult, Error> {
        let reference = &self.reference;
        let analysis = &self.analysis;
        let mut candidates = vec![original_with_score(
            self.source,
            reference,
            analysis.self_score(),
        )];
        let mut rejected = Vec::new();
        let refit = match reference.source_format {
            "jpeg" => {
                jpeg_candidates::generate(self, &mut candidates, &mut rejected, executor)?;
                finish_jpeg_candidates(
                    self.source,
                    reference,
                    analysis,
                    &mut candidates,
                    self.strength,
                )?;
                None
            }
            "png" => {
                let refit =
                    png_candidates::generate(self, &mut candidates, &mut rejected, executor)?;
                finish_png_candidates(
                    self.source,
                    reference,
                    analysis,
                    &mut candidates,
                    self.strength,
                )?;
                refit
            }
            _ => return Err(Error::Unsupported("format must be jpeg or png")),
        };
        let (selected, _) = best_entry(candidates.iter(), self.strength)
            .ok_or_else(|| Error::Encoding("no quality-safe candidate".into()))?;
        if let Some(refit) = refit {
            refit.apply(&mut candidates[selected])?;
        }
        Ok(SearchResult {
            candidates,
            rejected,
            selected,
        })
    }
}

/// Preserve input format and fall back to the original rather than lower quality
/// bounds or return a larger file. Strength 0 uses the same score-based selection.
pub fn compress(source: &[u8], strength: Strength) -> Result<Candidate, Error> {
    compress_with_budget(source, strength, crate::resources::DEFAULT_MEMORY_BYTES)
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
    let input = Compression::new(source, strength, memory_budget_bytes)?;
    // Free discarded candidates before decoding again or considering JPEG.
    let selected = input.select(&Serial)?.into_selected();
    let reference = input.reference();
    verify_transparency(reference, &selected.data, memory_budget_bytes)?;
    if policy == OutputPolicy::AllowJpeg
        && reference.source_format == "png"
        && reference.alpha.is_none()
        && reference.pixels.width() <= u32::from(u16::MAX)
        && reference.pixels.height() <= u32::from(u16::MAX)
    {
        return try_jpeg(&input, selected);
    }
    Ok(selected)
}

fn try_jpeg(input: &Compression<'_>, mut selected: Candidate) -> Result<Candidate, Error> {
    let reference = input.reference();
    let analysis = &input.analysis;
    // The optional path must never discard a valid PNG for unsupported metadata.
    let Ok(Some(metadata)) = crate::png_jpeg_metadata::prepare(input.source) else {
        return Ok(selected);
    };
    let mut alternatives = Vec::new();
    if jpeg_candidates::generate(input, &mut alternatives, &mut Vec::new(), &Serial).is_err() {
        return Ok(selected);
    }

    alternatives.sort_by_key(|candidate| candidate.bytes);
    for mut candidate in alternatives {
        if candidate.bytes >= selected.bytes {
            break;
        }
        if metadata.apply(&mut candidate).is_err() || candidate.bytes >= selected.bytes {
            continue;
        }
        // Verify actual encoded pixels against the original, not only
        // the prepared transform model. A failed optional candidate
        // leaves the complete normal PNG compression intact.
        if let Ok(decoded) =
            crate::decode_with_budget(&candidate.data, analysis.memory_budget_bytes)
            && decoded.pixels.dimensions() == reference.pixels.dimensions()
            && decoded.alpha.is_none()
            && let Some(score) =
                analysis.score_with_limits(&decoded.pixels, input.strength.limits())?
        {
            candidate.score = score;
            selected = candidate;
        }
    }

    Ok(selected)
}
