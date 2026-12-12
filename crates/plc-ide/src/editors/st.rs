//! Structured Text editor: syntax highlighting, line numbers, error marks and snippets.

use crate::style::{palette, Palette};
use egui::text::{LayoutJob, TextFormat};
use egui::{FontId, RichText, TextEdit};
use plc_core::st_lexer::{lex, TokenKind};
use plc_core::validate::{Diagnostic, Severity};
use crate::online::{LiveValue, Online};
use plc_core::{Id, Interface};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct StState {
    /// Cursor position (in chars) the last time the editor had focus, for snippet insertion.
    cursor: Option<usize>,
    /// Line (1-based) to scroll into view.
    pub goto_line: Option<usize>,
}

const SNIPPETS: &[(&str, &str)] = &[
    ("IF", "IF  THEN\n    \nEND_IF;\n"),
    ("IF…ELSE", "IF  THEN\n    \nELSE\n    \nEND_IF;\n"),
    ("CASE", "CASE  OF\n    1:\n        ;\n    ELSE\n        ;\nEND_CASE;\n"),
    ("FOR", "FOR #i := 0 TO 9 DO\n    \nEND_FOR;\n"),
    ("WHILE", "WHILE  DO\n    \nEND_WHILE;\n"),
    ("REGION", "REGION Name\n    \nEND_REGION\n"),
    ("TON call", "#tmr(IN := , PT := T#1s);\n"),
];

pub fn show(
    ui: &mut egui::Ui,
    src: &mut String,
    iface: &Interface,
    diags: &[Diagnostic],
    state: &mut StState,
    online: Option<(&dyn Online, Id)>,
) {
    let pal = palette(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Insert:").weak());
        for (label, text) in SNIPPETS {
            if ui.small_button(*label).clicked() {
                insert_at(src, state.cursor, text);
            }
        }
        ui.separator();
        ui.menu_button("Variables ▾", |ui| {
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (s, v) in iface.all() {
                    if ui.button(format!("#{}  ({}: {})", v.name, s.label(), v.data_type)).clicked() {
                        insert_at(src, state.cursor, &format!("#{}", v.name));
                        ui.close();
                    }
                }
            });
        });
    });

    // Line → worst severity, from diagnostics like "line 3, col 7".
    let mut marks: Vec<(usize, Severity, String)> = Vec::new();
    for d in diags {
        if let Some(rest) = d.detail.strip_prefix("line ")
            && let Some(n) = rest.split(',').next().and_then(|n| n.trim().parse::<usize>().ok()) {
                marks.push((n, d.severity, d.message.clone()));
            }
    }
    let error_lines: BTreeSet<usize> = marks.iter().filter(|m| m.1 == Severity::Error).map(|m| m.0).collect();

    let font = FontId::monospace(14.0);
    let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
        let mut job = highlight(buf.as_str(), &pal, &font);
        job.wrap.max_width = f32::INFINITY;
        ui.ctx().fonts_mut(|f| f.layout_job(job))
    };

    let lines = src.matches('\n').count() + 1;
    egui::ScrollArea::both().id_salt("st_scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            // Gutter with line numbers; error lines in red.
            let mut gutter = LayoutJob::default();
            for n in 1..=lines {
                let color = if error_lines.contains(&n) { pal.error } else { pal.muted };
                gutter.append(&format!("{n:>4}\n"), 0.0, TextFormat::simple(font.clone(), color));
            }
            let galley = ui.ctx().fonts_mut(|f| f.layout_job(gutter));
            let gutter_resp = ui.label(galley);
            let row_h = gutter_resp.rect.height() / lines as f32;
            if let Some(l) = state.goto_line.take() {
                let y = gutter_resp.rect.top() + (l.saturating_sub(1)) as f32 * row_h;
                let r = egui::Rect::from_min_size(egui::pos2(gutter_resp.rect.left(), y), egui::vec2(10.0, row_h));
                ui.scroll_to_rect(r, Some(egui::Align::Center));
                ui.painter().rect_filled(r.with_max_x(r.left() + 3.0), 0.0, pal.error);
            }
            if let Some(pos) = gutter_resp.hover_pos() {
                let line = ((pos.y - gutter_resp.rect.top()) / row_h) as usize + 1;
                let msgs: Vec<&str> = marks.iter().filter(|m| m.0 == line).map(|m| m.2.as_str()).collect();
                if !msgs.is_empty() {
                    gutter_resp.on_hover_text(msgs.join("\n"));
                }
            }
            let out = TextEdit::multiline(src)
                .id_salt("st_edit")
                .font(font.clone())
                .code_editor()
                .lock_focus(true)
                .desired_width(if online.is_some() { (ui.available_width() - 230.0).max(300.0) } else { f32::INFINITY })
                .desired_rows(30)
                .layouter(&mut layouter)
                .show(ui);
            if let Some(r) = out.cursor_range {
                state.cursor = Some(r.primary.index.0);
            }
            if let Some((on, block)) = online {
                // Monitor column: the values of the variables on each line.
                let mut job = LayoutJob::default();
                let small = FontId::monospace(14.0);
                for line in src.split('\n') {
                    let mut first = true;
                    for op in line_operands(line) {
                        let Some(v) = on.value(block, &op) else { continue };
                        let (text, color) = match v {
                            LiveValue::Bool(b) => (if b { "TRUE" } else { "FALSE" }.to_string(), if b { pal.live_on } else { pal.muted }),
                            LiveValue::Text(t) => (t, pal.literal),
                        };
                        if !first {
                            job.append("  ", 0.0, TextFormat::simple(small.clone(), pal.muted));
                        }
                        first = false;
                        job.append(&format!("{op}="), 0.0, TextFormat::simple(small.clone(), pal.muted));
                        job.append(&text, 0.0, TextFormat::simple(small.clone(), color));
                    }
                    job.append("\n", 0.0, TextFormat::simple(small.clone(), pal.muted));
                }
                job.wrap.max_width = f32::INFINITY;
                let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                ui.add_space(8.0);
                egui::Frame::new().fill(ui.visuals().faint_bg_color).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
                    // Align with the text inside the editor's frame.
                    ui.add_space(2.0);
                    ui.label(galley);
                });
            }
        });
    });
}

