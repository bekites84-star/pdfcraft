use super::render::{Camera, Mesh, Projection as RProjection, RenderError, Scene, render};
use super::u3d::{self, NodeKind, ResourceKind, U3dError};
use super::*;
use pdfcraft_cos::{PdfString, Stream};
use std::sync::Arc;

// ---- synthetic U3D ----

fn s(out: &mut Vec<u8>, v: &str) {
    out.extend((v.len() as u16).to_le_bytes());
    out.extend(v.as_bytes());
}
fn u(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes());
}
fn pad(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
fn block(ty: u32, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    u(&mut b, ty);
    u(&mut b, data.len() as u32);
    u(&mut b, 0);
    b.extend(data);
    pad(&mut b);
    b
}
fn header() -> Vec<u8> {
    let mut h = Vec::new();
    h.extend(0i16.to_le_bytes());
    h.extend(0i16.to_le_bytes());
    u(&mut h, 8); // profile: units scaling factor present
    u(&mut h, 0);
    h.extend(0u64.to_le_bytes());
    u(&mut h, 106);
    h.extend(0.001f64.to_le_bytes());
    block(u3d::FILE_HEADER, &h)
}
fn identity() -> [f32; 16] {
    [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.]
}
fn node(ty: u32, name: &str, parent: Option<&str>, resource: Option<&str>) -> Vec<u8> {
    let mut d = Vec::new();
    s(&mut d, name);
    u(&mut d, parent.is_some() as u32);
    if let Some(p) = parent {
        s(&mut d, p);
        for f in identity() {
            d.extend(f.to_le_bytes());
        }
    }
    if let Some(r) = resource {
        s(&mut d, r);
        if ty == 0xFFFF_FF22 {
            u(&mut d, 3);
        }
    }
    block(ty, &d)
}
fn chain(name: &str, inner: &[Vec<u8>]) -> Vec<u8> {
    let mut d = Vec::new();
    s(&mut d, name);
    u(&mut d, 0);
    u(&mut d, 1); // bounding sphere present
    for _ in 0..4 {
        d.extend(1f32.to_le_bytes());
    }
    pad(&mut d);
    u(&mut d, inner.len() as u32);
    for b in inner {
        d.extend(b);
    }
    block(0xFFFF_FF14, &d)
}
fn mesh_decl(name: &str, faces: u32, positions: u32) -> Vec<u8> {
    let mut d = Vec::new();
    s(&mut d, name);
    u(&mut d, 0);
    u(&mut d, 0);
    u(&mut d, faces);
    u(&mut d, positions);
    block(0xFFFF_FF31, &d)
}
fn sample_u3d() -> Vec<u8> {
    let mut f = header();
    f.extend(chain("Assembly", &[node(0xFFFF_FF21, "Assembly", Some(""), None)]));
    f.extend(chain("Wheel", &[node(0xFFFF_FF22, "Wheel", Some("Assembly"), Some("WheelMesh"))]));
    f.extend(chain("Axle", &[node(0xFFFF_FF22, "Axle", Some("Assembly"), Some("AxleMesh"))]));
    f.extend(chain("Camera", &[node(0xFFFF_FF24, "Camera", Some(""), Some("CameraView"))]));
    f.extend(chain("WheelMesh", &[mesh_decl("WheelMesh", 12, 8)]));
    f.extend(block(0xFFFF_FF3B, &[1, 2, 3, 4]));
    f.extend(block(0xFFFF_FF54, &{
        let mut d = Vec::new();
        s(&mut d, "Steel");
        d
    }));
    f.extend(block(0xFFFF_FF45, &[0; 8]));
    f
}

#[test]
fn u3d_header_nodes_and_tree() {
    let f = u3d::parse(&sample_u3d()).unwrap();
    assert_eq!(f.character_encoding, 106);
    assert_eq!(f.units_scale, Some(0.001));
    assert_eq!(f.nodes.len(), 4);
    assert_eq!(f.nodes[1].kind, NodeKind::Model);
    assert_eq!(f.nodes[1].resource.as_deref(), Some("WheelMesh"));
    assert_eq!(f.nodes[1].visibility, Some(3));
    assert_eq!(f.nodes[1].parents[0].transform, identity());
    let mesh = f.resources.iter().find(|r| r.kind == ResourceKind::Mesh).unwrap();
    assert_eq!((mesh.name.as_str(), mesh.faces, mesh.positions), ("WheelMesh", Some(12), Some(8)));
    assert!(f.resources.iter().any(|r| r.kind == ResourceKind::Material && r.name == "Steel"));
    assert_eq!((f.geometry_blocks, f.other_blocks), (1, 1));
    assert!(f.warnings.is_empty(), "{:?}", f.warnings);
    let tree: Vec<_> = f.tree().into_iter().map(|e| (e.name, e.depth)).collect();
    assert_eq!(tree, [("Assembly".to_string(), 0), ("Wheel".into(), 1), ("Axle".into(), 1), ("Camera".into(), 0)]);
}

#[test]
fn u3d_rejects_non_u3d() {
    assert_eq!(u3d::parse(b""), Err(U3dError::NotU3d));
    assert_eq!(u3d::parse(b"PRC\0 not u3d at all"), Err(U3dError::NotU3d));
    assert_eq!(u3d::parse(&block(0xFFFF_FF21, &[0, 0, 0, 0, 0, 0])), Err(U3dError::NotU3d));
}

#[test]
fn u3d_every_prefix_and_byte_flip_is_safe() {
    let data = sample_u3d();
    for n in 0..data.len() {
        let _ = u3d::parse(&data[..n]);
    }
    for i in 0..data.len() {
        for v in [0x00, 0xFF, 0x7F, 0x80] {
            let mut d = data.clone();
            d[i] = v;
            if let Ok(f) = u3d::parse(&d) {
                let _ = f.tree();
            }
        }
    }
}

#[test]
fn u3d_damaged_block_keeps_earlier_nodes() {
    let mut data = sample_u3d();
    data.extend([0x21, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]);
    let f = u3d::parse(&data).unwrap();
    assert_eq!(f.nodes.len(), 4);
    assert!(f.warnings.iter().any(|w| w.contains("stopped reading")));
}

#[test]
fn u3d_short_node_is_skipped_with_warning() {
    let mut data = header();
    data.extend(block(0xFFFF_FF22, &[5, 0, b'a']));
    data.extend(node(0xFFFF_FF21, "Group", None, None));
    let f = u3d::parse(&data).unwrap();
    assert_eq!(f.nodes.len(), 1);
    assert_eq!(f.warnings.len(), 1);
}

#[test]
fn u3d_deep_chains_and_cycles_are_bounded() {
    let mut inner = node(0xFFFF_FF21, "Deep", None, None);
    for i in 0..20 {
        inner = chain(&format!("c{i}"), &[inner]);
    }
    let mut data = header();
    data.extend(inner);
    data.extend(node(0xFFFF_FF21, "A", Some("B"), None));
    data.extend(node(0xFFFF_FF21, "B", Some("A"), None));
    data.extend(node(0xFFFF_FF21, "Self", Some("Self"), None));
    let f = u3d::parse(&data).unwrap();
    assert!(f.warnings.iter().any(|w| w.contains("nested deeper")));
    let tree = f.tree();
    assert_eq!(tree.len(), f.nodes.len());
    assert!(tree.iter().any(|e| e.name == "A") && tree.iter().any(|e| e.name == "B"));
}

// ---- 3D annotations ----

fn doc_with(annot: &str, extra: impl FnOnce(&mut Document) -> Vec<(String, Object)>) -> Document {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".into(),
        "<< /Type /Page /Parent 2 0 R >>".into(),
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        bytes.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    bytes.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    let mut doc = Document::open(Arc::new(bytes)).unwrap();
    let entries = extra(&mut doc);
    let mut a = Dict::new();
    a.set(b"Type".to_vec(), Object::name("Annot"));
    a.set(b"Subtype".to_vec(), Object::name(annot));
    a.set(b"Rect".to_vec(), Object::Array([300, 400, 100, 200].map(Object::Int).to_vec()));
    for (k, v) in entries {
        a.set(k.into_bytes(), v);
    }
    let ar = doc.add(Object::Dict(a));
    let page = ObjRef::new(3, 0);
    let mut p = doc.get(page).as_dict().unwrap().clone();
    p.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(ar)]));
    doc.set(page, Object::Dict(p));
    doc
}

