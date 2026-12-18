/* Picoli WASM implementation, licensed under the libdeflate COPYING terms. */
#ifndef LIB_WASM_FIND_MIN_COST_PATH_H
#define LIB_WASM_FIND_MIN_COST_PATH_H

#include <wasm_simd128.h>

static forceinline v128_t
deflate_packed_costs4(const u32 *lengths, const u32 *suffix, size_t pos)
{
	return wasm_i32x4_add(wasm_v128_load(lengths + pos),
			      wasm_v128_load(suffix + pos));
}

/* Match the scalar unsigned (cost, length) ordering, including wraparound
 * and ties. Overlap the last vector rather than reading beyond the range. */
static forceinline u32
deflate_min_packed_cost_wasm(const u32 *lengths, const u32 *suffix,
			     size_t first, size_t last)
{
	v128_t best;

	if (first + 2 >= last) {
		size_t mid = (first + last) / 2;
		u32 a = lengths[first] + suffix[first];
		u32 b = lengths[mid] + suffix[mid];
		u32 c = lengths[last] + suffix[last];

		return MIN(a, MIN(b, c));
	}
	best = deflate_packed_costs4(lengths, suffix, first);
	while (first + 3 < last) {
		first = MIN(first + 4, last - 3);
		best = wasm_u32x4_min(best,
			deflate_packed_costs4(lengths, suffix, first));
	}
	best = wasm_u32x4_min(best, wasm_i32x4_shuffle(best, best, 2, 3, 0, 1));
	best = wasm_u32x4_min(best, wasm_i32x4_shuffle(best, best, 1, 0, 3, 2));
	return wasm_u32x4_extract_lane(best, 0);
}

#define deflate_min_packed_cost_simd deflate_min_packed_cost_wasm
#define have_min_packed_cost_simd() 1
#define ATTRIBUTES

#endif
