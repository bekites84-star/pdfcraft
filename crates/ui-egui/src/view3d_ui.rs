//! View ▸ 3D content…: an interactive viewer for the document's 3D annotations.
//!
//! The scene is drawn by the engine's software renderer (`view3d::render`) into a texture, and
//! only again when the camera or the viewport size changes. Drag rotates, Shift-drag or the
//! secondary button pans, the wheel zooms; with the viewport focused, the arrow keys rotate and
//! + and − zoom.

use egui::{Color32, Sense, vec2};
use pdfcraft_engine::DocId;
use pdfcraft_engine::view3d::{self, Annotation3d, Model, render::Orbit};

use crate::PdfCraftApp;
use crate::theme::{self, Tokens};

/// The viewport size, in points.
const VIEWPORT: egui::Vec2 = vec2(560.0, 400.0);
/// The most pixels rendered on a side, whatever the display scale.
const MAX_SIDE: f32 = 2048.0;
/// Radians turned per point dragged.
const ROTATE_PER_POINT: f64 = 0.01;

pub(crate) struct State {
    doc: DocId,
    generation: u64,
    annots: Vec<Annotation3d>,
    selected: usize,
    model: Option<Result<Model, String>>,
    orbit: Option<Orbit>,
    /// The name of the view last chosen (or the initial view's).
    view_name: Option<String>,
    texture: Option<egui::TextureHandle>,
    drawn: Option<(Orbit, [u32; 2], bool)>,
}

impl State {
    /// The camera position, for tests.
    pub(crate) fn eye(&self) -> Option<[f64; 3]> {
        self.orbit.map(|o| o.camera().eye)
    }

    fn select(&mut self, app_doc: Option<&pdfcraft_engine::Document>, index: usize) {
        self.selected = index;
        self.model = app_doc.map(|d| d.model_3d(index).map(|(_, m)| m));
        self.orbit = self.model.as_ref().and_then(|m| m.as_ref().ok()).and_then(|m| m.orbit);
        self.view_name = self.annots.get(index).and_then(|a| a.initial_view.as_ref()).and_then(view_name);
        self.drawn = None;
    }
}

fn view_name(v: &view3d::View) -> Option<String> {
    v.name.clone().or_else(|| v.internal_name.clone())
}

/// The dialog body. Returns true when it should close.
pub(crate) fn body(ui: &mut egui::Ui, app: &mut PdfCraftApp) -> bool {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(tl!("3D content")).font(theme::semibold(18.0)));
    ui.add_space(8.0);
    let Some((index, id)) = app.active_ids() else { return true };
    let Some(doc) = app.session.get(id) else { return true };
    let generation = doc.edit_generation();
    if app.view3d.as_ref().is_none_or(|s| s.doc != id || s.generation != generation) {
        let mut state = State {
            doc: id,
            generation,
            annots: doc.annotations_3d(),
            selected: 0,
            model: None,
            orbit: None,
            view_name: None,
            texture: None,
            drawn: None,
        };
        // Start with the first 3D annotation on or after the current page.
        let page = app.views.get(index).map_or(0, |v| v.current);
        let first = state.annots.iter().position(|a| a.page >= page).unwrap_or(0);
        if !state.annots.is_empty() {
            state.select(Some(doc), first);
        }
        app.view3d = Some(state);
    }
    let labels: Vec<String> = app.view3d.as_ref().map_or_else(Vec::new, |s| {
        s.annots
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let label = doc.info.pages.get(a.page).map_or_else(|| (a.page + 1).to_string(), |p| p.label.clone());
                format!("{} · {}", crate::i18n::fmt(tl!("Page {label}"), &[("label", &label)]), i + 1)
            })
            .collect()
    });
    let Some(state) = app.view3d.as_mut() else { return true };
    if state.annots.is_empty() {
        ui.label(tl!("This document has no 3D content."));
        return close_row(ui);
    }

    let mut pick = None;
    let mut view_pick: Option<usize> = None;
    let mut reset = false;
    ui.horizontal(|ui| {
        if labels.len() > 1 {
            egui::ComboBox::from_id_salt("view3d-annot").selected_text(labels.get(state.selected).cloned().unwrap_or_default()).show_ui(ui, |ui| {
                for (i, l) in labels.iter().enumerate() {
                    if ui.selectable_label(i == state.selected, l).clicked() {
                        pick = Some(i);
                    }
                }
            });
        }
        let views = state.annots.get(state.selected).map(|a| a.views.as_slice()).unwrap_or_default();
        if !views.is_empty() {
            let name = |i: usize, v: &view3d::View| view_name(v).unwrap_or_else(|| format!("{}", i + 1));
            let label = ui.label(tl!("View"));
            let current = state.view_name.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("view3d-view")
                .selected_text(&current)
                .show_ui(ui, |ui| {
                    for (i, v) in views.iter().enumerate() {
                        let n = name(i, v);
                        if ui.selectable_label(n == current, &n).clicked() {
                            view_pick = Some(i);
                        }
                    }
                })
                .response
                .labelled_by(label.id);
        }
        reset = ui.button(tl!("Reset view")).clicked();
    });
    if let Some(i) = pick {
        state.select(Some(doc), i);
    }
    let scene_orbit = |state: &State, view: Option<&view3d::View>| {
        state.model.as_ref().and_then(|m| m.as_ref().ok()).and_then(|m| if view.is_some() { view3d::initial_orbit(view, &m.scene) } else { m.orbit })
    };
    if let Some(i) = view_pick {
        let view = state.annots.get(state.selected).and_then(|a| a.views.get(i)).cloned();
        state.orbit = scene_orbit(state, view.as_ref()).or(state.orbit);
        state.view_name = view.as_ref().and_then(view_name);
    }
    if reset {
        state.orbit = scene_orbit(state, None);
        state.view_name = state.annots.get(state.selected).and_then(|a| a.initial_view.as_ref()).and_then(view_name);
    }

    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(180.0);
            ui.label(egui::RichText::new(tl!("Model tree")).color(t.text_muted));
            egui::ScrollArea::vertical().id_salt("view3d-tree").max_height(VIEWPORT.y - 20.0).show(ui, |ui| {
                if let Some(Ok(m)) = &state.model {
                    for e in &m.tree {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0 * e.depth.min(12) as f32);
                            ui.label(&e.name);
                        });
                    }
                }
            });
        });
        viewport(ui, state, &t);
    });
    match &state.model {
        Some(Err(e)) => {
            ui.colored_label(t.text_muted, e);
        }
        Some(Ok(m)) if m.u3d.is_none() => {
            ui.colored_label(t.text_muted, tl!("This 3D format isn't read yet."));
        }
        Some(Ok(m)) if m.placeholder && m.scene.meshes.is_empty() => {
            ui.colored_label(t.text_muted, tl!("Shapes aren't decoded yet, and this model declares no part bounds."));
        }
        Some(Ok(m)) if m.placeholder => {
            ui.colored_label(t.text_muted, tl!("Shapes aren't decoded yet: boxes show the bounds each part declares."));
        }
        _ => {}
    }
    ui.colored_label(t.text_faint, tl!("Drag to rotate, Shift-drag to pan, scroll to zoom."));
    close_row(ui)
}

