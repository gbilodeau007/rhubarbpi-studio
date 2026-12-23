//! The help: a window over the IDE with a topic for every instruction, block, technology
//! object and editor. F1 opens it at what is selected ([`find`]); the topics are in
//! [`topics`].

pub mod find;
pub mod topics;

use crate::editors::{highlight, ladder};
use crate::style::palette;
use egui::text::{LayoutJob, TextFormat};
use egui::{FontId, Label, RichText, TextStyle, Vec2};
use plc_core::Project;
use topics::{Group, Table, Topic, CONTENTS};

pub struct Help {
    pub open: bool,
    current: String,
    back: Vec<String>,
    forward: Vec<String>,
    query: String,
    /// Set when another topic was opened: show it from its top, and in the contents.
    jumped: bool,
    /// Bring the window to the front.
    raise: bool,
}

impl Default for Help {
    fn default() -> Self {
        Help {
            open: false,
            current: CONTENTS.into(),
            back: Vec::new(),
            forward: Vec::new(),
            query: String::new(),
            jumped: false,
            raise: false,
        }
    }
}

impl Help {
    /// Opens the window at a topic.
    pub fn show_topic(&mut self, id: &str) {
        self.open = true;
        self.raise = true;
        self.query.clear();
        self.go(id);
    }

    #[cfg(test)]
    pub fn topic(&self) -> &str {
        &self.current
    }

    fn go(&mut self, id: &str) {
        self.jumped = true;
        if self.current != id {
            self.back.push(std::mem::replace(&mut self.current, id.to_string()));
            self.forward.clear();
        }
    }

    fn step(&mut self, forward: bool) {
        let (from, to) = if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        if let Some(id) = from.pop() {
            to.push(std::mem::replace(&mut self.current, id));
            self.jumped = true;
        }
    }

    pub fn window(&mut self, ctx: &egui::Context, p: &Project) {
        if !self.open {
            return;
        }
        let mut open = true;
        let id = egui::Id::unique("help_window");
        let screen = ctx.content_rect();
        let size = Vec2::new(780.0, 640.0).min(screen.size() - Vec2::new(60.0, 110.0));
        egui::Window::new("Help")
            .id(id)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            // At the right, to keep the project tree and most of the editor in view.
            .default_pos(egui::pos2(screen.right() - size.x - 24.0, screen.top() + 70.0))
            .min_size([420.0, 240.0])
            .show(ctx, |ui| self.contents(ui, p));
        if std::mem::take(&mut self.raise) {
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
        }
        self.open = open;
    }

