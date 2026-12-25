//! Deterministic orthographic preview. A shared depth pass keeps geometry identical
//! across candidate texture sets. The score is a proxy for this lighting setup.
use crate::asset::{Material, Scene, Vertex};
use glam::{Mat3, Vec2, Vec3, Vec4};
use image::RgbaImage;

#[derive(Clone, Copy, Default)]
pub struct Hit {
    pub mat: Option<usize>,
    uv: Vec2,
    normal: Vec3,
    tangent: Vec4,
}

pub fn raster(scene: &Scene, size: usize, yaw: f32, pitch: f32, zoom: f32) -> Vec<Hit> {
    let r = Mat3::from_rotation_x(pitch.to_radians()) * Mat3::from_rotation_y(yaw.to_radians());
    let center = size as f32 / 2.;
    let scale = 0.93 * center * zoom;
    let mut frame = vec![Hit::default(); size * size];
    let mut depth = vec![f32::NEG_INFINITY; size * size];
    for mesh in &scene.meshes {
        let vertices: Vec<_> = mesh
            .vertices
            .iter()
            .map(|v| {
                let p = r * v.pos;
                Vertex {
                    pos: Vec3::new(center + scale * p.x, center - scale * p.y, p.z),
                    uv: v.uv,
                    normal: r * v.normal,
                    tangent: (r * v.tangent.truncate()).extend(v.tangent.w),
                }
            })
            .collect();
        for face in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|k| vertices[face[k] as usize]);
            let ab = b.pos - a.pos;
            let ac = c.pos - a.pos;
            let det = ab.x * ac.y - ab.y * ac.x;
            if det.abs() < 1e-7 {
                continue;
            }
            let min = a.pos.min(b.pos).min(c.pos);
            let max = a.pos.max(b.pos).max(c.pos);
            let uv_ab = b.uv - a.uv;
            let uv_ac = c.uv - a.uv;
            let face_normal = Vec3::new(ab.x / scale, -ab.y / scale, ab.z)
                .cross(Vec3::new(ac.x / scale, -ac.y / scale, ac.z))
                .normalize_or_zero();
            let tangent = if a.tangent == Vec4::ZERO {
                let t = ab * uv_ac.y - ac * uv_ab.y;
                let sign = uv_ab.perp_dot(uv_ac).signum();
                (Vec3::new(t.x / scale, -t.y / scale, t.z).normalize_or_zero() * sign).extend(sign)
            } else {
                a.tangent
            };
            let x_stop = (max.x.ceil() as usize).min(size);
            for y in min.y as usize..(max.y.ceil() as usize).min(size) {
                let dy = y as f32 + 0.5 - a.pos.y;
                for x in min.x as usize..x_stop {
                    let dx = x as f32 + 0.5 - a.pos.x;
                    let beta = (dx * ac.y - dy * ac.x) / det;
                    let gamma = (dy * ab.x - dx * ab.y) / det;
                    let alpha = 1. - beta - gamma;
                    if alpha.min(beta).min(gamma) < -1e-5 {
                        continue;
                    }
                    let z = a.pos.z + ab.z * beta + ac.z * gamma;
                    let idx = y * size + x;
                    if z <= depth[idx] {
                        continue;
                    }
                    depth[idx] = z;
                    let n = if a.normal == Vec3::ZERO {
                        face_normal
                    } else {
                        (a.normal * alpha + b.normal * beta + c.normal * gamma).normalize_or_zero()
                    };
                    let t = if a.tangent == Vec4::ZERO {
                        tangent
                    } else {
                        a.tangent * alpha + b.tangent * beta + c.tangent * gamma
                    };
                    frame[idx] = Hit {
                        mat: Some(mesh.material),
                        normal: if n.z < 0. { -n } else { n },
                        tangent: t,
                        uv: a.uv + uv_ab * beta + uv_ac * gamma,
                    };
                }
            }
        }
    }
    frame
}

fn sample(img: &RgbaImage, uv: Vec2) -> Vec3 {
    let (w, h) = img.dimensions();
    let v = (uv - uv.floor()) * Vec2::new(w as f32, h as f32) - Vec2::splat(0.5);
    let f = v - v.floor();
    let x = (v.x.floor() as i32).rem_euclid(w as i32) as u32;
    let y = (v.y.floor() as i32).rem_euclid(h as i32) as u32;
    let x2 = (x + 1) % w;
    let y2 = (y + 1) % h;
    let rgb = |x, y| {
        let [r, g, b, _] = img.get_pixel(x, y).0;
        Vec3::new(r as f32, g as f32, b as f32) * (1. / 255.)
    };
    rgb(x, y)
        .lerp(rgb(x2, y), f.x)
        .lerp(rgb(x, y2).lerp(rgb(x2, y2), f.x), f.y)
}

