//! Komponen kecil. Semuanya bisa dipakai dengan keyboard dan pembaca layar.
use super::icons::{Icon, draw};
use super::theme::{ink, regular, semi};
use eframe::egui::{self, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, WidgetInfo, Role, pos2, vec2};

const ROUND: CornerRadius = CornerRadius::same(8);

pub fn say(ui: &mut Ui, s: impl Into<String>, font: FontId, color: Color32) -> Response { ui.label(RichText::new(s).font(font).color(color)) }
pub fn dim(ui: &mut Ui, s: impl Into<String>) -> Response { let c = ink(ui).dim; say(ui, s, regular(13.0), c) }

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind { Solid, Quiet, Danger }

/// `lead`: ikon di depan label.
pub fn button(ui: &mut Ui, label: &str, lead: Option<Icon>, kind: Kind, size: Vec2, enabled: bool) -> Response {
    let i = ink(ui);
    let (r, mut resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let hot = ui.ctx().animate_bool_responsive(resp.id, enabled && (resp.hovered() || resp.is_pointer_button_down_on()));
    let (fill, text) = match kind {
        Kind::Solid => (i.solid.lerp_to_gamma(i.dim, hot * 0.45), i.on_solid),
        Kind::Quiet => (i.bg.lerp_to_gamma(i.hover, hot), i.text),
        Kind::Danger => (Color32::TRANSPARENT.lerp_to_gamma(i.bad, hot), i.bad.lerp_to_gamma(if ui.visuals().dark_mode { i.on_solid } else { i.bg }, hot)),
    };
    let fade = if enabled { 1.0 } else { 0.4 };
    let p = ui.painter();
    p.rect_filled(r, ROUND, fill.gamma_multiply(fade));
    match kind {
        Kind::Solid => {}
        Kind::Quiet => { p.rect_stroke(r, ROUND, Stroke::new(1.0, i.line), StrokeKind::Inside); }
        Kind::Danger => { p.rect_stroke(r, ROUND, Stroke::new(1.0, i.bad), StrokeKind::Inside); }
    }
    let text = text.gamma_multiply(fade);
    let g = p.layout_no_wrap(label.into(), semi(14.0), text);
    let lead_w = if lead.is_some() { 24.0 } else { 0.0 };
    let x = r.center().x - (g.size().x + lead_w) / 2.0;
    if let Some(l) = lead { draw(p, pos2(x + 8.0, r.center().y), 14.0, l, text); }
    p.galley(pos2(x + lead_w, r.center().y - g.size().y / 2.0), g, text);
    ring(ui, &resp, r);
    if enabled { resp = resp.on_hover_cursor(CursorIcon::PointingHand); }
    resp
}

pub fn icon_button(ui: &mut Ui, g: Icon, tip: &str) -> Response {
    let i = ink(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tip));
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    ui.painter().rect_filled(r, ROUND, Color32::TRANSPARENT.lerp_to_gamma(i.line, hot));
    draw(ui.painter(), r.center(), 16.0, g, i.dim.lerp_to_gamma(i.text, hot));
    ring(ui, &resp, r);
    resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand)
}

/// Lingkar fokus, hanya terlihat saat berpindah dengan keyboard.
fn ring(ui: &Ui, resp: &Response, r: egui::Rect) {
    if resp.has_focus() { ui.painter().rect_stroke(r.expand(3.0), CornerRadius::same(11), Stroke::new(2.0, ink(ui).good), StrokeKind::Outside); }
}

