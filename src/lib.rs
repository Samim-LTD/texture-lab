mod asset;
#[cfg(target_os = "linux")]
mod gpu;
mod plan;
mod render;
use asset::Scene;
use image::{
    RgbaImage,
    imageops::{FilterType, resize},
};
use serde::Serialize;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
type Result<T> = std::result::Result<T, String>;
const TRAIN: [(f32, f32); 6] = [
    (0., 8.),
    (60., -12.),
    (120., 22.),
    (180., -8.),
    (240., 12.),
    (300., -22.),
];
const CHECK: [(f32, f32); 3] = [(30., -18.), (150., 18.), (270., 5.)];
const SIZE: usize = 224;

#[derive(Serialize)]
struct Row<'a> {
    name: &'a str,
    kind: &'a str,
    from: (u32, u32),
    to: (u32, u32),
    before: u64,
    after: u64,
    level: usize,
}
#[derive(Serialize)]
struct Report<'a> {
    original: u64,
    minimum: u64,
    budget: u64,
    used: u64,
    uniform_bytes: u64,
    triangles: usize,
    rmse: f64,
    uniform_rmse: f64,
    rows: Vec<Row<'a>>,
    training: [(f32, f32); 6],
    validation: [(f32, f32); 3],
    validation_pixels: usize,
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct Optimizer {
    scene: Scene,
    curves: Vec<Vec<(u64, f64)>>,
    selected: Vec<usize>,
    validation: Vec<(render::Hit, glam::Vec3)>,
}

fn references(s: &Scene) -> Vec<&RgbaImage> {
    s.maps.iter().map(|m| &m.levels[0]).collect()
}

