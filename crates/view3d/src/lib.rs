//! pdfcraft-view3d — 3D annotations (ISO 32000-2 §13.6): finding them, their views, the
//! structure of U3D streams (ECMA-363) and a software renderer for triangle scenes. See the README.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod render;
pub mod u3d;

use pdfcraft_cos::{Dict, Document, ObjRef, Object};
use serde::Serialize;

/// The largest 3D stream decoded (decompression-bomb defence).
pub const MAX_3D_BYTES: usize = 256 << 20;
/// The most views read from one 3D stream's /VA array.
pub const MAX_VIEWS: usize = 1024;
/// The most 3D annotations reported for one document.
pub const MAX_ANNOTATIONS: usize = 10_000;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum View3dError {
    #[error("the 3D annotation has no 3D stream")]
    NoStream,
    #[error("the 3D stream could not be decoded: {0}")]
    Decode(String),
    #[error(transparent)]
    U3d(#[from] u3d::U3dError),
    #[error(transparent)]
    Render(#[from] render::RenderError),
}

/// The format of a 3D stream's data (its /Subtype).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase", tag = "kind", content = "name")]
pub enum Format {
    U3d,
    Prc,
    /// Any other or missing subtype, as written.
    Other(String),
}

/// How the scene is projected (ISO 32000-2 §13.6.4.4, the /P projection dictionary).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase", tag = "kind")]
pub enum Projection {
    /// Field of view in degrees.
    Perspective { fov: f64 },
    /// Scale factor from camera units to points; `None` when the file gives none.
    Orthographic { scale: Option<f64> },
}

/// One 3D view dictionary (ISO 32000-2 §13.6.4).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    /// The external name shown to users (/XN).
    pub name: Option<String>,
    /// The internal name (/IN), used by /DV and /3DV strings.
    pub internal_name: Option<String>,
    /// Camera-to-world matrix (/C2W), as the 12 numbers of a 3D transformation matrix.
    pub camera_to_world: Option<[f64; 12]>,
    /// Distance from the camera to the centre of orbit (/CO).
    pub center_of_orbit: Option<f64>,
    pub projection: Option<Projection>,
}

/// A 3D annotation and what its stream declares.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Annotation3d {
    /// Zero-based page index.
    pub page: usize,
    #[serde(serialize_with = "ser_ref")]
    pub annot: Option<ObjRef>,
    pub rect: [f64; 4],
    #[serde(serialize_with = "ser_ref")]
    pub stream: Option<ObjRef>,
    pub format: Format,
    /// Encoded length of the stream data, in bytes.
    pub encoded_len: usize,
    /// The views of the stream's /VA array.
    pub views: Vec<View>,
    /// The initial view: the annotation's /3DV, else the stream's /DV, else the first of /VA.
    pub initial_view: Option<View>,
    /// Things read leniently or skipped.
    pub warnings: Vec<String>,
}

fn ser_ref<S: serde::Serializer>(r: &Option<ObjRef>, s: S) -> Result<S::Ok, S::Error> {
    match r {
        Some(r) => s.serialize_some(&r.to_string()),
        None => s.serialize_none(),
    }
}

fn text(doc: &Document, o: Option<&Object>) -> Option<String> {
    doc.resolve(o?).as_string().map(|s| s.to_text())
}

fn numbers(doc: &Document, o: Option<&Object>) -> Option<Vec<f64>> {
    let o = doc.resolve(o?);
    let v: Vec<f64> = o.as_array()?.iter().filter_map(|x| doc.resolve(x).as_f64()).filter(|x| x.is_finite()).collect();
    Some(v)
}

fn finite(doc: &Document, o: Option<&Object>) -> Option<f64> {
    doc.resolve(o?).as_f64().filter(|x| x.is_finite())
}

fn read_view(doc: &Document, d: &Dict) -> View {
    let camera_to_world = numbers(doc, d.get(b"C2W")).and_then(|v| <[f64; 12]>::try_from(v.as_slice()).ok());
    let projection = doc.resolve(d.get(b"P").unwrap_or(&Object::Null)).as_dict().and_then(|p| match p.name(b"Subtype") {
        Some(b"O") => Some(Projection::Orthographic { scale: finite(doc, p.get(b"OS")).filter(|s| *s > 0.0) }),
        Some(b"P") => Some(Projection::Perspective { fov: finite(doc, p.get(b"FOV")).filter(|f| *f > 0.0 && *f < 180.0).unwrap_or(90.0) }),
        _ => None,
    });
    View {
        name: text(doc, d.get(b"XN")),
        internal_name: text(doc, d.get(b"IN")),
        camera_to_world,
        center_of_orbit: finite(doc, d.get(b"CO")),
        projection,
    }
}

