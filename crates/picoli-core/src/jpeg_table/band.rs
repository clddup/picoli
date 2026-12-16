//! Rate-constrained chroma reallocation. Keep DC, luma and sampling untouched.
use super::{
    Analysis, Candidate, Error, Parameters, Reference, Strength,
    coefficient_io::{self, Coding},
    resources,
};
use jpeg_encoder::{ChromaSubsamplingMethod, PreparedFdct, SamplingFactor};
use zune_jpeg::QuantizedCoefficients;

#[derive(Clone, Copy, Default)]
struct Point {
    q: i32,
    threshold: i32,
    dist: f64,
    bits: f64,
}

// Use both chroma planes to fit the shared DQT. Each histogram bin stores
// count and activity-weighted count, indexed by 8x absolute FDCT magnitude.
fn allocate(
    fdct: &PreparedFdct,
    frame: &QuantizedCoefficients,
    sampling: u16,
) -> Option<[Point; 64]> {
    let old = &frame.components[1].quantization_table;
    let fine = sampling == 444 && old[0] <= 4;
    // Limit distortion relative to the current AC error, the DQT step
    // relative to its old value, and the zero interval in eighths of a step.
    // Fine 444 needs tighter error control to protect local color detail.
    let (ratio, cap, z, attenuation) = if fine {
        (0.62, 24, 7, 0.)
    } else if sampling == 420 {
        (0.92, 25, 7, 0.3)
    } else {
        (0.92, 26, 6, 0.45)
    };
    let raw = fdct.components[1..]
        .iter()
        .flat_map(|c| &c.blocks)
        .collect::<Vec<_>>();
    let half = raw.len() / 2;
    if half == 0
        || frame.components[1..]
            .iter()
            .any(|c| c.coefficients.len() != half * 64)
    {
        return None;
    }
    let weights = raw
        .iter()
        .map(|r| {
            if fine {
                return 96i64;
            }
            let power = r.data[1..]
                .iter()
                .map(|v| i32::from(*v).abs().min(240))
                .sum::<i32>();
            i64::from(64 + 18000 / (power + 150))
        })
        .collect::<Vec<_>>();
    let eigen = [0., 0.152, 0.586, 1.235, 2., 2.765, 3.414, 3.848];
    let mut curves = Vec::with_capacity(63);
    let mut baseline = 0.;
    let total = raw.len() as f64;
    let mut bins = vec![[0i64; 2]; 16384];
    let mut hist = Vec::new();
    for f in 1..64 {
        let factor = 1. / (1. + attenuation * (eigen[f / 8] + eigen[f % 8]));
        let mut top = 0;
        let mut base = 0i64;
        for (i, r) in raw.iter().enumerate() {
            let v = i32::from(r.data[f]);
            let k = v.unsigned_abs() as usize;
            top = top.max(k);
            let w = weights[i];
            let bin = bins.get_mut(k)?;
            bin[0] += 1;
            bin[1] += w;
            let original = frame.components[1 + i / half].coefficients[i % half * 64 + f];
            base += w * (i64::from(v) - 8 * i64::from(old[f]) * i64::from(original)).pow(2);
        }
        baseline += base as f64 * factor;
        hist.clear();
        for (k, b) in bins[..=top].iter_mut().enumerate() {
            if b[0] != 0 {
                hist.push((k as i32, *b));
                *b = [0; 2]
            }
        }
        let mut curve = Vec::with_capacity(208);
        for q in 2..=(i32::from(old[f]) * cap / 10).min(52) {
            let step = q * 8;
            let mut cats = [0i64; 16];
            let mut err = 0i64;
            let mut next = 0;
            for &(v, [count, w]) in &hist {
                let mag = (v + step / 2) / step;
                let k = (32 - mag.leading_zeros()) as usize;
                cats[k] += count;
                err += w * i64::from(v - step * mag).pow(2);
            }
            let rate = |k: usize, n: i64| {
                if n > 0 {
                    n as f64 * (k as f64 + (total / n as f64).log2())
                } else {
                    0.
                }
            };
            let bits = cats
                .iter()
                .enumerate()
                .skip(2)
                .map(|(k, &n)| rate(k, n))
                .sum::<f64>();
            // Moving the zero boundary only changes categories 0 and 1.
            for level in 4..=z {
                let threshold = level * q;
                let before = cats[0];
                while next < hist.len() && hist[next].0 < threshold {
                    let (v, [count, w]) = hist[next];
                    next += 1;
                    if v >= 4 * q {
                        cats[0] += count;
                        cats[1] -= count;
                        err += w * i64::from(2 * v * step - step * step);
                    }
                }
                if level != 4 && before == cats[0] {
                    continue;
                }
                curve.push(Point {
                    q,
                    threshold,
                    dist: err as f64 * factor,
                    bits: bits + rate(0, cats[0]) + rate(1, cats[1]),
                });
            }
        }
        if curve.is_empty() {
            return None;
        }
        curves.push(curve);
    }
    // Find a shared rate penalty. The actual file still has to win on
    // bytes and decoded loss; the histogram is not an admission test.
    let mut low = 0.;
    let mut high = 1e7;
    let mut out = None;
    for _ in 0..24 {
        let lambda = (low + high) * 0.5;
        let mut sol = [Point::default(); 64];
        let mut dist = 0.;
        for (slot, curve) in sol[1..].iter_mut().zip(&curves) {
            let mut best = f64::MAX;
            for &p in curve {
                let cost = p.dist + p.bits * lambda;
                if cost < best {
                    best = cost;
                    *slot = p
                }
            }
            dist += slot.dist;
        }
        if dist <= baseline * ratio {
            out = Some(sol);
            low = lambda
        } else {
            high = lambda
        }
    }
    out
}
pub(super) fn tune(
    r: &Reference,
    sampling: u16,
    frame: &mut QuantizedCoefficients,
) -> Option<usize> {
    let factor = match sampling {
        444 => SamplingFactor::R_4_4_4,
        422 => SamplingFactor::R_4_2_2,
        420 => SamplingFactor::R_4_2_0,
        _ => return None,
    };
    let fdct = PreparedFdct::new(
        r.pixels.as_raw(),
        frame.width as u16,
        frame.height as u16,
        factor,
        ChromaSubsamplingMethod::Average,
    )
    .ok()?;
    let table = allocate(&fdct, frame, sampling)?;
    let mut changed = 0;
    for (c, raw) in frame.components[1..].iter_mut().zip(&fdct.components[1..]) {
        for (q, p) in c.quantization_table[1..].iter_mut().zip(&table[1..]) {
            *q = p.q as u16;
        }
        for (dst, r) in c.coefficients.chunks_exact_mut(64).zip(&raw.blocks) {
            for f in 1..64 {
                let p = table[f];
                let a = i32::from(r.data[f]);
                let v = a.abs();
                let x = if v < p.threshold {
                    0
                } else {
                    ((v + 4 * p.q) / (8 * p.q) * a.signum()) as i16
                };
                changed += usize::from(dst[f] != x);
                dst[f] = x;
            }
        }
    }
    Some(changed)
}
pub(super) fn try_band(
    source: &[u8],
    r: &Reference,
    a: &Analysis,
    cs: &mut Vec<Candidate>,
    strength: Strength,
    sampling: u16,
    mut frame: QuantizedCoefficients,
) -> Result<(), Error> {
    let Some(current) = super::quality::best(cs.iter(), strength) else {
        return Ok(());
    };
    let n = frame.width * frame.height;
    if !(45000..=1000000).contains(&n)
        || frame.width.min(frame.height) < 96
        || strength.percent() != crate::quality::DEFAULT_STRENGTH
        || !(3..=10).contains(&frame.components[1].quantization_table[0])
    {
        return Ok(());
    }
    // Reuse the larger coupled-pass reservation for temporary FDCT planes,
    // histograms and rate curves. Release them before encoding.
    let Some(admit) = resources::preflight_coupled(source, r, a, cs, current, sampling) else {
        return Ok(());
    };
    let (cuts, control) = match &current.parameters {
        Parameters::JpegSuccessiveLuma { bits, control } => {
            (if *bits == 2 { [10, 42] } else { [3, 21] }, control)
        }
        Parameters::JpegSplitLuma { cuts, control } => (*cuts, control),
        _ => return Ok(()),
    };
    let Some(commits) = tune(r, sampling, &mut frame) else {
        return Ok(());
    };
    let coding = Coding {
        scans: 4,
        eob_runs: true,
        scan_huffman: true,
    };
    let Some((data, bits)) =
        coefficient_io::serialize_layout(r, &frame, coding, admit.output_limit, Some(cuts))?
    else {
        return Ok(());
    };
    drop(frame);
    if data.len() >= current.bytes {
        return Ok(());
    }
    let decoded = crate::decode_with_budget(&data, a.memory_budget_bytes)?;
    if decoded.pixels.dimensions() != r.pixels.dimensions() || decoded.alpha != r.alpha {
        return Err(Error::Encoding(
            "JPEG chroma allocation changed geometry".into(),
        ));
    }
    let score = a.score(&decoded.pixels)?;
    if !strength.limits().accepts(&score) || score.loss > current.score.loss {
        return Ok(());
    }
    let control = Box::new(Parameters::JpegChromaRefined {
        control: control.clone(),
        policy: "chroma_ac_allocation",
        commits,
        compensated_commits: 0,
    });
    let parameters = if bits == 0 {
        Parameters::JpegSplitLuma { control, cuts }
    } else {
        Parameters::JpegSuccessiveLuma { control, bits }
    };
    cs.push(Candidate {
        id: format!("{}-color", current.id),
        parameters,
        bytes: data.len(),
        data,
        score,
    });
    Ok(())
}
