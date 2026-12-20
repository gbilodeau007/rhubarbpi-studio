//! The Modbus TCP tab: a client that polls read blocks, writes, scans for unit IDs
//! and readable addresses, and logs every frame.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use egui::{Color32, RichText, TextEdit};
use plc_modbus::{Connection, Exchange};
use plc_vm::modbus as mb;
use serde::{Deserialize, Serialize};

use crate::log::{Dir, Log};
use crate::mbproto::{self as proto, Failure, Table};
use crate::values::{self, Format, Order};

// ---- Settings (saved between sessions) ------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub unit: u8,
    pub timeout_ms: u32,
    pub blocks: Vec<BlockCfg>,
    pub write: WriteCfg,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { host: "127.0.0.1".into(), port: 502, unit: 1, timeout_ms: 1000, blocks: vec![BlockCfg::default()], write: WriteCfg::default() }
    }
}

/// A range read again and again (or on demand).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockCfg {
    pub name: String,
    pub table: Table,
    pub address: u16,
    pub count: u16,
    /// Poll interval; 0 = only with "Read now".
    pub interval_ms: u32,
    pub poll: bool,
    pub format: Format,
    pub order: Order,
}

impl Default for BlockCfg {
    fn default() -> Self {
        BlockCfg { name: String::new(), table: Table::HoldingRegisters, address: 0, count: 10, interval_ms: 500, poll: true, format: Format::Signed, order: Order::Abcd }
    }
}

impl BlockCfg {
    fn title(&self) -> String {
        let range = format!("{} {}…{}", self.table.short(), self.address, self.address as u32 + self.count as u32 - 1);
        if self.name.trim().is_empty() { range } else { format!("{} · {range}", self.name.trim()) }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WriteCfg {
    pub coils: bool,
    pub address: u16,
    pub text: String,
    pub format: Format,
    pub order: Order,
    /// FC 15/16 even for one item (some devices only take those).
    pub always_multiple: bool,
}

impl Default for WriteCfg {
    fn default() -> Self {
        WriteCfg { coils: false, address: 0, text: String::new(), format: Format::Signed, order: Order::Abcd, always_multiple: false }
    }
}

// ---- Worker thread ----------------------------------------------------------------

enum Cmd {
    Connect { host: String, port: u16, timeout: Duration },
    Disconnect,
    Request { id: u64, unit: u8, pdu: Vec<u8>, timeout: Duration },
}

enum Event {
    Connected(String),
    ConnectFailed(String),
    Closed(String),
    /// `exchange` is None when there was no connection to send it on.
    Done { id: u64, exchange: Option<Exchange>, ms: f64 },
}

/// Owns the connection; requests run one after the other.
fn worker(rx: Receiver<Cmd>, tx: Sender<Event>, ctx: egui::Context) {
    let mut conn: Option<Connection> = None;
    let mut target: Option<(String, u16, Duration)> = None;
    let mut last_try: Option<Instant> = None;
    let send = |e: Event| {
        let _ = tx.send(e);
        ctx.request_repaint();
    };
    let open = |t: &(String, u16, Duration)| -> Result<Connection, String> {
        Connection::open(t.0.trim(), t.1, t.2).map_err(|s| format!("{}:{}: {}", t.0.trim(), t.1, proto::status_text(s)))
    };
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Connect { host, port, timeout } => {
                conn = None;
                let t = (host, port, timeout);
                last_try = Some(Instant::now());
                match open(&t) {
                    Ok(c) => {
                        send(Event::Connected(c.peer.clone()));
                        conn = Some(c);
                    }
                    Err(e) => send(Event::ConnectFailed(e)),
                }
                target = Some(t);
            }
            Cmd::Disconnect => {
                target = None;
                if conn.take().is_some() {
                    send(Event::Closed("disconnected".into()));
                }
            }
            Cmd::Request { id, unit, pdu, timeout } => {
                // Reconnect after a drop, at most once a second.
                if conn.is_none()
                    && let Some(t) = &target
                    && last_try.is_none_or(|l| l.elapsed() >= Duration::from_secs(1))
                {
                    last_try = Some(Instant::now());
                    match open(t) {
                        Ok(c) => {
                            send(Event::Connected(c.peer.clone()));
                            conn = Some(c);
                        }
                        Err(e) => send(Event::ConnectFailed(e)),
                    }
                }
                let Some(c) = conn.as_mut() else {
                    send(Event::Done { id, exchange: None, ms: 0.0 });
                    continue;
                };
                let t0 = Instant::now();
                let ex = c.exchange(unit, &pdu, timeout);
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                // A timeout keeps the connection (a late answer is skipped by its
                // transaction number); anything else drops it.
                let lost = matches!(ex.result, Err(s) if s != mb::STATUS_TIMEOUT);
                let reason = ex.result.as_ref().err().map(|s| proto::status_text(*s).to_string());
                send(Event::Done { id, exchange: Some(ex), ms });
                if lost {
                    conn = None;
                    send(Event::Closed(reason.unwrap_or_default()));
                }
            }
        }
    }
}

// ---- The tab ----------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Link {
    Off,
    Connecting,
    Up(String),
    Down(String),
}

/// What a request was for.
enum Purpose {
    Block(u64),
    Write { what: String, read_back: Option<u64> },
    Scan,
}

struct Block {
    id: u64,
    cfg: BlockCfg,
    values: Vec<u16>,
    /// The range the values are from (the settings may have changed since).
    values_of: (Table, u16),
    result: Option<Result<f64, String>>,
    pending: bool,
    last_sent: Option<Instant>,
    polls: u64,
    errors: u64,
}

impl Block {
    fn new(id: u64, cfg: BlockCfg) -> Self {
        Block { id, values_of: (cfg.table, cfg.address), cfg, values: Vec::new(), result: None, pending: false, last_sent: None, polls: 0, errors: 0 }
    }
}

