//! Built-in Light (white) and Dark (true black) appearances with blue accents.
use eframe::egui::{Color32, Stroke, Visuals};

/// Button fill: deep enough for white text in both appearances.
pub const BLUE: Color32 = Color32::from_rgb(0, 92, 230);
/// Links, outlines and indicators on black.
pub const NEON: Color32 = Color32::from_rgb(56, 182, 255);
pub const DARK_SURFACE: Color32 = Color32::from_rgb(12, 18, 32);
pub const LIGHT_SURFACE: Color32 = Color32::from_rgb(236, 243, 255);

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Indicator color for lines and outlines; Light's selection fill is too pale for them.
pub fn accent(v: &Visuals) -> Color32 {
    if crate::solarized::is_active(v) { v.selection.bg_fill } else { v.hyperlink_color }
}

pub fn apply(v: &mut Visuals) {
    let accent = if v.dark_mode { NEON } else { BLUE };
    let (text, border, resting, hovered, pressed);
    if v.dark_mode {
        (text, border) = (rgb(214, 226, 245), rgb(30, 46, 78));
        (resting, hovered, pressed) = (rgb(20, 31, 55), rgb(20, 46, 94), rgb(0, 72, 184));
        v.panel_fill = Color32::BLACK;
        v.window_fill = rgb(5, 8, 15);
        v.extreme_bg_color = rgb(5, 9, 17);
        v.faint_bg_color = DARK_SURFACE;
        v.selection.bg_fill = rgb(0, 84, 214);
        v.selection.stroke = Stroke::new(1.0_f32, rgb(234, 244, 255));
        v.window_stroke = Stroke::new(1.0_f32, rgb(28, 91, 168));
        v.window_shadow.color = Color32::from_rgba_unmultiplied(0, 110, 255, 60);
        v.popup_shadow.color = Color32::from_rgba_unmultiplied(0, 110, 255, 40);
    } else {
        (text, border) = (rgb(20, 38, 72), rgb(205, 219, 242));
        (resting, hovered, pressed) = (rgb(224, 235, 254), rgb(212, 228, 255), rgb(190, 214, 255));
        v.panel_fill = Color32::WHITE;
        v.window_fill = Color32::WHITE;
        v.extreme_bg_color = rgb(247, 250, 255);
        v.faint_bg_color = LIGHT_SURFACE;
        v.selection.bg_fill = rgb(176, 206, 255);
        v.selection.stroke = Stroke::new(1.0_f32, rgb(0, 72, 190));
        v.window_stroke = Stroke::new(1.0_f32, rgb(180, 203, 242));
    }
    v.override_text_color = Some(text);
    v.hyperlink_color = accent;
    v.text_cursor.stroke.color = accent;
    v.code_bg_color = resting;
    v.widgets.noninteractive.bg_fill = v.panel_fill;
    v.widgets.noninteractive.weak_bg_fill = v.panel_fill;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
    for (widget, fill) in [
        (&mut v.widgets.inactive, resting),
        (&mut v.widgets.hovered, hovered),
        (&mut v.widgets.active, pressed),
        (&mut v.widgets.open, hovered),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.fg_stroke.color = text;
    }
    // Checkboxes and slider rails have no outline, so they need more than a button's fill.
    v.widgets.inactive.bg_fill = if v.dark_mode { rgb(48, 72, 122) } else { rgb(168, 194, 238) };
    // egui reads strong text from the active widget.
    v.widgets.active.fg_stroke.color = if v.dark_mode { Color32::WHITE } else { rgb(4, 14, 36) };
    v.widgets.hovered.bg_stroke.color = accent;
    v.widgets.active.bg_stroke.color = accent;
    v.widgets.open.bg_stroke.color = border;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solarized::tests::contrast;

    #[test]
    fn text_links_and_selection_stay_readable() {
        assert!(contrast(BLUE, Color32::WHITE) >= 4.5);
        for mut v in [Visuals::light(), Visuals::dark()] {
            apply(&mut v);
            let text = v.text_color();
            for fill in [v.panel_fill, v.window_fill, v.extreme_bg_color, v.faint_bg_color,
                v.widgets.inactive.weak_bg_fill, v.widgets.hovered.weak_bg_fill, v.widgets.active.weak_bg_fill] {
                assert!(contrast(text, fill) >= 4.5, "text on {fill:?}");
            }
            assert_ne!(v.strong_text_color(), text);
            assert!(contrast(v.selection.bg_fill, v.panel_fill) > contrast(v.widgets.hovered.weak_bg_fill, v.panel_fill) + 0.2,
                "selection must outrank hover");
            assert!(contrast(v.hyperlink_color, v.panel_fill) >= 4.5);
            assert!(contrast(v.hyperlink_color, v.faint_bg_color) >= 4.5);
            assert!(contrast(v.selection.stroke.color, v.selection.bg_fill) >= 4.5);
        }
    }
}
