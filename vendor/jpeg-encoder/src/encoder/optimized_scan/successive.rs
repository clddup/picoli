//! Optional progressive JPEG luma AC refinement, without restart intervals.
//! The first two scans transmit coarse magnitudes. Later scans send signs for
//! newly significant coefficients and correction bits for existing ones.
use super::{
    AlignedBlock, CodingClass, Component, Counter, EncodingError, HuffmanTable, JfifWrite,
    JfifWriter, Vec, write_band, write_initial_band,
};

#[derive(Clone, Copy, Default)]
struct Bits {
    value: u64,
    len: u8,
}

impl Bits {
    fn push(&mut self, bit: u16) {
        self.value = (self.value << 1) | u64::from(bit);
        self.len += 1;
    }

    fn write<W: JfifWrite>(self, writer: &mut JfifWriter<W>) -> Result<(), EncodingError> {
        let mut left = self.len;
        while left > 0 {
            let n = left.min(16);
            left -= n;
            writer.write_bits((self.value >> left) as u32 & ((1 << n) - 1), n)?;
        }
        Ok(())
    }
}

enum Event {
    Symbol(u8, u16, u8),
    Correction(Bits),
}

// Pending correction bits follow the EOBRUN, not the individual block.
// Bound scratch independently of image size and use exactly the same flush
// boundaries for the frequency pass and the writer.
fn events<E>(
    blocks: &[AlignedBlock],
    low: u8,
    mut emit: impl FnMut(Event) -> Result<(), E>,
) -> Result<(), E> {
    let mut tail = [Bits::default(); 64];
    let mut used = 0;
    let mut run = 0u16;
    let flush = |run: &mut u16, pending: &[Bits], emit: &mut dyn FnMut(Event) -> Result<(), E>| {
        if *run != 0 {
            let n = run.ilog2() as u8;
            emit(Event::Symbol(n << 4, *run - (1 << n), n))?;
            for &bits in pending {
                emit(Event::Correction(bits))?;
            }
            *run = 0;
        }
        Ok(())
    };
    for block in blocks {
        let mut next = 1;
        let mut zeros = 0;
        let mut corrections = Bits::default();
        // At most three groups of 16 zeros in 63 AC positions. Defer ZRLs:
        // if no new coefficient follows, all these bits belong to the EOB.
        let mut splits = [0; 3];
        let mut last_new = 0;
        for (z, value) in block.nonzero(1, 64) {
            let magnitude = value.unsigned_abs() >> low;
            if magnitude == 0 {
                continue;
            }
            let previous = zeros;
            zeros += z - next;
            next = z + 1;
            for split in &mut splits[previous / 16..zeros / 16] {
                *split = corrections.len;
            }
            if magnitude > 1 {
                corrections.push(magnitude & 1);
                continue;
            }
            if run != 0 {
                flush(&mut run, &tail[..used], &mut emit)?;
                used = 0;
            }
            let mut sent = 0;
            for &end in &splits[..zeros / 16] {
                emit(Event::Symbol(0xf0, 0, 0))?;
                emit(Event::Correction(Bits {
                    value: corrections.value >> (corrections.len - end),
                    len: end - sent,
                }))?;
                sent = end;
            }
            emit(Event::Symbol(
                ((zeros % 16) as u8) << 4 | 1,
                u16::from(value > 0),
                1,
            ))?;
            corrections.len -= sent;
            emit(Event::Correction(corrections))?;
            last_new = z;
            corrections = Bits::default();
            zeros = 0;
        }
        if last_new != 63 {
            run += 1;
            if corrections.len != 0 {
                tail[used] = corrections;
                used += 1;
            }
            if run == 32767 || used == tail.len() {
                flush(&mut run, &tail[..used], &mut emit)?;
                used = 0;
            }
        }
    }
    flush(&mut run, &tail[..used], &mut emit)
}

fn write_refinement<W: JfifWrite>(
    writer: &mut JfifWriter<W>,
    component: &Component,
    blocks: &[AlignedBlock],
    low: u8,
) -> Result<(), EncodingError> {
    let mut freq = [0u32; 257];
    freq[256] = 1;
    events(blocks, low, |event| {
        if let Event::Symbol(symbol, ..) = event {
            freq[usize::from(symbol)] += 1;
        }
        Ok::<(), core::convert::Infallible>(())
    })
    .unwrap_or_else(|never| match never {});
    let table = HuffmanTable::new_optimized(freq);
    writer.write_huffman_segment(CodingClass::Ac, component.ac_huffman_table, &table)?;
    writer.write_scan_header_at(&[component], Some((1, 63)), low + 1, low)?;
    events(blocks, low, |event| match event {
        Event::Symbol(symbol, value, bits) => {
            writer.huffman_encode_value(bits, symbol, value, &table)
        }
        Event::Correction(corrections) => corrections.write(writer),
    })?;
    writer.finalize_bit_buffer()
}

struct Trial<'a> {
    data: &'a mut Vec<u8>,
    limit: usize,
}
impl JfifWrite for Trial<'_> {
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), EncodingError> {
        if bytes.len() > self.limit - self.data.len() {
            return Err(EncodingError::InvalidConfiguration("Luma trial size limit"));
        }
        self.data.extend_from_slice(bytes);
        Ok(())
    }
}

/// Return a complete AC stream only if strictly smaller than the original
/// bands, including tables, scan headers, stuffing and padding. No block copy.
pub(in crate::encoder) fn smaller(
    component: &Component,
    blocks: &[AlignedBlock],
    bands: &[(u8, u8)],
    shift: u8,
) -> Option<Vec<u8>> {
    let mut bytes = 0;
    let mut counter = JfifWriter::new(Counter(&mut bytes));
    for &(start, end) in bands {
        write_band(
            &mut counter,
            component,
            blocks,
            usize::from(start),
            usize::from(end),
            0,
        )
        .ok()?;
    }
    // One scratch stream at most the size of the raw luma FDCT reserve.
    let limit = usize::try_from(bytes)
        .ok()?
        .checked_sub(1)?
        .min(blocks.len().checked_mul(128)?);
    let mut data = Vec::new();
    data.try_reserve_exact(limit).ok()?;
    let mut writer = JfifWriter::new(Trial {
        data: &mut data,
        limit,
    });
    for (start, end) in [(1, 6), (6, 64)] {
        write_initial_band(&mut writer, component, blocks, start, end, 0, shift).ok()?;
    }
    for low in (0..shift).rev() {
        write_refinement(&mut writer, component, blocks, low).ok()?;
    }
    Some(data)
}