#[derive(Default)]
struct Stats {
    requests: u64,
    ok: u64,
    exceptions: u64,
    failed: u64,
    total_ms: f64,
    max_ms: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum ScanKind {
    Units,
    Addresses,
}

struct ScanCfg {
    kind: ScanKind,
    table: Table,
    unit_from: u8,
    unit_to: u8,
    address: u16,
    from: u16,
    to: u16,
    chunk: u16,
    timeout_ms: u32,
}

impl Default for ScanCfg {
    fn default() -> Self {
        ScanCfg { kind: ScanKind::Addresses, table: Table::HoldingRegisters, unit_from: 1, unit_to: 247, address: 0, from: 0, to: 999, chunk: 50, timeout_ms: 300 }
    }
}

/// One finding: a range and what reading it gave.
#[derive(Clone)]
struct Finding {
    from: u32,
    count: u32,
    result: Result<(), String>,
}

struct ScanRun {
    kind: ScanKind,
    table: Table,
    /// (unit or address, count) still to try.
    queue: VecDeque<(u32, u16)>,
    total: u32,
    done: u32,
    waiting: Option<(u64, u32, u16)>,
    found: Vec<Finding>,
    unit: u8,
    address: u16,
    timeout: Duration,
    stopped: bool,
}

pub struct ModbusTab {
    pub cfg: Settings,
    blocks: Vec<Block>,
    selected: usize,
    next_id: u64,
    tx: Sender<Cmd>,
    rx: Receiver<Event>,
    link: Link,
    pending: HashMap<u64, Purpose>,
    log: Log,
    stats: Stats,
    write_result: Option<Result<String, String>>,
    scan: ScanCfg,
    run: Option<ScanRun>,
}

impl ModbusTab {
    pub fn new(ctx: &egui::Context, cfg: Settings) -> Self {
        let (tx, worker_rx) = channel();
        let (worker_tx, rx) = channel();
        let c = ctx.clone();
        std::thread::Builder::new().name("modbus".into()).spawn(move || worker(worker_rx, worker_tx, c)).expect("thread");
        let mut tab = ModbusTab {
            blocks: Vec::new(),
            cfg,
            selected: 0,
            next_id: 1,
            tx,
            rx,
            link: Link::Off,
            pending: HashMap::new(),
            log: Log::new(true),
            stats: Stats::default(),
            write_result: None,
            scan: ScanCfg::default(),
            run: None,
        };
        let cfgs = std::mem::take(&mut tab.cfg.blocks);
        for b in cfgs {
            let id = tab.id();
            tab.blocks.push(Block::new(id, b));
        }
        tab
    }

    /// The settings to save.
    pub fn settings(&self) -> Settings {
        let mut s = self.cfg.clone();
        s.blocks = self.blocks.iter().map(|b| b.cfg.clone()).collect();
        s
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn wanted(&self) -> bool {
        !matches!(self.link, Link::Off)
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.cfg.timeout_ms.max(50) as u64)
    }

    fn request(&mut self, pdu: Vec<u8>, purpose: Purpose, unit: Option<u8>, timeout: Option<Duration>) -> u64 {
        let id = self.id();
        let unit = unit.unwrap_or(self.cfg.unit);
        let timeout = timeout.unwrap_or_else(|| self.timeout());
        self.pending.insert(id, purpose);
        let _ = self.tx.send(Cmd::Request { id, unit, pdu, timeout });
        id
    }

    fn read_block(&mut self, i: usize) {
        let b = &self.blocks[i];
        if b.pending {
            return;
        }
        let pdu = proto::read(b.cfg.table, b.cfg.address, b.cfg.count);
        let id = b.id;
        self.request(pdu, Purpose::Block(id), None, None);
        let b = &mut self.blocks[i];
        b.pending = true;
        b.last_sent = Some(Instant::now());
    }

    fn connect(&mut self) {
        self.link = Link::Connecting;
        for b in &mut self.blocks {
            b.polls = 0;
            b.errors = 0;
            b.result = None;
        }
        self.log.info(format!("connecting to {}:{}", self.cfg.host.trim(), self.cfg.port));
        let _ = self.tx.send(Cmd::Connect { host: self.cfg.host.clone(), port: self.cfg.port, timeout: self.timeout() });
    }

    fn disconnect(&mut self) {
        self.link = Link::Off;
        self.run = None;
        let _ = self.tx.send(Cmd::Disconnect);
    }