/// Mengembalikan pilihan baru bila diganti.
pub fn segmented(ui: &mut Ui, options: &[&str], at: usize) -> Option<usize> {
    let i = ink(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let id = ui.next_auto_id();
    ui.painter().rect_filled(r, ROUND, i.line.gamma_multiply(if ui.visuals().dark_mode { 0.55 } else { 0.75 }));
    let w = (r.width() - 6.0) / options.len() as f32;
    let cell = |n: f32| egui::Rect::from_min_size(pos2(r.left() + 3.0 + w * n, r.top() + 3.0), vec2(w, r.height() - 6.0));
    let slide = ui.ctx().animate_value_with_time(id.with("geser"), at as f32, 0.12);
    ui.painter().rect_filled(cell(slide), CornerRadius::same(6), if ui.visuals().dark_mode { i.dim.gamma_multiply(0.45) } else { i.bg });
    let mut picked = None;
    for (n, label) in options.iter().enumerate() {
        let resp = ui.interact(cell(n as f32), id.with(n), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, n == at, *label));
        let on = n == at;
        ui.painter().text(cell(n as f32).center(), Align2::CENTER_CENTER, label, if on { semi(13.5) } else { regular(13.5) }, if on || resp.hovered() { i.text } else { i.dim });
        ring(ui, &resp, cell(n as f32));
        if resp.clicked() && !on { picked = Some(n); }
    }
    picked
}

/// Baris berlabel dengan sakelar; seluruh baris bisa diklik.
pub fn toggle(ui: &mut Ui, label: &str, on: bool) -> bool {
    let i = ink(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, true, on, label));
    let t = ui.ctx().animate_bool_responsive(resp.id, on);
    let p = ui.painter();
    p.text(r.left_center(), Align2::LEFT_CENTER, label, regular(14.0), i.text);
    let track = egui::Rect::from_center_size(pos2(r.right() - 20.0, r.center().y), vec2(40.0, 22.0));
    p.rect_filled(track, CornerRadius::same(11), i.dim.gamma_multiply(0.6).lerp_to_gamma(i.good, t));
    p.circle_filled(pos2(egui::lerp(track.left() + 11.0..=track.right() - 11.0, t), track.center().y), 8.0, Color32::WHITE);
    ring(ui, &resp, track);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response { entry(ui, text, hint, width, false) }

