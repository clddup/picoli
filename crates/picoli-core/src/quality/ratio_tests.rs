//! Opt-in full-grid diagnostic. Input paths are supplied locally, never embedded.
use super::*;

#[test]
#[ignore = "local predictive-step diagnostic; set PICOLI_RATIO_INPUT/STRENGTH"]
fn inspect_predictive_steps() {
    let source = std::fs::read(std::env::var("PICOLI_RATIO_INPUT").unwrap()).unwrap();
    let budget = crate::compression_memory_plan(&source)
        .unwrap()
        .budget_bytes()
        .unwrap();
    let reference = crate::decode_with_budget(&source, budget).unwrap();
    let analysis = Analysis::for_reference(&reference, budget).unwrap();
    let strength = Strength::new(
        std::env::var("PICOLI_RATIO_STRENGTH")
            .unwrap_or("50".into())
            .parse()
            .unwrap(),
    )
    .unwrap();
    for step in std::iter::once(1).chain(predictive::STEPS) {
        let start = std::time::Instant::now();
        let Some(mut candidate) = predictive::candidate(&reference, &analysis, step, |score| {
            strength.limits().accepts(score)
        })
        .unwrap() else {
            eprintln!("STEP step={step} rejected");
            continue;
        };
        preserve_png_density(&source, &mut candidate).unwrap();
        let raw = candidate.bytes;
        let mut candidates = vec![candidate];
        finish_png_candidates(&source, &reference, &analysis, &mut candidates, strength).unwrap();
        let winner = best(candidates.iter(), strength).unwrap();
        eprintln!(
            "STEP step={step} raw={raw} packed={} elapsed_ms={:.1}",
            winner.bytes,
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
}

fn preserved_case(with_alpha: bool) -> (Vec<u8>, Reference, Analysis, Vec<Candidate>) {
    let reference = Reference {
        pixels: image::RgbImage::from_fn(96, 64, |x, y| {
            image::Rgb([(x * 2) as u8, (y * 3) as u8, (x + y) as u8])
        }),
        alpha: with_alpha.then(|| {
            image::GrayImage::from_fn(96, 64, |x, _| {
                image::Luma([if x % 3 == 0 { 0 } else { 128 }])
            })
        }),
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let mut raw = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut raw, 96, 64);
        encoder.set_color(if with_alpha {
            png::ColorType::Rgba
        } else {
            png::ColorType::Rgb
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_filter(png::Filter::NoFilter);
        encoder.set_deflate_compression(png::DeflateCompression::Level(0));
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: 3780,
            yppu: 3780,
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder.write_header().unwrap();
        let pixels: Vec<_> = reference
            .pixels
            .pixels()
            .enumerate()
            .flat_map(|(i, p)| {
                let mut values = p.0.to_vec();
                if let Some(alpha) = &reference.alpha {
                    values.push(alpha.as_raw()[i]);
                }
                values
            })
            .collect();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
    }
    let mut source =
        crate::png_deflate::candidate_with_level(&raw, crate::resources::DEFAULT_MEMORY_BYTES, 12)
            .unwrap()
            .unwrap()
            .data;
    // Legal empty contiguous IDAT chunks tune source length between the raw
    // intermediate and final pack, without changing pixels or display metadata.
    let mut empty = Vec::from([0u8; 4]);
    empty.extend_from_slice(b"IDAT");
    empty.extend_from_slice(&crc32fast::hash(b"IDAT").to_be_bytes());
    let count = (raw.len() - 12 - source.len()) / empty.len();
    let mut idat = 8;
    while &source[idat + 4..idat + 8] != b"IDAT" {
        idat += 12 + u32::from_be_bytes(source[idat..idat + 4].try_into().unwrap()) as usize;
    }
    source.splice(idat..idat, empty.repeat(count));
    let decoded = crate::decode_baseline(&source).unwrap();
    assert_eq!(decoded.pixels, reference.pixels);
    assert_eq!(decoded.alpha, reference.alpha);
    let analysis =
        Analysis::for_reference(&decoded, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    assert!(raw.len() > source.len() && raw.len() <= source.len() + source.len() / 4);
    let candidate = Candidate {
        id: "unfinished-control".into(),
        parameters: if with_alpha {
            Parameters::PngLossless
        } else {
            Parameters::PngPredictive {
                step: 1,
                filter: "none",
            }
        },
        bytes: raw.len(),
        data: raw,
        score: analysis.score(&decoded.pixels).unwrap(),
    };
    let original = original(&decoded, &analysis, &source).unwrap();
    (source, decoded, analysis, vec![original, candidate])
}

#[test]
fn shared_png_finishing_matches_existing_single_winner_stages() {
    for with_alpha in [false, true] {
        let (source, reference, analysis, mut candidates) = preserved_case(with_alpha);
        let (_, _, _, mut expected) = preserved_case(with_alpha);
        let strength = Strength::default();
        let prefix: Vec<_> = candidates
            .iter()
            .map(|c| (c.id.clone(), c.bytes, c.data.clone()))
            .collect();
        // Explicit pre-experiment stage order is the oracle. Do not introduce a
        // second palette search or finish another losing candidate afterwards.
        refine_png_candidates(&source, &mut expected, strength).unwrap();
        refine_png_rate_candidates(&source, &reference, &analysis, &mut expected, strength)
            .unwrap();
        refine_png_deflate_fast(&source, &reference, &analysis, &mut expected, strength).unwrap();
        finish_png_candidates(&source, &reference, &analysis, &mut candidates, strength).unwrap();
        assert_eq!(candidates.len(), expected.len());
        for (actual, expected) in candidates.iter().zip(&expected) {
            assert_eq!(actual.id, expected.id);
            assert_eq!(actual.bytes, expected.bytes);
            assert_eq!(actual.data, expected.data);
            assert_eq!(
                format!("{:?}", actual.parameters),
                format!("{:?}", expected.parameters)
            );
            for (actual, expected) in [
                (
                    actual.score.weighted_pixel_error,
                    expected.score.weighted_pixel_error,
                ),
                (
                    actual.score.weighted_edge_error,
                    expected.score.weighted_edge_error,
                ),
                (
                    actual.score.worst_tile_error,
                    expected.score.worst_tile_error,
                ),
                (actual.score.loss, expected.score.loss),
            ] {
                assert_eq!(actual.to_bits(), expected.to_bits());
            }
        }
        for (candidate, (id, bytes, data)) in candidates.iter().zip(prefix) {
            assert_eq!(candidate.id, id);
            assert_eq!(candidate.bytes, bytes);
            assert_eq!(candidate.data, data);
        }
        let winner = best(candidates.iter(), strength).unwrap();
        assert!(winner.bytes <= source.len());
        let decoded = crate::decode_baseline(&winner.data).unwrap();
        assert_eq!(decoded.pixels, reference.pixels);
        assert_eq!(decoded.alpha, reference.alpha);
        let info = png::Decoder::new(std::io::Cursor::new(&winner.data))
            .read_info()
            .unwrap();
        assert_eq!(info.info().pixel_dims.unwrap().xppu, 3780);
        assert_eq!(info.info().pixel_dims.unwrap().yppu, 3780);
        verify_transparency(
            &reference,
            &winner.data,
            crate::resources::DEFAULT_MEMORY_BYTES,
        )
        .unwrap();
    }
}

#[test]
fn shared_png_finishing_skips_zero_strength_and_other_formats() {
    for png in [false, true] {
        let (source, mut reference, analysis, mut candidates) = preserved_case(false);
        let strength = if png {
            Strength::new(0).unwrap()
        } else {
            reference.source_format = "jpeg";
            Strength::default()
        };
        let before: Vec<_> = candidates
            .iter()
            .map(|c| (c.id.clone(), c.bytes, c.data.clone()))
            .collect();
        finish_png_candidates(&source, &reference, &analysis, &mut candidates, strength).unwrap();
        let after: Vec<_> = candidates
            .iter()
            .map(|c| (c.id.clone(), c.bytes, c.data.clone()))
            .collect();
        assert_eq!(before, after);
    }
}

#[test]
#[ignore = "local PNG deflate tradeoff diagnostic; set PICOLI_RATIO_INPUT/STRENGTH"]
fn compare_packing_levels() {
    let source = std::fs::read(std::env::var("PICOLI_RATIO_INPUT").unwrap()).unwrap();
    let budget = crate::compression_memory_plan(&source)
        .unwrap()
        .budget_bytes()
        .unwrap();
    let strength = Strength::new(
        std::env::var("PICOLI_RATIO_STRENGTH")
            .unwrap_or("50".into())
            .parse()
            .unwrap(),
    )
    .unwrap();
    let control = compress_with_budget(&source, strength, budget).unwrap();
    let decoded = crate::decode_with_budget(&control.data, budget).unwrap();
    for level in [10, 11, 12] {
        let start = std::time::Instant::now();
        let trial = crate::png_deflate::candidate_with_level(&control.data, budget, level)
            .unwrap()
            .unwrap();
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        crate::png_rate::verify_current(&decoded, &trial.data, budget).unwrap();
        eprintln!(
            "PACK level={level} bytes={} elapsed_ms={ms:.1}",
            trial.data.len()
        );
    }
}

#[test]
#[ignore = "local full-grid ratio diagnostic; set PICOLI_RATIO_INPUT and optional PICOLI_RATIO_COLORS/STRENGTH"]
fn inspect_palette_grid() {
    let path = std::env::var("PICOLI_RATIO_INPUT").expect("PICOLI_RATIO_INPUT is required");
    let source = std::fs::read(path).unwrap();
    let budget = crate::compression_memory_plan(&source)
        .unwrap()
        .budget_bytes()
        .unwrap();
    let reference = crate::decode_with_budget(&source, budget).unwrap();
    let analysis = Analysis::for_reference(&reference, budget).unwrap();
    let strength = Strength::new(
        std::env::var("PICOLI_RATIO_STRENGTH")
            .unwrap_or("95".into())
            .parse()
            .unwrap(),
    )
    .unwrap();
    let hist = palette::Histogram::new(&reference, &analysis);
    let colors = std::env::var("PICOLI_RATIO_COLORS").unwrap_or("256,16,12".into());
    let coherences: Vec<u32> = std::env::var("PICOLI_RATIO_COHERENCES")
        .unwrap_or("0,64,256,1024,2048,4096,8192".into())
        .split(',')
        .map(|n| n.parse().unwrap())
        .collect();
    let modes: &[bool] = match std::env::var("PICOLI_RATIO_MAPPING").as_deref() {
        Ok("exact") => &[true],
        Ok("approx") => &[false],
        _ => &[false, true],
    };
    for count in colors.split(',').map(|n| n.parse::<usize>().unwrap()) {
        let palette = palette::train_from_histogram(&hist, count);
        for &exact in modes {
            let mut mapper = palette::Mapper::with_histogram(&reference, &hist, &palette, exact);
            let opaque = if reference.alpha.is_none() {
                crate::analysis::opaque::OpaqueContext::new(&analysis, strength.limits())
            } else {
                None
            };
            for &coherence in &coherences {
                let started = std::time::Instant::now();
                let (indices, reconstructed, score) = if let Some(context) = &opaque {
                    let Some((indices, score)) =
                        mapper.map_scored_indices(&reference, &analysis, coherence, None, context)
                    else {
                        eprintln!(
                            "GRID colors={count} exact={exact} coherence={coherence} rejected"
                        );
                        continue;
                    };
                    (indices, None, score)
                } else {
                    let (indices, mapped) = mapper.map(&reference, &analysis, coherence);
                    let Some(score) = analysis
                        .score_with_limits(&mapped, strength.limits())
                        .unwrap()
                    else {
                        continue;
                    };
                    (indices, Some(mapped), score)
                };
                let (data, filter) = palette::encode_for_reference_with(
                    &reference,
                    &indices,
                    &palette,
                    reconstructed.as_ref(),
                    false,
                )
                .unwrap();
                let mut candidate = Candidate {
                    id: format!("grid-{count}-{exact}-{coherence}"),
                    parameters: Parameters::Png {
                        colors: palette.len(),
                        coherence,
                        filter,
                        mapping: if exact {
                            "exact_cell_bounds"
                        } else {
                            "cell_two_nearest"
                        },
                        palette_order: "as_generated",
                    },
                    bytes: data.len(),
                    data,
                    score,
                };
                preserve_png_density(&source, &mut candidate).unwrap();
                let raw = candidate.bytes;
                let mut candidates = vec![candidate];
                refine_png_candidates(&source, &mut candidates, strength).unwrap();
                refine_png_deflate_fast(&source, &reference, &analysis, &mut candidates, strength)
                    .unwrap();
                let winner = best(candidates.iter(), strength).unwrap();
                let decoded = crate::decode_with_budget(&winner.data, budget).unwrap();
                assert!(
                    strength
                        .limits()
                        .accepts(&analysis.score(&decoded.pixels).unwrap())
                );
                verify_transparency(&reference, &winner.data, budget).unwrap();
                eprintln!(
                    "GRID colors={count} exact={exact} coherence={coherence} raw={raw} packed={} elapsed_ms={:.1}",
                    winner.bytes,
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
    }
}