    fn contents(&mut self, ui: &mut egui::Ui, p: &Project) {
        let jumped = std::mem::take(&mut self.jumped);
        let mut goto: Option<String> = None;
        egui::Panel::left("help_left").resizable(true).default_size(230.0).min_size(150.0).show(ui, |ui| {
            goto = self.left(ui, p, jumped);
        });
        let own;
        let topic = match topics::find(&self.current) {
            Some(t) => Some(t),
            None => {
                own = p.blocks.iter().find(|b| topics::block_id(&b.name) == self.current).and_then(|b| topics::user_block(p, b));
                own.as_ref()
            }
        };
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 2))).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.back.is_empty(), egui::Button::new("⏴")).on_hover_text("Back").clicked() {
                    self.step(false);
                }
                if ui.add_enabled(!self.forward.is_empty(), egui::Button::new("⏵")).on_hover_text("Forward").clicked() {
                    self.step(true);
                }
                if ui.button("Contents").clicked() {
                    goto = Some(CONTENTS.into());
                }
                if let Some(t) = topic {
                    ui.label(RichText::new(t.group.label()).weak());
                }
            });
            ui.separator();
            let mut area = egui::ScrollArea::vertical().id_salt("help_page").auto_shrink([false, false]);
            if jumped {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show(ui, |ui| match topic {
                Some(t) => {
                    if let Some(id) = page(ui, p, t) {
                        goto = Some(id);
                    }
                }
                None => {
                    ui.label("This block is no longer in the project.");
                }
            });
        });
        if let Some(id) = goto {
            self.go(&id);
        }
    }

    /// The search box and the contents, or what the search found.
    fn left(&mut self, ui: &mut egui::Ui, p: &Project, jumped: bool) -> Option<String> {
        let mut goto = None;
        let mut enter = false;
        // The × first, from the right, so the box takes what is left and the pane keeps its width.
        let row = Vec2::new(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !self.query.is_empty() && ui.small_button("×").on_hover_text("Clear the search").clicked() {
                self.query.clear();
            }
            let w = ui.available_width();
            let r = ui.add(egui::TextEdit::singleline(&mut self.query).id_salt("help_search").hint_text("Search").desired_width(w));
            enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("help_list").auto_shrink([false, false]).show(ui, |ui| {
            let mut entry = |ui: &mut egui::Ui, id: &str, title: &str| {
                let here = self.current == id;
                let r = ui.add(egui::Button::selectable(here, title).truncate());
                if here && jumped {
                    r.scroll_to_me(None);
                }
                if r.clicked() {
                    goto = Some(id.to_string());
                }
            };
            if !self.query.trim().is_empty() {
                let own = topics::of_project(p);
                let found = search(&self.query, topics::all().iter().chain(&own));
                if found.is_empty() {
                    ui.label(RichText::new("Nothing found.").weak());
                }
                for t in &found {
                    entry(ui, &t.id, &t.title);
                }
                if enter && let Some(t) = found.first() {
                    goto = Some(t.id.clone());
                }
                return;
            }
            let mut own: Vec<(String, String)> = p
                .blocks
                .iter()
                .filter(|b| matches!(b.block_type(), plc_core::BlockType::Fc | plc_core::BlockType::Fb))
                .map(|b| (topics::block_id(&b.name), b.title()))
                .collect();
            own.sort_by_key(|(_, title)| title.to_lowercase());
            for g in Group::ALL {
                let items: Vec<(&str, &str)> = if g == Group::Project {
                    own.iter().map(|(id, t)| (id.as_str(), t.as_str())).collect()
                } else {
                    topics::all().iter().filter(|t| t.group == g && t.id != CONTENTS).map(|t| (t.id.as_str(), t.title.as_str())).collect()
                };
                if items.is_empty() {
                    continue;
                }
                let here = items.iter().any(|(id, _)| *id == self.current);
                egui::CollapsingHeader::new(g.label()).id_salt(("help_group", g.label())).open((here && jumped).then_some(true)).show(ui, |ui| {
                    for (id, title) in items {
                        entry(ui, id, title);
                    }
                });
            }
        });
        goto
    }
}

/// Topics with every word of the query; those with it in their title come first.
pub fn search<'a>(query: &str, all: impl Iterator<Item = &'a Topic>) -> Vec<&'a Topic> {
    let q = query.trim().to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut found: Vec<(u8, &Topic)> = all
        .filter(|t| t.id != CONTENTS && words.iter().all(|w| t.search.contains(w)))
        .map(|t| {
            let title = t.title.to_lowercase();
            let rank = if t.id.eq_ignore_ascii_case(&q) {
                0
            } else if title.starts_with(&q) {
                1
            } else if words.iter().all(|w| title.contains(w)) {
                2
            } else {
                3
            };
            (rank, t)
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, t)| t).collect()
}

// ---- A page ----------------------------------------------------------------------------