fn view(xn: &str, inn: &str, c2w: [f64; 12]) -> Object {
    let mut v = Dict::new();
    v.set(b"Type".to_vec(), Object::name("3DView"));
    v.set(b"XN".to_vec(), Object::String(PdfString::text(xn)));
    v.set(b"IN".to_vec(), Object::String(PdfString::text(inn)));
    v.set(b"C2W".to_vec(), Object::Array(c2w.iter().map(|&x| Object::Real(x)).collect()));
    v.set(b"CO".to_vec(), Object::Real(10.0));
    let mut p = Dict::new();
    p.set(b"Subtype".to_vec(), Object::name("P"));
    p.set(b"FOV".to_vec(), Object::Real(45.0));
    v.set(b"P".to_vec(), Object::Dict(p));
    Object::Dict(v)
}

/// Camera at (0, 0, -10) looking along +z, y down.
const FRONT: [f64; 12] = [1., 0., 0., 0., -1., 0., 0., 0., 1., 0., 0., -10.];
const SIDE: [f64; 12] = [0., 0., 1., 0., -1., 0., -1., 0., 0., 10., 0., 0.];

fn stream_3d(doc: &mut Document, dv: Option<Object>) -> ObjRef {
    let mut d = Dict::new();
    d.set(b"Type".to_vec(), Object::name("3D"));
    d.set(b"Subtype".to_vec(), Object::name("U3D"));
    d.set(b"VA".to_vec(), Object::Array(vec![view("Front", "front", FRONT), view("Side", "side", SIDE), Object::Int(7)]));
    if let Some(dv) = dv {
        d.set(b"DV".to_vec(), dv);
    }
    doc.add(Object::Stream(Stream::flate(d, &sample_u3d())))
}

