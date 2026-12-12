//! Trends: up to four values recorded every PLC cycle (from the simulator or the
//! device), either continuously or once a trigger condition is met, and drawn as a
//! chart with one lane per value.

use crate::online::as_f64;
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use plc_compiler::ctypes::CType;
use plc_core::{Id, Trend, TrendTrigger, TriggerCondition};
use plc_link::Sample;
use std::collections::VecDeque;

/// Lane colours, one per tag.
pub const COLORS: [Color32; 4] =
    [Color32::from_rgb(70, 160, 255), Color32::from_rgb(255, 150, 40), Color32::from_rgb(80, 200, 110), Color32::from_rgb(230, 90, 200)];

/// Most samples kept, whatever the span (about 3 minutes at a 1 ms cycle).
const MAX_SAMPLES: usize = 200_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RunState {
    /// Continuous recording; the chart scrolls.
    Running,
    /// Waiting for the trigger; keeping the pre-trigger samples.
    Armed,
    /// Triggered at this time (ms); recording the rest.
    Triggered(f64),
    /// Recording complete; triggered at this time.
    Done(f64),
    /// Stopped by the user.
    Stopped,
}

/// What the trend editor asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrendCmd {
    Start(Id),
    Stop,
}

/// One recording of a trend.
pub struct TrendRun {
    pub trend: Id,
    /// The trend's settings when the recording started.
    pub cfg: Trend,
    /// Types of the recorded values: the tags, then the trigger operand if any.
    pub types: Vec<CType>,
    /// Sample time (ms, continuous across clock wraps) and values as numbers.
    pub samples: VecDeque<(f64, Vec<f64>)>,
    pub state: RunState,
    /// "simulation" or the device.
    pub source: String,
    /// Samples were lost (the device recorded faster than they were fetched).
    pub lost: bool,
    prev_trigger: Option<f64>,
    last_t: Option<u32>,
    wraps: f64,
}

impl TrendRun {
    pub fn new(cfg: Trend, types: Vec<CType>, source: String) -> TrendRun {
        let state = if matches!(cfg.trigger, TrendTrigger::Continuous) { RunState::Running } else { RunState::Armed };
        TrendRun { trend: cfg.id, cfg, types, samples: VecDeque::new(), state, source, lost: false, prev_trigger: None, last_t: None, wraps: 0.0 }
    }

    pub fn active(&self) -> bool {
        matches!(self.state, RunState::Running | RunState::Armed | RunState::Triggered(_))
    }

    fn pre_ms(&self) -> f64 {
        self.cfg.span_ms as f64 * self.cfg.pre_trigger_pct.min(100) as f64 / 100.0
    }

    pub fn push(&mut self, s: &Sample) {
        if !self.active() {
            return;
        }
        if self.last_t.is_some_and(|l| s.t_ms < l) {
            self.wraps += 4_294_967_296.0;
        }
        self.last_t = Some(s.t_ms);
        let t = s.t_ms as f64 + self.wraps;
        let values: Vec<f64> = s.values.iter().zip(&self.types).map(|(raw, ty)| as_f64(ty, *raw)).collect();
        let span = self.cfg.span_ms as f64;
        match self.state {
            RunState::Running => {
                self.samples.push_back((t, values));
                self.drop_before(t - span);
            }
            RunState::Armed => {
                let trigger = values.get(self.cfg.tags.len()).copied();
                self.samples.push_back((t, values));
                self.drop_before(t - self.pre_ms());
                if let (TrendTrigger::OnTag { condition, value, .. }, Some(cur)) = (&self.cfg.trigger, trigger) {
                    if let Some(prev) = self.prev_trigger
                        && fires(*condition, *value, prev, cur)
                    {
                        self.state = RunState::Triggered(t);
                    }
                    self.prev_trigger = Some(cur);
                }
            }
            RunState::Triggered(at) => {
                self.samples.push_back((t, values));
                if t - at >= span - self.pre_ms() {
                    self.state = RunState::Done(at);
                }
            }
            RunState::Done(_) | RunState::Stopped => {}
        }
        while self.samples.len() > MAX_SAMPLES {
            self.samples.pop_front();
        }
    }

    fn drop_before(&mut self, t: f64) {
        while self.samples.front().is_some_and(|(st, _)| *st < t) {
            self.samples.pop_front();
        }
    }

    /// Time range shown, in ms, and the time labelled 0.
    fn window(&self) -> (f64, f64, f64) {
        let span = self.cfg.span_ms as f64;
        let last = self.samples.back().map_or(0.0, |(t, _)| *t);
        match self.state {
            RunState::Triggered(at) | RunState::Done(at) => (at - self.pre_ms(), at - self.pre_ms() + span, at),
            RunState::Armed => (last - self.pre_ms(), last - self.pre_ms() + span, last),
            _ => (last - span, last, last),
        }
    }

