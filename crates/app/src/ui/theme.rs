//! Warna dan huruf. Hitam-putih, dan hijau hanya berarti "terhubung".
use crate::store::Look;
use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Theme, Visuals};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Ink {
    pub bg: Color32, pub side: Color32, pub text: Color32, pub dim: Color32, pub line: Color32,
    pub field: Color32, pub hover: Color32, pub solid: Color32, pub on_solid: Color32,
    pub good: Color32, pub warn: Color32, pub bad: Color32,
}

const fn c(v: u32) -> Color32 { Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8) }

const LIGHT: Ink = Ink {
    bg: c(0xFFFFFF), side: c(0xF4F5F7), text: c(0x15181E), dim: c(0x5B6270), line: c(0xDFE2E7),
    field: c(0xFFFFFF), hover: c(0xEDEFF2), solid: c(0x15181E), on_solid: c(0xFFFFFF),
    good: c(0x12834A), warn: c(0x9A5B00), bad: c(0xC4312E),
};
const DARK: Ink = Ink {
    bg: c(0x16181D), side: c(0x1D2027), text: c(0xF1F2F4), dim: c(0xA3A9B5), line: c(0x343944),
    field: c(0x1D2027), hover: c(0x2A2E37), solid: c(0xF1F2F4), on_solid: c(0x15181E),
    good: c(0x3CCB7F), warn: c(0xF0A23B), bad: c(0xFF7A75),
};

pub fn ink(ui: &egui::Ui) -> Ink { if ui.visuals().dark_mode { DARK } else { LIGHT } }

pub fn regular(size: f32) -> FontId { FontId::new(size, FontFamily::Proportional) }
pub fn semi(size: f32) -> FontId { FontId::new(size, FontFamily::Name("semi".into())) }
pub fn icon(size: f32) -> FontId { FontId::new(size, FontFamily::Name("icon".into())) }

pub fn set_look(ctx: &egui::Context, look: Look) {
    ctx.set_theme(match look { Look::System => egui::ThemePreference::System, Look::Light => egui::ThemePreference::Light, Look::Dark => egui::ThemePreference::Dark });
}

/// Memakai huruf bawaan sistem, jadi menyatu dengan sekitarnya dan exe tetap kecil.
pub fn install(ctx: &egui::Context) {
    let mut f = FontDefinitions::empty();
    // Berkas pertama yang ada, dan ketebalannya bila hurufnya variabel.
    let mut family = |family: FontFamily, name: &str, files: &[(&str, f32)]| {
        let found = files.iter().find_map(|(n, w)| std::fs::read(n).ok().map(|b| (b, *w)));
        if let Some((bytes, weight)) = found {
            let mut data = FontData::from_owned(bytes);
            if weight > 0.0 { data.tweak.coords.push(b"wght", weight); }
            f.font_data.insert(name.into(), Arc::new(data));
        }
        let list = if f.font_data.contains_key(name) { vec![name.into()] } else { vec![] };
        f.families.insert(family, list);
    };
    let semi = FontFamily::Name("semi".into());
    #[cfg(target_os = "linux")]
    let mut indexes = vec![];
    #[cfg(target_os = "linux")]
    for (to, name, bold) in [(FontFamily::Proportional, "sistem", false), (semi.clone(), "sistem-semi", true)] {
        let Some(t) = rf_media::font::find(bold) else { continue };
        family(to, name, &[(&t.file.to_string_lossy(), t.weight)]);
        indexes.push((name, t.index));
    }
    if cfg!(target_os = "linux") {
    } else if cfg!(target_os = "macos") {
        const SF: &str = "/System/Library/Fonts/SFNS.ttf";
        family(FontFamily::Proportional, "sf", &[(SF, 400.0)]);
        family(semi, "sf-semi", &[(SF, 600.0)]);
    } else {
        family(FontFamily::Proportional, "segoe", &[(r"C:\Windows\Fonts\segoeui.ttf", 0.0), (r"C:\Windows\Fonts\tahoma.ttf", 0.0), (r"C:\Windows\Fonts\arial.ttf", 0.0)]);
        family(semi, "segoe-semi", &[(r"C:\Windows\Fonts\seguisb.ttf", 0.0), (r"C:\Windows\Fonts\segoeuib.ttf", 0.0), (r"C:\Windows\Fonts\tahomabd.ttf", 0.0), (r"C:\Windows\Fonts\arialbd.ttf", 0.0)]);
        // Windows 11 lalu Windows 10; kode ikonnya sama.
        family(FontFamily::Name("icon".into()), "segoe-icon", &[(r"C:\Windows\Fonts\SegoeIcons.ttf", 0.0), (r"C:\Windows\Fonts\segmdl2.ttf", 0.0)]);
    }
    // Satu berkas bisa berisi beberapa huruf.
    #[cfg(target_os = "linux")]
    for (name, index) in indexes { if let Some(d) = f.font_data.get_mut(name) { Arc::make_mut(d).index = index; } }
    let main = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    f.families.insert(FontFamily::Monospace, main);
    ctx.set_fonts(f);

    for (theme, i, mut v) in [(Theme::Light, LIGHT, Visuals::light()), (Theme::Dark, DARK, Visuals::dark())] {
        v.panel_fill = i.bg;
        v.window_fill = i.bg;
        v.override_text_color = Some(i.text);
        v.weak_text_color = Some(i.dim);
        v.extreme_bg_color = i.field;
        v.selection.bg_fill = i.good.gamma_multiply(0.30);
        v.selection.stroke = Stroke::new(1.0, i.text);
        v.text_cursor.stroke = Stroke::new(1.5, i.text);
        v.window_stroke = Stroke::new(1.0, i.line);
        v.menu_corner_radius = CornerRadius::same(8);
        ctx.set_visuals_of(theme, v);
    }
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 0.0);
        s.interaction.selectable_labels = false;
        #[cfg(debug_assertions)]
        { s.debug.show_unaligned = false; }
        s.text_styles.insert(egui::TextStyle::Body, regular(14.0));
        s.text_styles.insert(egui::TextStyle::Button, regular(14.0));
        s.text_styles.insert(egui::TextStyle::Small, regular(12.5));
    });
}
