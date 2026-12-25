use crate::{Result, plan};
use glam::{Mat4, Vec2, Vec3, Vec4};
use gltf::{Gltf, binary::Glb, mesh::Mode};
use image::{
    ImageFormat, ImageReader, RgbaImage,
    imageops::{FilterType, resize},
};
use serde_json::Value;
use std::{borrow::Cow, io::Cursor};

pub struct Map {
    pub name: String,
    pub kind: &'static str,
    pub levels: Vec<RgbaImage>,
}
impl Map {
    pub fn cost(&self, index: usize) -> u64 {
        let img = &self.levels[index];
        plan::bytes(img.width(), img.height())
    }
}

pub struct Material {
    pub maps: [Option<usize>; 5], // color, normal, roughness/metal, occlusion, emission
    pub color: Vec3,
    pub rough: f32,
    pub metal: f32,
    pub emission: Vec3,
    pub normal_scale: f32,
    pub occlusion: f32,
}
#[derive(Clone, Copy)]
pub struct Vertex {
    pub pos: Vec3,
    pub normal: Vec3,
    pub tangent: Vec4,
    pub uv: Vec2,
}
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub material: usize,
}
pub struct Scene {
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub maps: Vec<Map>,
    pub triangles: usize,
    document: Value,
    bin: Vec<u8>,
}

fn load_meshes(g: &Gltf, data: &[u8]) -> Result<Vec<Mesh>> {
    let scene = g
        .default_scene()
        .or_else(|| g.scenes().next())
        .ok_or("Missing scene")?;
    let mut pending: Vec<_> = scene.nodes().map(|n| (n, Mat4::IDENTITY)).collect();
    let mut count = 0;
    let mut points = 0;
    let mut indices_total = 0;
    let mut meshes = vec![];
    let (mut low, mut high) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    while let Some((node, parent)) = pending.pop() {
        count += 1;
        if count > 4096 || pending.len() > 4096 {
            return Err("Too many nodes or cyclic graph".into());
        }
        let transform = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        pending.extend(node.children().map(|n| (n, transform)));
        let Some(mesh) = node.mesh() else { continue };
        let normal_matrix = transform.inverse().transpose();
        for prim in mesh.primitives() {
            if prim.mode() != Mode::Triangles {
                return Err("Only triangle meshes are supported".into());
            }
            let reader = prim.reader(|_| Some(data));
            let positions = reader.read_positions().ok_or("Missing vertex positions")?;
            points += positions.len();
            if points > 1_000_000 {
                return Err("More than one million vertices".into());
            }
            let mut normals = reader.read_normals();
            let mut tangents = reader.read_tangents();
            let mut uvs = reader.read_tex_coords(0).map(|t| t.into_f32());
            let mut vertices = Vec::with_capacity(positions.len());
            for p in positions {
                let pos = transform.transform_point3(Vec3::from(p));
                let normal = normals
                    .as_mut()
                    .and_then(|it| it.next())
                    .map(|n| {
                        normal_matrix
                            .transform_vector3(Vec3::from(n))
                            .normalize_or_zero()
                    })
                    .unwrap_or_default();
                let t = Vec4::from(
                    tangents
                        .as_mut()
                        .and_then(|it| it.next())
                        .unwrap_or_default(),
                );
                let tangent = transform
                    .transform_vector3(t.truncate())
                    .normalize_or_zero()
                    .extend(t.w);
                let uv = Vec2::from(uvs.as_mut().and_then(|it| it.next()).unwrap_or_default());
                if !pos.is_finite()
                    || !normal.is_finite()
                    || !uv.is_finite()
                    || !tangent.is_finite()
                {
                    return Err("Invalid mesh coordinates".into());
                }
                low = low.min(pos);
                high = high.max(pos);
                vertices.push(Vertex {
                    pos,
                    normal,
                    tangent,
                    uv,
                });
            }
            let index_iter = reader.read_indices();
            indices_total += index_iter
                .as_ref()
                .map_or(vertices.len(), |it| it.clone().into_u32().len());
            if indices_total > 3_000_000 {
                return Err("More than one million triangles".into());
            }
            let indices: Vec<_> = match index_iter {
                Some(it) => it.into_u32().collect(),
                None => (0..vertices.len() as u32).collect(),
            };
            if !indices.len().is_multiple_of(3)
                || indices.iter().any(|&i| i as usize >= vertices.len())
            {
                return Err("Invalid triangle indices".into());
            }
            meshes.push(Mesh {
                vertices,
                indices,
                material: prim.material().index().unwrap_or(g.materials().len()),
            });
        }
    }
    let center = (high + low) * 0.5;
    let radius = meshes
        .iter()
        .flat_map(|m| &m.vertices)
        .map(|v| v.pos.distance(center))
        .fold(0., f32::max);
    if !radius.is_finite() || radius <= 0. || indices_total == 0 {
        return Err("No renderable geometry".into());
    }
    for v in meshes.iter_mut().flat_map(|m| &mut m.vertices) {
        v.pos = (v.pos - center) / radius
    }
    Ok(meshes)
}

