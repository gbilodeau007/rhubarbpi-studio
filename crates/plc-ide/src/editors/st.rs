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
    /// The two ends of the selection (in chars) at that time; equal when nothing is
    /// selected. For the help on the word there.
    pub selection: Option<(usize, usize)>,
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
    ("SHL/SHR", " := SHL(IN := , N := 1);\n"),
    ("SWAP", " := SWAP();\n"),
    ("SET_CLOCK", "IF  THEN // a one-shot: setting it every scan stops the clock\n    #status := SET_CLOCK(DATE := D#2026-01-01, TOD := TOD#08:00:00);\nEND_IF;\n"),
    ("COM_Read", "#status := COM_Read(LADDR := %IB4, LEN := 12, RECORD => \"\"); // LEN is optional: the whole DB\n"),
    ("COM_Write", "#status := COM_Write(LADDR := %QB4, LEN := 12, RECORD := \"\"); // LEN is optional: the whole DB\n"),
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
        ui.menu_button("Variables ⏷", |ui| {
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
            // Split the width between the code and the monitor column: the code keeps its natural
            // width, the values get the rest (at least MIN_COLUMN; beyond that the view scrolls).
            const MIN_COLUMN: f32 = 90.0;
            const COLUMN_EXTRA: f32 = 24.0; // spacing, frame margins and editor padding
            let code_w = ui.ctx().fonts_mut(|f| f.layout_job(highlight(src, &pal, &font)).size().x) + 16.0;
            let column_w = (ui.available_width() - code_w - COLUMN_EXTRA).max(MIN_COLUMN);
            let out = TextEdit::multiline(src)
                .id_salt("st_edit")
                .font(font.clone())
                .code_editor()
                .lock_focus(true)
                .desired_width(if online.is_some() { (ui.available_width() - column_w - COLUMN_EXTRA).max(code_w) } else { f32::INFINITY })
                .desired_rows(30)
                .layouter(&mut layouter)
                .show(ui);
            if let Some(r) = out.cursor_range {
                state.cursor = Some(r.primary.index.0);
                state.selection = Some((r.primary.index.0, r.secondary.index.0));
            }
            if let Some((on, block)) = online {
                // Monitor column: the values of the variables on each line, shortened to fit.
                let char_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0')).max(1.0);
                let max_chars = ((column_w - 12.0) / char_w).floor().max(8.0) as usize;
                let mut job = LayoutJob::default();
                let mut full_lines: Vec<String> = Vec::new();
                for line in src.split('\n') {
                    let mut entries: Vec<(String, String, egui::Color32)> = Vec::new();
                    for op in line_operands(line) {
                        let Some(v) = on.value(block, &op) else { continue };
                        let (text, color) = match v {
                            LiveValue::Bool(b) => (if b { "TRUE" } else { "FALSE" }.to_string(), if b { pal.live_on } else { pal.muted }),
                            LiveValue::Text(t) => (t, pal.literal),
                        };
                        entries.push((op, text, color));
                    }
                    let pairs: Vec<(String, String)> = entries.iter().map(|(o, t, _)| (o.clone(), t.clone())).collect();
                    for (text, value_of) in fit_line(&pairs, max_chars) {
                        let color = value_of.map_or(pal.muted, |i| entries[i].2);
                        job.append(&text, 0.0, TextFormat::simple(font.clone(), color));
                    }
                    job.append("\n", 0.0, TextFormat::simple(font.clone(), pal.muted));
                    full_lines.push(join_entries(&pairs, false));
                }
                job.wrap.max_width = f32::INFINITY;
                let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                ui.add_space(8.0);
                egui::Frame::new().fill(ui.visuals().faint_bg_color).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
                    // Align with the text inside the editor's frame.
                    ui.add_space(2.0);
                    let resp = ui.label(galley).interact(egui::Sense::hover());
                    // Hovering a line shows its values in full.
                    if let Some(pos) = resp.hover_pos() {
                        let line = ((pos.y - resp.rect.top()) / row_h) as usize;
                        if let Some(full) = full_lines.get(line).filter(|f| !f.is_empty()) {
                            resp.on_hover_text(full.as_str());
                        }
                    }
                });
            }
        });
    });
}

/// `"Data".level_pct` → `level_pct`, `#motor.speed` → `speed`, `"Start"` → `Start`; `#a` and `%MW2` stay.
fn short_label(op: &str) -> String {
    let last = op.rsplit('.').next().unwrap_or(op);
    last.trim_matches('"').to_string()
}

fn join_entries(entries: &[(String, String)], short: bool) -> String {
    entries
        .iter()
        .map(|(op, v)| format!("{}={v}", if short { short_label(op) } else { op.clone() }))
        .collect::<Vec<_>>()
        .join("  ")
}

/// Lays out one line of the monitor column in at most `max_chars` characters: full operand names
/// if they fit, else short names, else values only, cut with "…" if still too long. Returns text
/// pieces, each tagged with the entry whose value it shows (`None` for names and separators), so
/// values keep their colour. The full text is shown on hover.
fn fit_line(entries: &[(String, String)], max_chars: usize) -> Vec<(String, Option<usize>)> {
    let fits = |short| join_entries(entries, short).chars().count() <= max_chars;
    let (labels, short) = if fits(false) { (true, false) } else if fits(true) { (true, true) } else { (false, false) };
    let mut pieces: Vec<(String, Option<usize>)> = Vec::new();
    for (i, (op, v)) in entries.iter().enumerate() {
        let sep = if i > 0 { "  " } else { "" };
        if labels {
            let label = if short { short_label(op) } else { op.clone() };
            pieces.push((format!("{sep}{label}="), None));
        } else if i > 0 {
            pieces.push((sep.to_string(), None));
        }
        pieces.push((v.clone(), Some(i)));
    }
    // Cut to fit, ending with "…".
    let total: usize = pieces.iter().map(|p| p.0.chars().count()).sum();
    if total <= max_chars {
        return pieces;
    }
    let mut left = max_chars.saturating_sub(1);
    let mut out = Vec::new();
    for (text, tag) in pieces {
        if left == 0 {
            break;
        }
        let n = text.chars().count();
        if n <= left {
            left -= n;
            out.push((text, tag));
        } else {
            out.push((text.chars().take(left).collect(), tag));
            left = 0;
        }
    }
    out.push(("…".to_string(), None));
    out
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
    fn monitor_column_fits() {
        let e = vec![("\"Data\".level_pct".to_string(), "100".to_string()), ("\"Data\".alarm_high".to_string(), "TRUE".to_string())];
        let text = |p: Vec<(String, Option<usize>)>| p.into_iter().map(|p| p.0).collect::<String>();
        // Room enough: full names.
        assert_eq!(text(fit_line(&e, 80)), "\"Data\".level_pct=100  \"Data\".alarm_high=TRUE");
        // Less room: short names.
        assert_eq!(text(fit_line(&e, 30)), "level_pct=100  alarm_high=TRUE");
        // Even less: values only (names on hover).
        assert_eq!(text(fit_line(&e, 20)), "100  TRUE");
        // Tiny: cut, and never longer than asked.
        let cut = text(fit_line(&e, 7));
        assert_eq!(cut, "100  T…");
        assert_eq!(cut.chars().count(), 7);
        // Values keep their entry tag for colouring.
        assert!(fit_line(&e, 80).iter().any(|p| p.0 == "TRUE" && p.1 == Some(1)));
        assert_eq!(short_label("#a"), "#a");
        assert_eq!(short_label("%MW2"), "%MW2");
        assert_eq!(short_label("#motor.speed"), "speed");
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
