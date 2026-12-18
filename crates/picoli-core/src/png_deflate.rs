//! Exact-pixel PNG recompression at a size-dependent libdeflate level.
//! Uses the locally patched C libdeflate via libdeflater.
use crate::{
    Error, Reference,
    analysis::Analysis,
    optimize::{Candidate, Parameters},
    png_encode::Deflate,
    quality::{self, Strength},
};
use std::{borrow::Cow, ops::Range};

// Optional-stage allowance for the fixed upstream context and scratch; this is
// admission accounting, not an allocator or process memory ceiling.
const BACKEND_ALLOWANCE: u64 = 32 * 1024 * 1024;

struct Png<'a> {
    chunks: Vec<([u8; 4], Range<usize>)>,
    idat: Cow<'a, [u8]>,
    filtered_size: usize,
    indexed: Option<(usize, usize)>,
    truecolor: Option<(usize, usize, usize)>,
}
fn parse(input: &[u8]) -> Result<Option<Png<'_>>, Error> {
    if input.len() < 33 || input.get(..8) != Some(b"\x89PNG\r\n\x1a\n") {
        return Err(Error::Encoding(
            "PNG deflate finisher received invalid PNG".into(),
        ));
    }
    let mut chunks = Vec::new();
    let mut idat: Cow<'_, [u8]> = Cow::Borrowed(&[]);
    let mut supported = true;
    let mut pos = 8usize;
    while pos + 12 <= input.len() {
        let size = u32::from_be_bytes(input[pos..pos + 4].try_into().unwrap()) as usize;
        let end = pos
            .checked_add(size)
            .and_then(|p| p.checked_add(12))
            .ok_or_else(|| Error::Encoding("PNG chunk overflow".into()))?;
        if end > input.len() {
            return Err(Error::Encoding("Truncated PNG chunk".into()));
        }
        let kind: [u8; 4] = input[pos + 4..pos + 8].try_into().unwrap();
        let crc = u32::from_be_bytes(input[end - 4..end].try_into().unwrap());
        if crc32fast::hash(&input[pos + 4..end - 4]) != crc {
            return Err(Error::Encoding("PNG chunk CRC mismatch".into()));
        }
        supported &= matches!(
            &kind,
            b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND" | b"pHYs" | b"sRGB" | b"gAMA"
        );
        if &kind == b"IDAT" {
            let part = &input[pos + 8..end - 4];
            if idat.is_empty() {
                idat = Cow::Borrowed(part);
            } else if !part.is_empty() {
                idat.to_mut().extend_from_slice(part);
            }
        }
        chunks.push((kind, pos..end));
        pos = end;
        if &kind == b"IEND" {
            break;
        }
    }
    if pos != input.len()
        || chunks.first().map(|c| c.0) != Some(*b"IHDR")
        || chunks.last().map(|c| c.0) != Some(*b"IEND")
        || idat.is_empty()
    {
        return Err(Error::Encoding("Incomplete PNG chunks".into()));
    }
    // No unsupported input becomes a new global processing error: this is an
    // optional <=8-bit, noninterlaced pass, not a general standalone PNG reader.
    if !supported
        || input[28] != 0
        || !matches!(input[24], 1 | 2 | 4 | 8)
        || (chunks.iter().any(|(kind, _)| kind == b"gAMA")
            && crate::inspect_png_chunks(input).is_err())
    {
        return Ok(None);
    }
    let width = u32::from_be_bytes(input[16..20].try_into().unwrap()) as usize;
    let height = u32::from_be_bytes(input[20..24].try_into().unwrap()) as usize;
    let samples = match input[25] {
        0 | 3 => 1usize,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Ok(None),
    };
    let filtered_size = width
        .checked_mul(samples)
        .and_then(|n| n.checked_mul(usize::from(input[24])))
        .and_then(|n| n.checked_add(7))
        .map(|n| n / 8)
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_mul(height));
    let Some(filtered_size) = filtered_size else {
        return Ok(None);
    };
    Ok(Some(Png {
        chunks,
        idat,
        filtered_size,
        indexed: (input[24..26] == [8, 3]).then_some((width, height)),
        truecolor: (input[24] == 8 && matches!(input[25], 2 | 6))
            .then_some((width, height, samples)),
    }))
}
fn add_chunk(output: &mut Vec<u8>, kind: &[u8; 4], bytes: &[u8]) {
    output.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    output.extend_from_slice(kind);
    output.extend_from_slice(bytes);
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(bytes);
    output.extend_from_slice(&crc.finalize().to_be_bytes());
}
pub(crate) struct Trial {
    pub data: Vec<u8>,
    pub zlib_bytes: usize,
    #[cfg(test)]
    reused_stream: bool,
    policy: &'static str,
}
#[cfg(test)]
pub(crate) fn candidate(input: &[u8], budget: u64) -> Result<Option<Trial>, Error> {
    candidate_with_level(input, budget, 12)
}