#[test]
fn finds_3d_annotation_views_and_data() {
    let doc = doc_with("3D", |doc| {
        let s = stream_3d(doc, Some(Object::Int(1)));
        vec![("3DD".into(), Object::Ref(s))]
    });
    let found = find(&doc);
    assert_eq!(found.len(), 1);
    let a = &found[0];
    assert_eq!((a.page, a.rect, &a.format), (0, [100., 200., 300., 400.], &Format::U3d));
    assert_eq!(a.views.len(), 2, "a non-dictionary /VA entry is skipped");
    assert_eq!(a.views[0].name.as_deref(), Some("Front"));
    assert_eq!(a.views[0].projection, Some(Projection::Perspective { fov: 45.0 }));
    assert_eq!(a.initial_view.as_ref().and_then(|v| v.internal_name.as_deref()), Some("side"), "/DV 1 picks the second view");
    let data = stream_data(&doc, a).unwrap();
    assert_eq!(u3d::parse(&data).unwrap().nodes.len(), 4);
    assert!(a.warnings.is_empty(), "{:?}", a.warnings);
}

#[test]
fn annotation_3dv_and_3dref() {
    for (sel, expect) in [
        (Object::String(PdfString::text("front")), Some("front")),
        (Object::name("L"), Some("side")),
        (Object::name("F"), Some("front")),
        (Object::name("D"), Some("side")),
        (Object::Int(99), Some("side")),
    ] {
        let doc = doc_with("3D", |doc| {
            let s = stream_3d(doc, Some(Object::String(PdfString::text("side"))));
            let mut r = Dict::new();
            r.set(b"Type".to_vec(), Object::name("3DRef"));
            r.set(b"3DD".to_vec(), Object::Ref(s));
            vec![("3DD".into(), Object::Dict(r)), ("3DV".into(), sel.clone())]
        });
        let a = &find(&doc)[0];
        assert!(a.stream.is_some());
        assert_eq!(a.initial_view.as_ref().and_then(|v| v.internal_name.as_deref()), expect, "{sel:?}");
    }
}

