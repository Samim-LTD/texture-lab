# Texture Lab

Choose a texture memory budget for a static GLB model. Texture Lab compares six views of the model to decide which textures can lose resolution with the least visible change. The same Rust optimizer powers the command line tool and the browser’s WebAssembly worker.

[Open the live demo](https://samimdawood.dev/assets/texture-lab/) · [Read the case study](https://samimdawood.dev/projects/texture-lab/) · [Inspect the benchmark data](web/benchmarks.json)

## Vintage Camera at a 16 MiB budget

On an RTX 4060 Laptop GPU, measured texture VRAM fell from **96.06 MiB to 15.75 MiB**, an **83.6% reduction**. Across three additional views, RGB root mean squared error was **16.6% lower** than uniform resizing at nearly the same raw texture size (11.19 versus 13.41).

In the demo, choose **Compare** and drag the divider across the lens. Switch to **Heatmap** to see where the pixels changed. Try a smaller budget, then export the optimized GLB. Your files stay on your device. The hosted demo labels saved GPU readings and browser estimates separately.

| Original | Pixel error after optimization |
|:--:|:--:|
| <img src="web/original.png" width="330" alt="Vintage Camera, adapted from Camera 01 by Rajil Jose Macatangay"> | <img src="web/error.png" width="330" alt="Heatmap of RGB differences at 16 MiB"> |

### Explore the implementation

- [Renderer](src/render.rs) and [optimizer](src/lib.rs) measure how much each texture contributes to the rendered image.
- [Budget solver](src/plan.rs) searches combinations of texture sizes and discards options that cost more memory without improving the image.
- [GPU measurement](src/gpu.rs) uploads mipmaps through Vulkan and reads process memory with NVIDIA’s NVML.
- [Browser worker](web/worker.js) runs the WebAssembly engine and checks saved measurements against the selected sample.

## Try it

Install stable Rust and Cargo. From the repository root, run

```sh
cargo run --release --locked -- serve
```

Open [Texture Lab](http://127.0.0.1:4174/). Drag the model to rotate it, or press play to spin it automatically. Select **Compare** and drag the divider to see the original and optimized renders. **Heatmap** shows where they differ.

Choose a preset, move the slider or enter a budget in MiB. Use **Export GLB** to save the optimized model or **Export JSON** to save the measurements. Click the model name at the top to switch samples or download an original GLB.

To test the full workflow, download the [Classic Laptop test GLB](web/classic-laptop.glb) and drop it onto the page or select **Open GLB**. Change the budget, export the optimized file and open it again. The starting texture memory now reflects the exported textures. Uploaded files never use saved readings, even when their names match a sample.

### Read the GPU counter

On Linux, use the exact loopback address above with the NVIDIA driver, NVML and Vulkan 1.1 or later on a supported discrete NVIDIA GPU. The preview runs the measurement automatically. Click the GPU name under **Texture VRAM** to see the original counter values, or use the circular arrow to rerun. The worker sends the GLB only to this same-origin local preview. The helper processes it in memory and discards it after each run.

| Badge | Source |
|---|---|
| Live | A fresh local GPU upload and process VRAM reading for this input and budget. |
| Recorded | A [saved hardware run](./web/benchmarks.json) for each bundled model at 4, 8, 16 or 32 MiB. The worker replays its exact selection and checks the resulting sizes and error. |
| Estimate | Raw RGBA8 pixels including mipmaps when live measurements and matching recordings are unavailable. |

The static build runs in the browser without contacting a helper. A visitor can try custom GLBs there. Live readings require the native preview or CLI.

### Run the command line tool

From this directory, the following creates a new GLB and prints JSON. The CLI will refuse to overwrite an existing output file. The measured mode fails explicitly when the driver counter is unavailable or the budget is below the measured minimum. Omit `--measure` for portable, pixel-based planning.

```sh
cargo build --release --locked
target/release/texture-lab --measure ./web/camera-01.glb 16 target/camera-16.glb > target/report.json
```

## How measurement works

1. Match the Vulkan physical device to NVML by PCI bus address. Warm up the graphics queue with a small upload. Read only this process’s [NVIDIA graphics memory counter](https://docs.nvidia.com/deploy/nvml-api/620/api/group__nvmlDeviceQueries.html).
2. Query Vulkan image requirements for each candidate resolution. Pack the selected images into a single aligned device-local block. Copy the actual pixels and all mip levels from a separate, host-visible system memory buffer.
3. Wait for the queue to finish. Record VRAM before upload, with the textures loaded, and after release. Reject a zero delta or a changed baseline. Measure the original and optimized sets separately.
4. If the measured difference exceeds the budget, reduce the solver limit and try again. After four failed passes, use the already measured minimum plan. The web control clamps to the measured range.

The JSON fields `gpu.original.delta` and `gpu.optimized.delta` are process byte differences. Each `image_bytes` array accounts for the packed Vulkan allocation including alignment. NVML can report extra driver rounding for the block. The top-level `used`, `original` and `uniform_bytes` always count raw RGBA8 bytes. Other hardware, compression and allocation strategies can produce different readings. This probe isolates the texture upload. It excludes the rest of a game or browser, including meshes and render targets.

## What the numbers mean

- **Estimated bytes.** Each embedded image is counted once at four bytes per pixel, including every mip level down to 1×1. Actual GPU usage depends on format, compression, alignment, sharing and the renderer. Exported images that change are encoded as PNG, so the GLB may grow on disk.
- **Optimization.** The software rasterizer renders six orthographic views at 224×224. It caches visible surfaces with a depth buffer. Each map is halved repeatedly using a triangle filter on stored channels, stopping once its long edge reaches 32 pixels or less. The solver measures squared RGB error by changing one map at a time, then uses a multiple-choice knapsack search to select one resolution per image. It prunes dominated states and retains at most 4,096 evenly spaced states per stage. This is an approximation because maps interact, and discrete resolutions can leave budget unused.
- **Evaluation.** Three other camera poses measure the combined result against the full model. The score is root mean squared error over visible RGB samples, on a 0–255 scale. The uniform method uses a common scale and integer dimensions that fit the raw mipmapped byte count of the selected textures. The uniform baseline is evaluated in the software renderer. Its VRAM is not sampled. The report includes its exact spend and both camera sets. Both methods use the same light and camera setup. This is a test of this renderer on these views. It says nothing about frame rate.
- **Heatmap.** Each pixel shows its largest absolute RGB channel difference. Navy is zero and red means 48 or more. The metric panel uses the three fixed test views even as you orbit.

## Reproducible checks

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --release --locked
node --test web.test.mjs
# On a compatible GPU, also run the hardware integration test.
cargo test --release --locked --test roundtrip -- --ignored
```

The integration test reloads the export and compares its pixels with the predicted result from a tenth camera. Unit tests compare small budget searches against exhaustive enumeration. The Node check runs the shipped WebAssembly build.

### Vintage Camera results

On an RTX 4060 Laptop GPU with driver 620.85.02, the process used 3.96875 MiB before the upload, 100.03125 MiB with the original textures and 3.96875 MiB after release. At the 16 MiB setting, the process reached 19.71875 MiB. The texture allocation fell from **96.0625 MiB to 15.75 MiB**. RGB RMSE was 16.6% lower than uniform resizing across three held-out views.

| Cap (MiB) | Measured VRAM (MiB) | Raw selected (MiB) | Raw uniform (MiB) | Selected RMSE | Uniform RMSE |
|---:|---:|---:|---:|---:|---:|
| 4 | 4 | 3.94 | 3.92 | 19.73 | 20.96 |
| 8 | 8 | 7.94 | 7.92 | 14.10 | 17.33 |
| 16 | 15.75 | 15.69 | 15.68 | 11.19 | 13.41 |
| 32 | 31.75 | 31.69 | 31.68 | 6.03 | 9.39 |

Results depend on the asset. At 32 MiB on Classic Laptop the uniform resize had slightly lower error, 1.92 versus 1.94. The benchmark JSON groups runs by input filename and includes the raw counter readings for all three models.

### Flight Helmet results

On an NVIDIA GeForce RTX 4060 Laptop GPU with driver 620.85.02, process VRAM started at 3.96875 MiB, rose to 84.03125 MiB with the original textures and returned to 3.96875 MiB after release. The original texture delta was **80.0625 MiB**. At a 16 MiB budget the process rose to 19.96875 MiB. Subtracting the baseline gave exactly **16 MiB**. That plan had 16.2% lower RGB RMSE than the uniform baseline on the test views.

| Cap (MiB) | Measured VRAM (MiB) | Raw selected (MiB) | Raw uniform (MiB) | Selected RMSE | Uniform RMSE |
|---:|---:|---:|---:|---:|---:|
| 4 | 4 | 3.97 | 3.96 | 7.23 | 8.06 |
| 8 | 8 | 7.97 | 7.94 | 5.94 | 6.90 |
| 16 | 16 | 15.92 | 15.91 | 4.60 | 5.48 |
| 32 | 32 | 31.92 | 31.89 | 1.97 | 4.13 |

At the measured minimum of 128 KiB, uniform resizing won with an error of 13.20 versus 13.29. View selection, downsampling in discrete steps and interactions between maps can all affect the result.

## Input and preview limits

Use a static binary glTF 2.0 model with one embedded buffer, triangle meshes, TEXCOORD_0 and 1–32 embedded PNG or JPEG images. Up to 64 MiB input, 64 × 1,024² source pixels combined, 8,192 pixels per side, 1 million vertices, 1 million triangles and 4,096 visited nodes. Large inputs can use several times their decoded size in browser memory. Avoid untrusted assets. No sparse accessors, animation, skins, morph targets, required extensions, external files, Draco or KTX2. Only optional transmission and punctual light extensions are accepted. The viewer uses the default scene, or the first scene if none is specified. Other scenes and materials that are invisible to the test cameras can lose detail.

Shading approximates metallic/roughness materials, normals, occlusion and emission with static studio lights, bilinear repeat sampling and opaque surfaces. It ignores vertex colors, custom samplers, alpha, transmission and authored lights. Texture filtering does not linearize sRGB, premultiply alpha or renormalize normal maps. Check the output in your target renderer before adopting it. The source model is never overwritten.

## Rebuild the web bindings and README images

The [web directory](web/) contains the static demo, including the generated engine.js and engine_bg.wasm files. A normal local build only needs native Cargo. To refresh them after changing Rust code, use the wasm-bindgen version pinned in Cargo.toml.

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.130
./build-web.sh
cargo run --release --locked --example preview
```

## Sample and credits

The three models are free, third-party [CC0 assets](https://creativecommons.org/publicdomain/zero/1.0/). Texture Lab supplies the optimizer, renders and measurements.

- **Vintage Camera** is adapted from [Camera 01 by Rajil Jose Macatangay](https://polyhaven.com/a/Camera_01) on Poly Haven. The demo omits the long strap, uses a dark opaque lens for the preview renderer, and combines the 2K body maps with the 1K lens and fitting maps.
- **Classic Laptop** is [Arrangemonk’s model](https://polyhaven.com/a/classic_laptop) from Poly Haven. The test file uses the 2K textures.

Both [Poly Haven models](https://polyhaven.com/license) were packed into standalone GLBs with MikkTSpace tangents using glTF Transform 4.3.0. Each includes a source credit in its glTF asset metadata.

The [Khronos Flight Helmet](https://github.com/KhronosGroup/glTF-Sample-Assets/tree/main/Models/FlightHelmet) is distributed under [CC0](https://creativecommons.org/publicdomain/zero/1.0/), with conversion by Gary Hsu. The bundled GLB uses resized textures for a smaller download. To recreate it from the upstream glTF folder, run these commands with the upstream files in FlightHelmet/glTF.

```sh
npx --yes @gltf-transform/cli@4.3.0 resize FlightHelmet/glTF/FlightHelmet.gltf target/flight.glb --width 1024 --height 1024
npx --yes @gltf-transform/cli@4.3.0 jpeg target/flight.glb ./web/flight-helmet.glb --quality 95 --formats png
```

The example program renders the original and error PNGs. The web demo bundles [DM Sans](web/fonts/dm-sans-license.txt) and [Bricolage Grotesque](web/fonts/bricolage-grotesque-license.txt) under the SIL Open Font License.