#[cfg(test)]
pub(crate) fn candidate_with_level(
    input: &[u8],
    budget: u64,
    level_num: i32,
) -> Result<Option<Trial>, Error> {
    let Some(parsed) = parse(input)? else {
        return Ok(None);
    };
    repack(input, parsed, budget, level_num)
}

fn compress(filtered: &[u8], profile: Deflate) -> Result<Option<Vec<u8>>, Error> {
    let Some(mut compressor) = profile.compressor()? else {
        return Ok(None);
    };
    let bound = compressor.zlib_compress_bound(filtered.len());
    let mut compressed = Vec::new();
    if compressed.try_reserve_exact(bound).is_err() {
        return Ok(None);
    }
    compressed.resize(bound, 0);
    let size = compressor
        .zlib_compress(filtered, &mut compressed)
        .map_err(|e| Error::Encoding(format!("Deflate compression failed: {e:?}")))?;
    compressed.truncate(size);
    Ok(Some(compressed))
}

type Stream = (Vec<u8>, Option<Vec<u8>>, i32);
fn choose_stream(
    filtered: &[u8],
    level: i32,
    reordered: Option<crate::png_rate::graph::Reordered>,
) -> Result<Option<Stream>, Error> {
    if let Some(graph) = reordered
        && let Some(data) = compress(&graph.rows, Deflate::Residual(graph.level))?
    {
        drop(graph.rows);
        if graph.compare_original
            && let Some(original) = compress(filtered, Deflate::Standard(level))?
            && original.len() <= data.len()
        {
            return Ok(Some((original, None, level)));
        }
        return Ok(Some((data, Some(graph.palette), graph.level)));
    }
    Ok(compress(filtered, Deflate::Standard(level))?.map(|data| (data, None, level)))
}

fn repack(
    input: &[u8],
    parsed: Png<'_>,
    budget: u64,
    level_num: i32,
) -> Result<Option<Trial>, Error> {
    if parsed.filtered_size as u64 > budget / 4 {
        return Ok(None);
    }
    let mut filtered =
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&parsed.idat, parsed.filtered_size)
            .map_err(|e| Error::Encoding(e.to_string()))?;
    if filtered.len() != parsed.filtered_size {
        return Err(Error::Encoding("PNG filtered row length mismatch".into()));
    }
    // The raw plane replaces the final compression buffer during pricing;
    // both compressors are sequential within the backend allowance.
    let refiltered = level_num == 10
        && parsed.truecolor.is_some_and(|(width, height, bpp)| {
            crate::png_rate::strips::refilter(&mut filtered, width, height, bpp).is_some()
        });
    // Index changes must never detach a transparency table from its palette.
    // The bounded graph and row scratch are released before final compression.
    let reordered = if level_num == 12
        && let Some((width, height)) = parsed.indexed
        && !parsed.chunks.iter().any(|c| &c.0 == b"tRNS")
        && let Some((_, range)) = parsed.chunks.iter().find(|c| &c.0 == b"PLTE")
    {
        crate::png_rate::graph::adapt(
            &filtered,
            width,
            height,
            &input[range.start + 8..range.end - 4],
        )
    } else {
        None
    };
    let Some((compressed, palette, level_num)) = choose_stream(&filtered, level_num, reordered)?
    else {
        return Ok(None);
    };
    drop(filtered);
    // IDAT boundaries have no effect on DEFLATE history. Coalesce them even
    // when the input zlib stream beats recompression, saving 12 B per boundary.
    let reused_stream = parsed.idat.len() <= compressed.len();
    let stream = if reused_stream {
        parsed.idat.as_ref()
    } else {
        &compressed
    };
    let zlib_bytes = stream.len();
    if zlib_bytes > i32::MAX as usize {
        return Ok(None);
    }
    let non_idat = parsed
        .chunks
        .iter()
        .filter(|c| &c.0 != b"IDAT")
        .map(|c| c.1.len())
        .sum::<usize>();
    let capacity = zlib_bytes
        .checked_add(non_idat)
        .and_then(|n| n.checked_add(8 + 12))
        .ok_or_else(|| Error::Encoding("PNG output size overflow".into()))?;
    let mut data = Vec::with_capacity(capacity);
    data.extend_from_slice(&input[..8]);
    let mut written = false;
    for (kind, range) in parsed.chunks {
        if &kind == b"IDAT" {
            if !written {
                add_chunk(&mut data, b"IDAT", stream);
                written = true;
            }
        } else if &kind == b"PLTE"
            && !reused_stream
            && let Some(rgb) = &palette
        {
            add_chunk(&mut data, b"PLTE", rgb);
        } else {
            data.extend_from_slice(&input[range]);
        }
    }
    let policy = match level_num {
        _ if reused_stream => "idat_coalesced_v1",
        10 if palette.is_some() => "libdeflate10_graph_v1",
        11 if palette.is_some() => "libdeflate11_graph_v1",
        10 if refiltered => "libdeflate10_strips_v1",
        10 => "libdeflate10_v1",
        11 => "libdeflate11_v1",
        _ => "libdeflate12_v1",
    };
    Ok(Some(Trial {
        data,
        zlib_bytes,
        #[cfg(test)]
        reused_stream,
        policy,
    }))
}
fn estimate(pixels: u64, source: u64, control: u64, retained: u64) -> Option<u64> {
    // Conservative optional-stage admission, not an allocator ceiling. Include
    // resident source/analysis, decoded current frame, growing PNG/inflate
    // buffers, retained candidate capacities and a separate backend allowance.
    pixels
        .checked_mul(64)?
        .checked_add(source)?
        .checked_add(control.checked_mul(4)?)?
        .checked_add(retained)?
        .checked_add(BACKEND_ALLOWANCE)
}
fn admitted(peak: Option<u64>, budget: u64) -> bool {
    peak.is_some_and(|n| n <= budget)
}
pub(crate) fn refine(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    refine_impl(
        source,
        reference,
        analysis,
        candidates,
        strength,
        Some(12),
        true,
    )
}