    pub fn status(&self) -> String {
        let lost = if self.lost { " Some samples were lost: the device recorded faster than they could be fetched." } else { "" };
        let s = match self.state {
            RunState::Running => format!("Recording continuously from the {}.", self.source),
            RunState::Armed => format!("Waiting for the trigger ({})…", self.source),
            RunState::Triggered(_) => format!("Triggered on the {}; recording…", self.source),
            RunState::Done(_) => format!("Triggered on the {}; recording complete.", self.source),
            RunState::Stopped => format!("Stopped (recorded from the {}).", self.source),
        };
        format!("{s}{lost}")
    }
}

fn fires(c: TriggerCondition, v: f64, prev: f64, cur: f64) -> bool {
    match c {
        TriggerCondition::Rising => prev == 0.0 && cur != 0.0,
        TriggerCondition::Falling => prev != 0.0 && cur == 0.0,
        TriggerCondition::Above => prev <= v && cur > v,
        TriggerCondition::Below => prev >= v && cur < v,
    }
}

fn fmt_num(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e12 { format!("{v:.0}") } else { format!("{v:.3}") }
}

/// Draws the recording: one lane per tag, a time axis, and the values under the mouse.
/// Values to label on a lane: the minimum and maximum in view (one value if the line is flat),
/// none for Bool lanes or when there is no data.
fn lane_labels(lo: f64, hi: f64, is_bool: bool) -> Vec<f64> {
    if is_bool || !lo.is_finite() {
        Vec::new()
    } else if hi - lo < 1e-9 {
        vec![lo]
    } else {
        vec![lo, hi]
    }
}

/// The value range a lane is drawn over: the data range plus 8 % padding, so the curve does not
/// touch the edges.
fn lane_scale(lo: f64, hi: f64, is_bool: bool) -> (f64, f64) {
    if is_bool || !lo.is_finite() {
        (0.0, 1.0)
    } else if hi - lo < 1e-9 {
        (lo - 1.0, hi + 1.0)
    } else {
        let pad = (hi - lo) * 0.08;
        (lo - pad, hi + pad)
    }
}

