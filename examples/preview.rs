//! Reproduce the image pair on the project page with the actual optimizer.
use image::RgbaImage;
use texture_lab::Optimizer;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::path::Path::new("./web");
    let mut app = Optimizer::open(&std::fs::read(path.join("flight-helmet.glb"))?)?;
    app.optimize(16 * 1024 * 1024)?;
    let side = 800;
    let frames = app.preview(side, -34., 9., 1.);
    let stride = side * side * 4;
    for (name, index) in [("original.png", 0), ("error.png", 2)] {
        let pixels = frames[index * stride..(index + 1) * stride].to_vec();
        RgbaImage::from_raw(side as u32, side as u32, pixels)
            .unwrap()
            .save(path.join(name))?;
    }
    Ok(())
}
