//! Evaluate each sampling with a shared FDCT and admit results in 420/422/444 order.
use super::{
    Analysis, Candidate, Compression, DEFAULT_STRENGTH, Error, Job, Parameters, Reference, Score,
    SearchExecutor, Strength, jpeg, jpeg_finish::refine_jpeg_scans,
};
use jpeg::Shape;

pub(super) const SAMPLINGS: &[u16] = &[420, 422, 444];

pub(super) fn generate(
    input: &Compression<'_>,
    candidates: &mut Vec<Candidate>,
    rejected: &mut Vec<Job>,
    executor: &impl SearchExecutor,
) -> Result<(), Error> {
    let reference = &input.reference;
    let analysis = &input.analysis;
    let strength = input.strength;
    // Probe 420 first: when 420 passes with comfortable quantization headroom
    // (scale >= 25), wider chroma samplings are much larger and skipped.
    // If 420 passes only at tiny scale (chroma-sensitive edges), skip 422 and
    // also check 444 so quality-constrained photos keep optimal compression.
    let mut skip_422 = false;

    for batch in SAMPLINGS.chunks(executor.workers().max(1)) {
        let trials = executor.map(batch, |&sampling| {
            if sampling == 422 && skip_422 {
                return Ok(None);
            }
            probe(reference, analysis, strength, sampling).map(Some)
        });
        if trials.len() != batch.len() {
            return Err(Error::Argument(
                "executor returned an incomplete JPEG batch",
            ));
        }
        for (&sampling, trial) in batch.iter().zip(trials) {
            if sampling == 422 && skip_422 {
                continue;
            }
            let Some(probe) = trial? else { continue };
            let done = sampling == 444 || probe.max_scale >= 25;
            if sampling == 420 && !probe.candidates.is_empty() {
                skip_422 = true;
            }
            candidates.extend(probe.candidates);
            rejected.extend(probe.rejected);
            if done {
                return refine_jpeg_scans(
                    reference,
                    analysis,
                    candidates,
                    strength,
                    probe.prepared,
                );
            }
        }
    }
    Err(Error::Argument("executor did not return all JPEG probes"))
}

const SHAPES: [Shape; 3] = [Shape::Detail, Shape::Spectrum, Shape::Standard];

struct SamplingProbe {
    prepared: Option<jpeg::PreparedSampling>,
    candidates: Vec<Candidate>,
    rejected: Vec<Job>,
    max_scale: u16,
}

fn probe(
    reference: &Reference,
    analysis: &Analysis,
    strength: Strength,
    sampling: u16,
) -> Result<SamplingProbe, Error> {
    if jpeg::rejects_finest(reference, analysis, strength, sampling)? {
        return Ok(SamplingProbe {
            prepared: None,
            candidates: Vec::new(),
            rejected: SHAPES.map(|shape| Job::Jpeg { sampling, shape }).into(),
            max_scale: 0,
        });
    }
    let mut prepared = jpeg::PreparedSampling::new(reference, sampling)?;
    let mut max_scale = 0;
    let mut candidates = Vec::new();
    let mut rejected = Vec::new();
    let mut detailed = None;
    let pixels = u64::from(reference.pixels.width()) * u64::from(reference.pixels.height());
    // At scale 1 all shapes use the same all-one tables, including rejection.
    let mut finest_score = None;
    for shape in SHAPES {
        let Some(c) = probe_shape(
            reference,
            analysis,
            strength,
            &mut prepared,
            shape,
            detailed,
            &mut finest_score,
        )?
        else {
            rejected.push(Job::Jpeg { sampling, shape });
            continue;
        };

        if let Parameters::Jpeg {
            quantization_scale, ..
        } = c.parameters
        {
            max_scale = max_scale.max(quantization_scale);
            if shape == Shape::Detail
                && reference.source_format == "jpeg"
                && strength.percent() == DEFAULT_STRENGTH
                && (20..=60).contains(&quantization_scale)
                && (45_000..=1_000_000).contains(&pixels)
            {
                detailed = Some(quantization_scale)
            }
        }
        candidates.push(c);
    }
    Ok(SamplingProbe {
        prepared: Some(prepared),
        candidates,
        rejected,
        max_scale,
    })
}

fn probe_shape(
    reference: &Reference,
    analysis: &Analysis,
    strength: Strength,
    prepared: &mut jpeg::PreparedSampling,
    shape: Shape,
    detailed: Option<u16>,
    finest_score: &mut Option<Option<Score>>,
) -> Result<Option<Candidate>, Error> {
    let limits = strength.limits();

    // A different table shape must be competitive with the already
    // accepted detail candidate. Probe the optimistic crossover first.
    let mut crossover_score = None;
    if let Some(scale) = detailed
        && let Some(probe) = jpeg::crossover(prepared, analysis, shape, scale)
    {
        let Some(score) =
            jpeg::score_prepared(prepared, reference, analysis, shape, probe, limits)?
                .filter(|s| limits.accepts(s))
        else {
            return Ok(None);
        };
        crossover_score = Some((probe, score));
    }
    crate::jpeg_search::run_prepared(
        prepared,
        strength,
        |p, scale| {
            if let Some((probe, score)) = &crossover_score
                && scale == *probe
            {
                return Ok(Some(score.clone()));
            }
            if scale == 1
                && let Some(score) = &*finest_score
            {
                return Ok(score.clone());
            }
            let score = jpeg::score_prepared(p, reference, analysis, shape, scale, limits)?;
            if scale == 1 {
                *finest_score = Some(score.clone());
            }
            Ok(score)
        },
        |p, scale, score| jpeg::encode_prepared(p, reference, analysis, shape, scale, score),
    )
}
