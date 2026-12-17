use super::{Analysis, Mapper, Reference, distance, key};
use image::RgbImage;

impl Mapper<'_> {
    pub(crate) fn map(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
    ) -> (Vec<u8>, RgbImage) {
        self.map_impl(reference, analysis, coherence, false, |_, _, _| true)
            .expect("unbounded mapping cannot reject a pixel")
    }

    pub(crate) fn map_transparent_scored(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        limits: crate::quality::Limits,
    ) -> Option<(Vec<u8>, RgbImage, crate::analysis::Score)> {
        let alpha = reference.alpha.as_ref()?;
        let mut scorer =
            crate::analysis::transparent::TransparentScorer::new(analysis, alpha, Some(limits));
        let (indices, rgb) = self.map_impl(reference, analysis, coherence, true, |_, _, px| {
            scorer.push_rgb(px)
        })?;
        let score = scorer.finish()?;
        Some((indices, rgb, score))
    }

    #[cfg(test)]
    pub(crate) fn map_scored(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        context: &crate::analysis::opaque::OpaqueContext<'_>,
    ) -> Option<(Vec<u8>, RgbImage, crate::analysis::Score)> {
        debug_assert!(reference.alpha.is_none());
        self.captured_tiles.clear();
        let mut scorer = context.start();
        let (indices, rgb) =
            self.map_impl(reference, analysis, coherence, true, |i, value, _| {
                scorer.push(i, value)
            })?;
        Some((indices, rgb, scorer.finish()))
    }

    #[cfg(test)]
    pub(crate) fn map_scored_indices(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        nearest_indices: Option<&[u8]>,
        context: &crate::analysis::opaque::OpaqueContext<'_>,
    ) -> Option<(Vec<u8>, crate::analysis::Score)> {
        let cached = nearest_indices.map(|indices| (indices, &[][..]));
        let (indices, _, score) =
            self.map_scored_indices_cached(reference, analysis, coherence, cached, false, context)?;
        Some((indices, score))
    }

    fn mask(&mut self, pixel: [u8; 3], value: [i32; 3]) -> [u64; 4] {
        let cell = key(pixel);
        if !self.two_nearest.is_empty() {
            let [a, b] = self.two_nearest[cell];
            let mut mask = [0; 4];
            mask[usize::from(a) / 64] |= 1 << (a % 64);
            mask[usize::from(b) / 64] |= 1 << (b % 64);
            return mask;
        }
        let mask = self.masks[cell];
        if self.nearest_cache.is_empty() {
            return mask;
        }
        let i = self.nearest(pixel, value, mask);
        let mut mask = [0; 4];
        mask[usize::from(i) / 64] = 1 << (i % 64);
        mask
    }

    #[inline]
    fn choose(
        &self,
        mask: [u64; 4],
        original: [i32; 3],
        weight: u8,
        alpha: Option<u8>,
        coherence: u32,
        neighbors: [Option<u8>; 2],
    ) -> u8 {
        let allowed = if self.bounded_neighbors {
            let mut nearest = u64::MAX;
            for (word, mut bits) in mask.into_iter().enumerate() {
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    nearest = nearest.min(distance(self.values[word * 64 + bit], original));
                }
            }
            nearest.max(self.neighbor_ceiling[usize::from(weight)])
        } else {
            u64::MAX
        };
        let mut best = (u64::MAX, 0u8);
        for (word, mut bits) in mask.into_iter().enumerate() {
            while bits != 0 {
                let bit = bits.trailing_zeros() as usize;
                let index = (word * 64 + bit) as u8;
                bits &= bits - 1;
                let raw_error = distance(self.values[usize::from(index)], original);
                if raw_error > allowed {
                    continue;
                }
                let mut error = raw_error * u64::from(weight);
                if let Some(alpha) = alpha {
                    let a = u64::from(alpha);
                    error = error * a * a / (255 * 255);
                }
                let transitions =
                    neighbors.iter().flatten().filter(|&&c| c != index).count() as u64;
                best = best.min((error + u64::from(coherence) * transitions, index));
            }
        }
        best.1
    }

    fn map_impl(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        start_small: bool,
        mut accept: impl FnMut(usize, [i32; 3], [u8; 3]) -> bool,
    ) -> Option<(Vec<u8>, RgbImage)> {
        let width = reference.pixels.width() as usize;
        let len = analysis.colors.len();
        let capacity = if start_small {
            (width * 16).min(len)
        } else {
            len
        };
        let mut indices: Vec<u8> = Vec::with_capacity(capacity);
        let mut rgb_raw = Vec::with_capacity(capacity * 3);

        let alpha_raw = reference.alpha.as_ref().map(|a| a.as_raw().as_slice());
        let weights = &analysis.weights;
        for (i, pixel) in reference.pixels.pixels().enumerate() {
            let neighbors = [
                (i % width > 0).then(|| indices[i - 1]),
                (i >= width).then(|| indices[i - width]),
            ];

            let mut mask = self.mask(pixel.0, analysis.colors.at(i));
            for &index in neighbors.iter().flatten() {
                mask[usize::from(index) / 64] |= 1 << (index % 64);
            }
            let chosen = self.choose(
                mask,
                analysis.colors.at(i),
                weights[i],
                alpha_raw.map(|a| a[i]),
                coherence,
                neighbors,
            );
            indices.push(chosen);

            let mapped_rgb = if alpha_raw.is_some_and(|a| a[i] == 0) {
                pixel.0 // Preserve invisible RGB independently of the mapped index.
            } else {
                self.palette[usize::from(chosen)]
            };
            rgb_raw.extend_from_slice(&mapped_rgb);
            if !accept(i, self.values[usize::from(chosen)], mapped_rgb) {
                return None;
            }
        }
        let rgb = RgbImage::from_raw(reference.pixels.width(), reference.pixels.height(), rgb_raw)
            .expect("mapped RGB length matches dimensions");
        Some((indices, rgb))
    }
}

pub(crate) fn map(
    reference: &Reference,
    analysis: &Analysis,
    palette: &[[u8; 3]],
    coherence: u32,
) -> (Vec<u8>, RgbImage) {
    Mapper::new(reference, palette, false).map(reference, analysis, coherence)
}