pub(crate) fn refine_fast(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
) -> Result<(), Error> {
    refine_impl(
        source,
        reference,
        analysis,
        candidates,
        strength,
        None,
        cfg!(debug_assertions),
    )
}

fn fast_level(winner: &Candidate, filtered_size: usize) -> i32 {
    if filtered_size > 512 * 1024 {
        return 10;
    }
    // Unfiltered masks mostly contain long runs. Level 11 retains the
    // near-optimal parser without the deepest match search.
    match winner.parameters {
        Parameters::Png {
            mapping: crate::palette::MASK_MAPPING,
            filter: "none",
            ..
        } => 11,
        _ => 12,
    }
}

fn refine_impl(
    source: &[u8],
    reference: &Reference,
    analysis: &Analysis,
    candidates: &mut Vec<Candidate>,
    strength: Strength,
    fixed_level: Option<i32>,
    verify_decode: bool,
) -> Result<(), Error> {
    if reference.source_format != "png" {
        return Ok(());
    }
    let Some(winner) = quality::best(candidates.iter(), strength) else {
        return Ok(());
    };
    if matches!(winner.parameters, Parameters::PngDeflatePacked { .. }) {
        return Ok(());
    }
    if winner.format() != "png" {
        return Ok(());
    }
    let retained = candidates
        .iter()
        .try_fold(0u64, |n, c| n.checked_add(c.data.capacity() as u64));
    let pixels = u64::from(reference.pixels.width()) * u64::from(reference.pixels.height());
    let peak = retained.and_then(|n| estimate(pixels, source.len() as u64, winner.bytes as u64, n));
    if !admitted(peak, analysis.memory_budget_bytes) {
        return Ok(());
    }
    let Some(parsed) = parse(&winner.data)? else {
        return Ok(());
    };
    let level = fixed_level.unwrap_or_else(|| fast_level(winner, parsed.filtered_size));
    let Some(trial) = repack(&winner.data, parsed, analysis.memory_budget_bytes, level)? else {
        return Ok(());
    };
    if trial.data.len() >= winner.bytes {
        return Ok(());
    }
    if verify_decode {
        let before = crate::decode_with_budget(&winner.data, analysis.memory_budget_bytes)?;
        crate::png_rate::verify_current(&before, &trial.data, analysis.memory_budget_bytes)?;
    }
    candidates.push(Candidate {
        id: format!("{}-deflate-packed", winner.id),
        parameters: Parameters::PngDeflatePacked {
            policy: trial.policy,
            zlib_bytes: trial.zlib_bytes,
        },
        bytes: trial.data.len(),
        data: trial.data,
        score: winner.score.clone(),
    });
    Ok(())
}
#[cfg(test)]
mod tests;
