//! Reuse one sampling's FDCT across quality probes and final scan layouts.
use super::{
    Analysis, Candidate, ChromaSubsamplingMethod, Encoder, Entropy, Error, Parameters, Reference,
    SamplingFactor, Shape, candidate_bounded, encode_entropy, tables,
};
use crate::{analysis::opaque::OpaqueContext, quality::Strength};

pub(crate) struct PreparedSampling {
    pub(crate) sampling: u16,
    fdct: jpeg_encoder::PreparedFdct,
    reconstructor: zune_jpeg::StreamReconstructor,
    coeffs: [Vec<i16>; 3],
    last_quantized: Option<(Shape, u16)>,
}

impl PreparedSampling {
    pub(crate) fn new(reference: &Reference, sampling: u16) -> Result<Self, Error> {
        let height = u16::try_from(reference.pixels.height())
            .map_err(|_| Error::Limit("JPEG height exceeds 65535"))?;
        Self::rows(reference, sampling, height)
    }

    fn rows(reference: &Reference, sampling: u16, height: u16) -> Result<Self, Error> {
        if reference.alpha.is_some() {
            return Err(Error::Unsupported(
                "JPEG cannot preserve transparency without an explicit matte",
            ));
        }
        let width = u16::try_from(reference.pixels.width())
            .map_err(|_| Error::Limit("JPEG width exceeds 65535"))?;
        let factor = match sampling {
            444 => SamplingFactor::R_4_4_4,
            422 => SamplingFactor::R_4_2_2,
            420 => SamplingFactor::R_4_2_0,
            _ => return Err(Error::Argument("JPEG sampling must be 444/422/420")),
        };
        let fdct = jpeg_encoder::PreparedFdct::new(
            reference.pixels.as_raw(),
            width,
            height,
            factor,
            ChromaSubsamplingMethod::Average,
        )
        .map_err(|e| Error::Encoding(e.to_string()))?;
        let reconstructor = zune_jpeg::StreamReconstructor::new(
            fdct.width,
            fdct.height,
            fdct.h_max as u8,
            fdct.v_max as u8,
        )
        .map_err(|e| Error::InvalidJpeg(e.to_string()))?;
        let coeffs = fdct.allocate_coeffs();
        Ok(Self {
            sampling,
            fdct,
            reconstructor,
            coeffs,
            last_quantized: None,
        })
    }

    fn reconstruct(
        &mut self,
        tables: &([u16; 64], [u16; 64]),
        consume: impl FnMut(&[u8]) -> bool,
    ) -> Result<bool, Error> {
        let (luma, chroma) = tables;
        let quantizers = jpeg_encoder::PreparedQuantizers::new(luma, chroma);
        self.last_quantized = None;
        self.reconstructor
            .reconstruct_rows(
                luma,
                chroma,
                &mut self.coeffs,
                |row, coeffs| self.fdct.quantize_mcu_row(row, &quantizers, coeffs),
                consume,
            )
            .map_err(|e| Error::InvalidJpeg(e.to_string()))
    }

    fn ensure_quantized(
        &mut self,
        analysis: &Analysis,
        shape: Shape,
        scale: u16,
    ) -> ([u16; 64], [u16; 64]) {
        let (luma, chroma) = tables(analysis, shape, scale);
        if self.last_quantized != Some((shape, scale)) {
            self.fdct.quantize_into(&luma, &chroma, &mut self.coeffs);
            self.last_quantized = Some((shape, scale));
        }
        (luma, chroma)
    }
}

/// Prove rejection of scale 1 before paying for a full-frame FDCT.
pub(crate) fn rejects_finest(
    reference: &Reference,
    analysis: &Analysis,
    strength: Strength,
    sampling: u16,
) -> Result<bool, Error> {
    // Avoid a second transform for short images or loose budgets.
    if !(128..=65535).contains(&reference.pixels.height()) || strength.percent() > 30 {
        return Ok(false);
    }
    let Some(context) = OpaqueContext::new(analysis, strength.limits()) else {
        return Ok(false);
    };
    let mut scorer = context.start();
    let mut index = 0;
    let mut rejected = false;
    reconstruct_prefix(reference, analysis, sampling, |rgb| {
        rejected = !scorer.push_rgb_rows(index, rgb);
        index += rgb.len() / 3;
        !rejected
    })?;
    Ok(rejected)
}

