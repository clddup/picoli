//! PNG display metadata regressions, including the shared compression/packing path.
use super::*;

const DENSITY: [u8; 9] = [0, 0, 14, 196, 0, 0, 14, 196, 1];
const OTHER_DENSITY: [u8; 9] = [0, 0, 7, 98, 0, 0, 3, 177, 0];
const PALETTE: [[u8; 3]; 4] = [[32, 64, 96], [96, 128, 160], [160, 192, 224], [224, 32, 64]];
const ALPHA: [u8; 4] = [0, 96, 192, 255];

fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = (payload.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out.extend_from_slice(&crc32fast::hash(&out[4..]).to_be_bytes());
    out
}

fn chunks(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
    let mut found = Vec::new();
    let mut pos = 8;
    while pos < data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let end = pos + len + 12;
        let kind = data[pos + 4..pos + 8].try_into().unwrap();
        assert_eq!(
            crc32fast::hash(&data[pos + 4..end - 4]),
            u32::from_be_bytes(data[end - 4..end].try_into().unwrap())
        );
        found.push((kind, &data[pos..end]));
        pos = end;
    }
    found
}

fn of_kind<'a>(data: &'a [u8], kind: &[u8; 4]) -> Vec<&'a [u8]> {
    chunks(data)
        .into_iter()
        .filter_map(|(k, bytes)| (&k == kind).then_some(bytes))
        .collect()
}

