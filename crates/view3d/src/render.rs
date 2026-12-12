//! A small software renderer for triangle scenes: z-buffered, flat-shaded with a light near the
//! camera.
//!
//! It runs everywhere the engine runs (desktop, headless automation, WASM) and gives the same
//! pixels on every machine, which makes it the reference for tests and posters. An interactive
//! viewer can draw the same [`Scene`] and [`Camera`] on the GPU.

use serde::Serialize;

/// The most pixels in one rendered image (8192 × 4096).
pub const MAX_PIXELS: usize = 8192 * 4096;
/// The most triangles in one scene.
pub const MAX_TRIANGLES: usize = 4_000_000;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum RenderError {
    #[error("image size {0}×{1} is empty or larger than the limit")]
    Size(u32, u32),
    #[error("the scene has more than {MAX_TRIANGLES} triangles")]
    TooManyTriangles,
    #[error("mesh {mesh}: triangle {triangle} refers to a missing position")]
    BadIndex { mesh: usize, triangle: usize },
    #[error("the camera is degenerate (zero or parallel direction vectors, or non-finite values)")]
    BadCamera,
}

pub type Vec3 = [f64; 3];
/// Camera-space point to screen x, y and a depth key (larger is nearer), if in front.
type Projector = dyn Fn(Vec3) -> Option<(f64, f64, f64)>;

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn normalize(a: Vec3) -> Option<Vec3> {
    let l = dot(a, a).sqrt();
    (l.is_finite() && l > 1e-12).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// A triangle mesh with one colour.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub color: [u8; 3],
}