#[test]
fn malformed_annotations_report_warnings() {
    let doc = doc_with("3D", |_| vec![("Rect".into(), Object::Int(4)), ("3DD".into(), Object::Int(1))]);
    let a = &find(&doc)[0];
    assert_eq!(a.stream, None);
    assert_eq!(a.warnings.len(), 2);
    assert_eq!(stream_data(&doc, a), Err(View3dError::NoStream));
    let doc = doc_with("Square", |_| Vec::new());
    assert!(find(&doc).is_empty());
}

#[test]
fn self_referencing_3dref_terminates() {
    let doc = doc_with("3D", |doc| {
        let r = doc.add(Object::Null);
        let mut d = Dict::new();
        d.set(b"3DD".to_vec(), Object::Ref(r));
        doc.set(r, Object::Dict(d));
        vec![("3DD".into(), Object::Ref(r))]
    });
    assert_eq!(find(&doc)[0].stream, None);
}

// ---- renderer ----

fn cube(color: [u8; 3], c: [f32; 3], h: f32) -> Mesh {
    let mut positions = Vec::new();
    for i in 0..8 {
        let sgn = |b: usize| if i & b != 0 { h } else { -h };
        positions.push([c[0] + sgn(1), c[1] + sgn(2), c[2] + sgn(4)]);
    }
    let q = |a: u32, b: u32, c: u32, d: u32| [[a, b, c], [a, c, d]];
    let triangles = [q(0, 1, 3, 2), q(4, 6, 7, 5), q(0, 4, 5, 1), q(2, 3, 7, 6), q(0, 2, 6, 4), q(1, 5, 7, 3)].concat();
    Mesh { positions, triangles, color }
}

const BG: [u8; 4] = [255, 255, 255, 0];

#[test]
fn renders_a_cube_from_a_pdf_view() {
    let scene = Scene { meshes: vec![cube([200, 0, 0], [0.0; 3], 1.0)] };
    let v = View {
        name: None,
        internal_name: None,
        camera_to_world: Some(FRONT),
        center_of_orbit: Some(10.0),
        projection: Some(Projection::Perspective { fov: 30.0 }),
    };
    let cam = v.camera().unwrap();
    let img = render(&scene, &cam, 64, 64, BG).unwrap();
    let centre = img.pixel(32, 32).unwrap();
    assert_eq!(centre[3], 255);
    assert!(centre[0] > 150 && centre[1] == 0, "{centre:?}");
    assert_eq!(img.pixel(0, 0), Some(BG));
    assert_eq!(img.pixel(64, 0), None);
}

#[test]
fn camera_y_points_down_in_pdf_views() {
    // A cube above the origin appears in the upper half of the image.
    let scene = Scene { meshes: vec![cube([0, 0, 200], [0.0, 2.0, 0.0], 0.5)] };
    let cam = Camera::from_camera_to_world(FRONT, RProjection::Perspective { fov: 40.0 }).unwrap();
    let img = render(&scene, &cam, 64, 64, BG).unwrap();
    let painted = |y0, y1| (y0..y1).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|&(x, y)| img.pixel(x, y) != Some(BG)).count();
    assert!(painted(0, 32) > 0);
    assert_eq!(painted(32, 64), 0);
}

#[test]
fn nearer_surfaces_hide_farther_ones() {
    let near = cube([255, 0, 0], [0.0, 0.0, -2.0], 0.5);
    let far = cube([0, 0, 255], [0.0, 0.0, 2.0], 1.5);
    for meshes in [vec![near.clone(), far.clone()], vec![far, near]] {
        let scene = Scene { meshes };
        let cam = Camera::look_at([0.0, 0.0, -10.0], [0.0; 3], [0.0, 1.0, 0.0], RProjection::Perspective { fov: 40.0 }).unwrap();
        let img = render(&scene, &cam, 80, 80, BG).unwrap();
        let c = img.pixel(40, 40).unwrap();
        assert!(c[0] > 0 && c[2] == 0, "red cube in front: {c:?}");
        let edge = img.pixel(40, 28).unwrap();
        assert!(edge[2] > 0 && edge[0] == 0, "blue cube behind, around it: {edge:?}");
    }
}