pub fn chart(ui: &mut egui::Ui, run: &TrendRun) {
    let n = run.cfg.tags.len();
    if n == 0 {
        return;
    }
    let bools: Vec<bool> = (0..n).map(|i| run.types.get(i).is_some_and(|t| t.is_bool())).collect();
    let lane_h: Vec<f32> = bools.iter().map(|b| if *b { 46.0 } else { 120.0 }).collect();
    let label_w = 170.0;
    let axis_h = 22.0;
    let width = ui.available_width().max(300.0);
    let height = lane_h.iter().sum::<f32>() + axis_h + 4.0 * n as f32;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    let vis = ui.visuals().clone();
    painter.rect_filled(rect, 4.0, vis.extreme_bg_color);
    let plot_x = rect.left() + label_w..=rect.right() - 8.0;
    let (t0, t1, zero) = run.window();
    let x_of = |t: f64| *plot_x.start() + ((t - t0) / (t1 - t0).max(1.0)) as f32 * (plot_x.end() - plot_x.start());
    let t_of = |x: f32| t0 + ((x - plot_x.start()) / (plot_x.end() - plot_x.start())) as f64 * (t1 - t0);
    let hover_t = resp.hover_pos().filter(|p| plot_x.contains(&p.x)).map(|p| t_of(p.x));
    // The sample under the mouse.
    let at_hover = hover_t.and_then(|ht| {
        let i = run.samples.partition_point(|(t, _)| *t < ht);
        let pick = [i.checked_sub(1), Some(i)].into_iter().flatten().filter_map(|i| run.samples.get(i));
        pick.min_by(|a, b| (a.0 - ht).abs().total_cmp(&(b.0 - ht).abs()))
    });
    let font = egui::FontId::proportional(12.0);
    let mono = egui::FontId::monospace(12.0);

    let mut y = rect.top() + 2.0;
    for i in 0..n {
        let h = lane_h[i];
        let lane = Rect::from_min_max(Pos2::new(*plot_x.start(), y), Pos2::new(*plot_x.end(), y + h));
        painter.rect_stroke(lane, 0.0, Stroke::new(1.0, vis.widgets.noninteractive.bg_stroke.color), egui::StrokeKind::Inside);
        let color = COLORS[i % COLORS.len()];
        let in_view = run.samples.iter().filter(|(t, _)| *t >= t0 && *t <= t1).filter_map(|(t, v)| v.get(i).map(|v| (*t, *v)));
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for (_, v) in in_view.clone() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        // The labels show the real minimum and maximum in view; the scale is padded around them.
        let labels = lane_labels(lo, hi, bools[i]);
        // The tag name wraps in the room left of the axis values, so a long name such as
        // "Conveyor_DB".data.runtime never runs over them.
        let values_w = labels
            .iter()
            .map(|v| painter.layout_no_wrap(fmt_num(*v), mono.clone(), color).size().x)
            .fold(0.0, f32::max);
        let name_w = (label_w - 8.0 - 4.0 - values_w - 8.0).max(40.0);
        let name = painter.layout(run.cfg.tags[i].clone(), font.clone(), color, name_w);
        painter.galley(Pos2::new(rect.left() + 8.0, y + 4.0), name, color);
        (lo, hi) = lane_scale(lo, hi, bools[i]);
        let y_of = |v: f64| lane.bottom() - 4.0 - ((v - lo) / (hi - lo)) as f32 * (h - 8.0);
        for v in labels {
            let y = y_of(v);
            painter.line_segment([Pos2::new(lane.left(), y), Pos2::new(lane.right(), y)], Stroke::new(1.0, vis.weak_text_color().gamma_multiply(0.25)));
            let label_y = y.clamp(lane.top() + 7.0, lane.bottom() - 7.0);
            painter.text(Pos2::new(lane.left() - 4.0, label_y), egui::Align2::RIGHT_CENTER, fmt_num(v), mono.clone(), vis.weak_text_color());
        }
        // Min/max per pixel column keeps long recordings fast and spikes visible.
        let mut pts: Vec<Pos2> = Vec::new();
        let mut col: Option<(i32, f64, f64, f64)> = None; // x, first, min, max ... last
        let mut last_v = None;
        let flush = |pts: &mut Vec<Pos2>, c: (i32, f64, f64, f64), last: f64| {
            let x = c.0 as f32;
            pts.push(Pos2::new(x, y_of(c.1)));
            pts.push(Pos2::new(x, y_of(c.2)));
            pts.push(Pos2::new(x, y_of(c.3)));
            pts.push(Pos2::new(x, y_of(last)));
        };
        for (t, v) in in_view {
            let x = x_of(t).round() as i32;
            match &mut col {
                Some(c) if c.0 == x => {
                    c.2 = c.2.min(v);
                    c.3 = c.3.max(v);
                }
                _ => {
                    if let (Some(c), Some(l)) = (col, last_v) {
                        flush(&mut pts, c, l);
                        if bools[i] {
                            // Steps, not ramps, for digital signals.
                            pts.push(Pos2::new(x as f32, y_of(l)));
                        }
                    }
                    col = Some((x, v, v, v));
                }
            }
            last_v = Some(v);
        }
        if let (Some(c), Some(l)) = (col, last_v) {
            flush(&mut pts, c, l);
        }
        if pts.len() >= 2 {
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
        }
        if let Some((_, vals)) = at_hover
            && let Some(v) = vals.get(i)
        {
            let text = if bools[i] { if *v != 0.0 { "TRUE".into() } else { "FALSE".into() } } else { fmt_num(*v) };
            painter.text(Pos2::new(rect.left() + 8.0, y + h - 4.0), egui::Align2::LEFT_BOTTOM, text, mono.clone(), vis.strong_text_color());
        }
        y += h + 4.0;
    }

    // Time axis: seconds relative to the trigger (or to the newest sample).
    let axis_y = y + 4.0;
    let span_s = (t1 - t0) / 1000.0;
    let step = [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0]
        .into_iter()
        .find(|s| span_s / s <= 10.0)
        .unwrap_or(120.0);
    let first = ((t0 - zero) / 1000.0 / step).ceil() as i64;
    let last = ((t1 - zero) / 1000.0 / step).floor() as i64;
    for k in first..=last {
        let ts = k as f64 * step;
        let x = x_of(zero + ts * 1000.0);
        painter.line_segment([Pos2::new(x, rect.top() + 2.0), Pos2::new(x, axis_y - 4.0)], Stroke::new(1.0, vis.widgets.noninteractive.bg_stroke.color.gamma_multiply(0.5)));
        let decimals = if step < 0.01 { 3 } else if step < 0.1 { 2 } else if step < 1.0 { 1 } else { 0 };
        painter.text(Pos2::new(x, axis_y), egui::Align2::CENTER_TOP, format!("{ts:.decimals$} s"), font.clone(), vis.weak_text_color());
    }
    if let RunState::Triggered(at) | RunState::Done(at) = run.state {
        let x = x_of(at);
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, axis_y - 4.0)], Stroke::new(1.5, Color32::from_rgb(230, 60, 60)));
        painter.text(Pos2::new(x + 3.0, rect.top() + 2.0), egui::Align2::LEFT_TOP, "trigger", font.clone(), Color32::from_rgb(230, 60, 60));
    }
    if let Some(ht) = hover_t {
        let x = x_of(ht);
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, axis_y - 4.0)], Stroke::new(1.0, vis.strong_text_color().gamma_multiply(0.6)));
        if let Some((t, _)) = at_hover {
            painter.text(Pos2::new(rect.left() + 8.0, axis_y), egui::Align2::LEFT_TOP, format!("{:+.3} s", (t - zero) / 1000.0), mono, vis.strong_text_color());
        }
    }
    if run.samples.is_empty() {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "No samples yet", font, vis.weak_text_color());
    }
}

