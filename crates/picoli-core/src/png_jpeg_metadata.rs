//! Translate the small supported PNG display-metadata subset without touching pixels.
use crate::{Error, optimize::Candidate};

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
// The standard sRGB writer needs only a small fraction of one APP2 segment.
const MAX_ICC_BYTES: usize = 65_519;

pub(crate) struct Metadata {
    segments: Vec<u8>,
    replace_jfif: bool,
}

#[derive(Default)]
struct Display {
    intent: Option<u8>,
    density: Option<(u32, u32, u8)>,
}

/// `None` keeps the PNG rather than silently dropping unsupported display semantics.
/// The caller has already decoded/validated the PNG and checked that it is opaque.
pub(crate) fn prepare(source: &[u8]) -> Result<Option<Metadata>, Error> {
    if source.len() > crate::MAX_INPUT_BYTES {
        return Err(Error::Limit("encoded input > 256 MiB"));
    }
    let Some(display) = inspect(source) else {
        return Ok(None);
    };
    let mut metadata = Metadata {
        segments: Vec::new(),
        replace_jfif: display.density.is_some(),
    };
    if let Some((x, y, unit)) = display.density {
        let (jfif_unit, jfif_x, jfif_y) = if unit == 0 {
            let Some((x, y)) = exact_ratio(x, y) else {
                return Ok(None);
            };
            (0, x, y)
        } else {
            append_segment(&mut metadata.segments, 0xe1, &resolution_exif(x, y))?;
            physical_jfif(x, y)
        };
        let mut jfif = b"JFIF\0\x01\x02".to_vec();
        jfif.push(jfif_unit);
        jfif.extend_from_slice(&jfif_x.to_be_bytes());
        jfif.extend_from_slice(&jfif_y.to_be_bytes());
        jfif.extend_from_slice(&[0, 0]); // no thumbnail
        // JFIF must be the first application segment, even when EXIF is present.
        let mut first = Vec::new();
        append_segment(&mut first, 0xe0, &jfif)?;
        metadata.segments.splice(..0, first);
    }
    if let Some(intent) = display.intent {
        let mut profile = moxcms::ColorProfile::new_srgb();
        profile.rendering_intent = match intent {
            0 => moxcms::RenderingIntent::Perceptual,
            1 => moxcms::RenderingIntent::RelativeColorimetric,
            2 => moxcms::RenderingIntent::Saturation,
            3 => moxcms::RenderingIntent::AbsoluteColorimetric,
            _ => return Ok(None),
        };
        let icc = profile
            .encode()
            .map_err(|e| Error::Encoding(format!("sRGB ICC serialization failed: {e}")))?;
        if icc.len() > MAX_ICC_BYTES {
            return Err(Error::Limit("standard sRGB ICC exceeds one JPEG segment"));
        }
        let mut payload = b"ICC_PROFILE\0\x01\x01".to_vec();
        payload.extend_from_slice(&icc);
        append_segment(&mut metadata.segments, 0xe2, &payload)?;
    }
    Ok(Some(metadata))
}

