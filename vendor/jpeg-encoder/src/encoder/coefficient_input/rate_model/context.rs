//! Exact standard independent-AC single-category replacement deltas.
use super::{CoefficientRateModel, ZIGZAG};
impl CoefficientRateModel {
    /// For every NATURAL AC position, report the change in independent standard
    /// Huffman bits for replacing its coefficient by category0..10 (0=zero).
    /// Sign/amplitude value within a category does not affect this bit count.
    /// Neighbors stay at their CURRENT categories. Summing multiple frequency
    /// replacements is only a linearized proposal model, not exact joint rate.
    pub fn category_replacement_deltas(
        &self,
        natural: &[i16; 64],
        chroma: bool,
    ) -> Option<[[i32; 11]; 64]> {
        let mut categories = [0u8; 64];
        for position in 1..64 {
            categories[position] = (16
                - natural[ZIGZAG[position] as usize & 63]
                    .unsigned_abs()
                    .leading_zeros()) as u8;
            if categories[position] > 10 {
                return None;
            }
        }
        let codes = &self.codes[usize::from(chroma)];
        let token = |run: usize, category: usize| -> Option<i32> {
            let symbol = (run % 16) * 16 + category;
            if category == 0 || codes[symbol] == 0 || (run >= 16 && codes[240] == 0) {
                return None;
            }
            Some(
                (run / 16) as i32 * i32::from(codes[240])
                    + i32::from(codes[symbol])
                    + category as i32,
            )
        };
        let eob_bits = codes[0];
        if eob_bits == 0 {
            return None;
        }
        let zrl_bits = codes[240];
        let mut result = [[0; 11]; 64];
        for (start, end) in crate::progressive::ac_ranges(self.scans) {
            let mut left = [0u8; 64];
            let mut next = [end as u8; 64];
            let mut run = 0u8;
            for position in start..end {
                left[position] = run;
                if categories[position] == 0 {
                    run += 1;
                } else {
                    run = 0;
                }
            }
            let mut after = end as u8;
            for position in (start..end).rev() {
                next[position] = after;
                if categories[position] != 0 {
                    after = position as u8;
                }
            }
            for position in start..end {
                let left_run = usize::from(left[position]);
                let following = usize::from(next[position]);
                let right = following - position - 1;
                let zero_cost = if following < end {
                    token(left_run + 1 + right, usize::from(categories[following]))
                } else {
                    Some(i32::from(eob_bits))
                }?;
                let nonzero_suffix = if following < end {
                    token(right, usize::from(categories[following]))?
                } else if right > 0 {
                    i32::from(eob_bits)
                } else {
                    0
                };
                if left_run >= 16 && zrl_bits == 0 {
                    return None;
                }
                let prefix_zrl = (left_run / 16) as i32 * i32::from(zrl_bits);
                let row = (left_run % 16) * 16;
                let current_cat = usize::from(categories[position]);
                let baseline = if current_cat == 0 {
                    zero_cost
                } else {
                    let sym_bits = codes[row + current_cat];
                    if sym_bits == 0 {
                        return None;
                    }
                    prefix_zrl + i32::from(sym_bits) + current_cat as i32 + nonzero_suffix
                };
                let dst = &mut result[ZIGZAG[position] as usize & 63];
                dst[0] = zero_cost - baseline;
                let delta_base = prefix_zrl + nonzero_suffix - baseline;
                for category in 1..11 {
                    let sym_bits = codes[row + category];
                    if sym_bits == 0 {
                        return None;
                    }
                    dst[category] = delta_base + i32::from(sym_bits) + category as i32;
                }
            }
        }
        Some(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_context_delta_matches_complete_rate_for_signed_sparse_dense_and_zrl_blocks() {
        let mut seed = 80u64;
        for scans in [2, 4] {
            for chroma in [false, true] {
                let model = CoefficientRateModel::new(scans).unwrap();
                for pattern in 0..48 {
                    let mut natural = [0; 64];
                    natural[0] = i16::MAX;
                    for (i, value) in natural.iter_mut().enumerate().skip(1) {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        if pattern == 0
                            || (pattern % 3 == 0 && i % 17 != 0)
                            || (pattern % 3 == 1 && seed & 3 != 0)
                        {
                            continue;
                        }
                        *value = ((seed >> 32) % 31) as i16 - 15;
                    }
                    let baseline = model.bits(&natural, chroma).unwrap() as i32;
                    let table = model.category_replacement_deltas(&natural, chroma).unwrap();
                    assert_eq!(table[0], [0; 11]);
                    for position in 1..64 {
                        let index = CoefficientRateModel::natural_index(position).unwrap();
                        for (category, &delta) in table[index].iter().enumerate() {
                            for sign in [-1i16, 1] {
                                let mut replacement = natural;
                                replacement[index] = if category == 0 {
                                    0
                                } else {
                                    sign * (1i16 << (category - 1))
                                };
                                assert_eq!(
                                    delta,
                                    model.bits(&replacement, chroma).unwrap() as i32 - baseline,
                                    "{:?}",
                                    (scans, chroma, pattern, position, category)
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