#[test]
fn orthographic_and_fit() {
    let scene = Scene { meshes: vec![cube([0, 200, 0], [5.0, 5.0, 5.0], 1.0)] };
    let cam = Camera::fit(&scene, [1.0, -1.0, 1.0], [0.0, 1.0, 0.0], 30.0).unwrap();
    let img = render(&scene, &cam, 50, 50, BG).unwrap();
    assert_ne!(img.pixel(25, 25), Some(BG));
    let ortho = Camera { projection: RProjection::Orthographic { scale: None }, ..cam };
    let img = render(&scene, &ortho, 50, 50, BG).unwrap();
    assert_ne!(img.pixel(25, 25), Some(BG));
    assert_eq!(img.pixel(0, 0), Some(BG));
}

#[test]
fn bad_input_is_an_error_not_a_crash() {
    let cam = Camera::look_at([0.0, 0.0, -5.0], [0.0; 3], [0.0, 1.0, 0.0], RProjection::Perspective { fov: 40.0 }).unwrap();
    let bad = Scene { meshes: vec![Mesh { positions: vec![[0.0; 3]], triangles: vec![[0, 0, 9]], color: [0; 3] }] };
    assert_eq!(render(&bad, &cam, 8, 8, BG), Err(RenderError::BadIndex { mesh: 0, triangle: 0 }));
    assert_eq!(render(&Scene::default(), &cam, 0, 8, BG), Err(RenderError::Size(0, 8)));
    assert_eq!(render(&Scene::default(), &cam, u32::MAX, u32::MAX, BG), Err(RenderError::Size(u32::MAX, u32::MAX)));
    assert_eq!(Camera::look_at([0.0; 3], [0.0; 3], [0.0, 1.0, 0.0], RProjection::Perspective { fov: 1.0 }), Err(RenderError::BadCamera));
    assert_eq!(Camera::look_at([0.0; 3], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0], RProjection::Perspective { fov: 1.0 }), Err(RenderError::BadCamera));
    assert_eq!(Camera::from_camera_to_world([f64::NAN; 12], RProjection::Perspective { fov: 1.0 }), Err(RenderError::BadCamera));
    // Extreme, behind-camera and non-finite vertices are skipped or clamped.
    let wild = Scene {
        meshes: vec![Mesh {
            positions: vec![
                [f32::MAX, 0.0, 1.0],
                [-f32::MAX, f32::MAX, 1.0],
                [0.0, -f32::MAX, 1.0],
                [f32::NAN, 0.0, 0.0],
                [0.0, 0.0, -20.0],
                [1e-30, 1e-30, 1.0],
            ],
            triangles: vec![[0, 1, 2], [3, 4, 5], [4, 5, 0], [5, 5, 5]],
            color: [9; 3],
        }],
    };
    for projection in [
        RProjection::Perspective { fov: f64::NAN },
        RProjection::Orthographic { scale: Some(f64::INFINITY) },
        RProjection::Orthographic { scale: Some(1e300) },
    ] {
        let _ = render(&wild, &Camera { projection, ..cam }, 16, 16, BG).unwrap();
    }
}

// ---- orbit and model loading ----

fn close3(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
}

#[test]
fn orbit_rotates_around_the_target_and_keeps_distance() {
    let cam = Camera::look_at([0.0, 0.0, -10.0], [0.0; 3], [0.0, 1.0, 0.0], RProjection::Perspective { fov: 30.0 }).unwrap();
    let mut o = render::Orbit::new(&cam, 10.0).unwrap();
    assert!(close3(o.target, [0.0; 3]));
    o.rotate(std::f64::consts::FRAC_PI_2, 0.0);
    let c = o.camera();
    assert!(close3(c.eye, [10.0, 0.0, 0.0]) || close3(c.eye, [-10.0, 0.0, 0.0]), "{:?}", c.eye);
    o.rotate(0.3, -0.7);
    let e = o.camera().eye;
    assert!(((e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt() - 10.0).abs() < 1e-9);
    o.pan(0.1, 0.0);
    assert!(!close3(o.target, [0.0; 3]));
    o.zoom(0.5);
    assert!((o.distance - 5.0).abs() < 1e-12);
    for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        let before = o;
        o.zoom(bad);
        if !bad.is_finite() {
            o.rotate(bad, 0.0);
            o.pan(bad, 0.0);
        }
        assert_eq!(o, before);
    }
    o.zoom(1e-300);
    assert_eq!(o.distance, render::Orbit::MIN_DISTANCE);
    assert!(render::Orbit::new(&cam, f64::NAN).is_err());
}