    /// Takes in what the worker did, and sends the polls that are due.
    fn tick(&mut self, ctx: &egui::Context) {
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Event::Connected(peer) => {
                    self.log.info(format!("connected to {peer}"));
                    if self.wanted() {
                        self.link = Link::Up(peer);
                    }
                }
                Event::ConnectFailed(m) => {
                    // Retries fail once a second: log a failure once, not each time.
                    if self.link != Link::Down(m.clone()) {
                        self.log.error(m.clone());
                    }
                    if self.wanted() {
                        self.link = Link::Down(m);
                    }
                }
                Event::Closed(m) => {
                    self.log.error(format!("connection closed: {m}"));
                    if self.wanted() {
                        self.link = Link::Down(format!("connection lost: {m}"));
                    }
                }
                Event::Done { id, exchange, ms } => self.done(id, exchange, ms),
            }
        }
        if self.wanted() {
            let now = Instant::now();
            for i in 0..self.blocks.len() {
                let b = &self.blocks[i];
                if b.cfg.poll && b.cfg.interval_ms > 0 && !b.pending && b.last_sent.is_none_or(|t| now.duration_since(t).as_millis() >= b.cfg.interval_ms as u128) {
                    self.read_block(i);
                }
            }
            self.scan_next();
            ctx.request_repaint_after(Duration::from_millis(25));
        }
    }

    fn done(&mut self, id: u64, exchange: Option<Exchange>, ms: f64) {
        let Some(purpose) = self.pending.remove(&id) else { return };
        let (answer, failure) = match &exchange {
            None => (None, Some(Failure::Status(mb::STATUS_CONNECT_FAILED))),
            Some(ex) => {
                self.log.frame(Dir::Tx, &ex.sent, proto::describe_request(&ex.sent[7..]), None);
                for f in &ex.received {
                    let late = f[..2] != ex.sent[..2];
                    let note = if late { format!("{} (late answer, skipped)", proto::describe_answer(&f[7..])) } else { proto::describe_answer(&f[7..]) };
                    self.log.frame(Dir::Rx, f, note, Some(ms));
                }
                match &ex.result {
                    Ok(a) => (Some(a.clone()), None),
                    Err(s) => {
                        self.log.error(format!("{} after {ms:.0} ms", proto::status_text(*s)));
                        (None, Some(Failure::Status(*s)))
                    }
                }
            }
        };
        let request = exchange.as_ref().map(|ex| ex.sent[7..].to_vec()).unwrap_or_default();
        if exchange.is_some() {
            self.stats.requests += 1;
            match (&answer, &failure) {
                (Some(a), _) if a.first().is_some_and(|f| f & 0x80 != 0) => self.stats.exceptions += 1,
                (Some(_), _) => self.stats.ok += 1,
                _ => self.stats.failed += 1,
            }
            if answer.is_some() {
                self.stats.total_ms += ms;
                self.stats.max_ms = self.stats.max_ms.max(ms);
            }
        }
        match purpose {
            Purpose::Block(bid) => {
                let Some(b) = self.blocks.iter_mut().find(|b| b.id == bid) else { return };
                b.pending = false;
                b.polls += 1;
                let got = match (answer, failure) {
                    (Some(a), _) => proto::read_answer(&request, &a),
                    (None, f) => Err(f.unwrap_or(Failure::Status(mb::STATUS_CLOSED))),
                };
                match got {
                    Ok(v) => {
                        b.values = v;
                        b.values_of = (b.cfg.table, b.cfg.address);
                        b.result = Some(Ok(ms));
                    }
                    Err(f) => {
                        b.errors += 1;
                        b.result = Some(Err(if exchange.is_none() { "not connected".into() } else { f.text() }));
                    }
                }
            }
            Purpose::Write { what, read_back } => {
                let r = match (answer, failure) {
                    (Some(a), _) => proto::write_answer(&request, &a),
                    (None, f) => Err(f.unwrap_or(Failure::Status(mb::STATUS_CLOSED))),
                };
                self.write_result = Some(match r {
                    Ok(()) => Ok(format!("{what}: OK ({ms:.1} ms)")),
                    Err(f) => Err(format!("{what}: {}", if exchange.is_none() { "not connected".into() } else { f.text() })),
                });
                if let Some(bid) = read_back
                    && let Some(i) = self.blocks.iter().position(|b| b.id == bid)
                {
                    self.read_block(i);
                }
            }
            Purpose::Scan => self.scan_done(id, &request, answer, failure),
        }
    }

    // ---- Scanner ----

    fn start_scan(&mut self) {
        let s = &self.scan;
        let mut queue = VecDeque::new();
        match s.kind {
            ScanKind::Units => {
                for u in s.unit_from.min(s.unit_to)..=s.unit_from.max(s.unit_to) {
                    queue.push_back((u as u32, 1));
                }
            }
            ScanKind::Addresses => {
                let (lo, hi) = (s.from.min(s.to) as u32, s.from.max(s.to) as u32);
                let chunk = s.chunk.clamp(1, s.table.max_read()) as u32;
                let mut a = lo;
                while a <= hi {
                    let n = chunk.min(hi - a + 1);
                    queue.push_back((a, n as u16));
                    a += n;
                }
            }
        }
        let total = queue.iter().map(|(_, n)| *n as u32).sum::<u32>().max(1);
        self.run = Some(ScanRun {
            kind: s.kind,
            table: s.table,
            queue,
            total,
            done: 0,
            waiting: None,
            found: Vec::new(),
            unit: self.cfg.unit,
            address: s.address,
            timeout: Duration::from_millis(s.timeout_ms.max(50) as u64),
            stopped: false,
        });
        self.log.info(match s.kind {
            ScanKind::Units => format!("scan: unit IDs {}…{}", s.unit_from, s.unit_to),
            ScanKind::Addresses => format!("scan: {} {}…{}", s.table.short(), s.from, s.to),
        });
    }

    fn scan_next(&mut self) {
        let Some(run) = &mut self.run else { return };
        if run.waiting.is_some() || run.stopped {
            return;
        }
        let Some((x, n)) = run.queue.pop_front() else { return };
        let (pdu, unit, timeout) = match run.kind {
            ScanKind::Units => (proto::read(run.table, run.address, 1), Some(x as u8), Some(run.timeout)),
            ScanKind::Addresses => (proto::read(run.table, x as u16, n), Some(run.unit), None),
        };
        let id = self.request(pdu, Purpose::Scan, unit, timeout);
        if let Some(run) = &mut self.run {
            run.waiting = Some((id, x, n));
        }
    }

    fn scan_done(&mut self, id: u64, request: &[u8], answer: Option<Vec<u8>>, failure: Option<Failure>) {
        let Some(run) = &mut self.run else { return };
        let Some((wid, x, n)) = run.waiting else { return };
        if wid != id {
            return;
        }
        run.waiting = None;
        let r = match (answer, failure) {
            (Some(a), _) => proto::read_answer(request, &a).map(|_| ()),
            (None, f) => Err(f.unwrap_or(Failure::Status(mb::STATUS_CLOSED))),
        };
        match run.kind {
            ScanKind::Units => {
                run.done += 1;
                // An exception is an answer too: the unit is there.
                let found = match &r {
                    Ok(()) => Some(Ok(())),
                    Err(Failure::Exception(c)) => Some(Err(format!("answers with exception {c}: {}", proto::exception_name(*c)))),
                    _ => None,
                };
                if let Some(result) = found {
                    run.found.push(Finding { from: x, count: 1, result });
                }
            }
            ScanKind::Addresses => match r {
                Ok(()) => {
                    run.done += n as u32;
                    run.found.push(Finding { from: x, count: n as u32, result: Ok(()) });
                }
                // Part of the chunk may be readable: try its addresses one by one.
                Err(Failure::Exception(2 | 3)) if n > 1 => {
                    for a in (x..x + n as u32).rev() {
                        run.queue.push_front((a, 1));
                    }
                }
                Err(f) => {
                    run.done += n as u32;
                    run.found.push(Finding { from: x, count: n as u32, result: Err(f.text()) });
                }
            },
        }
        if run.queue.is_empty() {
            let n_ok = run.found.iter().filter(|f| f.result.is_ok()).count();
            let msg = format!("scan finished: {n_ok} readable range(s) / unit(s) found");
            self.log.info(msg);
        }
    }

    // ---- Writing ----

    fn send_write(&mut self) {
        let w = self.cfg.write.clone();
        let read_back = self.blocks.iter().find(|b| (b.cfg.table == Table::Coils) == w.coils && b.cfg.table.writable()).map(|b| b.id);
        let (pdu, what) = if w.coils {
            match values::parse_bits(&w.text) {
                Ok(bits) if bits.len() == 1 && !w.always_multiple => (proto::write_coil(w.address, bits[0]), format!("coil {}", w.address)),
                Ok(bits) if bits.len() as u16 <= mb::MAX_WRITE_BITS => (proto::write_coils(w.address, &bits), format!("{} coil(s) from {}", bits.len(), w.address)),
                Ok(_) => return self.write_result = Some(Err(format!("at most {} coils", mb::MAX_WRITE_BITS))),
                Err(e) => return self.write_result = Some(Err(e)),
            }
        } else {
            match values::encode_list(&w.text, w.format, w.order) {
                Ok(regs) if regs.len() == 1 && !w.always_multiple => (proto::write_register(w.address, regs[0]), format!("register {}", w.address)),
                Ok(regs) if regs.len() as u16 <= mb::MAX_WRITE_REGISTERS => (proto::write_registers(w.address, &regs), format!("{} register(s) from {}", regs.len(), w.address)),
                Ok(_) => return self.write_result = Some(Err(format!("at most {} registers", mb::MAX_WRITE_REGISTERS))),
                Err(e) => return self.write_result = Some(Err(e)),
            }
        };
        self.write_result = None;
        self.request(pdu, Purpose::Write { what, read_back }, None, None);
    }

    // ---- UI ----

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.tick(ui.ctx());
        egui::Panel::top("mb_connection").show(ui, |ui| self.connection_bar(ui));
        egui::Panel::bottom("mb_log").resizable(true).default_size(220.0).min_size(80.0).show(ui, |ui| self.log_ui(ui));
        egui::Panel::left("mb_blocks").resizable(true).default_size(230.0).min_size(170.0).show(ui, |ui| self.blocks_list(ui));
        egui::Panel::right("mb_tools").resizable(true).default_size(330.0).min_size(260.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::CollapsingHeader::new(RichText::new("✏ Write").strong()).default_open(true).show(ui, |ui| self.write_ui(ui));
                egui::CollapsingHeader::new(RichText::new("🔍 Scan").strong()).default_open(true).show(ui, |ui| self.scan_ui(ui));
            });
        });
        egui::CentralPanel::default().show(ui, |ui| self.block_ui(ui));
    }

    fn connection_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let off = !self.wanted();
            ui.label("Device");
            ui.add_enabled(off, TextEdit::singleline(&mut self.cfg.host).desired_width(150.0).hint_text("IP address or host name"));
            ui.label("Port");
            ui.add_enabled(off, egui::DragValue::new(&mut self.cfg.port).range(1..=65535));
            ui.label("Unit ID").on_hover_text("The slave address. Gateways pass it on to the device behind them; most Modbus TCP devices answer any (often 1 or 255).");
            ui.add(egui::DragValue::new(&mut self.cfg.unit).range(0..=255));
            ui.label("Timeout");
            ui.add(egui::DragValue::new(&mut self.cfg.timeout_ms).range(50..=30000).suffix(" ms"));
            if off {
                if ui.button("🔌 Connect").clicked() {
                    self.connect();
                }
            } else if ui.button("⏹ Disconnect").clicked() {
                self.disconnect();
            }
            let (text, color) = match &self.link {
                Link::Off => ("not connected".to_string(), ui.visuals().weak_text_color()),
                Link::Connecting => ("connecting…".to_string(), ui.visuals().text_color()),
                Link::Up(peer) => (format!("● connected to {peer}"), Color32::from_rgb(60, 170, 80)),
                Link::Down(m) => (format!("● {m} (retrying)"), Color32::from_rgb(210, 80, 60)),
            };
            ui.label(RichText::new(text).color(color));
        });
        ui.add_space(2.0);
    }

    fn blocks_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong("Read blocks");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("🗑").on_hover_text("Remove this block").clicked() && !self.blocks.is_empty() {
                    self.blocks.remove(self.selected);
                    self.selected = self.selected.min(self.blocks.len().saturating_sub(1));
                }
                if copy_button(ui).on_hover_text("Copy this block").clicked()
                    && let Some(b) = self.blocks.get(self.selected)
                {
                    let mut cfg = b.cfg.clone();
                    cfg.address = cfg.address.saturating_add(cfg.count);
                    let id = self.id();
                    self.blocks.push(Block::new(id, cfg));
                    self.selected = self.blocks.len() - 1;
                }
                if ui.small_button("➕").on_hover_text("Add a block").clicked() {
                    let id = self.id();
                    self.blocks.push(Block::new(id, BlockCfg::default()));
                    self.selected = self.blocks.len() - 1;
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, b) in self.blocks.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let dot = match &b.result {
                        None => ui.visuals().weak_text_color(),
                        Some(Ok(_)) => Color32::from_rgb(60, 170, 80),
                        Some(Err(_)) => Color32::from_rgb(210, 80, 60),
                    };
                    ui.label(RichText::new("●").color(dot));
                    ui.checkbox(&mut b.cfg.poll, "").on_hover_text("Poll this block");
                    if ui.selectable_label(i == self.selected, b.cfg.title()).clicked() {
                        self.selected = i;
                    }
                });
            }
        });
    }

    fn block_ui(&mut self, ui: &mut egui::Ui) {
        if self.blocks.is_empty() {
            ui.label("No read block: add one with ➕.");
            return;
        }
        let i = self.selected.min(self.blocks.len() - 1);
        let mut read_now = false;
        let mut edit: Option<(u16, String)> = None;
        let mut toggle: Option<(u16, bool)> = None;
        {
            let b = &mut self.blocks[i];
            let c = &mut b.cfg;
            egui::Grid::new("block_cfg").num_columns(4).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                ui.add(TextEdit::singleline(&mut c.name).desired_width(160.0).hint_text("optional"));
                ui.label("Table");
                egui::ComboBox::from_id_salt("table").width(190.0).selected_text(c.table.label()).show_ui(ui, |ui| {
                    for t in Table::ALL {
                        ui.selectable_value(&mut c.table, t, t.label());
                    }
                });
                ui.end_row();
                ui.label("Address");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut c.address).range(0..=65535)).on_hover_text("As sent in requests, counted from 0");
                    ui.label(RichText::new(c.table.number(c.address)).monospace().weak()).on_hover_text("The same, numbered as in many device manuals");
                });
                ui.label("Count");
                let max = (c.table.max_read() as u32).min(65536 - c.address as u32) as u16;
                c.count = c.count.clamp(1, max);
                ui.add(egui::DragValue::new(&mut c.count).range(1..=max));
                ui.end_row();
                ui.label("Poll every");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut c.interval_ms).range(0..=600_000).suffix(" ms")).on_hover_text("0: only when you click Read now");
                    ui.checkbox(&mut c.poll, "poll");
                });
                if !c.table.bits() {
                    ui.label("Show as");
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("format").width(130.0).selected_text(c.format.label()).show_ui(ui, |ui| {
                            for f in Format::ALL {
                                ui.selectable_value(&mut c.format, f, f.label());
                            }
                        });
                        egui::ComboBox::from_id_salt("order").width(150.0).selected_text(c.order.label()).show_ui(ui, |ui| {
                            for o in Order::ALL {
                                ui.selectable_value(&mut c.order, o, o.label());
                            }
                        })
                        .response
                        .on_hover_text("Byte order of values over several registers. ABCD: high word first (Modbus standard, Siemens). CDAB: low word first (many meters and drives).");
                    });
                }
                ui.end_row();
            });
            ui.horizontal(|ui| {
                read_now = ui.add_enabled(self.link != Link::Off, egui::Button::new("⟳ Read now")).clicked();
                match &b.result {
                    None => ui.label(RichText::new("not read yet").weak()),
                    Some(Ok(ms)) => ui.label(format!("OK, {ms:.1} ms")),
                    Some(Err(e)) => ui.label(RichText::new(e).color(Color32::from_rgb(210, 80, 60))),
                };
                ui.label(RichText::new(format!("· {} read(s), {} error(s)", b.polls, b.errors)).weak());
            });
            ui.separator();
            // The values, as of the last good read of this range.
            let fresh = b.values_of == (c.table, c.address) && !b.values.is_empty();
            let n = if fresh { b.values.len().min(c.count as usize) } else { c.count as usize };
            let width = if c.table.bits() { 1 } else { c.format.width() };
            let rows: Vec<usize> = (0..n).step_by(width).collect();
            let mono = egui::TextStyle::Monospace;
            let row_h = ui.text_style_height(&mono) + 6.0;
            ui.horizontal(|ui| {
                for (h, w) in [("Address", 70.0), ("Number", 70.0), ("Raw", if c.table.bits() { 0.0 } else { 40.0 + 40.0 * width as f32 }), ("Value", 200.0)] {
                    if w > 0.0 {
                        ui.add_sized([w, row_h], egui::Label::new(RichText::new(h).weak()));
                    }
                }
            });
            egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, rows.len(), |ui, range| {
                for r in range {
                    let k = rows[r];
                    let addr = c.address as usize + k;
                    if addr > 65535 {
                        break;
                    }
                    ui.horizontal(|ui| {
                        ui.add_sized([70.0, row_h], egui::Label::new(RichText::new(format!("{addr}")).monospace()));
                        ui.add_sized([70.0, row_h], egui::Label::new(RichText::new(c.table.number(addr as u16)).monospace().weak()));
                        if c.table.bits() {
                            let v = fresh.then(|| b.values.get(k).copied()).flatten();
                            let (t, col) = match v {
                                Some(1) => ("ON (1)", Color32::from_rgb(60, 170, 80)),
                                Some(_) => ("OFF (0)", ui.visuals().text_color()),
                                None => ("—", ui.visuals().weak_text_color()),
                            };
                            ui.add_sized([90.0, row_h], egui::Label::new(RichText::new(t).monospace().color(col)));
                            if c.table == Table::Coils && v.is_some() && ui.small_button("toggle").on_hover_text("Write the opposite value (FC 5)").clicked() {
                                toggle = Some((addr as u16, v != Some(1)));
                            }
                        } else {
                            let regs: Option<&[u16]> = fresh.then(|| b.values.get(k..k + width)).flatten();
                            let raw = regs.map(|r| r.iter().map(|w| format!("{w:04X}")).collect::<Vec<_>>().join(" ")).unwrap_or_else(|| "—".into());
                            ui.add_sized([40.0 + 40.0 * width as f32, row_h], egui::Label::new(RichText::new(raw).monospace().weak()));
                            let shown = regs.map(|r| values::show(r, c.format, c.order)).unwrap_or_else(|| "—".into());
                            ui.add_sized([200.0, row_h], egui::Label::new(RichText::new(&shown).monospace()).halign(egui::Align::Min));
                            if c.table == Table::HoldingRegisters && ui.small_button("✏").on_hover_text("Put this value in the Write panel").clicked() {
                                edit = Some((addr as u16, if regs.is_some() { shown } else { String::new() }));
                            }
                        }
                    });
                }
            });
        }
        if read_now {
            self.read_block(i);
        }
        if let Some((addr, text)) = edit {
            let c = &self.blocks[i].cfg;
            self.cfg.write = WriteCfg { coils: false, address: addr, text, format: c.format, order: c.order, always_multiple: self.cfg.write.always_multiple };
        }
        if let Some((addr, on)) = toggle {
            let id = self.blocks[i].id;
            self.request(proto::write_coil(addr, on), Purpose::Write { what: format!("coil {addr}"), read_back: Some(id) }, None, None);
        }
    }

    fn write_ui(&mut self, ui: &mut egui::Ui) {
        let up = self.link != Link::Off;
        let w = &mut self.cfg.write;
        let mut enter = false;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut w.coils, false, "Holding registers");
            ui.selectable_value(&mut w.coils, true, "Coils");
        });
        egui::Grid::new("write_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label("Address");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut w.address).range(0..=65535));
                let t = if w.coils { Table::Coils } else { Table::HoldingRegisters };
                ui.label(RichText::new(t.number(w.address)).monospace().weak());
            });
            ui.end_row();
            if !w.coils {
                ui.label("Type");
                egui::ComboBox::from_id_salt("w_format").width(150.0).selected_text(w.format.label()).show_ui(ui, |ui| {
                    for f in Format::ALL {
                        ui.selectable_value(&mut w.format, f, f.label());
                    }
                });
                ui.end_row();
                ui.label("Order");
                egui::ComboBox::from_id_salt("w_order").width(150.0).selected_text(w.order.label()).show_ui(ui, |ui| {
                    for o in Order::ALL {
                        ui.selectable_value(&mut w.order, o, o.label());
                    }
                });
                ui.end_row();
            }
            ui.label("Value(s)");
            let hint = if w.coils { "1 0 1, or TRUE FALSE" } else if w.format == Format::Ascii { "text" } else { "12.5  or  1 2 3  or  16#FF" };
            let r = ui.add(TextEdit::singleline(&mut w.text).desired_width(170.0).hint_text(hint));
            enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.end_row();
        });
        ui.checkbox(&mut w.always_multiple, "Always FC 15/16").on_hover_text("Use the multiple-write functions even for one value (some devices only take those)");
        let n_text = if w.coils {
            values::parse_bits(&w.text).map(|b| if b.len() == 1 && !w.always_multiple { "FC 5".to_string() } else { format!("FC 15, {} coil(s)", b.len()) })
        } else {
            values::encode_list(&w.text, w.format, w.order).map(|r| {
                let hex: Vec<String> = r.iter().take(8).map(|w| format!("{w:04X}")).collect();
                let f = if r.len() == 1 && !w.always_multiple { "FC 6".to_string() } else { format!("FC 16, {} register(s)", r.len()) };
                format!("{f}: {}{}", hex.join(" "), if r.len() > 8 { " …" } else { "" })
            })
        };
        ui.horizontal(|ui| {
            let ok = n_text.is_ok();
            if ui.add_enabled(up && ok, egui::Button::new("⬆ Write")).clicked() || (enter && up && ok) {
                self.send_write();
            }
            match &n_text {
                Ok(t) => ui.label(RichText::new(t).monospace().weak()),
                Err(e) if !self.cfg.write.text.trim().is_empty() => ui.label(RichText::new(e).color(Color32::from_rgb(210, 80, 60))),
                Err(_) => ui.label(""),
            };
        });
        match &self.write_result {
            Some(Ok(m)) => {
                ui.label(RichText::new(format!("✔ {m}")).color(Color32::from_rgb(60, 170, 80)));
            }
            Some(Err(m)) => {
                ui.label(RichText::new(format!("✖ {m}")).color(Color32::from_rgb(210, 80, 60)));
            }
            None => {}
        }
        ui.add_space(6.0);
    }

    fn scan_ui(&mut self, ui: &mut egui::Ui) {
        let up = self.link != Link::Off;
        let running = self.run.as_ref().is_some_and(|r| !r.queue.is_empty() || r.waiting.is_some()) && !self.run.as_ref().is_some_and(|r| r.stopped);
        let s = &mut self.scan;
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.kind, ScanKind::Addresses, "Readable addresses");
                ui.selectable_value(&mut s.kind, ScanKind::Units, "Unit IDs");
            });
            egui::Grid::new("scan_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Table");
                egui::ComboBox::from_id_salt("scan_table").width(190.0).selected_text(s.table.label()).show_ui(ui, |ui| {
                    for t in Table::ALL {
                        ui.selectable_value(&mut s.table, t, t.label());
                    }
                });
                ui.end_row();
                match s.kind {
                    ScanKind::Addresses => {
                        ui.label("From / to");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut s.from).range(0..=65535));
                            ui.label("…");
                            ui.add(egui::DragValue::new(&mut s.to).range(0..=65535));
                        });
                        ui.end_row();
                        ui.label("Per request");
                        ui.add(egui::DragValue::new(&mut s.chunk).range(1..=s.table.max_read())).on_hover_text("A request that fails with exception 2 or 3 is tried again address by address");
                        ui.end_row();
                    }
                    ScanKind::Units => {
                        ui.label("Units");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut s.unit_from).range(0..=255));
                            ui.label("…");
                            ui.add(egui::DragValue::new(&mut s.unit_to).range(0..=255));
                        });
                        ui.end_row();
                        ui.label("Read address");
                        ui.add(egui::DragValue::new(&mut s.address).range(0..=65535));
                        ui.end_row();
                        ui.label("Wait");
                        ui.add(egui::DragValue::new(&mut s.timeout_ms).range(50..=10000).suffix(" ms"));
                        ui.end_row();
                    }
                }
            });
        });
        if self.scan.kind == ScanKind::Units {
            ui.label(RichText::new("Units that answer, even with an exception, are listed. A device that isn't a gateway often answers every unit ID.").weak().small());
        }
        ui.horizontal(|ui| {
            if running {
                if ui.button("⏹ Stop").clicked()
                    && let Some(r) = &mut self.run
                {
                    r.stopped = true;
                    r.queue.clear();
                }
            } else if ui.add_enabled(up, egui::Button::new("▶ Start scan")).clicked() {
                self.start_scan();
            }
            if let Some(r) = &self.run {
                let p = r.done as f32 / r.total as f32;
                ui.add(egui::ProgressBar::new(p.min(1.0)).desired_width(130.0).text(format!("{:.0}%", p.min(1.0) * 100.0)));
            }
        });
        if let Some(r) = &self.run {
            let lines = findings(r);
            if lines.is_empty() {
                ui.label(RichText::new(if running { "nothing found yet" } else { "nothing found" }).weak());
            }
            egui::ScrollArea::vertical().id_salt("scan_results").max_height(220.0).show(ui, |ui| {
                for (text, ok) in lines {
                    let c = if ok { Color32::from_rgb(60, 170, 80) } else { ui.visuals().weak_text_color() };
                    ui.label(RichText::new(text).monospace().color(c));
                }
            });
            if !running && !r.found.is_empty() && r.kind == ScanKind::Addresses && ui.small_button("📋 Copy results").clicked() {
                let text: Vec<String> = findings(r).into_iter().map(|(t, _)| t).collect();
                ui.ctx().copy_text(text.join("\n"));
            }
        }
    }

    fn log_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.strong("Traffic");
            let s = &self.stats;
            let answered = (s.ok + s.exceptions).max(1);
            let avg = s.total_ms / answered as f64;
            let short = format!(
                "{} req · {} OK · {} exc · {} failed · avg {:.1} ms · max {:.1} ms",
                s.requests, s.ok, s.exceptions, s.failed, avg, s.max_ms
            );
            let long = format!(
                "{} request(s), {} answered OK, {} exception(s), {} with no answer or failed\nresponse time: average {:.1} ms, longest {:.1} ms",
                s.requests, s.ok, s.exceptions, s.failed, avg, s.max_ms
            );
            // The buttons first, from the right; the counts get what is left and are cut short
            // with … rather than drawn under the buttons
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Reset counts").clicked() {
                    self.stats = Stats::default();
                }
                self.log.buttons(ui, "modbus-traffic.txt");
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(short).weak()).truncate()).on_hover_text(long);
                });
            });
        });
        self.log.ui(ui);
    }
}

