use image::{ExtendedColorType, ImageEncoder, Rgb, RgbImage, codecs::png::PngEncoder};
use picoli_core::quality::{Strength, compress_with_budget};
use std::{fs, process::Command};

// Exactly 131072 pixels: exercise the deferred palette path, not just tiny PNGs.
fn light_detail_png() -> Vec<u8> {
    let mut seed = 777u32;
    let image = RgbImage::from_fn(512, 256, |x, y| {
        if x < 200 {
            Rgb([249; 3])
        } else if y % 32 < 3 && x % 7 < 3 {
            Rgb([55, 34, 67])
        } else {
            Rgb(std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                215 + (seed >> 24) as u8 % 34
            }))
        }
    });
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(image.as_raw(), 512, 256, ExtendedColorType::Rgb8)
        .unwrap();
    png
}

fn check_cli(input: &[u8], format: &str, require_refit: bool) {
    let expected = compress_with_budget(input, Strength::default(), 128 << 20).unwrap();
    if require_refit {
        assert!(expected.id.ends_with("-palette-refit"), "{}", expected.id);
    }
    let root = std::env::temp_dir().join(format!("picoli-parity-{}-{format}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let source = root.join(format!("input.{format}"));
    fs::write(&source, input).unwrap();
    let mut serial = None;
    for jobs in ["1", "4"] {
        let out = root.join(jobs);
        let result = Command::new(env!("CARGO_BIN_EXE_picoli"))
            .arg("optimize")
            .arg(&source)
            .arg(&out)
            .args(["--jobs", jobs, "--memory-mib", "128"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(out.join("report.json")).unwrap()).unwrap();
        assert_eq!(report["selected"]["id"], expected.id);
        let profiles = (&report["candidates"], &report["rejected_profiles"]);
        if let Some((ref candidates, ref rejected)) = serial {
            assert_eq!(profiles, (candidates, rejected));
        } else {
            serial = Some((profiles.0.clone(), profiles.1.clone()));
        }
        for name in ["selected", expected.id.as_str()] {
            let bytes = fs::read(out.join(format!("{name}.{format}"))).unwrap();
            assert!(
                bytes == expected.data,
                "different {name} with {jobs} workers"
            );
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn deferred_palette_matches_serial_core() {
    check_cli(&light_detail_png(), "png", true);
}

#[test]
fn jpeg_matches_serial_core() {
    check_cli(
        include_bytes!("../../../scripts/fixtures/photo-noise.jpg"),
        "jpg",
        false,
    );
}