fn reconstruct_prefix(
    reference: &Reference,
    analysis: &Analysis,
    sampling: u16,
    mut consume: impl FnMut(&[u8]) -> bool,
) -> Result<(), Error> {
    // Keep one extra MCU row for vertical chroma interpolation. Never
    // score the artificial bottom edge, or normalize by the prefix area.
    let height = if sampling == 420 { 32 } else { 16 };
    let mut p = PreparedSampling::rows(reference, sampling, height)?;
    let mut remaining = 16 * p.fdct.width as usize * 3;
    p.reconstruct(&tables(analysis, Shape::Detail, 1), |rgb| {
        let n = remaining.min(rgb.len());
        remaining -= n;
        consume(&rgb[..n]) && remaining != 0
    })?;
    Ok(())
}

pub(crate) fn score_prepared(
    prepared: &mut PreparedSampling,
    reference: &Reference,
    analysis: &Analysis,
    shape: Shape,
    scale: u16,
    limits: crate::quality::Limits,
) -> Result<Option<crate::analysis::Score>, Error> {
    let Some(context) = OpaqueContext::new(analysis, limits) else {
        return Ok(candidate_bounded(
            reference,
            analysis,
            shape,
            prepared.sampling,
            scale,
            limits,
        )?
        .map(|c| c.score));
    };
    let mut scorer = context.start();
    let mut pixel_index = 0;
    let accepted = prepared.reconstruct(&tables(analysis, shape, scale), |rgb| {
        if !scorer.push_rgb_rows(pixel_index, rgb) {
            return false;
        }
        pixel_index += rgb.len() / 3;
        true
    })?;
    if !accepted {
        return Ok(None);
    }
    prepared.last_quantized = Some((shape, scale));
    let score = scorer.finish();
    debug_assert_eq!(
        pixel_index,
        usize::from(prepared.fdct.width) * usize::from(prepared.fdct.height)
    );
    Ok(Some(score))
}

pub(crate) fn encode_prepared(
    prepared: &mut PreparedSampling,
    reference: &Reference,
    analysis: &Analysis,
    shape: Shape,
    scale: u16,
    score: crate::analysis::Score,
) -> Result<Candidate, Error> {
    let data = encode_entropy_prepared(
        prepared,
        reference,
        analysis,
        shape,
        scale,
        4,
        Entropy::IndependentBlocks,
    )?;
    Ok(Candidate {
        id: format!("jpeg-{shape:?}-{}-scale{scale}", prepared.sampling),
        bytes: data.len(),
        data,
        score,
        parameters: Parameters::Jpeg {
            shape,
            sampling: prepared.sampling,
            quantization_scale: scale,
            scans_per_component: 4,
            eob_runs: false,
            scan_huffman: false,
            coefficient_rdo_lambda: 0,
            quantization_margin_percent: 100,
            coefficient_rdo_sampling_weights: false,
        },
    })
}

pub(crate) fn encode_entropy_prepared(
    prepared: &mut PreparedSampling,
    reference: &Reference,
    analysis: &Analysis,
    shape: Shape,
    scale: u16,
    scans: u8,
    entropy: Entropy,
) -> Result<Vec<u8>, Error> {
    if reference.alpha.is_some() {
        return Err(Error::Unsupported(
            "JPEG cannot preserve transparency without an explicit matte",
        ));
    }
    if !matches!(scans, 2 | 4) {
        return Err(Error::Argument("JPEG finishing scans must be 2/4"));
    }
    let (luma, chroma) = prepared.ensure_quantized(analysis, shape, scale);
    let components = [0, 1, 2].map(|i| {
        let plane = &prepared.fdct.components[i];
        jpeg_encoder::QuantizedComponent {
            horizontal_sampling_factor: plane.h_sample,
            vertical_sampling_factor: plane.v_sample,
            quantization_table: if i == 0 { &luma } else { &chroma },
            block_width: plane.block_width,
            block_height: plane.block_height,
            coefficients: &prepared.coeffs[i],
        }
    });
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 100);
    encoder.set_progressive_scans(scans);
    encoder.set_optimized_huffman_tables(true);
    encoder.set_progressive_eob_runs(!matches!(entropy, Entropy::IndependentBlocks));
    encoder.set_progressive_scan_huffman(matches!(entropy, Entropy::ScanHuffman));
    match encoder.encode_quantized(jpeg_encoder::QuantizedImage {
        width: prepared.fdct.width,
        height: prepared.fdct.height,
        color_type: jpeg_encoder::JpegColorType::Ycbcr,
        components: &components,
    }) {
        Ok(()) => reference.jpeg_metadata.attach(bytes),
        // Rare 8-bit DQT/category overflows fall back to the full encoder path.
        Err(_) => encode_entropy(
            reference,
            analysis,
            shape,
            prepared.sampling,
            scale,
            scans,
            entropy,
        ),
    }
}