/// A small button showing two overlapping pages, drawn rather than taken from a font:
/// no font has a copy symbol on every system (on a Mac the colour emoji page was cut off).
fn copy_button(ui: &mut egui::Ui) -> egui::Response {
    let response = ui.add(egui::Button::new("\u{2007}\u{2007}").small());
    if ui.is_rect_visible(response.rect) {
        let color = ui.style().interact(&response).fg_stroke.color;
        let stroke = egui::Stroke::new(1.2, color);
        let c = response.rect.center();
        let h = (response.rect.height() - 6.0).clamp(7.0, 11.0);
        let size = egui::vec2(h * 0.75, h);
        let back = egui::Rect::from_center_size(c + egui::vec2(-1.75, -1.75), size);
        let front = egui::Rect::from_center_size(c + egui::vec2(1.75, 1.75), size);
        let painter = ui.painter();
        painter.rect_stroke(back, 1.0, stroke, egui::StrokeKind::Middle);
        // The front page hides the back one where they overlap
        painter.rect_filled(front, 1.0, ui.style().interact(&response).weak_bg_fill);
        painter.rect_stroke(front, 1.0, stroke, egui::StrokeKind::Middle);
    }
    response
}

/// Scan findings merged into ranges, as lines (and whether they are good news).
fn findings(r: &ScanRun) -> Vec<(String, bool)> {
    let mut f = r.found.clone();
    f.sort_by_key(|x| x.from);
    match r.kind {
        ScanKind::Units => f
            .iter()
            .map(|x| match &x.result {
                Ok(()) => (format!("unit {:>3}: answers", x.from), true),
                Err(e) => (format!("unit {:>3}: {e}", x.from), true),
            })
            .collect(),
        ScanKind::Addresses => {
            let mut merged: Vec<Finding> = Vec::new();
            for x in f {
                if let Some(last) = merged.last_mut()
                    && last.from + last.count == x.from
                    && last.result == x.result
                {
                    last.count += x.count;
                    continue;
                }
                merged.push(x);
            }
            merged
                .iter()
                .map(|x| {
                    let a = x.from as u16;
                    let b = (x.from + x.count - 1) as u16;
                    let range = if x.count == 1 { format!("{a} ({})", r.table.number(a)) } else { format!("{a}…{b} ({}…{})", r.table.number(a), r.table.number(b)) };
                    match &x.result {
                        Ok(()) => (format!("{range}: readable"), true),
                        Err(e) => (format!("{range}: {e}"), false),
                    }
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_vm::layout::{DB_START, M_START, Q_START};
    use plc_vm::modbus::ModbusServer;
    use std::sync::{Arc, Mutex};

    /// PLC memory shared with the server's threads; the bool is RUN.
    #[derive(Clone)]
    struct TestPlc(Arc<Mutex<(Vec<u8>, bool)>>);

    impl plc_modbus::Plc for TestPlc {
        fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut [u8], bool) -> R + Send + 'static) -> Option<R> {
            let mut g = self.0.lock().ok()?;
            let (mem, running) = &mut *g;
            Some(f(mem, *running))
        }
    }

    const SERVER: u32 = M_START + 512;

    fn start(plc: &TestPlc, port: u16) -> plc_modbus::Server {
        // 8 holding registers from DB_START, a Real at registers 2-3.
        let cfg = ModbusServer { addr: 8 * SERVER, port, hold: (DB_START, 16), high_first: true, spans: vec![(2, 2)] };
        plc_modbus::Server::start("127.0.0.1", port, cfg, plc.clone()).unwrap()
    }

    fn frame(ctx: &egui::Context, tab: &mut ModbusTab) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| tab.ui(ui));
        out.textures_delta.clear();
    }

    fn until(ctx: &egui::Context, tab: &mut ModbusTab, what: &str, ok: impl Fn(&ModbusTab) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            frame(ctx, tab);
            if ok(tab) {
                return;
            }
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn scan_finished(t: &ModbusTab) -> bool {
        t.run.as_ref().is_some_and(|r| r.queue.is_empty() && r.waiting.is_none())
    }

    #[test]
    fn against_a_server() {
        let plc = TestPlc(Arc::new(Mutex::new((vec![0u8; (DB_START + 64) as usize], true))));
        let server = start(&plc, 0);
        let port = server.port();
        {
            let mut g = plc.0.lock().unwrap();
            let mem = &mut g.0;
            mem[SERVER as usize] = 1; // Enable
            mem[DB_START as usize..DB_START as usize + 2].copy_from_slice(&1234u16.to_le_bytes());
            mem[(DB_START + 4) as usize..(DB_START + 8) as usize].copy_from_slice(&2.5f32.to_le_bytes());
        }
        let ctx = egui::Context::default();
        let blocks = vec![
            BlockCfg { table: Table::HoldingRegisters, address: 0, count: 8, interval_ms: 20, format: Format::Unsigned, ..Default::default() },
            BlockCfg { table: Table::Coils, address: 0, count: 8, interval_ms: 20, ..Default::default() },
        ];
        let mut tab = ModbusTab::new(&ctx, Settings { host: "127.0.0.1".into(), port, timeout_ms: 500, blocks, ..Default::default() });
        frame(&ctx, &mut tab);
        tab.connect();

        // Polling: the registers, the Real high word first.
        until(&ctx, &mut tab, "the registers", |t| t.blocks[0].values.first() == Some(&1234));
        assert!(matches!(tab.link, Link::Up(_)));
        assert_eq!(values::show(&tab.blocks[0].values[2..4], Format::F32, Order::Abcd), "2.5");

        // Writes: a Real (FC 16), an Int (FC 6), three coils (FC 15).
        let write = |tab: &mut ModbusTab, w: WriteCfg| {
            tab.cfg.write = w;
            tab.write_result = None;
            tab.send_write();
        };
        write(&mut tab, WriteCfg { address: 2, text: "12.5".into(), format: Format::F32, ..Default::default() });
        until(&ctx, &mut tab, "the Real", |t| t.write_result.is_some());
        assert!(matches!(&tab.write_result, Some(Ok(m)) if m.starts_with("2 register(s) from 2: OK")), "{:?}", tab.write_result);
        write(&mut tab, WriteCfg { address: 0, text: "-5".into(), format: Format::Signed, ..Default::default() });
        until(&ctx, &mut tab, "the Int", |t| t.write_result.is_some());
        assert!(matches!(&tab.write_result, Some(Ok(m)) if m.starts_with("register 0: OK")), "{:?}", tab.write_result);
        write(&mut tab, WriteCfg { coils: true, address: 1, text: "1 0 1".into(), ..Default::default() });
        until(&ctx, &mut tab, "the coils", |t| t.write_result.is_some());
        {
            let g = plc.0.lock().unwrap();
            let mem = &g.0;
            assert_eq!(f32::from_le_bytes(mem[(DB_START + 4) as usize..(DB_START + 8) as usize].try_into().unwrap()), 12.5);
            assert_eq!(i16::from_le_bytes([mem[DB_START as usize], mem[DB_START as usize + 1]]), -5);
            assert_eq!(mem[Q_START as usize], 0b1010);
        }
        until(&ctx, &mut tab, "the coils polled", |t| t.blocks[1].values.get(..4) == Some(&[0, 1, 0, 1][..]));
        until(&ctx, &mut tab, "the new Real polled", |t| values::show(&t.blocks[0].values[2..4], Format::F32, Order::Abcd) == "12.5");

        // Scans: readable addresses (a chunk half past the end is split), unit IDs.
        tab.scan = ScanCfg { kind: ScanKind::Addresses, from: 0, to: 20, chunk: 5, ..Default::default() };
        tab.start_scan();
        until(&ctx, &mut tab, "the address scan", scan_finished);
        let lines: Vec<String> = findings(tab.run.as_ref().unwrap()).into_iter().map(|l| l.0).collect();
        assert_eq!(lines, ["0…7 (40001…40008): readable", "8…20 (40009…40021): exception 2: illegal data address"]);
        tab.scan = ScanCfg { kind: ScanKind::Units, unit_from: 1, unit_to: 3, ..Default::default() };
        tab.start_scan();
        until(&ctx, &mut tab, "the unit scan", scan_finished);
        assert_eq!(findings(tab.run.as_ref().unwrap()).len(), 3);

        // In STOP writes are refused with exception 6.
        plc.0.lock().unwrap().1 = false;
        write(&mut tab, WriteCfg { address: 0, text: "1".into(), ..Default::default() });
        until(&ctx, &mut tab, "the refusal", |t| t.write_result.is_some());
        assert!(matches!(&tab.write_result, Some(Err(m)) if m.contains("exception 6")), "{:?}", tab.write_result);
        assert!(tab.stats.exceptions >= 1 && tab.stats.ok >= 5, "{} {}", tab.stats.ok, tab.stats.exceptions);
        assert!(tab.log.lines_len() > 10);

        // The server goes away, then comes back on the same port: polling resumes.
        drop(server);
        until(&ctx, &mut tab, "the error", |t| matches!(t.link, Link::Down(_)) && matches!(t.blocks[0].result, Some(Err(_))));
        let _server = start(&plc, port);
        until(&ctx, &mut tab, "the reconnect", |t| matches!(t.link, Link::Up(_)) && matches!(t.blocks[0].result, Some(Ok(_))));

        tab.disconnect();
        frame(&ctx, &mut tab);
        assert_eq!(tab.link, Link::Off);
        assert_eq!(tab.settings().blocks.len(), 2);
    }
}

/// Against a real device, when COMMTEST_MB_HOST is set (read only):
/// COMMTEST_MB_HOST=10.0.0.96 cargo test -p plc-commtest live_ -- --nocapture
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    fn live_modbus_device() {
        let Ok(host) = std::env::var("COMMTEST_MB_HOST") else { return };
        let ctx = egui::Context::default();
        let blocks = vec![
            BlockCfg { table: Table::HoldingRegisters, address: 0, count: 16, interval_ms: 100, format: Format::Signed, ..Default::default() },
            BlockCfg { table: Table::Coils, address: 0, count: 8, interval_ms: 100, ..Default::default() },
        ];
        let mut tab = ModbusTab::new(&ctx, Settings { host, port: 502, timeout_ms: 1000, blocks, ..Default::default() });
        let step = |tab: &mut ModbusTab, what: &str, ok: &dyn Fn(&ModbusTab) -> bool| {
            let end = Instant::now() + Duration::from_secs(30);
            while !ok(tab) {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| tab.ui(ui));
                out.textures_delta.clear();
                assert!(Instant::now() < end, "timed out: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("ok: {what}");
        };
        tab.connect();
        step(&mut tab, "both blocks polled 20 times", &|t| t.blocks.iter().all(|b| b.polls >= 20 && matches!(b.result, Some(Ok(_)))));
        let v = &tab.blocks[0].values;
        println!("   holding 0..15: {v:?}");
        println!("   as Real ABCD at 4: {}, at 6: {}", values::show(&v[4..6], Format::F32, Order::Abcd), values::show(&v[6..8], Format::F32, Order::Abcd));
        println!("   DInt at 2: {}", values::show(&v[2..4], Format::I32, Order::Abcd));
        println!("   coils 0..7: {:?}", tab.blocks[1].values);
        tab.scan = ScanCfg { kind: ScanKind::Addresses, table: Table::Coils, from: 2040, to: 2060, chunk: 10, ..Default::default() };
        tab.start_scan();
        step(&mut tab, "coil scan past the end", &|t| t.run.as_ref().is_some_and(|r| r.queue.is_empty() && r.waiting.is_none()));
        for (l, _) in findings(tab.run.as_ref().unwrap()) {
            println!("   {l}");
        }
        let s = &tab.stats;
        println!("   {} requests, {} OK, {} exceptions, {} failed, avg {:.2} ms, max {:.2} ms", s.requests, s.ok, s.exceptions, s.failed, s.total_ms / (s.ok + s.exceptions).max(1) as f64, s.max_ms);
        tab.disconnect();
    }
}