// Stored DEFLATE makes a generated winner/packing improvement deterministic,
// without timing assertions or dependence on a particular encoder's heuristics.
fn fixture(color: u8, intent: Option<u8>, density: Option<[u8; 9]>) -> Vec<u8> {
    let (width, height) = (48u32, 40u32);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = width.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, color, 0, 0, 0]);
    out.extend(chunk(b"IHDR", &ihdr));
    if let Some(intent) = intent {
        out.extend(chunk(b"sRGB", &[intent]));
    }
    if color == 3 {
        out.extend(chunk(b"PLTE", &PALETTE.concat()));
        out.extend(chunk(b"tRNS", &ALPHA));
    }
    // pHYs is legal after PLTE; the copier must not stop at the palette.
    if let Some(density) = density {
        out.extend(chunk(b"pHYs", &density));
    }
    let mut rows = Vec::new();
    for y in 0..height {
        rows.push(0);
        for x in 0..width {
            let index = ((x / 4 + y / 4) % 4) as usize;
            match color {
                3 => rows.push(index as u8),
                2 | 6 => {
                    rows.extend_from_slice(&PALETTE[index]);
                    if color == 6 {
                        rows.push(ALPHA[index]);
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    out.extend(chunk(
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&rows, 0),
    ));
    out.extend(chunk(b"IEND", &[]));
    out
}

fn generated(data: Vec<u8>) -> Candidate {
    let reference = crate::decode_baseline(&data).unwrap();
    let analysis = Analysis::new(&reference.pixels).unwrap();
    Candidate {
        id: "png-lossless".into(),
        parameters: Parameters::PngLossless,
        bytes: data.len(),
        data,
        score: analysis.score(&reference.pixels).unwrap(),
    }
}

fn assert_metadata(source: &[u8], output: &[u8]) {
    let output_chunks = chunks(output);
    let first_pixels = output_chunks
        .iter()
        .position(|(kind, _)| kind == b"PLTE" || kind == b"IDAT")
        .unwrap();
    for kind in [b"sRGB", b"pHYs"] {
        let expected = of_kind(source, kind);
        assert_eq!(expected.len(), 1);
        assert_eq!(of_kind(output, kind), expected);
        assert!(output_chunks.iter().position(|(k, _)| k == kind).unwrap() < first_pixels);
    }
}

#[test]
fn all_intents_rgb_indexed_and_alpha_copy_before_palette_and_are_idempotent() {
    for intent in 0..=3 {
        for (source_color, candidate_color) in [(2, 2), (2, 3), (3, 2), (3, 3), (6, 6), (3, 6)] {
            let source = fixture(source_color, Some(intent), Some(DENSITY));
            crate::decode_baseline(&source).unwrap();
            let data = fixture(candidate_color, None, None);
            let before = crate::decode_baseline(&data).unwrap().rgba().unwrap();
            let mut candidate = generated(data);
            let old_len = candidate.bytes;
            preserve_png_density(&source, &mut candidate).unwrap();
            assert_eq!(candidate.bytes, old_len + 13 + 21);
            assert_eq!(candidate.bytes, candidate.data.len());
            assert_metadata(&source, &candidate.data);
            assert_eq!(
                crate::decode_baseline(&candidate.data)
                    .unwrap()
                    .rgba()
                    .unwrap(),
                before
            );
            let once = candidate.data.clone();
            preserve_png_density(&source, &mut candidate).unwrap();
            assert_eq!(candidate.data, once);
            assert_eq!(candidate.bytes, once.len());
        }
    }
}

#[test]
fn source_replaces_every_candidate_copy_without_changing_other_chunks() {
    let source = fixture(3, Some(0), Some(DENSITY));
    let mut candidate = generated(fixture(3, Some(3), Some(OTHER_DENSITY)));
    // Even duplicate/misplaced candidate copies must not survive replacement.
    let tail = candidate.data.len() - 12;
    candidate.data.splice(tail..tail, chunk(b"sRGB", &[2]));
    candidate
        .data
        .splice(33..33, chunk(b"pHYs", &OTHER_DENSITY));
    let unchanged: Vec<_> = chunks(&candidate.data)
        .into_iter()
        .filter(|(kind, _)| kind != b"sRGB" && kind != b"pHYs")
        .map(|(kind, bytes)| (kind, bytes.to_vec()))
        .collect();
    preserve_png_density(&source, &mut candidate).unwrap();
    assert_metadata(&source, &candidate.data);
    let after: Vec<_> = chunks(&candidate.data)
        .into_iter()
        .filter(|(kind, _)| kind != b"sRGB" && kind != b"pHYs")
        .map(|(kind, bytes)| (kind, bytes.to_vec()))
        .collect();
    assert_eq!(after, unchanged);
    assert_eq!(candidate.bytes, candidate.data.len());
    crate::decode_baseline(&candidate.data).unwrap();
}

#[test]
fn absent_source_fields_leave_candidate_fields_alone() {
    for (intent, density) in [(None, None), (Some(0), None), (None, Some(DENSITY))] {
        let source = fixture(2, intent, density);
        let mut candidate = generated(fixture(2, Some(3), Some(OTHER_DENSITY)));
        let before = candidate.data.clone();
        preserve_png_density(&source, &mut candidate).unwrap();
        for (kind, present) in [(b"sRGB", intent.is_some()), (b"pHYs", density.is_some())] {
            assert_eq!(
                of_kind(&candidate.data, kind),
                of_kind(if present { &source } else { &before }, kind)
            );
        }
        if intent.is_none() && density.is_none() {
            assert_eq!(candidate.data, before);
        }
        assert_eq!(candidate.bytes, candidate.data.len());
    }
    let mut candidate = generated(fixture(2, None, None));
    let before = candidate.data.clone();
    preserve_png_density(b"not a PNG", &mut candidate).unwrap();
    assert_eq!(candidate.data, before);
}

#[test]
fn metadata_size_is_accounted_for_before_winner_selection() {
    let source = fixture(2, Some(0), Some(DENSITY));
    let reference = crate::decode_baseline(&source).unwrap();
    let analysis = Analysis::new(&reference.pixels).unwrap();
    let mut candidates = [
        original(&reference, &analysis, &source).unwrap(),
        generated(fixture(2, None, None)),
    ];
    assert_eq!(
        best(candidates.iter(), Strength::default()).unwrap().id,
        "png-lossless"
    );
    preserve_png_density(&source, &mut candidates[1]).unwrap();
    assert_eq!(candidates[1].data, source);
    assert_eq!(candidates[1].bytes, source.len());
    assert_eq!(
        best(candidates.iter(), Strength::default()).unwrap().id,
        "original-preserved"
    );
}

#[test]
fn actual_nonzero_compression_keeps_all_intents_density_and_transparency() {
    for intent in 0..=3 {
        for color in [2, 3, 6] {
            let source = fixture(color, Some(intent), Some(DENSITY));
            let reference = crate::decode_baseline(&source).unwrap();
            let selected = compress(&source, Strength::default()).unwrap();
            assert!(!matches!(selected.parameters, Parameters::Original { .. }));
            assert!(selected.bytes < source.len());
            assert_eq!(selected.bytes, selected.data.len());
            assert!(Strength::default().limits().accepts(&selected.score));
            assert_metadata(&source, &selected.data);
            verify_transparency(
                &reference,
                &selected.data,
                crate::resources::DEFAULT_MEMORY_BYTES,
            )
            .unwrap();
        }
    }
}

#[test]
fn actual_deflate_finisher_accepts_srgb_and_preserves_every_non_idat_chunk() {
    for intent in 0..=3 {
        for color in [2, 3, 6] {
            let source = fixture(color, Some(intent), Some(DENSITY));
            let reference = crate::decode_baseline(&source).unwrap();
            let analysis = Analysis::for_reference(&reference, 128 * 1024 * 1024).unwrap();
            let mut candidate = generated(fixture(color, None, None));
            preserve_png_density(&source, &mut candidate).unwrap();
            let before = candidate.data.clone();
            let mut candidates = vec![candidate];
            refine_png_deflate_fast(
                &source,
                &reference,
                &analysis,
                &mut candidates,
                Strength::default(),
            )
            .unwrap();
            assert_eq!(candidates.len(), 2);
            let packed = best(candidates.iter(), Strength::default()).unwrap();
            assert!(matches!(
                packed.parameters,
                Parameters::PngDeflatePacked { .. }
            ));
            assert!(packed.bytes < before.len());
            assert_eq!(packed.bytes, packed.data.len());
            assert_metadata(&source, &packed.data);
            let non_idat = |data: &[u8]| {
                chunks(data)
                    .into_iter()
                    .filter(|(kind, _)| kind != b"IDAT")
                    .map(|(kind, bytes)| (kind, bytes.to_vec()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(non_idat(&before), non_idat(&packed.data));
            assert_eq!(
                crate::decode_baseline(&packed.data)
                    .unwrap()
                    .rgba()
                    .unwrap(),
                reference.rgba().unwrap()
            );
            refine_png_deflate_fast(
                &source,
                &reference,
                &analysis,
                &mut candidates,
                Strength::default(),
            )
            .unwrap();
            assert_eq!(candidates.len(), 2);
        }
    }
}

#[test]
fn zero_strength_preserves_samples_metadata_and_original_helper_is_byte_exact() {
    for intent in 0..=3 {
        for color in [2, 3, 6] {
            let source = fixture(color, Some(intent), Some(DENSITY));
            let selected = compress(&source, Strength::new(0).unwrap()).unwrap();
            assert!(selected.bytes <= source.len());
            assert_eq!(of_kind(&selected.data, b"sRGB"), of_kind(&source, b"sRGB"));
            assert_eq!(of_kind(&selected.data, b"pHYs"), of_kind(&source, b"pHYs"));
            let reference = crate::decode_baseline(&source).unwrap();
            assert_eq!(
                crate::decode_baseline(&selected.data)
                    .unwrap()
                    .rgba()
                    .unwrap(),
                reference.rgba().unwrap()
            );
            let analysis =
                Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES)
                    .unwrap();
            let mut selected = original(&reference, &analysis, &source).unwrap();
            preserve_png_density(
                &fixture(color, Some(3 - intent), Some(OTHER_DENSITY)),
                &mut selected,
            )
            .unwrap();
            assert_eq!(selected.data, source);
            assert_eq!(selected.bytes, source.len());
        }
    }
}

#[test]
fn invalid_ancillary_values_lengths_and_crcs_are_not_promoted_to_valid_metadata() {
    let mut invalid = vec![
        (*b"sRGB", Vec::new(), false),
        (*b"sRGB", vec![4], false),
        (*b"sRGB", vec![255], false),
        (*b"sRGB", vec![0, 1], false),
        (*b"sRGB", vec![0], true),
        (*b"pHYs", vec![0; 8], false),
        (*b"pHYs", DENSITY.to_vec(), true),
    ];
    let mut bad_unit = DENSITY;
    bad_unit[8] = 2;
    invalid.push((*b"pHYs", bad_unit.to_vec(), false));
    for (kind, payload, corrupt_crc) in invalid {
        let mut source = fixture(2, None, None);
        let mut bad = chunk(&kind, &payload);
        if corrupt_crc {
            *bad.last_mut().unwrap() ^= 1;
        }
        source.splice(33..33, bad);
        let mut candidate = generated(fixture(2, None, None));
        let before = candidate.data.clone();
        preserve_png_density(&source, &mut candidate).unwrap();
        assert_eq!(candidate.data, before);
        assert_eq!(candidate.bytes, before.len());

        // The existing decoder, not this metadata copier, owns the input
        // contract: an ancillary chunk may be ignored or rejected upstream.
        if crate::decode_baseline(&source).is_ok() {
            let zero = compress(&source, Strength::new(0).unwrap()).unwrap();
            assert!(zero.bytes <= source.len());
            assert_eq!(
                crate::decode_baseline(&zero.data).unwrap().rgba().unwrap(),
                crate::decode_baseline(&source).unwrap().rgba().unwrap()
            );
            let selected = compress(&source, Strength::default()).unwrap();
            assert!(!matches!(selected.parameters, Parameters::Original { .. }));
            assert!(of_kind(&selected.data, &kind).is_empty());
        } else {
            assert!(compress(&source, Strength::new(0).unwrap()).is_err());
            assert!(compress(&source, Strength::default()).is_err());
        }
    }
}

#[test]
fn misplaced_source_srgb_is_not_copied_and_truncated_candidate_is_not_mutated() {
    let mut source = fixture(3, None, None);
    // Just before IDAT is too late for sRGB when PLTE has already appeared.
    let idat = chunks(&source)
        .into_iter()
        .take_while(|(kind, _)| kind != b"IDAT")
        .map(|(_, bytes)| bytes.len())
        .sum::<usize>()
        + 8;
    source.splice(idat..idat, chunk(b"sRGB", &[0]));
    let mut candidate = generated(fixture(3, None, None));
    let before = candidate.data.clone();
    preserve_png_density(&source, &mut candidate).unwrap();
    assert_eq!(candidate.data, before);

    let source = fixture(2, Some(0), Some(DENSITY));
    candidate.data.truncate(candidate.data.len() - 1);
    let before = candidate.data.clone();
    let bytes = candidate.bytes;
    assert!(preserve_png_density(&source, &mut candidate).is_err());
    assert_eq!(candidate.data, before);
    assert_eq!(candidate.bytes, bytes);
}

#[test]
fn standard_gamma_with_explicit_srgb_preserves_samples_metadata_and_quality() {
    for intent in 0..=3 {
        for color in [2, 3, 6] {
            for before_srgb in [false, true] {
                let plain = fixture(color, Some(intent), Some(DENSITY));
                let mut source = plain.clone();
                let pos = if before_srgb { 33 } else { 46 };
                source.splice(pos..pos, chunk(b"gAMA", &crate::SRGB_GAMMA));
                let reference = crate::decode_baseline(&source).unwrap();
                assert_eq!(
                    reference.rgba().unwrap(),
                    crate::decode_baseline(&plain).unwrap().rgba().unwrap()
                );
                let analysis =
                    Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES)
                        .unwrap();
                for percent in [0, 50, 100] {
                    let strength = Strength::new(percent).unwrap();
                    let selected = compress(&source, strength).unwrap();
                    assert!(selected.bytes <= source.len());
                    assert_metadata(&source, &selected.data);
                    assert_eq!(of_kind(&selected.data, b"gAMA"), of_kind(&source, b"gAMA"));
                    let decoded = crate::decode_baseline(&selected.data).unwrap();
                    assert!(
                        strength
                            .limits()
                            .accepts(&analysis.score(&decoded.pixels).unwrap())
                    );
                    verify_transparency(
                        &reference,
                        &selected.data,
                        crate::resources::DEFAULT_MEMORY_BYTES,
                    )
                    .unwrap();
                    if percent == 0 {
                        assert_eq!(decoded.rgba().unwrap(), reference.rgba().unwrap());
                    }
                    let before = selected.data.clone();
                    let mut copied = selected;
                    preserve_png_density(&source, &mut copied).unwrap();
                    assert_eq!(copied.data, before);
                }
            }
        }
    }
}

#[test]
fn gamma_alone_nonstandard_duplicate_corrupt_and_late_declarations_stay_rejected() {
    let gamma = chunk(b"gAMA", &crate::SRGB_GAMMA);
    let mut cases = Vec::new();
    let mut alone = fixture(2, None, None);
    alone.splice(33..33, gamma.clone());
    cases.push(alone);
    for payload in [
        vec![],
        vec![0; 3],
        vec![0; 8],
        0u32.to_be_bytes().to_vec(),
        45_454u32.to_be_bytes().to_vec(),
        100_000u32.to_be_bytes().to_vec(),
    ] {
        let mut source = fixture(2, Some(0), None);
        source.splice(33..33, chunk(b"gAMA", &payload));
        cases.push(source);
    }
    let mut duplicate = fixture(2, Some(0), None);
    duplicate.splice(33..33, [gamma.clone(), gamma.clone()].concat());
    cases.push(duplicate);
    let mut corrupt = fixture(2, Some(0), None);
    let mut bad = gamma.clone();
    *bad.last_mut().unwrap() ^= 1;
    corrupt.splice(33..33, bad);
    cases.push(corrupt);
    let mut late = fixture(2, Some(0), None);
    let end = late.len() - 12;
    late.splice(end..end, gamma.clone());
    cases.push(late);
    let mut after_palette = fixture(3, Some(0), None);
    let plte = chunks(&after_palette)
        .into_iter()
        .position(|(kind, _)| kind == *b"PLTE")
        .unwrap();
    let pos = 8 + chunks(&after_palette)[..=plte]
        .iter()
        .map(|(_, bytes)| bytes.len())
        .sum::<usize>();
    after_palette.splice(pos..pos, gamma.clone());
    cases.push(after_palette);
    for extra_srgb in [chunk(b"sRGB", &[0]), chunk(b"sRGB", &[4])] {
        let mut source = fixture(2, Some(0), None);
        source.splice(33..33, [gamma.clone(), extra_srgb].concat());
        cases.push(source);
    }
    for source in cases {
        assert!(crate::compression_memory_plan(&source).is_err());
        assert!(crate::decode_baseline(&source).is_err());
        let mut candidate = generated(fixture(2, None, None));
        preserve_png_density(&source, &mut candidate).unwrap();
        assert!(of_kind(&candidate.data, b"gAMA").is_empty());
        assert!(
            crate::png_jpeg_metadata::prepare(&source)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn gamma_survives_actual_deflate_packing_without_changing_any_samples() {
    for color in [2, 3, 6] {
        let mut source = fixture(color, Some(0), Some(DENSITY));
        source.splice(33..33, chunk(b"gAMA", &crate::SRGB_GAMMA));
        let reference = crate::decode_baseline(&source).unwrap();
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let mut candidates = vec![generated(source.clone())];
        refine_png_deflate_fast(
            &source,
            &reference,
            &analysis,
            &mut candidates,
            Strength::default(),
        )
        .unwrap();
        assert_eq!(candidates.len(), 2);
        let packed = best(candidates.iter(), Strength::default()).unwrap();
        assert!(packed.bytes < source.len());
        let non_idat = |data: &[u8]| {
            chunks(data)
                .into_iter()
                .filter(|(kind, _)| kind != b"IDAT")
                .map(|(kind, bytes)| (kind, bytes.to_vec()))
                .collect::<Vec<_>>()
        };
        assert_eq!(non_idat(&packed.data), non_idat(&source));
        assert_eq!(
            crate::decode_baseline(&packed.data)
                .unwrap()
                .rgba()
                .unwrap(),
            reference.rgba().unwrap()
        );
    }
}

#[test]
fn unsupported_color_and_orientation_metadata_stay_rejected() {
    for kind in [
        b"iCCP", b"gAMA", b"cHRM", b"cICP", b"mDCV", b"cLLI", b"eXIf",
    ] {
        let mut source = fixture(2, Some(0), Some(DENSITY));
        source.splice(33..33, chunk(kind, &[0; 4]));
        assert!(matches!(
            crate::decode_baseline(&source),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            compress(&source, Strength::default()),
            Err(Error::Unsupported(_))
        ));
    }
}