/// A coloured square for the tag list.
pub fn swatch(ui: &mut egui::Ui, i: usize) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    ui.painter().rect_filled(r, 2.0, COLORS[i % COLORS.len()]);
}

/// The status line of a recording.
pub fn status_label(ui: &mut egui::Ui, run: &TrendRun) {
    let pal = crate::style::palette(ui);
    let color = match run.state {
        RunState::Running | RunState::Triggered(_) => Color32::from_rgb(40, 200, 70),
        RunState::Armed => Color32::from_rgb(230, 170, 0),
        _ => pal.muted,
    };
    // Shortened to the space left on the row (full text on hover), so a long status such as
    // "Triggered on the device /dev/ttyACM0; recording complete." never widens the page.
    let text = format!("● {}", run.status());
    ui.add(egui::Label::new(RichText::new(&text).color(if run.lost { pal.warning } else { color })).truncate())
        .on_hover_text(text);
}

#[cfg(test)]
mod tests {
    #[test]
    fn lane_labels_show_real_range() {
        // Level from 0 to 78.125: labels are the data, the scale is padded around it.
        assert_eq!(lane_labels(0.0, 78.125, false), vec![0.0, 78.125]);
        let (lo, hi) = lane_scale(0.0, 78.125, false);
        assert!(lo < 0.0 && hi > 78.125);
        // Flat line: a single label at its value.
        assert_eq!(lane_labels(5.0, 5.0, false), vec![5.0]);
        // Bool lanes and empty lanes: no labels.
        assert!(lane_labels(0.0, 1.0, true).is_empty());
        assert!(lane_labels(f64::INFINITY, f64::NEG_INFINITY, false).is_empty());
    }
    use super::*;
    use plc_core::types::Elementary as E;

    fn trend(trigger: TrendTrigger) -> Trend {
        Trend { id: 1, name: "T".into(), tags: vec!["\"a\"".into()], trigger, span_ms: 100, pre_trigger_pct: 20 }
    }

    #[test]
    fn continuous_keeps_the_span() {
        let mut r = TrendRun::new(trend(TrendTrigger::Continuous), vec![CType::Elem(E::Int)], "sim".into());
        for t in 0..500u32 {
            r.push(&Sample { t_ms: t, values: vec![t as u64] });
        }
        assert_eq!(r.state, RunState::Running);
        assert_eq!(r.samples.front().unwrap().0, 399.0);
        assert_eq!(r.samples.len(), 101);
    }

    #[test]
    fn trigger_keeps_pre_and_post_samples() {
        let cfg = trend(TrendTrigger::OnTag { operand: "\"go\"".into(), condition: TriggerCondition::Rising, value: 0.0 });
        let mut r = TrendRun::new(cfg, vec![CType::Elem(E::Int), CType::Elem(E::Bool)], "sim".into());
        for t in 0..1000u32 {
            let go = (t >= 500) as u64;
            r.push(&Sample { t_ms: t, values: vec![t as u64, go] });
        }
        assert_eq!(r.state, RunState::Done(500.0));
        // 20 ms before the trigger, 80 ms after.
        assert_eq!(r.samples.front().unwrap().0, 480.0);
        assert_eq!(r.samples.back().unwrap().0, 580.0);
    }

    #[test]
    fn above_triggers_on_crossing_only() {
        let cfg = trend(TrendTrigger::OnTag { operand: "\"x\"".into(), condition: TriggerCondition::Above, value: 10.0 });
        let mut r = TrendRun::new(cfg, vec![CType::Elem(E::Int), CType::Elem(E::Real)], "sim".into());
        // Already above when armed: no trigger until it drops and rises again.
        for (t, v) in [(0u32, 20.0f64), (1, 20.0), (2, 5.0), (3, 12.0)] {
            r.push(&Sample { t_ms: t, values: vec![0, v.to_bits()] });
        }
        assert_eq!(r.state, RunState::Triggered(3.0));
    }
}