pub fn shade(hit: &Hit, m: &Material, images: &[&RgbaImage]) -> Vec3 {
    let tex = |i: usize, fallback| m.maps[i].map_or(fallback, |id| sample(images[id], hit.uv));
    let albedo = tex(0, Vec3::ONE);
    let tangent = hit.tangent.truncate().normalize_or_zero();
    let bitangent = hit.normal.cross(tangent) * hit.tangent.w;
    let delta = tex(1, Vec3::new(0.5, 0.5, 1.)) * 2. - Vec3::ONE;
    let n = (hit.normal * delta.z + (tangent * delta.x + bitangent * delta.y) * m.normal_scale)
        .normalize_or_zero();
    let orm = tex(2, Vec3::ONE);
    let rough = (orm.y * m.rough).clamp(0.04, 1.);
    let metallic = orm.z * m.metal;
    let ao = 1. - m.occlusion * (1. - tex(3, Vec3::ONE).x);
    let color = albedo * albedo * m.color;
    let light = Vec3::new(-0.52, 0.64, 0.56);
    let key = n.dot(light).max(0.);
    let fill = n.dot(Vec3::new(0.84, 0.3, 0.45)).max(0.);
    let rim = n.dot(Vec3::new(0.8, 0.5, -0.32)).max(0.).powi(4);
    let spec = n
        .dot((light + Vec3::Z).normalize())
        .max(0.)
        .powf(4. + 110. * (1. - rough).powi(2));
    let reflection = n * (2. * n.z) - Vec3::Z;
    let panel = (1. - ((reflection.y - 0.35).abs() * 4. - 0.48).max(0.) / (0.08 + rough)).max(0.);
    let fresnel = (1. - n.z.clamp(0., 1.)).powi(4);
    let sky = Vec3::new(0.75, 0.88, 1.);
    let diffuse = color
        * (Vec3::splat(0.32 + 0.14 * n.y) + Vec3::new(1.4, 1.28, 1.13) * key + sky * 0.55 * fill);
    let reflectance = Vec3::splat(0.04).lerp(color, metallic);
    let glossy = reflectance
        * (spec * (5. - rough * 4.4)
            + panel * (1. - rough).powi(2) * 2.
            + metallic * (0.22 + 0.55 * reflection.y.max(0.)));
    let em = tex(4, Vec3::ONE);
    let lit = (diffuse * (1. - metallic * 0.79) + glossy + sky * (rim * 1.25 + fresnel * 0.18))
        * ao
        + em * em * m.emission;
    // Soft highlight roll-off followed by approximate linear-to-display conversion.
    let c = lit.max(Vec3::ZERO);
    let v = (c * 1.22 / (Vec3::ONE + c * 0.85)).min(Vec3::ONE);
    Vec3::new(v.x.sqrt(), v.y.sqrt(), v.z.sqrt()) * 255.
}

pub fn compare(
    scene: &Scene,
    images: &[&RgbaImage],
    size: usize,
    yaw: f32,
    pitch: f32,
    zoom: f32,
) -> Vec<u8> {
    let original: Vec<_> = scene.maps.iter().map(|m| &m.levels[0]).collect();
    let bytes = size * size * 4;
    let mut frames = vec![0; bytes * 3];
    for (i, hit) in raster(scene, size, yaw, pitch, zoom).iter().enumerate() {
        let Some(m) = hit.mat.map(|id| &scene.materials[id]) else {
            continue;
        };
        let a = shade(hit, m, &original);
        let b = shade(hit, m, images);
        let t = ((a - b).abs().max_element() / 48.).min(1.);
        let gradient = [
            Vec3::new(16., 23., 42.),
            Vec3::new(54., 96., 215.),
            Vec3::new(169., 108., 250.),
            Vec3::new(254., 170., 101.),
            Vec3::new(244., 66., 39.),
        ];
        let j = ((t * 4.) as usize).min(3);
        let heat = gradient[j].lerp(gradient[j + 1], 4. * t - j as f32);
        for (k, c) in [a, b, heat].iter().enumerate() {
            let at = k * bytes + i * 4;
            frames[at..at + 4].copy_from_slice(&[
                c.x.round() as u8,
                c.y.round() as u8,
                c.z.round() as u8,
                255,
            ]);
        }
    }
    frames
}
