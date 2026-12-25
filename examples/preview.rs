//! Render the demo poster, case study and sample thumbnails with the real optimizer.
use image::RgbaImage;
use serde_json::Value;
use std::{fs, path::Path};
use texture_lab::Optimizer;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new("./web");
    let runs: Value = serde_json::from_slice(&fs::read(path.join("benchmarks.json"))?)?;
    for (name, yaw, pitch) in [
        ("camera-01", 28., 20.),
        ("classic-laptop", 32., 24.),
        ("flight-helmet", -34., 9.),
    ] {
        let file = format!("{name}.glb");
        let mut app = Optimizer::open(&fs::read(path.join(&file))?)?;
        let thumb = app.preview(144, yaw, pitch, 1.);
        save(&path.join(format!("{name}.png")), &thumb, 144, 0)?;
        if name == "camera-01" {
            // Use the raw byte count of the measured 16 MiB plan, then check
            // every map to ensure the heatmap matches the hardware selection.
            let run = runs[&file]
                .as_array()
                .ok_or("Missing camera runs")?
                .iter()
                .find(|r| r["budget"] == 16 * 1024 * 1024)
                .ok_or("Missing 16 MiB run")?;
            let plan: Value = serde_json::from_str(
                &app.optimize(run["used"].as_u64().ok_or("Missing byte count")?)?,
            )?;
            assert_eq!(plan["rows"], run["rows"]);
            let pair = app.preview(800, yaw, pitch, 1.);
            save(&path.join("original.png"), &pair, 800, 0)?;
            save(&path.join("error.png"), &pair, 800, 2)?;
        }
    }
    Ok(())
}

fn save(path: &Path, frames: &[u8], side: usize, index: usize) -> image::ImageResult<()> {
    let stride = side * side * 4;
    let pixels = frames[index * stride..(index + 1) * stride].to_vec();
    RgbaImage::from_raw(side as u32, side as u32, pixels)
        .unwrap()
        .save(path)
}