impl Optimizer {
    pub fn open(input: &[u8]) -> Result<Self> {
        let scene = Scene::load(input)?;
        let mut curves: Vec<Vec<_>> = scene
            .maps
            .iter()
            .map(|m| (0..m.levels.len()).map(|l| (m.cost(l), 0.)).collect())
            .collect();
        let mut images = references(&scene);
        // Re-shade visible fragments changing only one image at a time. A packed
        // occlusion/roughness/metal image can occur in more than one material slot.
        for (yaw, pitch) in TRAIN {
            for hit in render::raster(&scene, SIZE, yaw, pitch, 1.) {
                let Some(m) = hit.mat.map(|id| &scene.materials[id]) else {
                    continue;
                };
                let target = render::shade(&hit, m, &images);
                for (slot, &id) in m.maps.iter().enumerate() {
                    let Some(i) = id else { continue };
                    if m.maps[..slot].contains(&id) {
                        continue;
                    }
                    for (l, entry) in curves[i].iter_mut().enumerate().skip(1) {
                        images[i] = &scene.maps[i].levels[l];
                        entry.1 += target.distance_squared(render::shade(&hit, m, &images)) as f64;
                    }
                    images[i] = &scene.maps[i].levels[0];
                }
            }
        }
        let mut validation = vec![];
        for (yaw, pitch) in CHECK {
            for hit in render::raster(&scene, SIZE, yaw, pitch, 1.) {
                if let Some(id) = hit.mat {
                    validation.push((hit, render::shade(&hit, &scene.materials[id], &images)))
                }
            }
        }
        if validation.is_empty() {
            return Err("Model has no visible triangles in the validation views".into());
        }
        let selected = vec![0; scene.maps.len()];
        Ok(Self {
            scene,
            curves,
            selected,
            validation,
        })
    }
    fn selected_images(&self) -> Vec<&RgbaImage> {
        self.scene
            .maps
            .iter()
            .zip(&self.selected)
            .map(|(m, &l)| &m.levels[l])
            .collect()
    }
    fn rmse(&self, images: &[&RgbaImage]) -> f64 {
        let loss = self
            .validation
            .iter()
            .map(|(h, target)| {
                let m = &self.scene.materials[h.mat.unwrap()];
                target.distance_squared(render::shade(h, m, images)) as f64
            })
            .sum::<f64>();
        (loss / (3 * self.validation.len()) as f64).sqrt()
    }
    pub fn original(&self) -> u64 {
        self.curves.iter().map(|c| c[0].0).sum()
    }
    pub fn minimum(&self) -> u64 {
        self.curves.iter().map(|c| c.last().unwrap().0).sum()
    }
    pub fn optimize(&mut self, budget: u64) -> Result<String> {
        let original = self.original();
        self.selected = if budget >= original {
            vec![0; self.scene.maps.len()]
        } else {
            plan::solve(&self.curves, budget)
                .ok_or_else(|| format!("Budget below minimum of {} bytes", self.minimum()))?
        };
        self.report(budget)
    }
    fn report(&self, budget: u64) -> Result<String> {
        let original = self.original();
        let rows: Vec<_> = self
            .scene
            .maps
            .iter()
            .zip(&self.selected)
            .map(|(m, &l)| Row {
                name: &m.name,
                kind: m.kind,
                from: m.levels[0].dimensions(),
                to: m.levels[l].dimensions(),
                before: m.cost(0),
                after: m.cost(l),
                level: l,
            })
            .collect();
        let used = rows.iter().map(|r| r.after).sum();
        let (uniform_bytes, uniform_rmse, rmse) = if used == original {
            (used, 0., 0.)
        } else {
            let (w, error) = self.uniform(used);
            (w, error, self.rmse(&self.selected_images()))
        };
        serde_json::to_string_pretty(&Report {
            original,
            minimum: self.minimum(),
            budget,
            used,
            uniform_bytes,
            triangles: self.scene.triangles,
            rmse,
            uniform_rmse,
            rows,
            training: TRAIN,
            validation: CHECK,
            validation_pixels: self.validation.len(),
        })
        .map_err(|e| e.to_string())
    }
    // Match actual spend, including the mip tail and integer rounding. Uniform
    // resizing gets arbitrary dimensions, even between the solver's discrete levels.
    fn uniform(&self, cap: u64) -> (u64, f64) {
        let size = |w: u32, s: f64| ((w as f64 * s).floor() as u32).max(1);
        let cost = |s| {
            self.scene
                .maps
                .iter()
                .map(|m| {
                    let (w, h) = m.levels[0].dimensions();
                    plan::bytes(size(w, s), size(h, s))
                })
                .sum::<u64>()
        };
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..32 {
            let mid = (lo + hi) / 2.;
            if cost(mid) <= cap { lo = mid } else { hi = mid }
        }
        let baseline: Vec<_> = self
            .scene
            .maps
            .iter()
            .map(|m| {
                let src = &m.levels[0];
                resize(
                    src,
                    size(src.width(), lo),
                    size(src.height(), lo),
                    FilterType::Triangle,
                )
            })
            .collect();
        (cost(lo), self.rmse(&baseline.iter().collect::<Vec<_>>()))
    }
    pub fn preview(&self, size: usize, yaw: f32, pitch: f32, zoom: f32) -> Vec<u8> {
        render::compare(
            &self.scene,
            &self.selected_images(),
            size.clamp(1, 1200),
            yaw,
            pitch,
            zoom.clamp(0.5, 5.),
        )
    }
    pub fn export(&self) -> Result<Vec<u8>> {
        self.scene.export(&self.selected)
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl Optimizer {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> std::result::Result<Optimizer, JsError> {
        Self::open(bytes).map_err(|e| JsError::new(&e))
    }
    pub fn limits(&self) -> Vec<f64> {
        vec![self.minimum() as f64, self.original() as f64]
    }
    pub fn thumbnails(&self) -> Vec<u8> {
        self.scene
            .maps
            .iter()
            .flat_map(|map| image::imageops::thumbnail(&map.levels[0], 48, 48).into_raw())
            .collect()
    }
    pub fn plan(&mut self, bytes: f64) -> std::result::Result<String, JsError> {
        self.optimize(bytes as u64).map_err(|e| JsError::new(&e))
    }
    pub fn apply_levels(&mut self, levels: &[u8]) -> std::result::Result<(), JsError> {
        if self.curves.len() != levels.len()
            || self
                .curves
                .iter()
                .zip(levels)
                .any(|(curve, &level)| level as usize >= curve.len())
        {
            return Err(JsError::new("Invalid GPU texture selection"));
        }
        self.selected = levels.iter().map(|&level| level as usize).collect();
        Ok(())
    }
    pub fn selection_report(&self, bytes: f64) -> std::result::Result<String, JsError> {
        self.report(bytes as u64).map_err(|e| JsError::new(&e))
    }
    pub fn render(&self, size: usize, yaw: f32, pitch: f32, zoom: f32) -> Vec<u8> {
        self.preview(size, yaw, pitch, zoom)
    }
    pub fn glb(&self) -> std::result::Result<Vec<u8>, JsError> {
        self.export().map_err(|e| JsError::new(&e))
    }
}
