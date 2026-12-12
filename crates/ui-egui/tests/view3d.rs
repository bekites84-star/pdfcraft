//! View ▸ 3D content…: the viewer lists the model tree, explains what isn't drawn yet, and the
//! keyboard turns and zooms the camera.

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_ui_egui::PdfCraftApp;

fn s(out: &mut Vec<u8>, v: &str) {
    out.extend((v.len() as u16).to_le_bytes());
    out.extend(v.as_bytes());
}
fn block(ty: u32, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    for v in [ty, data.len() as u32, 0] {
        b.extend(v.to_le_bytes());
    }
    b.extend(data);
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
    b
}

/// U3D data with one model node, "Bracket", inside a chain that declares a bounding box.
fn u3d() -> Vec<u8> {
    let mut h = Vec::new();
    h.extend([0u8; 4]);
    h.extend(0u32.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    h.extend(0u64.to_le_bytes());
    h.extend(106u32.to_le_bytes());
    let mut node = Vec::new();
    s(&mut node, "Bracket");
    node.extend(0u32.to_le_bytes());
    s(&mut node, "BracketMesh");
    node.extend(3u32.to_le_bytes());
    let mut chain = Vec::new();
    s(&mut chain, "Bracket");
    chain.extend(0u32.to_le_bytes());
    chain.extend(2u32.to_le_bytes());
    for v in [0f32, 0., 0., 4., 2., 1.] {
        chain.extend(v.to_le_bytes());
    }
    while !chain.len().is_multiple_of(4) {
        chain.push(0);
    }
    chain.extend(1u32.to_le_bytes());
    chain.extend(block(0xFFFF_FF22, &node));
    let mut f = block(0x0044_3355, &h);
    f.extend(block(0xFFFF_FF14, &chain));
    f
}

fn pdf() -> Vec<u8> {
    let data = u3d();
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R] >>".to_vec(),
        b"<< /Type /Annot /Subtype /3D /Rect [100 300 500 600] /3DD 5 0 R >>".to_vec(),
        [format!("<< /Type /3D /Subtype /U3D /Length {} >>\nstream\n", data.len()).into_bytes(), data, b"\nendstream".to_vec()].concat(),
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend(format!("{} 0 obj\n", i + 1).as_bytes());
        bytes.extend(o);
        bytes.extend(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        bytes.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    bytes.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    bytes
}

fn harness(bytes: Vec<u8>) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("model.pdf", None, bytes.clone()).unwrap();
        app
    });
    h.run_steps(6);
    h
}

#[test]
fn the_viewer_shows_the_model_tree_and_turns_with_the_keyboard() {
    let mut h = harness(pdf());
    h.state_mut().execute("view.3d");
    h.run_steps(4);
    assert!(h.query_by_label("Model tree").is_some());
    assert!(h.query_by_label("Bracket").is_some(), "the model tree lists the node");
    assert!(h.query_by_label("Shapes aren't decoded yet: boxes show the bounds each part declares.").is_some());
    let start = h.state().view3d_eye().expect("a camera framing the part");

    // The viewport is the second widget labelled "3D content" (after the title).
    h.get_all_by_label("3D content").last().expect("viewport").click();
    h.run_steps(2);
    h.key_press(Key::ArrowLeft);
    h.run_steps(2);
    let turned = h.state().view3d_eye().unwrap();
    assert_ne!(turned, start, "the left arrow turns the camera");
    let dist = |e: [f64; 3]| (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
    h.key_press(Key::Plus);
    h.run_steps(2);
    assert!(dist(h.state().view3d_eye().unwrap()) < dist(turned) + 1e-9);

    h.get_by_label("Reset view").click();
    h.run_steps(2);
    assert_eq!(h.state().view3d_eye(), Some(start));
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert_eq!(h.state().view3d_eye(), None, "closing drops the viewer state");
}

#[test]
fn a_document_without_3d_says_so() {
    let mut bytes = pdf();
    // Same file with the annotation's subtype changed: no 3D annotation remains.
    let at = bytes.windows(7).position(|w| w == b"/3D /Re").unwrap();
    bytes[at..at + 3].copy_from_slice(b"/Sq");
    let mut h = harness(bytes);
    h.state_mut().execute("view.3d");
    h.run_steps(4);
    assert!(h.query_by_label("This document has no 3D content.").is_some());
    assert_eq!(h.state().view3d_eye(), None);
}