fn close_row(ui: &mut egui::Ui) -> bool {
    ui.add_space(8.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.button(tl!("Close")).clicked()).inner
}

fn viewport(ui: &mut egui::Ui, state: &mut State, t: &Tokens) {
    let (rect, response) = ui.allocate_exact_size(VIEWPORT, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, tl!("3D content")));
    if response.clicked() {
        response.request_focus();
    }
    let dark = t.kind == theme::ThemeKind::Dark;
    let background = if dark { [44, 46, 52, 255] } else { [232, 235, 240, 255] };
    let Some(orbit) = state.orbit.as_mut() else {
        ui.painter().rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(background[0], background[1], background[2], 255));
        return;
    };

    let d = response.drag_delta();
    let shift = ui.input(|i| i.modifiers.shift);
    if response.dragged_by(egui::PointerButton::Primary) && !shift {
        orbit.rotate(-f64::from(d.x) * ROTATE_PER_POINT, -f64::from(d.y) * ROTATE_PER_POINT);
    } else if response.dragged() {
        let h = f64::from(rect.height().max(1.0));
        orbit.pan(-f64::from(d.x) / h, f64::from(d.y) / h);
    }
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            orbit.zoom((-f64::from(scroll) * 0.002).exp());
        }
    }
    if response.has_focus() {
        let step = 0.1;
        ui.input(|i| {
            let k = |key| i.key_pressed(key);
            let yaw = if k(egui::Key::ArrowLeft) {
                step
            } else if k(egui::Key::ArrowRight) {
                -step
            } else {
                0.0
            };
            let pitch = if k(egui::Key::ArrowUp) {
                step
            } else if k(egui::Key::ArrowDown) {
                -step
            } else {
                0.0
            };
            orbit.rotate(yaw, pitch);
            if k(egui::Key::Plus) || k(egui::Key::Equals) {
                orbit.zoom(0.8);
            }
            if k(egui::Key::Minus) {
                orbit.zoom(1.25);
            }
        });
    }

    let ppp = ui.ctx().pixels_per_point();
    let size = [(rect.width() * ppp).clamp(1.0, MAX_SIDE) as u32, (rect.height() * ppp).clamp(1.0, MAX_SIDE) as u32];
    let key = (*orbit, size, dark);
    if state.drawn.as_ref() != Some(&key) || state.texture.is_none() {
        let scene = state.model.as_ref().and_then(|m| m.as_ref().ok()).map(|m| &m.scene);
        let empty = view3d::render::Scene::default();
        let image = view3d::render::render(scene.unwrap_or(&empty), &orbit.camera(), size[0], size[1], background);
        let color = match image {
            Ok(img) => egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba),
            Err(_) => egui::ColorImage::filled([1, 1], Color32::from_rgba_unmultiplied(background[0], background[1], background[2], 255)),
        };
        match &mut state.texture {
            Some(tex) => tex.set(color, egui::TextureOptions::LINEAR),
            None => state.texture = Some(ui.ctx().load_texture("view3d", color, egui::TextureOptions::LINEAR)),
        }
        state.drawn = Some(key);
    }
    if let Some(tex) = &state.texture {
        ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    }
    let stroke = if response.has_focus() { egui::Stroke::new(1.5, t.accent) } else { egui::Stroke::new(1.0, t.border) };
    ui.painter().rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
}