/// Resolve a view selector (/DV of a stream, /3DV of an annotation): a view dictionary, an index
/// into /VA, a string naming a view's /IN, or the names /F (first), /L (last) and /D (default).
fn select_view(doc: &Document, sel: &Object, views: &[View], default: Option<&View>) -> Option<View> {
    let sel = doc.resolve(sel);
    if let Some(d) = sel.as_dict() {
        return Some(read_view(doc, d));
    }
    if let Some(i) = sel.as_int() {
        return usize::try_from(i).ok().and_then(|i| views.get(i)).cloned();
    }
    if let Some(s) = sel.as_string() {
        let s = s.to_text();
        return views.iter().find(|v| v.internal_name.as_deref() == Some(s.as_str())).cloned();
    }
    match sel.as_name() {
        Some(b"F") => views.first().cloned(),
        Some(b"L") => views.last().cloned(),
        Some(b"D") => default.cloned(),
        _ => None,
    }
}

/// The 3D stream behind an annotation's /3DD: the stream itself, or a 3D reference dictionary
/// (/Type /3DRef) pointing at it.
fn stream_of(doc: &Document, annot: &Dict) -> Option<(Option<ObjRef>, std::sync::Arc<Object>)> {
    let mut entry = annot.get(b"3DD")?.clone();
    for _ in 0..4 {
        let r = entry.as_ref();
        let o = doc.resolve(&entry);
        match &*o {
            Object::Stream(_) => return Some((r, o)),
            Object::Dict(d) => entry = d.get(b"3DD")?.clone(),
            _ => return None,
        }
    }
    None
}

/// Every 3D annotation in the document, in page order. Malformed entries are reported with
/// warnings instead of failing.
pub fn find(doc: &Document) -> Vec<Annotation3d> {
    let mut out = Vec::new();
    for (page, p) in pdfcraft_model::pages(doc).iter().enumerate() {
        let annots = p.dict.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()).unwrap_or_default();
        for a in &annots {
            if out.len() >= MAX_ANNOTATIONS {
                return out;
            }
            let obj = doc.resolve(a);
            let Some(d) = obj.as_dict() else { continue };
            if d.name(b"Subtype") != Some(b"3D") {
                continue;
            }
            out.push(read_annotation(doc, page, a.as_ref(), d));
        }
    }
    out
}

