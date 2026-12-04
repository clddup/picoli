//! Local ratio/search diagnostic. No images leave the device and no files are written.
//! `cargo run --release -p picoli-cli --example ratio_probe -- production|profiles STRENGTH INPUT...`
//! Profiles expands the PNG job set using the same quality limits and fast finishers;
//! it is a diagnostic, NOT an exhaustive codec oracle or the old production policy.
use picoli_core::{
    Error, Reference,
    analysis::{Analysis, Score},
    optimize::{Candidate, Job},
    quality::{self, Strength},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, fs, time::Instant};

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn verify(source: &[u8], output: &[u8], strength: Strength, budget: u64) -> Result<Score, Error> {
    let reference = picoli_core::decode_with_budget(source, budget)?;
    let analysis = Analysis::for_reference(&reference, budget)?;
    let decoded = picoli_core::decode_with_budget(output, budget)?;
    let score = analysis.score(&decoded.pixels)?;
    assert!(strength.limits().accepts(&score));
    assert_eq!(reference.source_format, decoded.source_format);
    assert_eq!(reference.pixels.dimensions(), decoded.pixels.dimensions());
    assert!(output.len() <= source.len());
    quality::verify_transparency(&reference, output, budget)?;
    Ok(score)
}

fn finish_png(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidate: Candidate,
    strength: Strength,
) -> Result<Candidate, Error> {
    let mut candidates = vec![candidate];
    quality::refine_png_candidates(source, &mut candidates, strength)?;
    let pixels = u64::from(reference.pixels.width()) * u64::from(reference.pixels.height());
    if pixels <= 300_000 {
        quality::refine_png_rate_candidates(
            source,
            reference,
            analysis,
            &mut candidates,
            strength,
        )?;
    }
    quality::refine_png_deflate_fast(source, reference, analysis, &mut candidates, strength)?;
    let selected = quality::best(candidates.iter(), strength)
        .ok_or(Error::Argument("no candidate meets error bounds"))?;
    let index = candidates
        .iter()
        .position(|c| std::ptr::eq(c, selected))
        .unwrap();
    Ok(candidates.swap_remove(index))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() < 3 || !matches!(args[0].as_str(), "production" | "profiles" | "verify") {
        return Err("usage: ratio_probe production|profiles STRENGTH INPUT...; verify STRENGTH INPUT OUTPUT".into());
    }
    let strength = Strength::new(args[1].parse()?)?;
    if args[0] == "verify" {
        if args.len() != 4 {
            return Err("verify requires one input and one output".into());
        }
        let source = fs::read(&args[2])?;
        let output = fs::read(&args[3])?;
        let plan = picoli_core::compression_memory_plan(&source)?;
        let budget = plan.budget_bytes().ok_or("memory plan overflow")?;
        let score = verify(&source, &output, strength, budget)?;
        println!(
            "{}",
            json!({"kind":"verified", "path":args[2], "output_path":args[3],
            "strength": strength.percent(), "input_sha256":sha256(&source), "output_sha256":sha256(&output),
            "input_bytes":source.len(), "output_bytes":output.len(), "encoded_score":score, "limits":strength.limits()})
        );
        return Ok(());
    }
    for path in &args[2..] {
        let source = fs::read(path)?;
        let plan = picoli_core::compression_memory_plan(&source)?;
        let budget = plan.budget_bytes().ok_or("memory plan overflow")?;
        if args[0] == "production" {
            let start = Instant::now();
            let candidate = quality::compress_with_budget(&source, strength, budget)?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            // Full encoded-result scoring is deliberately OUTSIDE the timed call.
            let actual_score = verify(&source, &candidate.data, strength, budget)?;
            println!(
                "{}",
                json!({
                    "kind": "production", "path": path, "strength": strength.percent(),
                    "input_bytes": source.len(), "output_bytes": candidate.bytes,
                    "width": plan.width, "height": plan.height, "format": plan.format,
                    "input_sha256": sha256(&source),
                    "output_sha256": sha256(&candidate.data),
                    "elapsed_ms": elapsed_ms, "id": candidate.id, "parameters": candidate.parameters,
                    "encoded_score": actual_score, "limits": strength.limits(),
                })
            );
        } else {
            if plan.format != "png" {
                return Err("profiles requires a PNG".into());
            }
            let reference = picoli_core::decode_with_budget(&source, budget)?;
            let analysis = Analysis::for_reference(&reference, budget)?;
            let jobs = [Job::PngLossless, Job::PngPredictive]
                .into_iter()
                .chain([256, 128, 64, 32, 16, 12, 8, 6, 5, 4].map(|colors| Job::Png { colors }));
            for job in jobs {
                let start = Instant::now();
                let result = quality::run_job(&reference, &analysis, job, strength)?;
                if let Some(mut candidate) = result {
                    quality::preserve_png_density(&source, &mut candidate)?;
                    let before_bytes = candidate.bytes;
                    let candidate =
                        finish_png(&source, &reference, &analysis, candidate, strength)?;
                    println!(
                        "{}",
                        json!({
                            "kind": "profile", "path": path, "strength": strength.percent(),
                            "job": format!("{job:?}"), "before_bytes": before_bytes,
                            "output_bytes": candidate.bytes, "id": candidate.id,
                            "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
                            "parameters": candidate.parameters, "score": candidate.score,
                        })
                    );
                } else {
                    println!(
                        "{}",
                        json!({
                            "kind": "profile", "path": path, "strength": strength.percent(),
                            "job": format!("{job:?}"), "rejected": true,
                            "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
                        })
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};

    fn png(pixels: &RgbaImage, compression: image::codecs::png::CompressionType) -> Vec<u8> {
        let mut data = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut data,
            compression,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            ExtendedColorType::Rgba8,
        )
        .unwrap();
        data
    }

    #[test]
    fn zero_strength_verifies_reencoded_identical_samples() {
        let pixels = RgbaImage::from_pixel(16, 16, Rgba([12, 34, 56, 0]));
        let source = png(&pixels, image::codecs::png::CompressionType::Uncompressed);
        let output = png(&pixels, image::codecs::png::CompressionType::Best);
        assert!(output.len() < source.len());
        verify(
            &source,
            &output,
            Strength::new(0).unwrap(),
            64 * 1024 * 1024,
        )
        .unwrap();
    }

    #[test]
    fn zero_strength_accepts_low_alpha_rgb_changes_within_score_limits() {
        let pixels = RgbaImage::from_pixel(16, 16, Rgba([10, 20, 30, 1]));
        let source = png(&pixels, image::codecs::png::CompressionType::Uncompressed);
        let changed = RgbaImage::from_pixel(16, 16, Rgba([11, 20, 30, 1]));
        let output = png(&changed, image::codecs::png::CompressionType::Best);
        assert_ne!(pixels, changed);
        verify(
            &source,
            &output,
            Strength::new(0).unwrap(),
            64 * 1024 * 1024,
        )
        .unwrap();
    }

    #[test]
    #[should_panic]
    fn zero_strength_verification_rejects_changed_hidden_rgb() {
        let pixels = RgbaImage::from_pixel(16, 16, Rgba([12, 34, 56, 0]));
        let source = png(&pixels, image::codecs::png::CompressionType::Uncompressed);
        let changed = RgbaImage::from_pixel(16, 16, Rgba([13, 34, 56, 0]));
        let output = png(&changed, image::codecs::png::CompressionType::Best);
        verify(
            &source,
            &output,
            Strength::new(0).unwrap(),
            64 * 1024 * 1024,
        )
        .unwrap();
    }
}
