# WASM compression regression harness

`wasm-bench.mjs` runs the actual `web/pkg` web-target WASM in Node without external dependencies. It extends the small synthetic-image approach in `web/tests/wasm-smoke.mjs`; it does not replace that smoke test or test the browser UI, worker pool, or batch scheduler.

## Run and record

Use Node 24 or newer. Build `web/pkg` with the commands in the root [README](../README.md#webassembly) if the binary and bindings are missing, then run these commands from the repository root.

```sh
node --test scripts/wasm-bench.test.mjs
node scripts/wasm-bench.mjs smoke

# Record the CURRENT working WASM. Choose a new filename for each baseline.
node scripts/wasm-bench.mjs record --baseline /tmp/picoli-baseline-3be3759.json

# After rebuilding a candidate, compare against that explicit baseline file.
node scripts/wasm-bench.mjs compare \
  --baseline /tmp/picoli-baseline-3be3759.json \
  --output /tmp/picoli-candidate.json
```

A baseline filename is just a label: it does not select or rebuild a Git revision. The initial reference is the current `3be3759` checkout and its working WASM, **not reconstructed measurements for an older version**. No historical performance numbers or full generated benchmark reports ship with the harness; the small committed size-only fixture below is the deliberate exception for automated regression checks.

Each report records the checkout revision and dirty status, WASM and JS-binding SHA-256 hashes, binary size and modification time, Cargo lockfile hash, installed tool versions, and relevant environment variables. The ignored `web/pkg` package has no embedded build-commit provenance, so the checkout revision does **not** certify which source produced an existing binary. For a source-verified baseline, build it yourself from the intended clean source revision using the documented build commands, then record it and retain the build log alongside the report. Installed tool versions and current flags describe the measuring environment, not verified past build inputs.

`record` requires `--baseline` and writes only that new file. `compare` requires an existing explicit baseline and optionally writes a new `--output` report. `smoke` uses the same corpus and checks with fewer repeats; it accepts an optional `--output` but no baseline. Every report write uses exclusive creation, so these commands never overwrite an existing baseline or candidate report.

Keep reports in `/tmp` or the already ignored `output/` directory; create `output/` yourself if you use it. Do not commit generated reports or private images. The harness reads only its fixed synthetic fixtures and never scans `samples/` or accepts private sample paths.

## Fixed corpus and checks

All five inputs are 96 × 64 pixels. The four generated RGBA PNGs contain seeded photo-like spatial color variation and noise, a smooth gradient, sharp lines, and flat regions with alpha values 0/64/128/255. PNG construction uses filter 0 and level-0 zlib, as in the existing smoke test, so these deliberately unoptimized inputs exercise compression rather than represent typical camera or already-optimized images.

The repository has no tracked JPEG image fixture. `fixtures/photo-noise.jpg` freezes a public synthetic JPEG made from the seeded photo-noise PNG through the working WASM's `baseline_encode(input, 'jpeg', 92)` at checkout `3be3759`. Its SHA-256 is `cc3b8cd809b960c41aa803f83c849ec7ef830223d8e9586aad0e72320ee5473d`. The harness reads these frozen JPEG bytes; it does not regenerate them with the candidate encoder. The unit tests pin every input's hash.

Every image runs at strengths 0, 50, and 100. Each of the 15 cases checks the following invariants:

- The PNG signature or JPEG SOI/EOI remains valid, and WASM header inspection reports the original format and dimensions.
- Strength 0 returns the exact input bytes, and no output exceeds its input size.
- Warmup and measured calls return deterministic bytes within the run.
- The output decodes to the original dimensions. Alpha values and fully transparent pixels' hidden RGB remain byte-exact.
- Decoded RGB RMSE stays at or below 64 on an 8-bit scale. This broad sanity ceiling catches gross corruption, not subtle visual regressions.

The PNG source reference pixels come directly from Node's inflate/unfilter of the synthetic input. JPEG reference pixels and all output pixels use `baseline_encode(..., 'png', 0)` as a decode/lossless-reencode bridge, followed by Node inflate/unfilter of its RGB, RGBA, grayscale, or indexed PNG. Output decoding shares the engine's decoder, so these checks are **not independent codec conformance tests**. Reports include RGB RMSE and maximum channel error; comparisons print RMSE deltas for manual review. An RGB RMSE delta alone does not fail a comparison, and neither the sanity ceiling nor these synthetic inputs prove perceptual equivalence.

## Default smoke size gate

`smoke` automatically checks all 15 cases against the committed `fixtures/wasm-size-baseline.json`; no manual baseline path or report generation is necessary. This compact fixture contains only input hashes, input/output byte counts, strengths, formats, dimensions, the measured WASM hash, and the explicit unverified compiled-source provenance. It records the existing working WASM at checkout `3be3759`, not an inferred historical build, and contains no timing data.

Each case allows growth of `max(baseline_bytes * 0.02, 64)` bytes. A larger increase exits with status 1 and identifies the failing case, so an automated job can run `node scripts/wasm-bench.mjs smoke` to block obvious size regressions without flaky timing gates. The output-must-not-exceed-input constraint remains independent and absolute, even when a baseline allowance would otherwise permit growth. The check also rejects changed input hashes, formats, dimensions, strengths, or missing cases rather than silently using an incompatible corpus.

Treat changes to the committed fixture as reviewed baseline changes: measure the intended working WASM, verify the fixed corpus, and update the size entries and provenance explicitly. The harness never rewrites this fixture automatically. No CI workflow changes are part of this harness.

## Compare thresholds

Manual `compare` uses the same default size rule: a case fails when its output grows by **more than both 2% and 64 bytes** relative to its explicit recorded report. Equivalently, the allowance is `max(baseline_bytes * 0.02, 64)`. These defaults avoid treating tiny absolute changes as failures; they do not tolerate an output larger than its original input.

Set explicit allowances when you need a stricter check. Zero allowances fail on any byte increase.

```sh
node scripts/wasm-bench.mjs compare \
  --baseline /tmp/picoli-baseline-3be3759.json \
  --max-size-percent 0 --max-size-bytes 0
```

Timings remain advisory by default, regardless of how much they change. You can explicitly gate per-case median increases on a controlled machine, but this tiny corpus includes submillisecond strength-0 calls and is not a good timing gate for shared machines.

```sh
node scripts/wasm-bench.mjs compare \
  --baseline /tmp/picoli-baseline-3be3759.json \
  --runs 10 --warmups 2 --max-time-percent 30
```

Record the baseline with matching `--runs` and `--warmups` for that experiment. Runs and warmups each accept integers from 1 to 100; ordinary record/compare runs use five measured repeats after one untimed warmup per case, while smoke uses two measured repeats. `--help` lists all options.

Comparisons reject mismatched harness/fixture fingerprints, strengths, input hashes, decoded-reference hashes, dimensions, or formats instead of comparing unlike workloads. After intentionally changing the harness or corpus, record a new baseline. Exit status 0 means all mandatory checks and enabled thresholds pass; status 1 means an invariant, comparison compatibility check, size threshold, explicitly enabled timing threshold, or execution fails.

## Measurement boundaries

The harness times only the synchronous `compress_experimental` call, including its JS/WASM transfers. Fixture generation, module initialization, hashing, validation, and decoded quality checks stay outside each timed interval. Reports retain every warm measured sample plus min/median/max; initialization time appears separately. Image/strength cases run serially in a fixed order on one shared WASM instance with automatic per-image memory planning.

Node/V8, CPU model and count, OS, architecture, total machine memory, and repetition settings make the environment visible. The comparison warns if these environment or repetition settings differ, but it still applies an explicitly requested timing threshold. CPU power state, background load, JIT, garbage collection, thermal changes, and case order can affect timings even after warming.

The reported final linear-memory size is not peak RSS, available memory, or a memory-safety benchmark. These small fixtures do not measure production throughput, large-image memory behavior, browser responsiveness, or concurrent worker scheduling. Use representative separately managed public corpora and real-browser measurements for those questions.

## Diagnose search and finishing losses locally

The native `ratio_probe` example reads only the image paths you supply and writes JSON lines to stdout. Production mode times the complete core call, then independently decodes and scores its output outside the timer. It checks the requested quality limits, format, dimensions, transparency, zero-strength passthrough, and output size.

```sh
cargo run --locked --release -p picoli-cli --example ratio_probe -- \
  production 50 /path/to/image.png

cargo run --locked --release -p picoli-cli --example ratio_probe -- \
  profiles 50 /path/to/image.png

# Decode and score an actual output file, including a result produced by WASM.
cargo run --locked --release -p picoli-cli --example ratio_probe -- \
  verify 50 /path/to/image.png /path/to/compressed.png
```

The PNG-only `profiles` mode finishes every existing palette/lossless/predictive job separately, instead of rejecting a job based on its intermediate size relative to the input. It uses the current fast finishers and each job's current mapping policy. It is an expanded-candidate diagnostic, not an exhaustive oracle, the old compressor, or a fair timing comparison with production: it repeats histogram construction and finishing work.

Production PNG finishing is shared by the CLI and WASM core and retains the existing single-winner stage order: palette reorder, the existing small-image rate pass, then adaptive libdeflate packing. It does not add a second palette/coherence search or retry a losing candidate after finishing. Those experiments reduced size but significantly increased runtime and are not enabled. Retained mapping optimizations must match the existing indices and scores, including tie-breaking and early rejection, rather than weaken quality checks. Validate both actual decoded outputs and controlled before/after runtime; a smaller file does not justify a noticeable slowdown.

Opt-in ignored tests inspect the complete palette/coherence grid, predictive steps, or exact-pixel DEFLATE level tradeoffs. They require local paths and do not run in ordinary CI. The palette-grid test verifies actual decoded quality and transparency; timings include diagnostic verification overhead and must not be presented as production timings.

```sh
PICOLI_RATIO_INPUT=/path/to/image.png PICOLI_RATIO_STRENGTH=50 \
  PICOLI_RATIO_COLORS=256,128 \
  cargo test --locked --release -p picoli-core \
  quality::ratio_tests::inspect_palette_grid -- --ignored --nocapture

# Probe finer gaps without re-running every coarse point or mapping mode.
PICOLI_RATIO_INPUT=/path/to/image.png PICOLI_RATIO_STRENGTH=95 \
  PICOLI_RATIO_COLORS=12 PICOLI_RATIO_MAPPING=approx \
  PICOLI_RATIO_COHERENCES=4608,5120,6144,7168 \
  cargo test --locked --release -p picoli-core \
  quality::ratio_tests::inspect_palette_grid -- --ignored --nocapture

PICOLI_RATIO_INPUT=/path/to/image.png PICOLI_RATIO_STRENGTH=50 \
  cargo test --locked --release -p picoli-core \
  quality::ratio_tests::inspect_predictive_steps -- --ignored --nocapture

PICOLI_RATIO_INPUT=/path/to/image.png PICOLI_RATIO_STRENGTH=50 \
  cargo test --locked --release -p picoli-core \
  quality::ratio_tests::compare_packing_levels -- --ignored --nocapture
```

Keep representative inputs, private filenames, and generated reports outside tracked source (for example, in ignored `samples/` and `output/`). Preserve the baseline binary and input hashes before making codec changes. Run before/after timing measurements serially on the same machine, without overlapping builds or other benchmarks; overlapping diagnostic jobs are useful for byte comparisons, not trustworthy speed comparisons.
