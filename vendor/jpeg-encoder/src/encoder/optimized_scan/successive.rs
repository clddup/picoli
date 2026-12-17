//! Adaptive progressive JPEG AC scans, without restart intervals.
//! One or two initial scans transmit coarse magnitudes. Later scans send signs for
//! newly significant coefficients and correction bits for existing ones.
use super::{
    AlignedBlock, CodingClass, Component, EncodingError, HuffmanTable, JfifWrite, JfifWriter, Vec,
    measured, write_initial_band,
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
            return Err(EncodingError::InvalidConfiguration("AC trial size limit"));
        }
        self.data.extend_from_slice(bytes);
        Ok(())
    }
}

// Entropy bits + DHT + SOS give a safe byte lower bound. Stuffing can
// only increase the real length. Only close contests need exact counting.
fn byte_floor(blocks: &[AlignedBlock], start: usize, end: usize) -> usize {
    use crate::progressive::{AcEvent, initial_ac_events};
    let mut counts = [0u32; 257];
    counts[256] = 1;
    let mut payload = 0usize;
    initial_ac_events(blocks, start, end, 0, 0, |e| {
        if let AcEvent::Symbol { symbol, bits, .. } = e {
            counts[symbol as usize] += 1;
            payload += usize::from(bits);
        }
        Ok::<(), core::convert::Infallible>(())
    })
    .unwrap_or_else(|never| match never {});
    let table = HuffmanTable::new_optimized(counts);
    for &symbol in table.values() {
        payload += usize::from(table.get_for_value(symbol).0) * counts[symbol as usize] as usize;
    }
    // DHT (21 bytes plus symbols) and single-component SOS (10 bytes).
    31 + table.values().len() + payload.div_ceil(8)
}

// Each layout includes the actual DHT/SOS, padding and byte stuffing. Append
// a challenger after the incumbent, stopping as soon as it cannot win.
fn best_initial(
    component: &Component,
    blocks: &[AlignedBlock],
    shift: u8,
    limit: usize,
) -> Option<Vec<u8>> {
    let cuts = match shift {
        0 => [64, 3, 6], // Chroma: prefer the original single band on ties.
        1 => [6, 3, 10],
        _ => [6, 64, 3],
    };
    let mut data = Vec::new();
    data.try_reserve_exact(limit).ok()?;
    let encode = |data: &mut Vec<u8>, cut: usize, limit| {
        let mut writer = JfifWriter::new(Trial { data, limit });
        write_initial_band(&mut writer, component, blocks, 1, cut, 0, shift)?;
        if cut < 64 {
            write_initial_band(&mut writer, component, blocks, cut, 64, 0, shift)?;
        }
        Ok::<_, EncodingError>(())
    };
    encode(&mut data, cuts[0], limit).ok()?;
    for cut in &cuts[1..] {
        let base = data.len();
        let cap = limit.min(base.checked_mul(2)? - 1);
        if encode(&mut data, *cut, cap).is_ok() {
            data.drain(..base);
        } else {
            data.truncate(base);
        }
    }
    Some(data)
}

pub(in crate::encoder) fn adaptive(
    component: &Component,
    blocks: &[AlignedBlock],
    bands: &[(u8, u8)],
    luma: bool,
) -> Option<(Vec<u8>, u8)> {
    let scratch = blocks.len().checked_mul(128)?;
    if !luma {
        return best_initial(component, blocks, 0, scratch).map(|data| (data, 0));
    }
    let shift = if bands[0].1 == 10 { 2 } else { 1 };
    let bound: usize = bands
        .iter()
        .map(|&(a, b)| byte_floor(blocks, a as usize, b as usize))
        .sum();
    let limit = bound.checked_mul(2)?.min(scratch);
    let mut data = best_initial(component, blocks, shift, limit)?;
    let mut writer = JfifWriter::new(Trial {
        data: &mut data,
        limit,
    });
    for low in (0..shift).rev() {
        write_refinement(&mut writer, component, blocks, low).ok()?;
    }
    if data.len() >= bound {
        let mut bytes = 0u64;
        for &(a, b) in bands {
            bytes += measured(component, blocks, a as usize, b as usize, 0).ok()?;
        }
        if data.len() as u64 >= bytes {
            return None;
        }
    }
    Some((data, shift))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_bound_never_overstates_encoded_band_length() {
        let component = Component {
            id: 1,
            quantization_table: 0,
            dc_huffman_table: 0,
            ac_huffman_table: 0,
            horizontal_sampling_factor: 1,
            vertical_sampling_factor: 1,
        };
        let mut blocks = Vec::new();
        for i in 0..128 {
            let mut block = AlignedBlock::new([0; 64]);
            for k in 1..64 {
                if i % 5 != 0 && k % (i % 13 + 1) == 0 {
                    block.data[k] = ((i * k) % 511) as i16 - 255;
                }
            }
            blocks.push(block);
        }
        for n in [1, 2, 32, 128] {
            for (a, b) in [(1, 3), (3, 21), (21, 64), (1, 10), (10, 42), (42, 64)] {
                let floor = byte_floor(&blocks[..n], a, b);
                let bytes = measured(&component, &blocks[..n], a, b, 0).unwrap();
                assert!(floor as u64 <= bytes);
            }
        }
    }
}
