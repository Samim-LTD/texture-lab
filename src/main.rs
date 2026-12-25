mod preview;
use std::{env, fs, process::ExitCode};
use texture_lab::Optimizer;

fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = env::args().collect::<Vec<_>>();
    if args.len() == 2 && args[1] == "serve" {
        return preview::serve(std::path::Path::new("web"));
    }
    let measure = args.get(1).is_some_and(|s| s == "--measure");
    if measure {
        args.remove(1);
    }
    if args.len() != 4 {
        return Err(
            "Usage: texture-lab serve | texture-lab [--measure] model.glb budget-in-MiB output.glb"
                .into(),
        );
    }
    let cap: f64 = args[2].parse()?;
    if !cap.is_finite() || cap <= 0. {
        return Err("Supply a positive MiB budget".into());
    }
    if fs::metadata(&args[1])?.len() > 64 * 1024 * 1024 {
        return Err("GLB must be at most 64 MiB".into());
    }
    let mut optimizer = Optimizer::open(&fs::read(&args[1])?)?;
    let bytes = (cap * 1048576.) as u64;
    let report = if measure {
        #[cfg(target_os = "linux")]
        {
            optimizer.measure(bytes)?
        }
        #[cfg(not(target_os = "linux"))]
        return Err("VRAM measurement requires Linux with NVIDIA Vulkan and NVML".into());
    } else {
        optimizer.optimize(bytes)?
    };
    let data = optimizer.export()?;
    use std::io::Write;
    fs::File::create_new(&args[3])?.write_all(&data)?;
    println!("{report}");
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