fn read_annotation(doc: &Document, page: usize, annot: Option<ObjRef>, d: &Dict) -> Annotation3d {
    let mut warnings = Vec::new();
    let rect = numbers(doc, d.get(b"Rect"))
        .and_then(|v| <[f64; 4]>::try_from(v.as_slice()).ok())
        .map(|v| [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
        .unwrap_or_else(|| {
            warnings.push("missing or malformed /Rect".into());
            [0.0; 4]
        });
    let found = stream_of(doc, d);
    let (stream, format, encoded_len, views, default) = match found.as_ref().map(|(r, o)| (r, &**o)) {
        Some((r, Object::Stream(s))) => {
            let format = match s.dict.name(b"Subtype") {
                Some(b"U3D") => Format::U3d,
                Some(b"PRC") => Format::Prc,
                Some(n) => Format::Other(String::from_utf8_lossy(n).into_owned()),
                None => Format::Other(String::new()),
            };
            let va = s.dict.get(b"VA").map(|v| doc.resolve(v)).and_then(|v| v.as_array().cloned()).unwrap_or_default();
            if va.len() > MAX_VIEWS {
                warnings.push(format!("/VA has {} views; only the first {MAX_VIEWS} are read", va.len()));
            }
            let views: Vec<View> = va.iter().take(MAX_VIEWS).filter_map(|v| doc.resolve(v).as_dict().map(|vd| read_view(doc, vd))).collect();
            let default = match s.dict.get(b"DV") {
                Some(dv) => select_view(doc, dv, &views, None),
                None => views.first().cloned(),
            };
            (*r, format, s.raw.len(), views, default)
        }
        _ => {
            warnings.push("no 3D stream (/3DD)".into());
            (None, Format::Other(String::new()), 0, Vec::new(), None)
        }
    };
    let initial_view = match d.get(b"3DV") {
        Some(sel) => select_view(doc, sel, &views, default.as_ref()).or_else(|| {
            warnings.push("/3DV names no view; using the default".into());
            default.clone()
        }),
        None => default,
    };
    Annotation3d { page, annot, rect, stream, format, encoded_len, views, initial_view, warnings }
}

impl View {
    /// The camera this view describes, if it has a usable /C2W matrix. A view without a
    /// projection is drawn in perspective with a 30° field of view.
    pub fn camera(&self) -> Option<render::Camera> {
        let projection = match self.projection {
            Some(Projection::Orthographic { scale }) => render::Projection::Orthographic { scale },
            Some(Projection::Perspective { fov }) => render::Projection::Perspective { fov },
            None => render::Projection::Perspective { fov: 30.0 },
        };
        render::Camera::from_camera_to_world(self.camera_to_world?, projection).ok()
    }
}

/// What can be shown of a 3D annotation.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub u3d: Option<u3d::U3dFile>,
    /// The model tree (U3D node hierarchy).
    pub tree: Vec<u3d::TreeEntry>,
    /// What to draw. Shapes are not decoded yet, so for U3D data these are boxes for the
    /// bounds its modifier chains declare; empty when it declares none.
    pub scene: render::Scene,
    /// True when `scene` holds stand-in bounding boxes rather than the real shapes.
    pub placeholder: bool,
    /// The camera to start from: the initial view's, or one framing the scene.
    pub orbit: Option<render::Orbit>,
}

/// Colours for parts, cycled.
const PART_COLORS: [[u8; 3]; 6] = [[86, 140, 214], [220, 140, 70], [96, 176, 120], [200, 96, 110], [150, 120, 200], [190, 170, 80]];

/// Read an annotation's 3D data into a [`Model`]. A U3D stream that can't be read is an error;
/// other formats give an empty model.
pub fn load(doc: &Document, a: &Annotation3d) -> Result<Model, View3dError> {
    let mut model = Model { u3d: None, tree: Vec::new(), scene: render::Scene::default(), placeholder: false, orbit: None };
    if a.format == Format::U3d {
        let file = u3d::parse(&stream_data(doc, a)?)?;
        model.tree = file.tree();
        for (i, b) in file.bounds.iter().enumerate() {
            let fin = |v: &[f32]| v.iter().all(|x| x.is_finite());
            let (min, max) = match (b.aabb, b.sphere) {
                (Some(m), _) if fin(&m) && m[0] <= m[3] && m[1] <= m[4] && m[2] <= m[5] => ([m[0], m[1], m[2]], [m[3], m[4], m[5]]),
                (_, Some(s)) if fin(&s) && s[3] > 0.0 => ([s[0] - s[3], s[1] - s[3], s[2] - s[3]], [s[0] + s[3], s[1] + s[3], s[2] + s[3]]),
                _ => continue,
            };
            if !fin(&min) || !fin(&max) {
                continue;
            }
            model.scene.meshes.push(render::Mesh::cuboid(min, max, PART_COLORS[i % PART_COLORS.len()]));
        }
        model.placeholder = true;
        model.u3d = Some(file);
    }
    model.orbit = initial_orbit(a.initial_view.as_ref(), &model.scene);
    Ok(model)
}

/// The orbit camera for a view, orbiting its centre of orbit (or the scene's centre); without a
/// usable view, a camera framing the scene from above the front right, with z up.
pub fn initial_orbit(view: Option<&View>, scene: &render::Scene) -> Option<render::Orbit> {
    let (centre, radius) = scene.bounds().unwrap_or(([0.0; 3], 1.0));
    if let Some(camera) = view.and_then(View::camera) {
        let to_centre = [centre[0] - camera.eye[0], centre[1] - camera.eye[1], centre[2] - camera.eye[2]];
        let along = to_centre[0] * camera.forward[0] + to_centre[1] * camera.forward[1] + to_centre[2] * camera.forward[2];
        let distance = view.and_then(|v| v.center_of_orbit).filter(|d| d.is_finite() && *d > 0.0).unwrap_or(if along > 0.0 { along } else { radius });
        if let Ok(o) = render::Orbit::new(&camera, distance) {
            return Some(o);
        }
    }
    let camera = render::Camera::fit(scene, [-1.0, 1.0, -0.8], [0.0, 0.0, 1.0], 30.0).ok()?;
    let d = [centre[0] - camera.eye[0], centre[1] - camera.eye[1], centre[2] - camera.eye[2]];
    render::Orbit::new(&camera, (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()).ok()
}

/// The decoded data of an annotation's 3D stream, at most [`MAX_3D_BYTES`].
pub fn stream_data(doc: &Document, a: &Annotation3d) -> Result<Vec<u8>, View3dError> {
    let r = a.stream.ok_or(View3dError::NoStream)?;
    match &*doc.get(r) {
        Object::Stream(s) => s.decoded_within(MAX_3D_BYTES).map_err(|e| View3dError::Decode(e.to_string())),
        _ => Err(View3dError::NoStream),
    }
}

#[cfg(test)]
mod tests;