/// Operands referenced on a line: `#a`, `"Tag"`, `"DB".x.y`, `%MW2`.
fn line_operands(line: &str) -> Vec<String> {
    let toks: Vec<_> = lex(line).into_iter().filter(|t| t.kind != TokenKind::Whitespace).collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if t.kind == TokenKind::Comment {
            break;
        }
        if matches!(t.kind, TokenKind::LocalRef | TokenKind::GlobalRef | TokenKind::Address) {
            let mut op = t.text(line).to_string();
            while i + 2 < toks.len() && toks[i + 1].text(line) == "." && matches!(toks[i + 2].kind, TokenKind::Ident | TokenKind::Builtin) {
                op.push('.');
                op.push_str(toks[i + 2].text(line));
                i += 2;
            }
            // Indexed elements need the index value; skip them.
            let indexed = toks.get(i + 1).is_some_and(|n| n.text(line) == "[");
            let call = toks.get(i + 1).is_some_and(|n| n.text(line) == "(");
            if !indexed && !call && !out.contains(&op) {
                out.push(op);
            }
        }
        i += 1;
    }
    out
}

fn insert_at(src: &mut String, cursor_chars: Option<usize>, text: &str) {
    let byte = cursor_chars
        .and_then(|c| src.char_indices().nth(c).map(|(b, _)| b).or(Some(src.len())))
        .unwrap_or(src.len());
    let needs_newline = byte == src.len() && !src.is_empty() && !src.ends_with('\n');
    if needs_newline {
        src.push('\n');
        src.push_str(text);
    } else {
        src.insert_str(byte, text);
    }
}

pub fn highlight(src: &str, pal: &Palette, font: &FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    for t in lex(src) {
        let color = match t.kind {
            TokenKind::Keyword => pal.keyword,
            TokenKind::TypeName => pal.type_name,
            TokenKind::Builtin => pal.builtin,
            TokenKind::LocalRef => pal.local,
            TokenKind::GlobalRef => pal.global,
            TokenKind::Address => pal.global,
            TokenKind::Number | TokenKind::TimeLiteral | TokenKind::StringLiteral => pal.literal,
            TokenKind::Comment => pal.comment,
            TokenKind::Error => pal.error,
            _ => pal.text,
        };
        let mut fmt = TextFormat::simple(font.clone(), color);
        if t.kind == TokenKind::Error {
            fmt.underline = egui::Stroke::new(1.0, pal.error);
        }
        job.append(t.text(src), 0.0, fmt);
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operands_on_a_line() {
        assert_eq!(line_operands("#a := \"DB\".x.y + #a + %MW2; // #c"), vec!["#a", "\"DB\".x.y", "%MW2"]);
        assert_eq!(line_operands("#arr[#i] := #tmr(IN := #b);"), vec!["#i", "#b"]);
    }

    #[test]
    fn insert_at_cursor_or_end() {
        let mut s = String::from("ab");
        insert_at(&mut s, Some(1), "X");
        assert_eq!(s, "aXb");
        insert_at(&mut s, None, "Y");
        assert_eq!(s, "aXb\nY");
        let mut u = String::from("äö");
        insert_at(&mut u, Some(1), "-");
        assert_eq!(u, "ä-ö");
    }
}