/// Draws a topic. Returns the id of a topic whose link was clicked.
fn page(ui: &mut egui::Ui, p: &Project, t: &Topic) -> Option<String> {
    let mut goto = None;
    ui.heading(&t.title);
    ui.add_space(4.0);
    for text in &t.text {
        paragraph(ui, text);
        ui.add_space(4.0);
    }
    if t.id == CONTENTS {
        for g in Group::ALL {
            let own = if g == Group::Project { topics::of_project(p) } else { Vec::new() };
            let items: Vec<&Topic> = topics::all().iter().chain(&own).filter(|t| t.group == g && t.id != CONTENTS).collect();
            if items.is_empty() {
                continue;
            }
            section(ui, g.label());
            links(ui, items.into_iter().map(|t| (t.id.as_str(), t.title.as_str())), &mut goto);
        }
        return goto;
    }
    for (i, table) in t.tables.iter().enumerate() {
        section(ui, &table.heading);
        ui.push_id(i, |ui| draw_table(ui, table));
    }
    if !t.notes.is_empty() {
        section(ui, "Notes");
        for n in &t.notes {
            ui.horizontal_top(|ui| {
                ui.label("•");
                paragraph(ui, n);
            });
        }
    }
    if let Some((caption, net)) = &t.lad {
        section(ui, caption);
        egui::Frame::group(ui.style()).show(ui, |ui| ladder::preview(ui, net));
    }
    if let Some(st) = &t.st {
        section(ui, if t.group == Group::Project { "Call in structured text" } else { "Structured text example" });
        egui::Frame::group(ui.style()).fill(ui.visuals().extreme_bg_color).show(ui, |ui| {
            egui::ScrollArea::horizontal().id_salt("help_st").auto_shrink([false, true]).show(ui, |ui| {
                let job = highlight(st, &palette(ui), &FontId::monospace(13.0));
                ui.add(Label::new(job).selectable(true).extend());
            });
        });
        if ui.small_button("Copy").on_hover_text("Copy the example").clicked() {
            ui.ctx().copy_text(st.clone());
        }
    }
    let see: Vec<&Topic> = t.see.iter().filter_map(|id| topics::find(id)).collect();
    if !see.is_empty() {
        section(ui, "See also");
        links(ui, see.into_iter().map(|t| (t.id.as_str(), t.title.as_str())), &mut goto);
    }
    ui.add_space(12.0);
    goto
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.strong(title);
    ui.add_space(2.0);
}

fn links<'a>(ui: &mut egui::Ui, items: impl Iterator<Item = (&'a str, &'a str)>, goto: &mut Option<String>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        // A title that doesn't fit goes to the next line whole.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        for (id, title) in items {
            if ui.link(title).clicked() {
                *goto = Some(id.to_string());
            }
        }
    });
}

/// Text with the parts between backquotes as code.
fn rich(ui: &egui::Ui, text: &str) -> LayoutJob {
    let body = TextStyle::Body.resolve(ui.style());
    let code = FontId::monospace(body.size - 0.5);
    let color = palette(ui).text;
    let mut job = LayoutJob::default();
    for (i, part) in text.split('`').enumerate() {
        let mut f = TextFormat::simple(if i % 2 == 1 { code.clone() } else { body.clone() }, color);
        if i % 2 == 1 {
            f.background = ui.visuals().widgets.noninteractive.weak_bg_fill;
        }
        job.append(part, 0.0, f);
    }
    job
}

fn paragraph(ui: &mut egui::Ui, text: &str) {
    let job = rich(ui, text);
    ui.add(Label::new(job).wrap());
}

fn draw_table(ui: &mut egui::Ui, table: &Table) {
    let mono = FontId::monospace(TextStyle::Body.resolve(ui.style()).size - 0.5);
    let body = TextStyle::Body.resolve(ui.style());
    let pal = palette(ui);
    let total = ui.available_width() - 12.0;
    let gap = 10.0;
    let widest = |font: &FontId, texts: &mut dyn Iterator<Item = &str>| {
        ui.ctx().fonts_mut(|f| texts.map(|t| f.layout_no_wrap(t.to_string(), font.clone(), pal.text).size().x).fold(0.0, f32::max)).ceil() + 1.0
    };
    let w_name = widest(&mono, &mut table.rows.iter().map(|r| r.name.as_str())).min(total * 0.32);
    let has_type = table.rows.iter().any(|r| !r.ty.is_empty());
    let w_type = if has_type { widest(&body, &mut table.rows.iter().map(|r| r.ty.as_str())).min(total * 0.26) } else { 0.0 };
    let w_text = (total - w_name - gap - if has_type { w_type + gap } else { 0.0 }).max(80.0);
    for (i, r) in table.rows.iter().enumerate() {
        let text = rich(ui, &r.text);
        let fill = if i % 2 == 0 { ui.visuals().faint_bg_color } else { egui::Color32::TRANSPARENT };
        egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.horizontal_top(|ui| {
                let mut cell = |w: f32, l: Label| {
                    ui.allocate_ui_with_layout(Vec2::new(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(w);
                        ui.add(l.wrap());
                    });
                };
                cell(w_name, Label::new(RichText::new(&r.name).font(mono.clone()).color(pal.text)));
                if has_type {
                    cell(w_type, Label::new(RichText::new(&r.ty).color(pal.type_name)));
                }
                cell(w_text, Label::new(text));
            });
        });
    }
}

#[cfg(test)]
mod tests;