impl Mesh {
    /// An axis-aligned box from `min` to `max`.
    pub fn cuboid(min: [f32; 3], max: [f32; 3], color: [u8; 3]) -> Self {
        let positions = (0..8)
            .map(|i| [if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }])
            .collect();
        let q = |a: u32, b: u32, c: u32, d: u32| [[a, b, c], [a, c, d]];
        let triangles = [q(0, 1, 3, 2), q(4, 6, 7, 5), q(0, 4, 5, 1), q(2, 3, 7, 6), q(0, 2, 6, 4), q(1, 5, 7, 3)].concat();
        Self { positions, triangles, color }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Scene {
    pub meshes: Vec<Mesh>,
}

impl Scene {
    /// Centre and radius of a sphere around every finite position, or `None` for an empty scene.
    pub fn bounds(&self) -> Option<(Vec3, f64)> {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in self.meshes.iter().flat_map(|m| &m.positions) {
            let p = p.map(f64::from);
            if p.iter().all(|v| v.is_finite()) {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        if !lo[0].is_finite() {
            return None;
        }
        let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        let r = dot(sub(hi, c), sub(hi, c)).sqrt();
        Some((c, if r > 0.0 && r.is_finite() { r } else { 1.0 }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase", tag = "kind")]
pub enum Projection {
    /// Vertical field of view in degrees.
    Perspective { fov: f64 },
    /// Pixels per scene unit; `None` fits the scene to the image.
    Orthographic { scale: Option<f64> },
}

/// A camera: position, viewing direction and up direction, in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Camera {
    pub eye: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub projection: Projection,
}

impl Camera {
    /// A camera at `eye` looking at `target`, with `up` as near to up as the direction allows.
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3, projection: Projection) -> Result<Self, RenderError> {
        let forward = normalize(sub(target, eye)).ok_or(RenderError::BadCamera)?;
        let right = normalize(cross(forward, up)).ok_or(RenderError::BadCamera)?;
        Ok(Self { eye, forward, up: cross(right, forward), projection })
    }

    /// The camera of a PDF 3D view's /C2W matrix (ISO 32000-2 §13.6.4): the camera sits at the
    /// matrix's origin and looks along its z axis, with its y axis pointing down.
    pub fn from_camera_to_world(m: [f64; 12], projection: Projection) -> Result<Self, RenderError> {
        if m.iter().any(|v| !v.is_finite()) {
            return Err(RenderError::BadCamera);
        }
        let forward = normalize([m[6], m[7], m[8]]).ok_or(RenderError::BadCamera)?;
        let down = [m[3], m[4], m[5]];
        Self::look_at([m[9], m[10], m[11]], [m[9] + forward[0], m[10] + forward[1], m[11] + forward[2]], [-down[0], -down[1], -down[2]], projection)
    }

    /// A perspective camera looking at the whole scene from `direction` (towards the scene).
    pub fn fit(scene: &Scene, direction: Vec3, up: Vec3, fov: f64) -> Result<Self, RenderError> {
        let (c, r) = scene.bounds().unwrap_or(([0.0; 3], 1.0));
        let d = normalize(direction).ok_or(RenderError::BadCamera)?;
        let fov = if fov.is_finite() && fov > 1.0 && fov < 179.0 { fov } else { 30.0 };
        let dist = r / (fov.to_radians() / 2.0).sin();
        Self::look_at([c[0] - d[0] * dist, c[1] - d[1] * dist, c[2] - d[2] * dist], c, up, Projection::Perspective { fov })
    }
}

/// A camera that orbits a target point: drag to rotate, pan and zoom.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Orbit {
    pub target: Vec3,
    pub distance: f64,
    pub forward: Vec3,
    pub up: Vec3,
    pub projection: Projection,
}

/// `v` rotated by `angle` radians around the unit vector `axis` (Rodrigues' formula).
fn rotate(v: Vec3, axis: Vec3, angle: f64) -> Vec3 {
    let (s, c) = angle.sin_cos();
    let k = cross(axis, v);
    let d = dot(axis, v) * (1.0 - c);
    [v[0] * c + k[0] * s + axis[0] * d, v[1] * c + k[1] * s + axis[1] * d, v[2] * c + k[2] * s + axis[2] * d]
}

impl Orbit {
    pub const MIN_DISTANCE: f64 = 1e-6;
    pub const MAX_DISTANCE: f64 = 1e12;

    /// Orbit the point `distance` in front of `camera`.
    pub fn new(camera: &Camera, distance: f64) -> Result<Self, RenderError> {
        let forward = normalize(camera.forward).ok_or(RenderError::BadCamera)?;
        let right = normalize(cross(forward, camera.up)).ok_or(RenderError::BadCamera)?;
        if !distance.is_finite() || distance <= 0.0 || camera.eye.iter().any(|v| !v.is_finite()) {
            return Err(RenderError::BadCamera);
        }
        let distance = distance.clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
        let target = [camera.eye[0] + forward[0] * distance, camera.eye[1] + forward[1] * distance, camera.eye[2] + forward[2] * distance];
        Ok(Self { target, distance, forward, up: cross(right, forward), projection: camera.projection })
    }

    pub fn camera(&self) -> Camera {
        let (t, f, d) = (self.target, self.forward, self.distance);
        Camera { eye: [t[0] - f[0] * d, t[1] - f[1] * d, t[2] - f[2] * d], forward: f, up: self.up, projection: self.projection }
    }

    /// Turn the camera around the target: `yaw` around its up direction, `pitch` around its
    /// right direction, both in radians. Non-finite angles are ignored.
    pub fn rotate(&mut self, yaw: f64, pitch: f64) {
        if !yaw.is_finite() || !pitch.is_finite() {
            return;
        }
        let f = rotate(self.forward, self.up, yaw);
        let Some(right) = normalize(cross(f, self.up)) else { return };
        let (f, up) = (rotate(f, right, pitch), rotate(self.up, right, pitch));
        if let (Some(f), Some(up)) = (normalize(f), normalize(up)) {
            self.forward = f;
            self.up = up;
        }
    }

    /// Move the target sideways (`dx`, right) and up (`dy`), in multiples of the distance.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        let Some(right) = normalize(cross(self.forward, self.up)) else { return };
        let (dx, dy) = (dx * self.distance, dy * self.distance);
        let t = [
            self.target[0] + right[0] * dx + self.up[0] * dy,
            self.target[1] + right[1] * dx + self.up[1] * dy,
            self.target[2] + right[2] * dx + self.up[2] * dy,
        ];
        if t.iter().all(|v| v.is_finite()) {
            self.target = t;
        }
    }

    /// Move closer (`factor` < 1) or farther (`factor` > 1). An orthographic scale shrinks or
    /// grows to match.
    pub fn zoom(&mut self, factor: f64) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        self.distance = (self.distance * factor).clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
        if let Projection::Orthographic { scale: Some(s) } = self.projection {
            let s = s / factor;
            if s.is_finite() && s > 0.0 {
                self.projection = Projection::Orthographic { scale: Some(s) };
            }
        }
    }
}

/// An RGBA8 image, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize).checked_mul(self.width as usize)?.checked_add(x as usize)?.checked_mul(4)?;
        self.rgba.get(i..i.checked_add(4)?).and_then(|s| <[u8; 4]>::try_from(s).ok())
    }
}