// An allowlist deliberately rejects unknown ancillary display extensions. Text and
// modification time do not affect rendering. Alpha semantics belong to the caller.
fn inspect(source: &[u8]) -> Option<Display> {
    if !source.starts_with(SIGNATURE) {
        return None;
    }
    let mut display = Display::default();
    let mut gamma = false;
    let mut pos = 8usize;
    let (mut ihdr, mut palette, mut transparency, mut idat, mut ended_idat) =
        (false, false, false, false, false);
    while pos < source.len() {
        let header = source.get(pos..pos.checked_add(8)?)?;
        let len = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
        let end = pos.checked_add(12)?.checked_add(len)?;
        let chunk = source.get(pos..end)?;
        let kind = &header[4..8];
        let payload = &chunk[8..chunk.len() - 4];
        let crc = u32::from_be_bytes(chunk[chunk.len() - 4..].try_into().ok()?);
        if crc32fast::hash(&chunk[4..chunk.len() - 4]) != crc || (!ihdr && kind != b"IHDR") {
            return None;
        }
        if idat && kind != b"IDAT" {
            ended_idat = true;
        }
        match kind {
            b"IHDR" if !ihdr && pos == 8 && len == 13 => ihdr = true,
            b"PLTE" if !palette && !idat && len > 0 && len <= 768 && len.is_multiple_of(3) => {
                palette = true;
            }
            b"tRNS" if !transparency && !idat => transparency = true,
            b"sRGB" if display.intent.is_none() && !palette && !idat && len == 1 => {
                if payload[0] > 3 {
                    return None;
                }
                display.intent = Some(payload[0]);
            }
            b"gAMA" if !gamma && !palette && !idat && payload == crate::SRGB_GAMMA => {
                gamma = true;
            }
            b"pHYs" if display.density.is_none() && !idat && len == 9 => {
                let x = u32::from_be_bytes(payload[..4].try_into().ok()?);
                let y = u32::from_be_bytes(payload[4..8].try_into().ok()?);
                if x == 0 || y == 0 || payload[8] > 1 {
                    return None;
                }
                display.density = Some((x, y, payload[8]));
            }
            b"IDAT" if !ended_idat => idat = true,
            b"IEND" if idat && len == 0 && end == source.len() => {
                return if gamma && display.intent.is_none() {
                    None
                } else {
                    Some(display)
                };
            }
            b"tEXt" | b"zTXt" | b"iTXt" | b"tIME" => {}
            _ => return None,
        }
        pos = end;
    }
    None
}

fn exact_ratio(mut x: u32, mut y: u32) -> Option<(u16, u16)> {
    let (original_x, original_y) = (x, y);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    if x == 0 {
        return None;
    }
    Some((
        u16::try_from(original_x / x).ok()?,
        u16::try_from(original_y / x).ok()?,
    ))
}

fn physical_jfif(x: u32, y: u32) -> (u8, u16, u16) {
    // EXIF below is authoritative and exact. JFIF's integer pixels/cm are rounded
    // only when representable; extreme densities use an aspect-only fallback.
    let rounded_x = (u64::from(x) + 50) / 100;
    let rounded_y = (u64::from(y) + 50) / 100;
    if (1..=65_535).contains(&rounded_x) && (1..=65_535).contains(&rounded_y) {
        return (2, rounded_x as u16, rounded_y as u16);
    }
    if let Some((x, y)) = exact_ratio(x, y) {
        return (0, x, y);
    }
    let largest = u64::from(x.max(y));
    let scale = |value| ((u64::from(value) * 65_535 + largest / 2) / largest).max(1) as u16;
    (0, scale(x), scale(y))
}

fn resolution_exif(x: u32, y: u32) -> Vec<u8> {
    let mut exif = b"Exif\0\0II\x2a\0\x08\0\0\0".to_vec();
    exif.extend_from_slice(&3u16.to_le_bytes());
    // TIFF offsets are relative to its header, after the six-byte EXIF prefix.
    for (tag, kind, value) in [(0x11au16, 5u16, 50u32), (0x11b, 5, 58), (0x128, 3, 3)] {
        exif.extend_from_slice(&tag.to_le_bytes());
        exif.extend_from_slice(&kind.to_le_bytes());
        exif.extend_from_slice(&1u32.to_le_bytes());
        exif.extend_from_slice(&value.to_le_bytes());
    }
    exif.extend_from_slice(&0u32.to_le_bytes()); // no next IFD
    for value in [x, y] {
        exif.extend_from_slice(&value.to_le_bytes());
        exif.extend_from_slice(&100u32.to_le_bytes()); // pixels/metre -> pixels/cm
    }
    exif
}

