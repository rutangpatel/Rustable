//! Cached SQL highlighting: tokenization runs only when text or appearance changes.
use eframe::egui::{self, Color32, FontId, TextFormat, text::LayoutJob};
use std::sync::Arc;

pub const EDITOR_FONT_SIZE: f32 = 14.0;
pub const EDITOR_LINE_HEIGHT: f32 = 18.0;

#[derive(Default)]
struct Highlighter;
impl egui::cache::ComputerMut<(&str, bool, bool, bool), Arc<LayoutJob>> for Highlighter {
    fn compute(&mut self, (code, dark, editor, solarized): (&str, bool, bool, bool)) -> Arc<LayoutJob> {
        let mut job = highlight_palette(code, dark, solarized);
        if editor {
            for section in &mut job.sections {
                section.format.font_id = FontId::monospace(EDITOR_FONT_SIZE);
                section.format.line_height = Some(EDITOR_LINE_HEIGHT);
            }
        }
        Arc::new(job)
    }
}

#[derive(Clone, Copy)]
struct LayoutKey<'a> {
    text: &'a str,
    dark: bool,
    solarized: bool,
    editor: bool,
    width: u32,
    max_rows: usize,
    highlighted: &'a Arc<LayoutJob>,
}
impl std::hash::Hash for LayoutKey<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // Highlighting is a pure function of text/theme/editor. Hash those inputs,
        // not every format record in the supplied immutable intermediate job.
        (self.text, self.dark, self.solarized, self.editor, self.width, self.max_rows).hash(state);
    }
}
#[derive(Default)]
struct LayoutComputer;
impl egui::cache::ComputerMut<LayoutKey<'_>, Arc<LayoutJob>> for LayoutComputer {
    fn compute(&mut self, key: LayoutKey<'_>) -> Arc<LayoutJob> {
        let mut job = (**key.highlighted).clone();
        job.wrap.max_width = f32::from_bits(key.width);
        job.wrap.max_rows = key.max_rows;
        Arc::new(job)
    }
}

pub fn layout(
    ui: &egui::Ui,
    text: &dyn egui::TextBuffer,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    layout_rows(ui, text, width, usize::MAX, false)
}

/// Keep token colors readable over a muted editor-only selection background.
pub fn selection_style(visuals: &mut egui::Visuals) {
    visuals.selection.preserve_text_color = true;
    if crate::solarized::is_active(visuals) {
        visuals.selection.bg_fill = visuals.faint_bg_color;
        return;
    }
    visuals.selection.bg_fill = if visuals.dark_mode {
        Color32::from_rgb(20, 52, 110)
    } else {
        Color32::from_rgb(205, 224, 255)
    };
}

/// Roomier typography for the editable SQL pane; compact previews retain their density.
pub fn editor_layout(ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32) -> std::sync::Arc<egui::Galley> {
    layout_rows(ui, text, width, usize::MAX, true)
}

/// Compact highlighted preview with whole lines and an overflow ellipsis.
pub fn preview(ui: &egui::Ui, text: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    layout_rows(ui, &text, width, 2, false)
}

fn layout_rows(ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32, max_rows: usize, editor: bool) -> std::sync::Arc<egui::Galley> {
    type SyntaxCache = egui::cache::FrameCache<Arc<LayoutJob>, Highlighter>;
    type LayoutCache = egui::cache::FrameCache<Arc<LayoutJob>, LayoutComputer>;
    let width = width.max(1.0).round().to_bits();
    let dark = ui.visuals().dark_mode;
    let solarized = crate::solarized::is_active(ui.visuals());
    let job = ui.ctx().memory_mut(|memory| {
        // Keep syntax alive across frames so resizing only prepares a new wrap,
        // without re-tokenizing an unchanged document.
        let highlighted = memory.caches.cache::<SyntaxCache>()
            .get((text.as_str(), dark, editor, solarized));
        memory.caches.cache::<LayoutCache>().get(LayoutKey {
            text: text.as_str(), dark, solarized, editor, width, max_rows, highlighted: &highlighted,
        })
    });
    ui.fonts_mut(|fonts| fonts.layout_job_shared(job))
}

#[cfg(test)]
fn highlight(code: &str, dark: bool) -> LayoutJob {
    highlight_palette(code, dark, false)
}