/// Render `scene` seen by `camera` into a `width` × `height` image over `background`.
///
/// Triangles reaching behind the camera are skipped rather than clipped.
pub fn render(scene: &Scene, camera: &Camera, width: u32, height: u32, background: [u8; 4]) -> Result<Image, RenderError> {
    let (w, h) = (width as usize, height as usize);
    let pixels = w.checked_mul(h).filter(|p| *p > 0 && *p <= MAX_PIXELS).ok_or(RenderError::Size(width, height))?;
    if scene.meshes.iter().map(|m| m.triangles.len()).try_fold(0usize, |a, n| a.checked_add(n)).is_none_or(|n| n > MAX_TRIANGLES) {
        return Err(RenderError::TooManyTriangles);
    }
    let forward = normalize(camera.forward).ok_or(RenderError::BadCamera)?;
    let right = normalize(cross(forward, camera.up)).ok_or(RenderError::BadCamera)?;
    let up = cross(right, forward);
    if camera.eye.iter().any(|v| !v.is_finite()) {
        return Err(RenderError::BadCamera);
    }
    // Lit from just above and left of the camera, so faces at different angles read apart.
    let light_dir =
        normalize([forward[0] - 0.5 * up[0] + 0.3 * right[0], forward[1] - 0.5 * up[1] + 0.3 * right[1], forward[2] - 0.5 * up[2] + 0.3 * right[2]])
            .unwrap_or(forward);
    let (wf, hf) = (f64::from(width), f64::from(height));
    let (center, radius) = scene.bounds().unwrap_or(([0.0; 3], 1.0));
    let near = radius * 1e-6;
    // Screen position and a depth key (larger is nearer) of a camera-space point.
    let project: Box<Projector> = match camera.projection {
        Projection::Perspective { fov } => {
            let fov = if fov.is_finite() && fov > 0.1 && fov < 179.0 { fov } else { 30.0 };
            let f = (hf / 2.0) / (fov.to_radians() / 2.0).tan();
            Box::new(move |v: Vec3| (v[2] > near).then(|| (wf / 2.0 + v[0] / v[2] * f, hf / 2.0 - v[1] / v[2] * f, 1.0 / v[2])))
        }
        Projection::Orthographic { scale } => {
            let cz = dot(sub(center, camera.eye), forward);
            // Without a scale, show what a 30° perspective view would at the centre's distance,
            // so moving the camera closer zooms in; behind the camera, fit the scene.
            let span = if cz.is_finite() && cz > near { cz * (15f64).to_radians().tan() } else { radius };
            let fit = wf.min(hf) / 2.0 / span;
            let s = scale.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(fit);
            Box::new(move |v: Vec3| Some((wf / 2.0 + v[0] * s, hf / 2.0 - v[1] * s, cz - v[2])))
        }
    };
    let mut rgba = Vec::with_capacity(pixels * 4);
    for _ in 0..pixels {
        rgba.extend_from_slice(&background);
    }
    let mut depth = vec![f64::NEG_INFINITY; pixels];
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        for (ti, t) in mesh.triangles.iter().enumerate() {
            let mut world = [[0f64; 3]; 3];
            for (k, &i) in t.iter().enumerate() {
                let p = mesh.positions.get(i as usize).ok_or(RenderError::BadIndex { mesh: mi, triangle: ti })?;
                world[k] = p.map(f64::from);
            }
            if world.iter().flatten().any(|v| !v.is_finite()) {
                continue;
            }
            let mut screen = [(0f64, 0f64, 0f64); 3];
            let mut visible = true;
            for k in 0..3 {
                let v = sub(world[k], camera.eye);
                match project([dot(v, right), dot(v, up), dot(v, forward)]) {
                    Some(s) => screen[k] = s,
                    None => visible = false,
                }
            }
            if !visible {
                continue;
            }
            let Some(n) = normalize(cross(sub(world[1], world[0]), sub(world[2], world[0]))) else { continue };
            let light = 0.35 + 0.65 * dot(n, light_dir).abs();
            let shade = |c: u8| (f64::from(c) * light).round().clamp(0.0, 255.0) as u8;
            let color = [shade(mesh.color[0]), shade(mesh.color[1]), shade(mesh.color[2]), 255];
            fill(&screen, color, width, height, &mut rgba, &mut depth);
        }
    }
    Ok(Image { width, height, rgba })
}

fn fill(s: &[(f64, f64, f64); 3], color: [u8; 4], width: u32, height: u32, rgba: &mut [u8], depth: &mut [f64]) {
    let [(x0, y0, z0), (x1, y1, z1), (x2, y2, z2)] = *s;
    let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
    if !area.is_finite() || area.abs() < 1e-12 {
        return;
    }
    // Clamp the bounding box before converting, so huge or NaN coordinates stay in the image.
    let clamp = |v: f64, max: u32| v.clamp(0.0, f64::from(max)) as u32;
    let (xa, xb) = (clamp(x0.min(x1).min(x2).floor(), width), clamp(x0.max(x1).max(x2).ceil(), width));
    let (ya, yb) = (clamp(y0.min(y1).min(y2).floor(), height), clamp(y0.max(y1).max(y2).ceil(), height));
    for y in ya..yb {
        let py = f64::from(y) + 0.5;
        for x in xa..xb {
            let px = f64::from(x) + 0.5;
            let w0 = ((x1 - px) * (y2 - py) - (x2 - px) * (y1 - py)) / area;
            let w1 = ((x2 - px) * (y0 - py) - (x0 - px) * (y2 - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let z = w0 * z0 + w1 * z1 + w2 * z2;
            let i = y as usize * width as usize + x as usize;
            match depth.get_mut(i) {
                Some(d) if z > *d => *d = z,
                _ => continue,
            }
            if let Some(px) = rgba.get_mut(i * 4..i * 4 + 4) {
                px.copy_from_slice(&color);
            }
        }
    }
}
