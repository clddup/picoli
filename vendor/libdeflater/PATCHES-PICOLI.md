# Isolated Picoli research changes

This directory contains libdeflater 1.25.2, an Apache-2.0 Rust wrapper around the upstream C libdeflate codec. The original notices and license remain intact. The codec's compression algorithms are upstream work, not Picoli inventions. The C library has its own retained COPYING notice in libdeflate-sys.

The initial local changes add `Compressor::try_new`, preserving the original constructor while allowing a null C allocation to return `None`. The Rust allocator callbacks now use checked layout arithmetic, check allocation failure before writing a header, tolerate `free(NULL)`, and retain a sixteen-byte-aligned allocation header. The header stores the requested size so that freeing reconstructs the original Rust layout. The callback tests cover writable aligned storage, zero-size storage, overflow, and null freeing.

The empty workspace declaration isolates this research copy from parent workspace discovery. It does not change the library API or licensing.

The consuming probe uses Cargo resolver 2 and target-specific dependencies: native builds use the normal C allocator and do not enable `freestanding`; wasm32 builds enable upstream `freestanding` and `use_rust_alloc`. Enabling freestanding for native previously exported scalar C memory functions into an unoptimized native test and caused a severe slowdown. The interrupted test log and CPU sample are retained outside this directory. The same assertions must complete on the corrected build; interruption is not a passing test.

The allocator source is also included directly in the probe's native tests, so the exact callback implementation is tested without changing the normal native library allocator. Actual wasm32 execution remains a separate required check. This research does not claim a browser test, a Rust 1.88 toolchain test, a product promotion, or a compression result before those checks are performed.

## libdeflate-sys 1.27.0 / libdeflate 1.27

The sibling vendor/libdeflate-sys directory contains the build inputs from the
crates.io archive (SHA-256 aa4661836b2a47449413dab14ff61360085122df4a36739c8f8c9353979a9319).
Upstream's bindings, notices, and C library license are retained. Compare the
following files with that archive to review Picoli's changes:

- libdeflate/libdeflate.h and src/lib.rs: expose the opt-in residual model.
  The Rust wrapper supplies Compressor::enable_png_residuals for the local
  static build. Only lattice packing and graph-reordered trials opt in.
  Ordinary streams retain upstream match choices and cost initialization.
- build.rs: track the local C source tree for incremental builds.
- libdeflate/lib/bt_matchfinder.h: look up short prefixes of 4 and 5 bytes
  directly for residuals, hash 6 bytes for the binary tree, and coalesce consecutive matches
  with identical offsets. The two additional tables cost 256 KiB for levels
  10–12. Collisions can change which matches are found, not what they decode to.
- libdeflate/lib/deflate_compress.c: seed the first parse of residual blocks using
  the existing literals-only Huffman lengths for dense alphabets. For sparse
  two-pass blocks, increase estimated literal costs within the upstream bound.
- libdeflate/lib/wasm/find_min_cost_path.h (new): minimize packed unsigned costs
  over four lengths at a time on WASM SIMD builds. The scalar tie-breaking
  order and the DEFLATE format are unchanged.