fn highlight_palette(code: &str, dark: bool, solarized: bool) -> LayoutJob {
    let plain = if dark {
        Color32::from_rgb(218, 224, 235)
    } else {
        Color32::from_rgb(45, 55, 72)
    };
    let keyword = if dark {
        Color32::from_rgb(77, 166, 255)
    } else {
        Color32::from_rgb(0, 102, 194)
    };
    let string = if dark {
        Color32::from_rgb(141, 202, 159)
    } else {
        Color32::from_rgb(37, 123, 79)
    };
    let identifier = if dark {
        Color32::from_rgb(224, 132, 176)
    } else {
        Color32::from_rgb(162, 55, 108)
    };
    let number = if dark {
        Color32::from_rgb(185, 137, 238)
    } else {
        Color32::from_rgb(128, 67, 174)
    };
    let comment = if dark {
        Color32::from_rgb(106, 184, 112)
    } else {
        Color32::from_rgb(36, 113, 48)
    };
    let (plain, keyword, string, identifier, number, comment) = if solarized {
        use crate::solarized::*;
        (if dark { BASE0 } else { BASE00 }, GREEN, CYAN, BLUE, MAGENTA, if dark { BASE01 } else { BASE1 })
    } else { (plain, keyword, string, identifier, number, comment) };
    let mut job = LayoutJob::default();
    if code.is_empty() {
        // Empty LayoutJobs have a zero-height galley row. Retain the editor
        // font metrics so the first caret and line number share a full baseline.
        job.append(
            "",
            0.0,
            TextFormat {
                font_id: FontId::monospace(13.0),
                color: plain,
                ..Default::default()
            },
        );
    }
    let mut index = 0;
    let bytes = code.as_bytes();
    while index < bytes.len() {
        let start = index;
        let mut color = plain;
        if code[index..].starts_with("--") {
            index = code[index..]
                .find('\n')
                .map(|n| index + n)
                .unwrap_or(code.len());
            color = comment;
        } else if code[index..].starts_with("/*") {
            index = code[index + 2..]
                .find("*/")
                .map(|n| index + n + 4)
                .unwrap_or(code.len());
            color = comment;
        } else if matches!(bytes[index], b'\'' | b'"' | b'`' | b'[') {
            let open = bytes[index];
            let close = if open == b'[' { b']' } else { open };
            index += 1;
            while index < bytes.len() {
                if bytes[index] == close {
                    index += 1;
                    if index < bytes.len() && bytes[index] == close && open != b'[' {
                        index += 1;
                    } else {
                        break;
                    }
                } else {
                    index += 1;
                }
            }
            color = if open == b'\'' { string } else { identifier };
        } else if bytes[index].is_ascii_digit() {
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'.')
            {
                index += 1;
            }
            color = number;
        } else if bytes[index].is_ascii_alphabetic() || bytes[index] == b'_' {
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            if KEYWORDS.iter().any(|word| word.eq_ignore_ascii_case(&code[start..index])) {
                color = keyword;
            }
        } else {
            index += code[index..].chars().next().unwrap().len_utf8();
        }
        // Adjacent tokens with the same format need only one layout section.
        // This also keeps long whitespace/Unicode runs from retaining a section
        // per character in the highlight and font-layout caches.
        if let Some(section) = job.sections.last_mut()
            && section.format.color == color
        {
            job.text.push_str(&code[start..index]);
            section.byte_range.end = index;
            continue;
        }
        job.append(
            &code[start..index],
            0.0,
            TextFormat {
                font_id: FontId::monospace(13.0),
                color,
                ..Default::default()
            },
        );
    }
    job
}

const KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "AS",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "CROSS",
    "ON",
    "USING",
    "GROUP",
    "BY",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "ASC",
    "DESC",
    "DISTINCT",
    "UNION",
    "ALL",
    "WITH",
    "RECURSIVE",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "ALTER",
    "DROP",
    "TABLE",
    "VIEW",
    "INDEX",
    "TRIGGER",
    "BEGIN",
    "END",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "RELEASE",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "UNIQUE",
    "DEFAULT",
    "CHECK",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "IN",
    "IS",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "RETURNING",
    "PRAGMA",
    "EXPLAIN",
    "OVER",
    "PARTITION",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "ROUND",
    "COALESCE",
    "CAST",
    "INTEGER",
    "TEXT",
    "REAL",
    "BLOB",
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_jobs_reuse_storage_and_match_owned_layout() {
        let ctx = egui::Context::default();
        let sql = "SELECT '日本語', customer_name FROM customers;\n".repeat(30);
        let mut job = highlight(&sql, true);
        job.wrap.max_width = 300.0;
        let job = Arc::new(job);
        for frame in 0..6 {
            if frame == 3 {
                // Exercise a real font-definition replacement, not an identical
                // set_fonts request that egui deliberately ignores.
                let mut fonts = egui::FontDefinitions::default();
                fonts.families.get_mut(&egui::FontFamily::Monospace).unwrap().reverse();
                ctx.set_fonts(fonts);
                ctx.set_pixels_per_point(2.0);
            }
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                ctx.fonts_mut(|fonts| {
                    let shared = fonts.layout_job_shared(job.clone());
                    assert!(Arc::ptr_eq(&shared.job, &job));
                    let owned = fonts.layout_job((*job).clone());
                    assert!(Arc::ptr_eq(&shared, &owned));
                    let mut fractional = (*job).clone();
                    fractional.wrap.max_width = 250.25;
                    let fractional = Arc::new(fractional);
                    let shared = fonts.layout_job_shared(fractional.clone());
                    assert_eq!(fractional.wrap.max_width, 250.25);
                    assert_eq!(shared.job.wrap.max_width, 250.0);
                    let owned = fonts.layout_job((*fractional).clone());
                    assert!(Arc::ptr_eq(&shared, &owned));
                });
            });
        }
    }

    #[test]
    fn prepared_editor_jobs_reuse_ownership_and_invalidate_all_inputs() {
        let ctx = egui::Context::default();
        let mut previous = None;
        for _ in 0..4 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let current = editor_layout(ui, &"SELECT 42", 300.0);
                    if let Some(previous) = &previous {
                        assert!(Arc::ptr_eq(&current.job, previous));
                    }
                    previous = Some(current.job.clone());
                    for (text, width, rows, editor) in [
                        ("SELECT 43", 300.0, usize::MAX, true),
                        ("SELECT 42", 100.0, usize::MAX, true),
                        ("SELECT 42", 300.0, 2, true),
                        ("SELECT 42", 300.0, usize::MAX, false),
                    ] {
                        let changed = layout_rows(ui, &text, width, rows, editor);
                        assert!(!Arc::ptr_eq(&changed.job, &current.job));
                    }
                    let dark = ui.visuals().dark_mode;
                    ui.visuals_mut().dark_mode = !dark;
                    let changed = editor_layout(ui, &"SELECT 42", 300.0);
                    assert_ne!(changed.job.sections[0].format.color, current.job.sections[0].format.color);
                });
            });
        }
    }

    #[test]
    fn solarized_switch_invalidates_cached_syntax_and_layout() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let original = editor_layout(ui, &"SELECT 42", 300.0);
                let visuals = ui.visuals().clone();
                crate::solarized::apply(ui.visuals_mut());
                let solarized = editor_layout(ui, &"SELECT 42", 300.0);
                assert_eq!(solarized.job.sections[0].format.color, crate::solarized::GREEN);
                assert!(!Arc::ptr_eq(&original.job, &solarized.job));
                let repeated = editor_layout(ui, &"SELECT 42", 300.0);
                assert!(Arc::ptr_eq(&solarized.job, &repeated.job));
                *ui.visuals_mut() = visuals;
                let restored = editor_layout(ui, &"SELECT 42", 300.0);
                assert_eq!(restored.job.sections, original.job.sections);
            });
        });
    }

    #[test]
    fn compact_sections_preserve_layout_and_colors() {
        for dark in [false, true] {
            let sql = "select  customer_name, 日本語\n    FROM customers -- comment\nWHERE name = 'it''s fine' AND value >= 42;";
            let mut compact = highlight(sql, dark);
            assert_eq!(compact.text, sql);
            assert!(compact.sections.windows(2).all(|pair| {
                pair[0].byte_range.end == pair[1].byte_range.start
                    && pair[0].format != pair[1].format
            }));
            // Splitting identical formatting at every character must render the
            // same glyph positions/colors as the compact representation.
            let mut split = LayoutJob::default();
            for section in &compact.sections {
                for ch in sql[section.byte_range.clone()].chars() {
                    split.append(ch.encode_utf8(&mut [0; 4]), 0.0, section.format.clone());
                }
            }
            compact.wrap.max_width = 180.0;
            split.wrap = compact.wrap.clone();
            let ctx = egui::Context::default();
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                let a = ctx.fonts_mut(|fonts| fonts.layout_job(compact.clone()));
                let b = ctx.fonts_mut(|fonts| fonts.layout_job(split.clone()));
                assert_eq!(a.rect, b.rect);
                assert_eq!(a.rows.len(), b.rows.len());
                for (a, b) in a.rows.iter().zip(&b.rows) {
                    assert_eq!(a.pos, b.pos);
                    assert_eq!(a.visuals.mesh, b.visuals.mesh);
                }
            });
        }
        let whitespace = highlight(&" ".repeat(32_768), true);
        assert_eq!(whitespace.sections.len(), 1);
        let lowercase = highlight("select", true);
        assert_eq!(lowercase.sections[0].format, highlight("SELECT", true).sections[0].format);
        assert_ne!(lowercase.sections[0].format, highlight("selection", true).sections[0].format);
    }

    #[test]
    fn selection_preserves_token_colors_in_both_themes() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            let mut visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
            let sql = "SELECT 42; -- comment\n/* comment */";
            let job = highlight(sql, dark);
            for section in &job.sections {
                if sql[section.byte_range.clone()].contains("comment") {
                    let color = section.format.color;
                    assert!(color.g() > color.r() && color.g() > color.b());
                }
            }
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                let original = ctx.fonts_mut(|fonts| fonts.layout_job(job.clone()));
                let glyph_colors = |galley: &egui::Galley| -> Vec<Color32> {
                    galley.rows.iter().flat_map(|row| {
                        row.visuals.mesh.vertices[row.visuals.glyph_vertex_range.clone()]
                            .iter().map(|vertex| vertex.color)
                    }).collect()
                };
                let range = egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(sql.chars().count()),
                );
                // Ordinary fields retain the existing selected-text override.
                let mut ordinary = original.clone();
                egui::text_selection::visuals::paint_text_selection(&mut ordinary, &visuals, &range, None);
                assert_ne!(glyph_colors(&ordinary), glyph_colors(&original));
                selection_style(&mut visuals);
                let mut selected = original.clone();
                egui::text_selection::visuals::paint_text_selection(&mut selected, &visuals, &range, None);
                assert_eq!(glyph_colors(&selected), glyph_colors(&original));
                assert!(selected.rows[0].visuals.mesh.vertices.iter()
                    .any(|vertex| vertex.color == visuals.selection.bg_fill));
            });
        }
    }

    #[test]
    fn preview_elides_long_sql_without_limiting_the_editor() {
        let ctx = egui::Context::default();
        let sql = "SELECT customer_id, customer_name, total_value FROM customers WHERE total_value > 100 ORDER BY customer_name;";
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let compact = preview(ui, sql, 120.0);
                assert_eq!(compact.rows.len(), 2);
                assert!(compact.elided);
                let full = layout(ui, &sql, 120.0);
                assert!(full.rows.len() > 2);
                assert!(!full.elided);
            });
        });
    }
    #[test]
    fn highlighting_preserves_unicode_and_incomplete_input() {
        for sql in [
            "SELECT '日本;é', 42; -- SELECT\n",
            "SELECT 'unfinished",
            "/* unfinished 日本",
            "SELECT [odd name], \"a\"\"b\", `field`;",
            "SELECT 'it''s fine';",
        ] {
            let job = highlight(sql, false);
            assert_eq!(job.text, sql);
            assert_eq!(job.sections.last().unwrap().byte_range.end, sql.len());
        }
    }
    #[test]
    fn keywords_identifiers_and_numbers_have_distinct_reference_colors() {
        let sql = "SELECT \"name\", 42";
        let job = highlight(sql, true);
        let color = |token: &str| {
            job.sections
                .iter()
                .find(|section| &sql[section.byte_range.clone()] == token)
                .unwrap()
                .format
                .color
        };
        assert_eq!(color("SELECT"), Color32::from_rgb(77, 166, 255));
        assert_eq!(color("\"name\""), Color32::from_rgb(224, 132, 176));
        assert_eq!(color("42"), Color32::from_rgb(185, 137, 238));
    }

    #[test]
    fn strings_and_comments_are_not_keywords() {
        let job = highlight("SELECT 'SELECT' -- SELECT", false);
        assert_ne!(job.sections[0].format.color, job.sections[2].format.color);
        assert_ne!(
            job.sections[0].format.color,
            job.sections.last().unwrap().format.color
        );
    }
}


#[cfg(test)]
#[path = "sql_highlight_performance.rs"]
mod performance;