fn append_segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) -> Result<(), Error> {
    let len = payload
        .len()
        .checked_add(2)
        .and_then(|n| u16::try_from(n).ok())
        .ok_or(Error::Limit("JPEG metadata segment too large"))?;
    out.extend_from_slice(&[0xff, marker]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

impl Metadata {
    pub(crate) fn apply(&self, candidate: &mut Candidate) -> Result<(), Error> {
        if candidate.format() != "jpeg" {
            return Ok(());
        }
        if self.segments.is_empty() {
            candidate.bytes = candidate.data.len();
            return Ok(());
        }
        let encoded = &candidate.data;
        if !encoded.starts_with(&[0xff, 0xd8]) {
            return Err(Error::Encoding("encoder omitted JPEG SOI".into()));
        }
        let capacity = encoded
            .len()
            .checked_add(self.segments.len())
            .ok_or(Error::Limit("JPEG metadata size overflow"))?;
        let mut out = Vec::new();
        out.try_reserve_exact(capacity)
            .map_err(|_| Error::Limit("JPEG metadata allocation failed"))?;
        out.extend_from_slice(&encoded[..2]);
        out.extend_from_slice(&self.segments);
        let mut pos = 2;
        let mut retained_jfif = false;
        while pos < encoded.len() {
            let start = pos;
            if encoded.get(pos) != Some(&0xff) {
                return Err(Error::Encoding("malformed encoded JPEG marker".into()));
            }
            while encoded.get(pos) == Some(&0xff) {
                pos += 1;
            }
            let marker = *encoded
                .get(pos)
                .ok_or_else(|| Error::Encoding("truncated encoded JPEG marker".into()))?;
            pos += 1;
            if marker == 0xd9 {
                return Err(Error::Encoding("encoder omitted JPEG scan".into()));
            }
            if matches!(marker, 0 | 0xd0..=0xd8) {
                return Err(Error::Encoding("unexpected encoded JPEG marker".into()));
            }
            if marker == 0x01 {
                out.extend_from_slice(&encoded[start..pos]);
                continue;
            }
            let length = encoded
                .get(pos..pos + 2)
                .ok_or_else(|| Error::Encoding("truncated encoded JPEG length".into()))?;
            let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
            let end = pos
                .checked_add(length)
                .filter(|_| length >= 2)
                .ok_or_else(|| Error::Encoding("invalid encoded JPEG length".into()))?;
            let payload = encoded
                .get(pos + 2..end)
                .ok_or_else(|| Error::Encoding("truncated encoded JPEG segment".into()))?;
            if marker == 0xda {
                if !payload.first().is_some_and(|&n| {
                    (1..=4).contains(&n) && payload.len() == 4 + 2 * usize::from(n)
                }) {
                    return Err(Error::Encoding("invalid encoded JPEG scan header".into()));
                }
                // The encoder owns entropy validity. Copy all scans byte-for-byte.
                out.extend_from_slice(&encoded[start..]);
                candidate.bytes = out.len();
                candidate.data = out;
                return Ok(());
            }
            let jfif = marker == 0xe0 && payload.starts_with(b"JFIF\0");
            let replace = (marker == 0xe1 && payload.starts_with(b"Exif\0\0"))
                || (marker == 0xe2 && payload.starts_with(b"ICC_PROFILE\0"))
                || (self.replace_jfif && jfif);
            if jfif && !self.replace_jfif {
                if retained_jfif || payload.len() < 14 {
                    return Err(Error::Encoding("invalid or duplicate encoded JFIF".into()));
                }
                // Keep the encoder's default JFIF immediately after SOI, before
                // our ICC. Unlike JpegMetadata::extract, retain square unit0 too.
                out.splice(2..2, encoded[start..end].iter().copied());
                retained_jfif = true;
            } else if !replace {
                out.extend_from_slice(&encoded[start..end]);
            }
            pos = end;
        }
        Err(Error::Encoding("encoder omitted JPEG scan".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analysis::Analysis, optimize::Parameters};
    use image::{ImageDecoder, ImageReader};
    use std::io::Cursor;

    fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = (payload.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out.extend_from_slice(&crc32fast::hash(&out[4..]).to_be_bytes());
        out
    }

    fn fixture(intent: Option<u8>, density: Option<(u32, u32, u8)>) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        let mut header = 19u32.to_be_bytes().to_vec();
        header.extend_from_slice(&17u32.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        out.extend(chunk(b"IHDR", &header));
        if let Some(intent) = intent {
            out.extend(chunk(b"sRGB", &[intent]));
        }
        if let Some((x, y, unit)) = density {
            out.extend(chunk(b"pHYs", &density_payload(x, y, unit)));
        }
        let mut raw = Vec::new();
        for y in 0..17 {
            raw.push(0);
            for x in 0..19 {
                raw.extend_from_slice(&[(x * 11) as u8, (y * 13) as u8, ((x + y) * 7) as u8]);
            }
        }
        out.extend(chunk(
            b"IDAT",
            &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1),
        ));
        out.extend(chunk(b"IEND", &[]));
        out
    }

    fn density_payload(x: u32, y: u32, unit: u8) -> Vec<u8> {
        [
            x.to_be_bytes().as_slice(),
            y.to_be_bytes().as_slice(),
            &[unit],
        ]
        .concat()
    }

    fn candidate(source: &[u8]) -> Candidate {
        let reference = crate::decode_baseline(source).unwrap();
        let data = crate::encode_jpeg_baseline(&reference, 91).unwrap();
        let analysis = Analysis::new(&reference.pixels).unwrap();
        Candidate {
            id: "metadata-test".into(),
            parameters: Parameters::Original {
                source_format: "jpeg",
            },
            bytes: data.len(),
            score: analysis.score(&reference.pixels).unwrap(),
            data,
        }
    }

    // Test-only reader for the JPEG headers; scan bytes remain opaque.
    fn headers(data: &[u8]) -> Vec<(u8, &[u8])> {
        assert_eq!(&data[..2], &[0xff, 0xd8]);
        let mut pos = 2;
        let mut result = Vec::new();
        while pos < data.len() {
            assert_eq!(data[pos], 0xff);
            let marker = data[pos + 1];
            if marker == 0xda || marker == 0xd9 {
                break;
            }
            let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
            result.push((marker, &data[pos + 4..pos + 2 + len]));
            pos += 2 + len;
        }
        result
    }

    fn payload<'a>(data: &'a [u8], marker: u8, prefix: &[u8]) -> &'a [u8] {
        let found: Vec<_> = headers(data)
            .into_iter()
            .filter(|(m, p)| *m == marker && p.starts_with(prefix))
            .collect();
        assert_eq!(found.len(), 1);
        found[0].1
    }

    fn without_display(data: &[u8]) -> Vec<u8> {
        let mut pos = 2;
        let mut out = data[..2].to_vec();
        for (marker, p) in headers(data) {
            let end = pos + p.len() + 4;
            if !((marker == 0xe0 && p.starts_with(b"JFIF\0"))
                || (marker == 0xe1 && p.starts_with(b"Exif\0\0"))
                || (marker == 0xe2 && p.starts_with(b"ICC_PROFILE\0")))
            {
                out.extend_from_slice(&data[pos..end]);
            }
            pos = end;
        }
        out.extend_from_slice(&data[pos..]);
        out
    }

    fn check_apply(source: &[u8]) -> Candidate {
        let metadata = prepare(source).unwrap().unwrap();
        let mut output = candidate(source);
        let coding = without_display(&output.data);
        let pixels = crate::decode_baseline(&output.data).unwrap().pixels;
        output.bytes = usize::MAX;
        metadata.apply(&mut output).unwrap();
        assert_eq!(output.bytes, output.data.len());
        assert_eq!(without_display(&output.data), coding);
        assert_eq!(crate::decode_baseline(&output.data).unwrap().pixels, pixels);
        let once = output.data.clone();
        metadata.apply(&mut output).unwrap();
        assert_eq!(output.data, once);
        assert_eq!(output.bytes, once.len());
        output
    }

    #[test]
    fn all_srgb_intents_roundtrip_through_actual_jpeg_decoder() {
        for intent in 0..=3 {
            let output = check_apply(&fixture(Some(intent), None));
            let decoded = crate::decode_baseline(&output.data).unwrap();
            assert!(decoded.jpeg_metadata.has_icc);
            assert_eq!(headers(&output.data)[0].0, 0xe0);
            payload(&output.data, 0xe0, b"JFIF\0");
            let mut decoder = ImageReader::new(Cursor::new(&output.data))
                .with_guessed_format()
                .unwrap()
                .into_decoder()
                .unwrap();
            let icc = decoder.icc_profile().unwrap().unwrap();
            let profile = moxcms::ColorProfile::new_from_slice(&icc).unwrap();
            assert_eq!(u32::from(profile.rendering_intent), u32::from(intent));
            assert_eq!(profile.color_space, moxcms::DataColorSpace::Rgb);
            let mut expected = moxcms::ColorProfile::new_srgb();
            expected.rendering_intent = profile.rendering_intent;
            assert_eq!(icc, expected.encode().unwrap());
            assert_eq!(
                &payload(&output.data, 0xe2, b"ICC_PROFILE\0")[12..14],
                &[1, 1]
            );
        }
    }

    #[test]
    fn physical_density_is_exact_exif_rationals_with_sensible_jfif() {
        for (x, y) in [
            (3780, 7559),
            (1, 1),
            (1, u32::MAX),
            (u32::MAX, u32::MAX - 1),
        ] {
            let output = check_apply(&fixture(Some(2), Some((x, y, 1))));
            let exif = payload(&output.data, 0xe1, b"Exif\0\0");
            let tiff = &exif[6..];
            assert_eq!(&tiff[..8], b"II\x2a\0\x08\0\0\0");
            assert_eq!(u16::from_le_bytes(tiff[8..10].try_into().unwrap()), 3);
            for (index, tag, numerator) in [(0, 0x11au16, x), (1, 0x11b, y)] {
                let entry = &tiff[10 + index * 12..22 + index * 12];
                assert_eq!(u16::from_le_bytes(entry[..2].try_into().unwrap()), tag);
                assert_eq!(u16::from_le_bytes(entry[2..4].try_into().unwrap()), 5);
                assert_eq!(u32::from_le_bytes(entry[4..8].try_into().unwrap()), 1);
                let offset = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
                assert_eq!(
                    u32::from_le_bytes(tiff[offset..offset + 4].try_into().unwrap()),
                    numerator
                );
                assert_eq!(
                    u32::from_le_bytes(tiff[offset + 4..offset + 8].try_into().unwrap()),
                    100
                );
            }
            assert_eq!(&tiff[34..46], &[0x28, 1, 3, 0, 1, 0, 0, 0, 3, 0, 0, 0]);
            let jfif = payload(&output.data, 0xe0, b"JFIF\0");
            assert_eq!(jfif.len(), 14);
            if x == 3780 {
                assert_eq!(&jfif[7..12], &[2, 0, 38, 0, 76]);
            }
        }
    }

    #[test]
    fn aspect_ratios_are_exact_or_conversion_is_skipped() {
        for (x, y, reduced_x, reduced_y) in [
            (2, 3, 2u16, 3u16),
            (196_608, 131_072, 3, 2),
            (u32::MAX, u32::MAX, 1, 1),
            (65_535, 1, 65_535, 1),
        ] {
            let output = check_apply(&fixture(None, Some((x, y, 0))));
            let jfif = payload(&output.data, 0xe0, b"JFIF\0");
            assert_eq!(jfif[7], 0);
            assert_eq!(
                u16::from_be_bytes(jfif[8..10].try_into().unwrap()),
                reduced_x
            );
            assert_eq!(
                u16::from_be_bytes(jfif[10..12].try_into().unwrap()),
                reduced_y
            );
            assert!(
                !crate::decode_baseline(&output.data)
                    .unwrap()
                    .jpeg_metadata
                    .has_exif
            );
        }
        for (x, y) in [(65_536, 1), (u32::MAX, u32::MAX - 1)] {
            assert!(prepare(&fixture(None, Some((x, y, 0)))).unwrap().is_none());
        }
    }

    #[test]
    fn absent_metadata_is_byte_identical_and_non_jpeg_is_untouched() {
        let source = fixture(None, None);
        let mut output = candidate(&source);
        let before = output.data.clone();
        output.bytes = 0;
        prepare(&source)
            .unwrap()
            .unwrap()
            .apply(&mut output)
            .unwrap();
        assert_eq!(output.data, before);
        assert_eq!(output.bytes, before.len());
        output.parameters = Parameters::PngLossless;
        output.data = source.clone();
        output.bytes = source.len();
        prepare(&fixture(Some(3), Some((3780, 3780, 1))))
            .unwrap()
            .unwrap()
            .apply(&mut output)
            .unwrap();
        assert_eq!(output.data, source);
        assert_eq!(output.bytes, source.len());
    }

    #[test]
    fn replacement_removes_duplicates_including_square_jfif_and_keeps_other_apps() {
        let source = fixture(Some(1), Some((100, 100, 0)));
        let metadata = prepare(&source).unwrap().unwrap();
        let mut output = candidate(&source);
        let mut extra = Vec::new();
        for _ in 0..2 {
            append_segment(&mut extra, 0xe0, b"JFIF\0\x01\x02\x01\0\x90\0\x48\0\0").unwrap();
            append_segment(&mut extra, 0xe1, b"Exif\0\0old").unwrap();
            append_segment(&mut extra, 0xe2, b"ICC_PROFILE\0old").unwrap();
        }
        append_segment(&mut extra, 0xee, b"unrelated APP14").unwrap();
        output.data.splice(2..2, extra);
        let coding = without_display(&output.data);
        metadata.apply(&mut output).unwrap();
        assert_eq!(without_display(&output.data), coding);
        assert_eq!(output.bytes, output.data.len());
        assert_eq!(
            &payload(&output.data, 0xe0, b"JFIF\0")[7..12],
            &[0, 0, 1, 0, 1]
        );
        payload(&output.data, 0xe2, b"ICC_PROFILE\0");
        assert!(
            !headers(&output.data)
                .iter()
                .any(|(m, p)| *m == 0xe1 && p.starts_with(b"Exif\0\0"))
        );
        crate::decode_baseline(&output.data).unwrap();
    }

    #[test]
    fn standard_gamma_and_srgb_translate_to_the_same_jpeg_display_metadata() {
        for intent in 0..=3 {
            let plain = fixture(Some(intent), Some((3780, 7560, 1)));
            let expected = prepare(&plain).unwrap().unwrap();
            for pos in [33, 46] {
                let mut source = plain.clone();
                source.splice(pos..pos, chunk(b"gAMA", &crate::SRGB_GAMMA));
                let metadata = prepare(&source).unwrap().unwrap();
                assert_eq!(metadata.segments, expected.segments);
                let mut output = candidate(&source);
                metadata.apply(&mut output).unwrap();
                let decoded = crate::decode_baseline(&output.data).unwrap();
                assert!(decoded.jpeg_metadata.has_icc);
                assert_eq!(
                    decoded.pixels.dimensions(),
                    crate::decode_baseline(&plain).unwrap().pixels.dimensions()
                );
            }
        }
    }

    #[test]
    fn malformed_duplicate_late_and_unsupported_chunks_skip_conversion() {
        let plain = fixture(None, None);
        let before_iend = plain.len() - 12;
        let mut invalid = vec![Vec::new(), plain[..plain.len() - 1].to_vec()];
        let mut trailing = plain.clone();
        trailing.push(0);
        invalid.push(trailing);
        for kind in [b"sRGB", b"pHYs"] {
            let p = if kind == b"sRGB" {
                vec![1]
            } else {
                density_payload(3780, 3780, 1)
            };
            let good = chunk(kind, &p);
            let mut bad_crc = good.clone();
            *bad_crc.last_mut().unwrap() ^= 1;
            for insertion in [bad_crc, [good.as_slice(), good.as_slice()].concat()] {
                let mut png = plain.clone();
                png.splice(33..33, insertion);
                invalid.push(png);
            }
            let mut late = plain.clone();
            late.splice(before_iend..before_iend, good);
            invalid.push(late);
        }
        for (kind, p) in [
            (*b"sRGB", vec![]),
            (*b"sRGB", vec![4]),
            (*b"sRGB", vec![255]),
            (*b"sRGB", vec![0, 1]),
            (*b"pHYs", vec![0; 8]),
            (*b"pHYs", density_payload(1, 1, 2)),
            (*b"pHYs", density_payload(0, 1, 0)),
            (*b"pHYs", density_payload(1, 0, 1)),
        ] {
            let mut png = plain.clone();
            png.splice(33..33, chunk(&kind, &p));
            invalid.push(png);
        }
        for kind in [
            b"gAMA", b"cHRM", b"iCCP", b"eXIf", b"cICP", b"mDCV", b"cLLI", b"bKGD", b"sBIT",
            b"acTL", b"vpAg", b"fRAc",
        ] {
            let mut png = plain.clone();
            png.splice(33..33, chunk(kind, &[0; 8]));
            invalid.push(png);
        }
        let mut huge_length = plain.clone();
        huge_length[33..37].copy_from_slice(&u32::MAX.to_be_bytes());
        invalid.push(huge_length);
        for (index, png) in invalid.iter().enumerate() {
            assert!(prepare(png).unwrap().is_none(), "malformed case {index}");
        }
    }

    #[test]
    fn srgb_precedes_palette_but_phys_may_follow_it_and_text_is_harmless() {
        let mut png = fixture(None, None);
        let before_palette = [
            chunk(b"sRGB", &[3]),
            chunk(b"PLTE", &[10, 20, 30]),
            chunk(b"pHYs", &density_payload(2, 3, 0)),
            chunk(b"tEXt", b"Title\0Example"),
        ]
        .concat();
        png.splice(33..33, before_palette);
        crate::decode_baseline(&png).unwrap();
        assert!(prepare(&png).unwrap().is_some());
        let mut late_srgb = fixture(None, None);
        late_srgb.splice(
            33..33,
            [chunk(b"PLTE", &[10, 20, 30]), chunk(b"sRGB", &[3])].concat(),
        );
        assert!(prepare(&late_srgb).unwrap().is_none());
    }

    #[test]
    fn malformed_jpeg_header_errors_without_mutating_candidate() {
        let metadata = prepare(&fixture(Some(0), Some((3780, 3780, 1))))
            .unwrap()
            .unwrap();
        let mut output = candidate(&fixture(None, None));
        for bad in [
            vec![],
            vec![0xff, 0xd8],
            vec![0xff, 0xd8, 0xff],
            vec![0xff, 0xd8, 0xff, 0xe0, 0, 1],
            vec![0xff, 0xd8, 0xff, 0xe0, 0, 20, 0],
            vec![0xff, 0xd8, 0, 0],
            vec![0xff, 0xd8, 0xff, 0xd8],
            vec![0xff, 0xd8, 0xff, 0xd9],
            vec![0xff, 0xd8, 0xff, 0xda],
            vec![0xff, 0xd8, 0xff, 0xda, 0, 2],
        ] {
            output.data = bad.clone();
            output.bytes = bad.len();
            assert!(metadata.apply(&mut output).is_err());
            assert_eq!(output.data, bad);
            assert_eq!(output.bytes, bad.len());
        }
    }
}