impl Scene {
    pub fn load(input: &[u8]) -> Result<Self> {
        if input.len() > 64 * 1024 * 1024 || input.len() < 20 || !input.starts_with(b"glTF") {
            return Err("Choose a binary GLB file up to 64 MiB".into());
        }
        if u32::from_le_bytes(input[8..12].try_into().unwrap()) as usize != input.len() {
            return Err("Incomplete GLB file".into());
        }
        let binary = Glb::from_slice(input).map_err(|e| e.to_string())?;
        let document: Value = serde_json::from_slice(&binary.json).map_err(|e| e.to_string())?;
        if document
            .get("extensionsRequired")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            return Err("Use core glTF without required extensions, Draco or KTX2".into());
        }
        if document["extensionsUsed"].as_array().is_some_and(|exts| {
            exts.iter()
                .any(|e| e != "KHR_materials_transmission" && e != "KHR_lights_punctual")
        }) {
            return Err("Unsupported GLB extension. Export a static core glTF 2.0 model".into());
        }
        let g = Gltf::from_slice(input).map_err(|e| format!("Invalid GLB: {e}"))?;
        let bin = g.blob.as_deref().ok_or("GLB must contain embedded data")?;
        if g.buffers().len() != 1
            || g.buffers()
                .any(|b| !matches!(b.source(), gltf::buffer::Source::Bin))
            || g.views()
                .any(|v| v.offset().saturating_add(v.length()) > bin.len())
        {
            return Err("Use a self-contained GLB with valid buffer ranges".into());
        }
        if g.images().len() == 0 || g.images().len() > 32 {
            return Err("Choose a GLB with 1 to 32 embedded PNG or JPEG images".into());
        }
        if g.animations().len() > 0
            || g.skins().len() > 0
            || g.meshes()
                .any(|m| m.primitives().any(|p| p.morph_targets().len() > 0))
        {
            return Err("This version supports static models only".into());
        }
        for accessor in g.accessors() {
            let view = accessor.view().ok_or("Missing accessor buffer view")?;
            let stride = view.stride().unwrap_or(accessor.size());
            if accessor.sparse().is_some()
                || !(1..=3_000_000).contains(&accessor.count())
                || stride < accessor.size()
                || accessor
                    .offset()
                    .saturating_add((accessor.count() - 1).saturating_mul(stride))
                    .saturating_add(accessor.size())
                    > view.length()
            {
                return Err("Invalid or unsupported accessor layout".into());
            }
        }
        let meshes = load_meshes(&g, bin)?;
        let mut materials = vec![];
        let mut labels = vec![None; g.images().len()];
        for m in g.materials() {
            let p = m.pbr_metallic_roughness();
            let maps = [
                p.base_color_texture().map(|t| t.texture().source().index()),
                m.normal_texture().map(|t| t.texture().source().index()),
                p.metallic_roughness_texture()
                    .map(|t| t.texture().source().index()),
                m.occlusion_texture().map(|t| t.texture().source().index()),
                m.emissive_texture().map(|t| t.texture().source().index()),
            ];
            if p.base_color_texture().is_some_and(|t| t.tex_coord() != 0)
                || m.normal_texture().is_some_and(|t| t.tex_coord() != 0)
                || p.metallic_roughness_texture()
                    .is_some_and(|t| t.tex_coord() != 0)
                || m.occlusion_texture().is_some_and(|t| t.tex_coord() != 0)
                || m.emissive_texture().is_some_and(|t| t.tex_coord() != 0)
            {
                return Err("Use only the first texture coordinate set (TEXCOORD_0)".into());
            }
            for (id, kind) in maps.iter().zip([
                "Color",
                "Normal",
                if maps[2] == maps[3] {
                    "AO / roughness / metal"
                } else {
                    "Roughness / metal"
                },
                "Occlusion",
                "Emission",
            ]) {
                if let Some(i) = *id {
                    let label = m.name().unwrap_or("Material").trim_end_matches("Mat");
                    labels[i].get_or_insert_with(|| (label.to_string(), kind));
                }
            }
            materials.push(Material {
                maps,
                color: Vec4::from(p.base_color_factor()).truncate(),
                metal: p.metallic_factor(),
                rough: p.roughness_factor(),
                emission: m.emissive_factor().into(),
                normal_scale: m.normal_texture().map_or(1., |t| t.scale()),
                occlusion: m.occlusion_texture().map_or(1., |t| t.strength()),
            });
        }
        materials.push(Material {
            maps: [None; 5],
            color: Vec3::ONE,
            metal: 0.,
            rough: 1.,
            emission: Vec3::ZERO,
            normal_scale: 1.,
            occlusion: 1.,
        });
        let mut maps = vec![];
        let mut pixels = 0u64;
        let mut used = std::collections::HashSet::new();
        for image in g.images() {
            let gltf::image::Source::View { view, .. } = image.source() else {
                return Err("External image. Embed all PNG/JPEG images in the GLB".into());
            };
            if !used.insert(view.index())
                || g.accessors()
                    .any(|a| a.view().is_some_and(|v| v.index() == view.index()))
            {
                return Err("Expected a separate buffer view for each image".into());
            }
            let bytes = &bin[view.offset()..view.offset() + view.length()];
            let reader = ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .map_err(|e| e.to_string())?;
            let Some(format @ (ImageFormat::Jpeg | ImageFormat::Png)) = reader.format() else {
                return Err("Only embedded JPEG and PNG images are supported".into());
            };
            let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
            pixels = pixels.saturating_add(u64::from(w) * u64::from(h));
            if w.max(h) > 8192 || pixels > 64 * 1024 * 1024 || w.min(h) == 0 {
                return Err("Image limit is 8192 per side and 64 megapixels total".into());
            }
            let mut img = image::load_from_memory_with_format(bytes, format)
                .map_err(|e| e.to_string())?
                .into_rgba8();
            let (name, kind) = labels[image.index()]
                .take()
                .unwrap_or_else(|| (image.name().unwrap_or("Other").into(), "Unused"));
            let mut levels = vec![];
            while img.width().max(img.height()) > 32 {
                let next = resize(
                    &img,
                    (img.width() / 2).max(1),
                    (img.height() / 2).max(1),
                    FilterType::Triangle,
                );
                levels.push(img);
                img = next;
            }
            levels.push(img);
            maps.push(Map { name, kind, levels });
        }
        let triangles = meshes.iter().map(|m| m.indices.len() / 3).sum();
        Ok(Self {
            meshes,
            materials,
            maps,
            triangles,
            document,
            bin: g.blob.unwrap(),
        })
    }

    // Rebuild the BIN chunk rather than appending new images and leaving old ones in the file.
    pub fn export(&self, selected: &[usize]) -> Result<Vec<u8>> {
        let mut doc = self.document.clone();
        let mut replacement = std::collections::HashMap::new();
        for (i, &level) in selected.iter().enumerate() {
            if level == 0 {
                continue;
            }
            let img = &self.maps[i].levels[level];
            let mut output = Cursor::new(vec![]);
            img.write_to(&mut output, ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            let info = &mut doc["images"][i];
            let view = info["bufferView"].as_u64().ok_or("Missing image view")? as usize;
            info["mimeType"] = "image/png".into();
            replacement.insert(view, output.into_inner());
        }
        let mut bin = vec![];
        for (i, v) in doc["bufferViews"]
            .as_array_mut()
            .ok_or("Missing buffer views")?
            .iter_mut()
            .enumerate()
        {
            let start = v["byteOffset"].as_u64().unwrap_or_default() as usize;
            let size = v["byteLength"].as_u64().ok_or("Missing buffer length")? as usize;
            let data = replacement
                .get(&i)
                .map_or(&self.bin[start..start + size], Vec::as_slice);
            bin.resize(bin.len().next_multiple_of(4), 0);
            v["byteOffset"] = bin.len().into();
            v["byteLength"] = data.len().into();
            bin.extend_from_slice(data);
        }
        doc["buffers"][0]["byteLength"] = bin.len().into();
        let json = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
        Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: Cow::Owned(json),
            bin: Some(Cow::Owned(bin)),
        }
        .to_vec()
        .map_err(|e| e.to_string())
    }
}
