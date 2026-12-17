use super::{Candidate, Error, Parameters, Reference};
/// Verify the encoded result, not only the in-memory quantization model.
pub fn verify_transparency(
    reference: &Reference,
    encoded: &[u8],
    memory_budget_bytes: u64,
) -> Result<(), Error> {
    let Some(alpha) = &reference.alpha else {
        return Ok(());
    };
    let decoded = crate::decode_with_budget(encoded, memory_budget_bytes)?;
    if decoded.pixels.dimensions() != reference.pixels.dimensions()
        || decoded.alpha != reference.alpha
    {
        return Err(Error::Encoding(
            "encoded PNG changed per-pixel transparency".into(),
        ));
    }
    for ((before, after), a) in reference
        .pixels
        .pixels()
        .zip(decoded.pixels.pixels())
        .zip(alpha.pixels())
    {
        if a[0] == 0 && before != after {
            return Err(Error::Encoding("encoded PNG changed hidden RGB".into()));
        }
    }
    Ok(())
}

fn metadata(bytes: &[u8]) -> [Option<&[u8]>; 3] {
    let mut found = [None, None, None];
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return found;
    }
    let mut pos = 8usize;
    let mut seen_palette = false;
    while pos.checked_add(12).is_some_and(|end| end <= bytes.len()) {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let Some(end) = pos.checked_add(12).and_then(|n| n.checked_add(len)) else {
            break;
        };
        if end > bytes.len() {
            break;
        }
        let slot = match &bytes[pos + 4..pos + 8] {
            b"sRGB" if !seen_palette && len == 1 && bytes[pos + 8] <= 3 => Some(0),
            b"pHYs" if len == 9 && bytes[pos + 16] <= 1 => Some(1),
            b"gAMA" if !seen_palette && bytes[pos + 8..end - 4] == crate::SRGB_GAMMA => Some(2),
            b"PLTE" => {
                seen_palette = true;
                None
            }
            b"IDAT" | b"IEND" => break,
            _ => None,
        };
        if let Some(slot) = slot {
            let crc = u32::from_be_bytes(bytes[end - 4..end].try_into().unwrap());
            if found[slot].is_none() && crc32fast::hash(&bytes[pos + 4..end - 4]) == crc {
                found[slot] = Some(&bytes[pos..end]);
            }
        }
        pos = end;
    }
    // Gamma is meaningful here only with a valid, unambiguous sRGB source.
    // Keep invalid/duplicate/late ancillary data from becoming valid on copy.
    if found[2].is_some() && (found[0].is_none() || crate::inspect_png_chunks(bytes).is_err()) {
        found[2] = None;
    }
    found
}

/// Keep validated PNG sRGB intent, its optional standard gamma and pixel density.
/// The historical name is retained for native/WASM callers. Other color metadata
/// still requires color management and is rejected by the input inspector.
pub fn preserve_png_density(source: &[u8], candidate: &mut Candidate) -> Result<(), Error> {
    if candidate.format() != "png" || matches!(&candidate.parameters, Parameters::Original { .. }) {
        return Ok(());
    }
    let source_metadata = metadata(source);
    if source_metadata.iter().all(Option::is_none) {
        return Ok(());
    }
    if candidate.data.len() < 33
        || !candidate.data.starts_with(b"\x89PNG\r\n\x1a\n")
        || candidate.data[8..16] != [0, 0, 0, 13, b'I', b'H', b'D', b'R']
    {
        return Err(Error::Encoding("invalid PNG candidate header".into()));
    }
    let mut replacements = Vec::new();
    let mut pos = 33usize;
    while pos < candidate.data.len() {
        let end = pos
            .checked_add(12)
            .filter(|&end| end <= candidate.data.len())
            .and_then(|end| {
                let len = u32::from_be_bytes(candidate.data[pos..pos + 4].try_into().unwrap());
                end.checked_add(len as usize)
            })
            .filter(|&end| end <= candidate.data.len())
            .ok_or_else(|| Error::Encoding("truncated PNG candidate chunk".into()))?;
        let kind = &candidate.data[pos + 4..pos + 8];
        if (source_metadata[0].is_some() && kind == b"sRGB")
            || (source_metadata[1].is_some() && kind == b"pHYs")
            || (source_metadata[2].is_some() && kind == b"gAMA")
        {
            replacements.push(pos..end);
        }
        pos = end;
    }
    // Remove every candidate copy of each source-provided field, then insert
    // after IHDR: sRGB/gAMA precede PLTE and every display field precedes IDAT.
    // Fields absent from the source retain the historical no-op behavior.
    for range in replacements.into_iter().rev() {
        candidate.data.drain(range);
    }
    candidate.data.splice(
        33..33,
        source_metadata.into_iter().flatten().flatten().copied(),
    );
    candidate.bytes = candidate.data.len();
    Ok(())
}