#[cfg(test)]
pub(crate) fn candidate_prepared(
    prepared: &mut PreparedSampling,
    reference: &Reference,
    analysis: &Analysis,
    shape: Shape,
    scale: u16,
    limits: crate::quality::Limits,
) -> Result<Option<Candidate>, Error> {
    let Some(score) = score_prepared(prepared, reference, analysis, shape, scale, limits)? else {
        return Ok(None);
    };
    Ok(Some(encode_prepared(
        prepared, reference, analysis, shape, scale, score,
    )?))
}

/// Estimate the finest competing scale using regularly spaced FDCT samples.
/// This is advisory: use the original search for close calls and sparse images.
pub(crate) fn crossover(
    p: &PreparedSampling,
    a: &Analysis,
    shape: Shape,
    detail: u16,
) -> Option<u16> {
    let cost = |shape, scale| {
        let (y, c) = tables(a, shape, scale);
        let mut sum = 0u64;
        for (i, plane) in p.fdct.components.iter().enumerate() {
            let table = if i == 0 { &y } else { &c };
            let stride = plane.blocks.len().div_ceil(56).max(1);
            let mut bits = 0u64;
            for b in plane.blocks.iter().skip(stride / 2).step_by(stride) {
                for (&v, &q) in b.data[1..].iter().zip(&table[1..]) {
                    let step = u32::from(q) * 8;
                    let v = u32::from(v.unsigned_abs());
                    if v >= step / 2 {
                        bits += u64::from(3 + 2 * ((v + step / 2) / step).ilog2());
                    }
                }
            }
            sum += bits * stride as u64;
        }
        sum
    };
    let reference = cost(Shape::Detail, detail);
    if reference < 40000 {
        return None;
    }
    let mut lo = 1;
    let mut hi = detail * 2;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if cost(shape, mid) * 100 > reference * 107 {
            lo = mid
        } else {
            hi = mid
        }
    }
    (lo >= 4).then_some(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_rejection_uses_the_full_decoders_first_sixteen_rows() {
        for w in [1, 17, 129] {
            let reference = Reference {
                pixels: image::RgbImage::from_fn(w, 139, |x, y| {
                    image::Rgb([(x * 11 + y * 37) as u8, (x * y) as u8, (y * 71) as u8])
                }),
                source_format: "jpeg",
                alpha: None,
                jpeg_metadata: Default::default(),
            };
            let analysis = Analysis::new(&reference.pixels).unwrap();
            for sampling in [420, 422, 444] {
                let mut rgb = Vec::new();
                reconstruct_prefix(&reference, &analysis, sampling, |rows| {
                    rgb.extend_from_slice(rows);
                    true
                })
                .unwrap();
                let bytes = super::super::encode(&reference, &analysis, Shape::Detail, sampling, 1)
                    .unwrap();
                let decoded = crate::decode_baseline(&bytes).unwrap();
                assert_eq!(rgb, &decoded.pixels.as_raw()[..16 * 3 * w as usize]);
                assert!(
                    rejects_finest(&reference, &analysis, Strength::new(0).unwrap(), sampling)
                        .unwrap()
                );
                assert!(
                    !rejects_finest(&reference, &analysis, Strength::default(), sampling).unwrap()
                );
            }
        }
    }
}
