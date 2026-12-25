use serde_json::Value;
use std::fs;
use texture_lab::Optimizer;

fn sample() -> Vec<u8> {
    fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/web/flight-helmet.glb"
    ))
    .unwrap()
}

#[test]
fn rejects_incomplete_files() {
    assert!(Optimizer::open(b"glTF").is_err());
    assert!(Optimizer::open(&sample()[..100]).is_err());
    assert!(Optimizer::open(b"not a binary glTF file").is_err());
}

#[test]
fn budget_and_export_match_reloaded_asset() {
    let original = sample();
    let mut app = Optimizer::open(&original).unwrap();
    let cap = 16 * 1024 * 1024;
    assert!(app.optimize(app.minimum() - 1).is_err());
    let full: Value = serde_json::from_str(&app.optimize(app.original()).unwrap()).unwrap();
    assert_eq!(full["rmse"], 0.0);
    assert_eq!(full["rows"].as_array().unwrap().len(), 15);
    assert_eq!(full["triangles"], 94722);
    for bytes in [app.minimum(), cap] {
        let r: Value = serde_json::from_str(&app.optimize(bytes).unwrap()).unwrap();
        let spent = r["used"].as_u64().unwrap();
        assert!(spent <= bytes);
        assert!(r["uniform_bytes"].as_u64().unwrap() <= spent);
        assert!(r["validation_pixels"].as_u64().unwrap() > 0);
        if bytes == cap {
            assert!(r["rmse"].as_f64().unwrap() < r["uniform_rmse"].as_f64().unwrap());
            let exported = app.export().unwrap();
            let model = Optimizer::open(&exported).unwrap();
            assert_eq!(model.original(), spent);
            // The decoded export must match the prediction pixel-for-pixel,
            // including at an orientation outside both fixed camera sets.
            let planned = app.preview(128, 43., 27., 1.);
            let actual = model.preview(128, 43., 27., 1.);
            let frame = 128 * 128 * 4;
            assert_eq!(planned[frame..frame * 2], actual[..frame]);
            assert_ne!(planned[..frame], actual[..frame]);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "Requires a discrete NVIDIA GPU, Vulkan and per-process NVML counters"]
fn measured_budget_survives_export_and_release() {
    let mut app = Optimizer::open(&sample()).unwrap();
    assert!(
        app.measure(1)
            .unwrap_err()
            .to_string()
            .contains("Minimum measured")
    );
    for budget in [16 * 1024 * 1024, 314_573] {
        let result: Value = serde_json::from_str(&app.measure(budget).unwrap()).unwrap();
        let measured = &result["gpu"]["optimized"];
        assert!(measured["delta"].as_u64().unwrap() <= budget);
        for kind in ["original", "optimized"] {
            let sample = &result["gpu"][kind];
            assert_eq!(sample["released"], sample["before"]);
            let delta = sample["loaded"].as_u64().unwrap() - sample["before"].as_u64().unwrap();
            assert!(delta > 0);
            assert_eq!(sample["delta"], delta);
            let allocated: u64 = sample["image_bytes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap())
                .sum();
            assert_eq!(sample["allocation"], allocated);
        }
        let mut exported = Optimizer::open(&app.export().unwrap()).unwrap();
        let reopened: Value = serde_json::from_str(&exported.measure(budget).unwrap()).unwrap();
        assert_eq!(reopened["gpu"]["original"]["delta"], measured["delta"]);
        assert_eq!(reopened["rmse"], 0.);
    }
}