#[test]
fn orthographic_zoom_scales() {
    let cam = Camera::look_at([0.0, 0.0, -10.0], [0.0; 3], [0.0, 1.0, 0.0], RProjection::Orthographic { scale: Some(4.0) }).unwrap();
    let mut o = render::Orbit::new(&cam, 10.0).unwrap();
    o.zoom(0.5);
    assert_eq!(o.projection, RProjection::Orthographic { scale: Some(8.0) });
    // Without a scale, moving closer still makes the scene larger.
    let scene = Scene { meshes: vec![Mesh::cuboid([-1.0; 3], [1.0; 3], [1, 2, 3])] };
    let painted = |o: &render::Orbit| {
        let img = render(&scene, &o.camera(), 64, 64, BG).unwrap();
        img.rgba.chunks(4).filter(|p| *p != BG).count()
    };
    let mut o = render::Orbit::new(&Camera { projection: RProjection::Orthographic { scale: None }, ..cam }, 10.0).unwrap();
    let far = painted(&o);
    o.zoom(0.5);
    assert!(painted(&o) > far);
}

fn sample_with_bounds() -> Vec<u8> {
    let mut d = Vec::new();
    s(&mut d, "Body");
    u(&mut d, 0);
    u(&mut d, 2); // axis-aligned bounding box present
    for v in [0f32, 0., 0., 2., 1., 1.] {
        d.extend(v.to_le_bytes());
    }
    pad(&mut d);
    u(&mut d, 1);
    d.extend(node(0xFFFF_FF22, "Body", Some(""), Some("BodyMesh")));
    let mut f = sample_u3d();
    f.extend(block(0xFFFF_FF14, &d));
    f
}

#[test]
fn load_builds_placeholder_boxes_tree_and_camera() {
    let doc = doc_with("3D", |doc| {
        let mut d = Dict::new();
        d.set(b"Subtype".to_vec(), Object::name("U3D"));
        let s = doc.add(Object::Stream(Stream::flate(d, &sample_with_bounds())));
        vec![("3DD".into(), Object::Ref(s))]
    });
    let a = &find(&doc)[0];
    let m = load(&doc, a).unwrap();
    assert!(m.placeholder);
    // The sample's chains declare one sphere (centre 1,1,1, radius 1) and the Body box.
    assert_eq!(m.scene.meshes.len(), m.u3d.as_ref().unwrap().bounds.len());
    assert!(m.scene.meshes.len() >= 2);
    assert!(m.tree.iter().any(|e| e.name == "Body"));
    let o = m.orbit.unwrap();
    let img = render(&m.scene, &o.camera(), 64, 64, BG).unwrap();
    assert_ne!(img.pixel(32, 32), Some(BG), "the default camera frames the parts");
}

#[test]
fn load_uses_the_initial_view_and_rejects_bad_u3d() {
    let doc = doc_with("3D", |doc| {
        let s = stream_3d(doc, Some(Object::Int(0)));
        vec![("3DD".into(), Object::Ref(s))]
    });
    let m = load(&doc, &find(&doc)[0]).unwrap();
    let o = m.orbit.unwrap();
    assert!(close3(o.camera().eye, [0.0, 0.0, -10.0]));
    assert_eq!(o.distance, 10.0, "/CO is the orbit distance");
    let doc = doc_with("3D", |doc| {
        let mut d = Dict::new();
        d.set(b"Subtype".to_vec(), Object::name("U3D"));
        let s = doc.add(Object::Stream(Stream::from_raw(d, b"not u3d".to_vec())));
        vec![("3DD".into(), Object::Ref(s))]
    });
    assert_eq!(load(&doc, &find(&doc)[0]), Err(View3dError::U3d(U3dError::NotU3d)));
}
