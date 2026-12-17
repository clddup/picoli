use super::{Args, sha256, write_new};
use picoli_core::{
    MAX_INPUT_BYTES,
    quality::{self, Strength},
};
use rayon::prelude::*;
use std::{
    error::Error,
    fs::{self, File},
    io::Read,
    path::Path,
    time::Instant,
};

struct Parallel(rayon::ThreadPool);

impl quality::SearchExecutor for Parallel {
    fn workers(&self) -> usize {
        self.0.current_num_threads()
    }

    fn map<I: Sync, T: Send>(&self, jobs: &[I], run: impl Fn(&I) -> T + Sync) -> Vec<T> {
        self.0.install(|| jobs.par_iter().map(&run).collect())
    }
}

pub(super) fn run(args: Args) -> Result<(), Box<dyn Error>> {
    let start = Instant::now();
    let strength = Strength::new(args.strength)?;
    let mut source = Vec::new();
    File::open(&args.input)?
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut source)?;
    let host_memory = super::resources::memory_budget(args.memory_mib)?;
    let input = quality::Compression::new(&source, strength, host_memory.budget_bytes)?;
    let reference = input.reference();
    let plan = input.worker_plan(args.jobs)?;
    let threads = plan.workers;
    if let Some(parent) = args.output.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(&args.output)?;
    eprintln!(
        "Strength {}%; {} search, {threads} workers; no file-size target",
        strength.percent(),
        reference.source_format
    );
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let search = input.search(&Parallel(pool))?;
    write_images(&args.output, &search)?;
    write_report(&args.output, &input, &search, &host_memory, &plan, start)?;
    let selected = search.selected();
    println!(
        "{}: {} -> {} bytes, {}, strength {}%",
        reference.source_format,
        source.len(),
        selected.bytes,
        selected.id,
        strength.percent()
    );
    println!(
        "Results: {}. Visual quality and competitor equivalence require separate evaluation.",
        args.output.display()
    );
    Ok(())
}

fn write_images(output: &Path, search: &quality::SearchResult) -> Result<(), Box<dyn Error>> {
    let selected = search.selected();
    let extension = if selected.format() == "jpeg" {
        "jpg"
    } else {
        "png"
    };
    for c in search.candidates() {
        write_new(&output.join(format!("{}.{}", c.id, extension)), &c.data)?;
    }
    write_new(
        &output.join(format!("selected.{extension}")),
        &selected.data,
    )
}

fn write_report(
    output: &Path,
    input: &quality::Compression<'_>,
    search: &quality::SearchResult,
    host_memory: &super::resources::HostMemory,
    plan: &picoli_core::resources::Plan,
    start: Instant,
) -> Result<(), Box<dyn Error>> {
    let reference = input.reference();
    let results = search.candidates();
    let selected = search.selected();
    let rejected: Vec<_> = search
        .rejected()
        .iter()
        .map(|job| format!("{job:?}"))
        .collect();
    let strength = input.strength();
    let report = serde_json::json!({
        "status":"experimental_default_not_perceptually_calibrated", "production_eligible":false,
        "strength_percent":strength.percent(), "error_limits":strength.limits(),
        "threads":plan.workers,"host_memory":host_memory,"resource_plan":plan,
        "resource_measurement":"estimates_not_peak_RSS",
        "elapsed_ms":start.elapsed().as_millis(),
        "source":{"sha256":sha256(input.source()),"bytes":input.source().len(),"format":reference.source_format,"dimensions":reference.pixels.dimensions()},
        "selected":{"id":selected.id,"bytes":selected.bytes,"sha256":sha256(&selected.data),"parameters":selected.parameters,"score":selected.score},
        "candidates":results,"rejected_profiles":rejected,
        "transparency":"per_pixel_alpha_preserved_no_matte; encoded_alpha_checked_when_present",
        "has_transparency":reference.alpha.is_some(),
        "quality_gate":"proxy_limits_met_human_equivalence_not_proven", "tinypng":"not_evaluated",
        "selection":"smallest same-format file within predeclared strength error bounds; original retained as exact fallback; no target byte count"
    });
    write_new(
        &output.join("report.json"),
        &serde_json::to_vec_pretty(&report)?,
    )
}

#[cfg(test)]
mod strength_tests {
    use super::*;
    use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn zero_strength_searches_png_jobs_and_preserves_all_samples() {
        let root = std::env::temp_dir().join(format!(
            "picoli-cli-zero-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        for transparent in [false, true] {
            let pixels = RgbaImage::from_fn(16, 16, |x, y| {
                let rgb = if (x + y) % 2 == 0 {
                    [240, 30, 10]
                } else {
                    [10, 60, 220]
                };
                let alpha = if transparent {
                    [0, 127, 255][(x % 3) as usize]
                } else {
                    255
                };
                Rgba([rgb[0], rgb[1], rgb[2], alpha])
            });
            let mut source = Vec::new();
            image::codecs::png::PngEncoder::new_with_quality(
                &mut source,
                image::codecs::png::CompressionType::Uncompressed,
                image::codecs::png::FilterType::NoFilter,
            )
            .write_image(pixels.as_raw(), 16, 16, ExtendedColorType::Rgba8)
            .unwrap();
            let input = root.join(format!("input-{transparent}.png"));
            let output = root.join(format!("output-{transparent}"));
            fs::write(&input, &source).unwrap();
            run(Args {
                optimize: true,
                input,
                output: output.clone(),
                target: 65_000,
                strength: 0,
                jobs: 1,
                memory_mib: Some(64),
            })
            .unwrap();
            let selected = fs::read(output.join("selected.png")).unwrap();
            assert!(selected.len() < source.len());
            assert_eq!(
                image::load_from_memory(&selected).unwrap().to_rgba8(),
                pixels
            );
            assert_eq!(
                fs::read(output.join("original-preserved.png")).unwrap(),
                source
            );
            let report: serde_json::Value =
                serde_json::from_slice(&fs::read(output.join("report.json")).unwrap()).unwrap();
            assert_eq!(report["strength_percent"], 0);
            assert!(
                report["candidates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["id"] == "png-lossless")
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod table_parameter_tests {
    use picoli_core::optimize::Parameters;

    #[test]
    fn allocated_jpeg_serializes_literal_table_coding_and_model_provenance() {
        let parameters = Parameters::JpegTableAllocated {
            control: Box::new(Parameters::Original {
                source_format: "jpeg",
            }),
            luma_quantization_table: vec![8; 64],
            rewritten_frequencies: vec![1, 17],
            scans_per_component: 4,
            eob_runs: true,
            scan_huffman: true,
            model: "v80_source_fdct_histogram_independent_ac_critical16_full_legal_q",
            allocation: "single_luma_tables",
            exchanges: 2,
        };
        let value = serde_json::to_value(parameters).unwrap();
        assert_eq!(value["format"], "jpeg_table_allocated");
        assert_eq!(
            value["luma_quantization_table"],
            serde_json::json!(vec![8; 64])
        );
        assert_eq!(value["rewritten_frequencies"], serde_json::json!([1, 17]));
        assert_eq!(value["scans_per_component"], 4);
        assert_eq!(value["eob_runs"], true);
        assert_eq!(value["scan_huffman"], true);
        assert_eq!(value["allocation"], "single_luma_tables");
        assert_eq!(value["exchanges"], 2);
        assert_eq!(
            value["model"],
            "v80_source_fdct_histogram_independent_ac_critical16_full_legal_q"
        );
        assert_eq!(value["control"]["source_format"], "jpeg");
    }
}
