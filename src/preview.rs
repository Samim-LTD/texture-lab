//! Serve the local demo and optional GPU probe on the same origin.
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};
use tiny_http::{Header, Method, Request, Response, ResponseBox, Server};

pub fn serve(output: &Path) -> Result<()> {
    let root = output.canonicalize()?;
    let server = Server::http("127.0.0.1:4174")?;
    println!("Preview at http://127.0.0.1:4174/ (Ctrl+C to stop)");
    for mut request in server.incoming_requests() {
        let response = respond(&root, &mut request).unwrap_or_else(|error| {
            eprintln!("Cannot serve {}: {error}", request.url());
            Response::from_string("Cannot read the requested asset.")
                .with_status_code(500)
                .boxed()
        });
        if let Err(error) = request.respond(response) {
            eprintln!("Connection closed: {error}");
        }
    }
    Ok(())
}

fn respond(root: &Path, request: &mut Request) -> io::Result<ResponseBox> {
    #[cfg(target_os = "linux")]
    if request.method() == &Method::Post && request.url() == "/api/texture-lab" {
        return measure(request);
    }
    if !matches!(request.method(), Method::Get | Method::Head) {
        return Ok(Response::empty(405)
            .with_header(header("Allow", "GET, HEAD"))
            .boxed());
    }
    let Some(path) = resolve(root, request.url()) else {
        return Ok(Response::empty(404).boxed());
    };
    let mime = content_type(&path);
    let response = Response::from_file(File::open(&path)?)
        .with_header(header("Content-Type", mime))
        .with_header(header("Cache-Control", "no-cache"))
        .with_header(header("X-Content-Type-Options", "nosniff"));
    // This marker is absent on static hosts. Only our loopback server can
    // request a probe, and only for files already opened on this machine.
    #[cfg(target_os = "linux")]
    let response = if path.ends_with("engine_bg.wasm") {
        response.with_header(header("X-Texture-Lab", "vulkan-nvml"))
    } else {
        response
    };
    Ok(response.boxed())
}

// The preview serves one request at a time, so two GPU probes can never
// contaminate the same process counter. No URLs, file names or paths accepted.
#[cfg(target_os = "linux")]
fn measure(request: &mut Request) -> io::Result<ResponseBox> {
    use std::io::Read;
    let field = |name: &'static str| {
        request
            .headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.as_str())
    };
    if field("Host") != Some("127.0.0.1:4174")
        || field("Origin") != Some("http://127.0.0.1:4174")
        || field("Content-Type") != Some("application/octet-stream")
    {
        return Ok(Response::empty(403).boxed());
    }
    let Some(budget @ 1..=1073741824) =
        field("X-Texture-Budget").and_then(|s| s.parse::<u64>().ok())
    else {
        return Ok(Response::empty(400).boxed());
    };
    let Some(len @ 20..=67108864) = request.body_length() else {
        return Ok(Response::empty(413).boxed());
    };
    let mut input = Vec::with_capacity(len);
    request
        .as_reader()
        .take(len as u64)
        .read_to_end(&mut input)?;
    let result = std::panic::catch_unwind(|| -> Result<String> {
        let mut model = texture_lab::Optimizer::open(&input)?;
        model.measure_interactive(budget)
    });
    let (status, body) = match result {
        Ok(Ok(json)) => (200, json),
        Ok(Err(e)) => (422, serde_json::json!({"error":e.to_string()}).to_string()),
        Err(_) => (
            422,
            serde_json::json!({"error":"Cannot measure this GLB"}).to_string(),
        ),
    };
    Ok(Response::from_string(body)
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("X-Content-Type-Options", "nosniff"))
        .boxed())
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).expect("static ASCII header")
}

fn resolve(root: &Path, url: &str) -> Option<PathBuf> {
    let path = url.split('?').next()?.strip_prefix('/')?;
    let mut file = root.to_owned();
    for part in path
        .trim_end_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
    {
        if part.starts_with('.')
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return None;
        }
        file.push(part);
    }
    if file.is_dir() {
        file.push("index.html");
    }
    let resolved = file.canonicalize().ok()?;
    (resolved.starts_with(root) && resolved.is_file()).then_some(resolved)
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("glb") => "model/gltf-binary",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_local_paths_and_strips_queries() {
        let root = Path::new("src").canonicalize().unwrap();
        assert_eq!(resolve(&root, "/main.rs?v=2"), Some(root.join("main.rs")));
        for bad in [
            "/../Cargo.toml",
            "/%2e%2e/Cargo.toml",
            "/..\\Cargo.toml",
            "/C:/main.rs",
            "//../Cargo.toml",
            "/missing",
        ] {
            assert_eq!(resolve(&root, bad), None);
        }
    }
}