/// Isian yang hurufnya tidak terlihat.
pub fn secret(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response { entry(ui, text, hint, width, true) }

fn entry(ui: &mut Ui, text: &mut String, hint: &str, width: f32, hidden: bool) -> Response {
    let i = ink(ui);
    let (r, _) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
    let edit = TextEdit::singleline(text).password(hidden).font(regular(15.0)).hint_text(RichText::new(hint).font(regular(15.0)).color(i.dim))
        .frame(Frame::NONE).desired_width(width - 28.0);
    // Pinggirannya ikut bisa diklik, bukan hanya baris teksnya.
    let around = ui.interact(r, ui.next_auto_id().with("pinggir"), Sense::click()).on_hover_cursor(CursorIcon::Text);
    ui.painter().rect_filled(r, ROUND, i.field);
    // Ui anak, supaya letak berikutnya tetap dihitung dari kotaknya.
    let inner = egui::Rect::from_center_size(r.center(), vec2(width - 28.0, 22.0));
    let resp = ui.new_child(egui::UiBuilder::new().max_rect(inner)).add(edit);
    if around.clicked() { resp.request_focus(); }
    let edge = if resp.has_focus() { Stroke::new(2.0, i.text) } else { Stroke::new(1.0, if resp.hovered() || around.hovered() { i.dim } else { i.line }) };
    ui.painter().rect_stroke(r, ROUND, edge, StrokeKind::Inside);
    resp
}

/// Enam kotak angka. Tempel dengan spasi pun diterima.
pub fn pin_field(ui: &mut Ui, pin: &mut String, enabled: bool, wrong: bool) -> Response {
    let i = ink(ui);
    // Bersama jeda tengahnya pas 342, selebar isi dialog.
    const BOX: Vec2 = vec2(48.0, 56.0);
    const GAP: f32 = 8.0;
    const MID: f32 = 14.0;
    let (r, _) = ui.allocate_exact_size(vec2(BOX.x * 6.0 + GAP * 5.0 + MID, BOX.y), Sense::hover());
    let resp = ui.scope(|ui| {
        // Penyuntingan ditangani TextEdit biasa yang teksnya tak terlihat.
        ui.visuals_mut().text_cursor.stroke = Stroke::NONE;
        ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
        ui.put(r, TextEdit::singleline(pin).interactive(enabled).text_color(Color32::TRANSPARENT).font(regular(28.0)).frame(Frame::NONE).min_size(r.size()).desired_width(r.width()))
    }).inner;
    resp.widget_info(|| WidgetInfo::labeled(Role::TextInput, enabled, "PIN 6 angka"));
    pin.retain(|c| c.is_ascii_digit());
    pin.truncate(6);
    let digits: Vec<char> = pin.chars().collect();
    for n in 0..6 {
        // Jeda lebih lebar di tengah, mengikuti cara PIN ditampilkan: 123 456.
        let x = r.left() + n as f32 * (BOX.x + GAP) + if n >= 3 { MID } else { 0.0 };
        let b = egui::Rect::from_min_size(pos2(x, r.top()), BOX);
        let here = enabled && resp.has_focus() && n == digits.len().min(5);
        ui.painter().rect_filled(b, ROUND, i.field);
        let edge = if wrong { Stroke::new(1.5, i.bad) } else if here { Stroke::new(2.0, i.text) } else { Stroke::new(1.0, i.line) };
        ui.painter().rect_stroke(b, ROUND, edge, StrokeKind::Inside);
        if let Some(d) = digits.get(n) { ui.painter().text(b.center(), Align2::CENTER_CENTER, d, semi(26.0), if enabled { i.text } else { i.dim }); }
    }
    resp
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick { Open, Forget }

/// Baris PC yang bisa dipilih. `saved`: loginnya tersimpan, dan bisa dilupakan.
pub fn pc_row(ui: &mut Ui, title: &str, sub: &str, live: bool, saved: bool) -> Option<Pick> {
    let i = ink(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Sambungkan ke {title}")));
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered() || resp.has_focus());
    let p = ui.painter();
    p.rect_filled(r, ROUND, Color32::TRANSPARENT.lerp_to_gamma(i.hover, hot));
    let at = pos2(r.left() + 26.0, r.center().y);
    draw(p, at, 20.0, Icon::Pc, i.dim);
    if live { p.circle(at + vec2(10.0, 8.0), 4.5, i.good, Stroke::new(2.0, i.bg.lerp_to_gamma(i.hover, hot))); }
    let text = p.with_clip_rect(r.with_max_x(r.right() - if saved { 84.0 } else { 44.0 }));
    let sub = match (saved, sub) { (false, s) => s.to_string(), (true, "") => "Login tersimpan".into(), (true, s) => format!("{s}, login tersimpan") };
    text.text(pos2(r.left() + 54.0, r.center().y - 9.0), Align2::LEFT_CENTER, title, semi(14.5), i.text);
    text.text(pos2(r.left() + 54.0, r.center().y + 11.0), Align2::LEFT_CENTER, sub, regular(13.0), i.dim);
    draw(p, pos2(r.right() - 22.0, r.center().y), 12.0, Icon::Go, i.dim.lerp_to_gamma(i.text, hot));
    ring(ui, &resp, r.shrink(3.0));
    // Di atas barisnya, jadi kliknya tidak ikut menyambungkan.
    let spot = egui::Rect::from_center_size(pos2(r.right() - 58.0, r.center().y), vec2(32.0, 32.0));
    let forget = saved && ui.new_child(egui::UiBuilder::new().max_rect(spot)).scope(|ui| icon_button(ui, Icon::Close, &format!("Lupakan login {title}"))).inner.clicked();
    let open = resp.on_hover_cursor(CursorIcon::PointingHand).clicked();
    if forget { Some(Pick::Forget) } else { open.then_some(Pick::Open) }
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, color);
}

pub fn hairline(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0, ink(ui).line);
}
