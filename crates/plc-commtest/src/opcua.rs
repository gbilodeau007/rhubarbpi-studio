//! The OPC UA tab: endpoints, a session with any security and login, a browse tree,
//! a node's attributes, reads, writes, and a watch list on a subscription.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use egui::{Color32, RichText, TextEdit};
use pi_opcua::client::{self as ua, ConnectOptions, Connection, SecurityMode};
use pi_opcua::opcua::client::{DataChangeCallback, MonitoredItem};
use pi_opcua::opcua::types::{
    AttributeId, DataValue, MessageSecurityMode, MonitoredItemCreateRequest, NodeClass, NodeId, ObjectId, ReadValueId, StatusCode, TimestampsToReturn, Variant, VariableId,
};
use pi_opcua::plc_types::{PlcType, format_variant};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::log::Log;

// ---- Settings ---------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub url: String,
    /// "None", "Sign" or "SignAndEncrypt".
    pub mode: String,
    /// Empty: the strongest the server offers.
    pub policy: String,
    pub login: bool,
    /// The user name (the password is never saved).
    pub user: String,
    pub trust_any: bool,
    pub timeout_ms: u32,
    pub interval_ms: u32,
    /// Watched node ids, as text.
    pub watch: Vec<String>,
    /// Their names, in the same order.
    pub watch_names: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            url: "opc.tcp://127.0.0.1:4840/".into(),
            mode: "None".into(),
            policy: String::new(),
            login: false,
            user: String::new(),
            trust_any: true,
            timeout_ms: 5000,
            interval_ms: 500,
            watch: Vec::new(),
            watch_names: Vec::new(),
        }
    }
}

const POLICIES: [&str; 5] = ["Basic256Sha256", "Aes128Sha256RsaOaep", "Aes256Sha256RsaPss", "Basic256", "Basic128Rsa15"];
const MODES: [(&str, SecurityMode); 3] = [("None", SecurityMode::None), ("Sign", SecurityMode::Sign), ("SignAndEncrypt", SecurityMode::SignAndEncrypt)];

fn mode_of(s: &str) -> SecurityMode {
    MODES.iter().find(|(n, _)| *n == s).map(|(_, m)| *m).unwrap_or(SecurityMode::None)
}

// ---- Worker -----------------------------------------------------------------------

enum Cmd {
    Endpoints(ConnectOptions),
    Connect(ConnectOptions),
    Disconnect,
    Browse(NodeId),
    Details(NodeId),
    Write { node: NodeId, text: String, ty: Option<PlcType> },
    Watch(NodeId),
    Unwatch(NodeId),
    Interval(u32),
}

#[derive(Clone)]
struct EndpointRow {
    mode: &'static str,
    policy: String,
    text: String,
}

#[derive(Clone)]
struct Child {
    id: NodeId,
    name: String,
    class: NodeClass,
}

#[derive(Clone)]
struct Details {
    id: NodeId,
    browse_name: String,
    display_name: String,
    class: String,
    description: String,
    data_type: String,
    plc_type: Option<PlcType>,
    variable: bool,
    writable: bool,
    value: Option<DataValue>,
    ms: f64,
}

enum Event {
    Endpoints(Result<Vec<EndpointRow>, String>),
    Connected { endpoint: String, namespaces: Vec<String> },
    ConnectFailed(String),
    Lost(String),
    Disconnected,
    Children(NodeId, Result<Vec<Child>, String>),
    Details(NodeId, Result<Details, String>),
    Written(NodeId, Result<String, String>),
    Watching(NodeId, Result<(), String>),
    Change(NodeId, DataValue),
}

fn attr(n: &NodeId, a: AttributeId) -> ReadValueId {
    ReadValueId { node_id: n.clone(), attribute_id: a as u32, ..Default::default() }
}

fn text_of(v: &DataValue) -> String {
    match &v.value {
        Some(Variant::LocalizedText(t)) => t.text.as_ref().to_string(),
        Some(Variant::QualifiedName(q)) => {
            if q.namespace_index == 0 { q.name.as_ref().to_string() } else { format!("{}:{}", q.namespace_index, q.name.as_ref()) }
        }
        Some(Variant::Empty) | None => String::new(),
        Some(v) => format_variant(v),
    }
}

async fn details(c: &Connection, n: &NodeId) -> anyhow::Result<Details> {
    let t0 = Instant::now();
    let ids = [
        attr(n, AttributeId::BrowseName),
        attr(n, AttributeId::DisplayName),
        attr(n, AttributeId::NodeClass),
        attr(n, AttributeId::Description),
        attr(n, AttributeId::DataType),
        attr(n, AttributeId::UserAccessLevel),
        attr(n, AttributeId::Value),
    ];
    let r = c.read_ids(&ids).await?;
    let class_code = match &r[2].value {
        Some(Variant::Int32(c)) => *c,
        _ => 0,
    };
    if r[0].status.is_some_and(|s| !s.is_good()) && class_code == 0 {
        anyhow::bail!("{}", r[0].status.unwrap_or(StatusCode::BadNodeIdUnknown));
    }
    let class = match class_code {
        1 => "Object",
        2 => "Variable",
        4 => "Method",
        8 => "ObjectType",
        16 => "VariableType",
        32 => "ReferenceType",
        64 => "DataType",
        128 => "View",
        _ => "?",
    };
    let variable = class_code == 2;
    let dt = match &r[4].value {
        Some(Variant::NodeId(id)) => Some((**id).clone()),
        _ => None,
    };
    let plc_type = dt.as_ref().and_then(PlcType::from_data_type);
    let mut data_type = match (&plc_type, &dt) {
        (Some(t), _) => t.name().to_string(),
        (None, Some(id)) => id.to_string(),
        (None, None) => String::new(),
    };
    // A data type without a PLC name: show its browse name.
    if plc_type.is_none()
        && let Some(id) = &dt
        && let Ok(v) = c.read_ids(&[attr(id, AttributeId::BrowseName)]).await
        && let Some(v) = v.first()
    {
        let name = text_of(v);
        if !name.is_empty() {
            data_type = format!("{name} ({id})");
        }
    }
    let writable = matches!(&r[5].value, Some(Variant::Byte(level)) if level & 0x02 != 0);
    Ok(Details {
        id: n.clone(),
        browse_name: text_of(&r[0]),
        display_name: text_of(&r[1]),
        class: class.to_string(),
        description: text_of(&r[3]),
        data_type,
        plc_type,
        variable,
        writable,
        value: variable.then(|| r[6].clone()),
        ms: t0.elapsed().as_secs_f64() * 1000.0,
    })
}

struct Sub {
    id: u32,
    items: HashMap<NodeId, u32>,
}

async fn make_subscription(c: &Connection, interval: u32, tx: &Sender<Event>, ctx: &egui::Context) -> anyhow::Result<u32> {
    let (tx, ctx) = (tx.clone(), ctx.clone());
    c.session
        .create_subscription(
            Duration::from_millis(interval.max(10) as u64),
            60,
            10,
            0,
            0,
            true,
            DataChangeCallback::new(move |dv: DataValue, item: &MonitoredItem| {
                let _ = tx.send(Event::Change(item.item_to_monitor().node_id.clone(), dv));
                ctx.request_repaint();
            }),
        )
        .await
        .map_err(|e| anyhow::anyhow!("CreateSubscription failed: {e}"))
}

async fn add_item(c: &Connection, sub: &mut Sub, n: &NodeId, interval: u32) -> Result<(), String> {
    if sub.items.contains_key(n) {
        return Ok(());
    }
    let mut r: MonitoredItemCreateRequest = n.clone().into();
    r.requested_parameters.sampling_interval = interval as f64;
    r.requested_parameters.queue_size = 10;
    let res = c.session.create_monitored_items(sub.id, TimestampsToReturn::Both, vec![r]).await.map_err(|e| format!("CreateMonitoredItems failed: {e}"))?;
    let Some(first) = res.first() else { return Err("no result".into()) };
    if !first.result.status_code.is_good() {
        return Err(first.result.status_code.to_string());
    }
    sub.items.insert(n.clone(), first.result.monitored_item_id);
    Ok(())
}

async fn run(mut rx: UnboundedReceiver<Cmd>, tx: Sender<Event>, ctx: egui::Context) {
    let send = |e: Event| {
        let _ = tx.send(e);
        ctx.request_repaint();
    };
    let mut conn: Option<Connection> = None;
    let mut sub: Option<Sub> = None;
    let mut interval: u32 = 500;
    let mut check = tokio::time::interval(Duration::from_secs(3));
    let state = VariableId::Server_ServerStatus_State;
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Cmd::Endpoints(opts) => {
                        let r = ua::get_endpoints(&opts).await.map(|eps| {
                            eps.iter()
                                .map(|e| EndpointRow {
                                    mode: match e.security_mode {
                                        MessageSecurityMode::Sign => "Sign",
                                        MessageSecurityMode::SignAndEncrypt => "SignAndEncrypt",
                                        _ => "None",
                                    },
                                    policy: ua::policy_name(e.security_policy_uri.as_ref()).to_string(),
                                    text: ua::describe_endpoint(e),
                                })
                                .collect()
                        });
                        send(Event::Endpoints(r.map_err(|e| format!("{e:#}"))));
                    }
                    Cmd::Connect(opts) => {
                        if let Some(c) = conn.take() {
                            c.disconnect().await;
                        }
                        sub = None;
                        match Connection::connect(&opts).await {
                            Ok(c) => {
                                let namespaces = c.namespaces().await.unwrap_or_default();
                                send(Event::Connected { endpoint: ua::describe_endpoint(&c.endpoint), namespaces });
                                conn = Some(c);
                            }
                            Err(e) => send(Event::ConnectFailed(format!("{e:#}"))),
                        }
                    }
                    Cmd::Disconnect => {
                        sub = None;
                        if let Some(c) = conn.take() {
                            c.disconnect().await;
                        }
                        send(Event::Disconnected);
                    }
                    Cmd::Browse(n) => {
                        let r = match &conn {
                            Some(c) => c.browse(&n).await.map(|items| {
                                items.into_iter()
                                    .map(|i| Child { name: if i.display_name.is_empty() { i.browse_name } else { i.display_name }, id: i.node_id, class: i.node_class })
                                    .collect()
                            }).map_err(|e| format!("{e:#}")),
                            None => Err("not connected".into()),
                        };
                        send(Event::Children(n, r));
                    }
                    Cmd::Details(n) => {
                        let r = match &conn {
                            Some(c) => details(c, &n).await.map_err(|e| format!("{e:#}")),
                            None => Err("not connected".into()),
                        };
                        send(Event::Details(n, r));
                    }
                    Cmd::Write { node, text, ty } => {
                        let r = match &conn {
                            Some(c) => {
                                let t0 = Instant::now();
                                match c.write_text(&node, &text, ty).await {
                                    Ok((v, st)) if st.is_good() => Ok(format!("wrote {} ({:.1} ms)", format_variant(&v), t0.elapsed().as_secs_f64() * 1000.0)),
                                    Ok((v, st)) => Err(format!("writing {} refused: {st}", format_variant(&v))),
                                    Err(e) => Err(format!("{e:#}")),
                                }
                            }
                            None => Err("not connected".into()),
                        };
                        send(Event::Written(node, r));
                    }
                    Cmd::Watch(n) => {
                        let r = match &conn {
                            Some(c) => {
                                if sub.is_none() {
                                    match make_subscription(c, interval, &tx, &ctx).await {
                                        Ok(id) => sub = Some(Sub { id, items: HashMap::new() }),
                                        Err(e) => {
                                            send(Event::Watching(n, Err(format!("{e:#}"))));
                                            continue;
                                        }
                                    }
                                }
                                match &mut sub {
                                    Some(s) => add_item(c, s, &n, interval).await,
                                    None => Err("no subscription".into()),
                                }
                            }
                            None => Err("not connected".into()),
                        };
                        send(Event::Watching(n, r));
                    }
                    Cmd::Unwatch(n) => {
                        if let (Some(c), Some(s)) = (&conn, &mut sub)
                            && let Some(item) = s.items.remove(&n)
                        {
                            let _ = c.session.delete_monitored_items(s.id, &[item]).await;
                        }
                    }
                    Cmd::Interval(ms) => {
                        interval = ms.max(10);
                        // A new subscription at the new rate, with the same items.
                        if let (Some(c), Some(old)) = (&conn, sub.take()) {
                            let _ = c.session.delete_subscription(old.id).await;
                            match make_subscription(c, interval, &tx, &ctx).await {
                                Ok(id) => {
                                    let mut s = Sub { id, items: HashMap::new() };
                                    for n in old.items.keys() {
                                        let r = add_item(c, &mut s, n, interval).await;
                                        send(Event::Watching(n.clone(), r));
                                    }
                                    sub = Some(s);
                                }
                                Err(e) => {
                                    for n in old.items.keys() {
                                        send(Event::Watching(n.clone(), Err(format!("{e:#}"))));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ = check.tick(), if conn.is_some() => {
                // The session still answers? (No automatic reconnect: a test tool
                // should show that the link went down.)
                let n: NodeId = state.into();
                let ok = match &conn {
                    Some(c) => tokio::time::timeout(Duration::from_secs(5), c.read_values(&[n])).await.ok().and_then(|r| r.ok()).is_some(),
                    None => true,
                };
                if !ok {
                    sub = None;
                    if let Some(c) = conn.take() {
                        let _ = tokio::time::timeout(Duration::from_secs(2), c.disconnect()).await;
                    }
                    send(Event::Lost("the server stopped answering".into()));
                }
            }
        }
    }
}

// ---- The tab ----------------------------------------------------------------------

#[derive(Clone, PartialEq)]
enum Link {
    Off,
    Connecting,
    Up(String),
    Down(String),
}

enum Kids {
    Loading,
    Loaded(Vec<Child>),
    Failed(String),
}

struct Watch {
    id: NodeId,
    name: String,
    value: Option<DataValue>,
    changes: u64,
    error: Option<String>,
}

pub struct OpcUaTab {
    pub cfg: Settings,
    password: String,
    tx: UnboundedSender<Cmd>,
    rx: Receiver<Event>,
    link: Link,
    endpoints: Option<Result<Vec<EndpointRow>, String>>,
    namespaces: Vec<String>,
    kids: HashMap<NodeId, Kids>,
    open: HashSet<NodeId>,
    names: HashMap<NodeId, String>,
    selected: Option<NodeId>,
    details: Option<Result<Details, String>>,
    goto: String,
    write_text: String,
    write_type: Option<PlcType>,
    write_result: Option<Result<String, String>>,
    watch: Vec<Watch>,
    log: Log,
    /// The client certificate's folder.
    pki: std::path::PathBuf,
}

fn pki_dir() -> std::path::PathBuf {
    crate::config_dir().map(|d| d.join("pki-client")).unwrap_or_else(|| "pki-client".into())
}

impl OpcUaTab {
    pub fn new(ctx: &egui::Context, cfg: Settings) -> Self {
        let (tx, worker_rx) = unbounded_channel();
        let (worker_tx, rx) = channel();
        let c = ctx.clone();
        std::thread::Builder::new()
            .name("opcua".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio");
                rt.block_on(run(worker_rx, worker_tx, c));
            })
            .expect("thread");
        let watch = cfg
            .watch
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let id = ua::parse_node_id(t, 2).ok()?;
                let name = cfg.watch_names.get(i).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| id.to_string());
                Some(Watch { name, id, value: None, changes: 0, error: None })
            })
            .collect();
        let _ = tx.send(Cmd::Interval(cfg.interval_ms));
        OpcUaTab {
            cfg,
            password: String::new(),
            tx,
            rx,
            link: Link::Off,
            endpoints: None,
            namespaces: Vec::new(),
            kids: HashMap::new(),
            open: HashSet::new(),
            names: HashMap::new(),
            selected: None,
            details: None,
            goto: String::new(),
            write_text: String::new(),
            write_type: None,
            write_result: None,
            watch,
            log: Log::new(false),
            pki: pki_dir(),
        }
    }

    pub fn settings(&self) -> Settings {
        let mut s = self.cfg.clone();
        s.watch = self.watch.iter().map(|w| w.id.to_string()).collect();
        s.watch_names = self.watch.iter().map(|w| w.name.clone()).collect();
        s
    }

    fn options(&self) -> ConnectOptions {
        let mut o = ConnectOptions::new(self.cfg.url.trim());
        o.mode = mode_of(&self.cfg.mode);
        o.policy = (!self.cfg.policy.is_empty()).then(|| self.cfg.policy.clone());
        o.user = (self.cfg.login && !self.cfg.user.trim().is_empty()).then(|| (self.cfg.user.trim().to_string(), self.password.clone()));
        o.pki_dir = self.pki.clone();
        o.trust_server = self.cfg.trust_any;
        o.timeout = Duration::from_millis(self.cfg.timeout_ms.max(500) as u64);
        o
    }

    fn up(&self) -> bool {
        matches!(self.link, Link::Up(_))
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    fn select(&mut self, id: NodeId) {
        self.selected = Some(id.clone());
        self.details = None;
        self.write_result = None;
        self.write_type = None;
        self.send(Cmd::Details(id));
    }

    fn add_watch(&mut self, id: NodeId, name: String) {
        if self.watch.iter().any(|w| w.id == id) {
            return;
        }
        self.watch.push(Watch { id: id.clone(), name, value: None, changes: 0, error: None });
        if self.up() {
            self.send(Cmd::Watch(id));
        }
    }

    fn tick(&mut self) {
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Event::Endpoints(r) => {
                    match &r {
                        Ok(v) => self.log.info(format!("{} endpoint(s) at {}", v.len(), self.cfg.url.trim())),
                        Err(e) => self.log.error(format!("endpoints: {e}")),
                    }
                    self.endpoints = Some(r);
                }
                Event::Connected { endpoint, namespaces } => {
                    self.log.info(format!("session open: {}", endpoint.split_whitespace().collect::<Vec<_>>().join(" ")));
                    self.link = Link::Up(endpoint);
                    self.namespaces = namespaces;
                    self.kids.clear();
                    let root: NodeId = ObjectId::ObjectsFolder.into();
                    self.open.insert(root.clone());
                    self.kids.insert(root.clone(), Kids::Loading);
                    self.send(Cmd::Browse(root));
                    for w in &mut self.watch {
                        w.error = None;
                        let _ = self.tx.send(Cmd::Watch(w.id.clone()));
                    }
                    if let Some(id) = self.selected.clone() {
                        self.send(Cmd::Details(id));
                    }
                }
                Event::ConnectFailed(m) => {
                    self.log.error(format!("cannot connect: {m}"));
                    self.link = Link::Down(m);
                }
                Event::Lost(m) => {
                    self.log.error(format!("connection lost: {m}"));
                    self.link = Link::Down(format!("connection lost: {m}"));
                }
                Event::Disconnected => {
                    self.log.info("disconnected");
                    self.link = Link::Off;
                }
                Event::Children(n, r) => {
                    if let Ok(v) = &r {
                        for c in v {
                            self.names.insert(c.id.clone(), c.name.clone());
                        }
                    } else if let Err(e) = &r {
                        self.log.error(format!("browse {n}: {e}"));
                    }
                    self.kids.insert(n, r.map(Kids::Loaded).unwrap_or_else(Kids::Failed));
                }
                Event::Details(n, r) => {
                    if self.selected.as_ref() == Some(&n) {
                        if let Ok(d) = &r {
                            if !d.display_name.is_empty() {
                                self.names.insert(n.clone(), d.display_name.clone());
                            }
                            if let Some(v) = &d.value {
                                self.log.info(format!("read {n} = {} ({:.1} ms)", ua::ShowValue(v), d.ms));
                            }
                        } else if let Err(e) = &r {
                            self.log.error(format!("read {n}: {e}"));
                        }
                        self.details = Some(r);
                    }
                }
                Event::Written(n, r) => {
                    match &r {
                        Ok(m) => self.log.info(format!("{n}: {m}")),
                        Err(m) => self.log.error(format!("{n}: {m}")),
                    }
                    self.write_result = Some(r);
                    if self.selected.as_ref() == Some(&n) {
                        self.send(Cmd::Details(n));
                    }
                }
                Event::Watching(n, r) => {
                    if let Some(w) = self.watch.iter_mut().find(|w| w.id == n) {
                        if let Err(e) = &r {
                            self.log.error(format!("watch {n}: {e}"));
                        }
                        w.error = r.err();
                    }
                }
                Event::Change(n, dv) => {
                    if let Some(w) = self.watch.iter_mut().find(|w| w.id == n) {
                        w.value = Some(dv);
                        w.changes += 1;
                    }
                }
            }
        }
    }

    // ---- UI ----

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.tick();
        egui::Panel::top("ua_connection").show(ui, |ui| self.connection_bar(ui));
        egui::Panel::bottom("ua_log").resizable(true).default_size(170.0).min_size(70.0).show(ui, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.strong("Log");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.log.buttons(ui, "opcua-log.txt"));
            });
            self.log.ui(ui);
        });
        egui::Panel::left("ua_tree").resizable(true).default_size(320.0).min_size(200.0).show(ui, |ui| self.tree_ui(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("ua_main").show(ui, |ui| {
                self.details_ui(ui);
                ui.add_space(10.0);
                self.watch_ui(ui);
                ui.add_space(10.0);
                egui::CollapsingHeader::new(format!("Namespaces ({})", self.namespaces.len())).show(ui, |ui| {
                    for (i, n) in self.namespaces.iter().enumerate() {
                        ui.label(RichText::new(format!("ns={i}  {n}")).monospace());
                    }
                });
            });
        });
    }

    fn connection_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let off = matches!(self.link, Link::Off | Link::Down(_));
        ui.horizontal_wrapped(|ui| {
            ui.label("Server");
            ui.add_enabled(off, TextEdit::singleline(&mut self.cfg.url).desired_width(260.0).hint_text("opc.tcp://192.168.0.10:4840/"));
            if ui.add_enabled(off, egui::Button::new("Endpoints")).on_hover_text("Ask the server which security modes, policies and logins it offers").clicked() {
                self.endpoints = None;
                self.log.info(format!("GetEndpoints {}", self.cfg.url.trim()));
                self.send(Cmd::Endpoints(self.options()));
            }
            ui.separator();
            ui.add_enabled_ui(off, |ui| {
                ui.label("Security");
                egui::ComboBox::from_id_salt("ua_mode").width(120.0).selected_text(self.cfg.mode.clone()).show_ui(ui, |ui| {
                    for (n, _) in MODES {
                        ui.selectable_value(&mut self.cfg.mode, n.to_string(), n);
                    }
                });
                if self.cfg.mode != "None" {
                    let shown = if self.cfg.policy.is_empty() { "strongest offered".to_string() } else { self.cfg.policy.clone() };
                    egui::ComboBox::from_id_salt("ua_policy").width(170.0).selected_text(shown).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.cfg.policy, String::new(), "strongest offered");
                        for p in POLICIES {
                            ui.selectable_value(&mut self.cfg.policy, p.to_string(), p);
                        }
                    });
                }
                ui.separator();
                ui.checkbox(&mut self.cfg.login, "Login");
                if self.cfg.login {
                    ui.add(TextEdit::singleline(&mut self.cfg.user).desired_width(90.0).hint_text("user"));
                    ui.add(TextEdit::singleline(&mut self.password).password(true).desired_width(90.0).hint_text("password"))
                        .on_hover_text("Not saved: typed again each time the tool starts");
                }
                ui.checkbox(&mut self.cfg.trust_any, "Trust any certificate").on_hover_text(
                    "On: accept the server's certificate without checks (usual when testing PLCs). Off: only certificates in the trusted folder, with host name and dates checked.",
                );
            });
            ui.separator();
            if off {
                if ui.button("🔌 Connect").clicked() {
                    self.link = Link::Connecting;
                    self.log.info(format!("connecting to {} ({})", self.cfg.url.trim(), self.cfg.mode));
                    self.send(Cmd::Connect(self.options()));
                }
            } else if ui.button("⏹ Disconnect").clicked() {
                self.send(Cmd::Disconnect);
            }
            let (text, color) = match &self.link {
                Link::Off => ("not connected".to_string(), ui.visuals().weak_text_color()),
                Link::Connecting => ("connecting…".to_string(), ui.visuals().text_color()),
                Link::Up(_) => ("● connected".to_string(), Color32::from_rgb(60, 170, 80)),
                Link::Down(m) => (format!("● {}", first_line(m)), Color32::from_rgb(210, 80, 60)),
            };
            let r = ui.label(RichText::new(text).color(color));
            if let Link::Up(e) | Link::Down(e) = &self.link {
                r.on_hover_text(e);
            }
        });
        match self.endpoints.clone() {
            Some(Ok(rows)) => {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Endpoints offered:").strong());
                    if ui.small_button("hide").clicked() {
                        self.endpoints = None;
                    }
                });
                for r in rows {
                    ui.horizontal(|ui| {
                        if ui.small_button("Use").on_hover_text("Set the security mode and policy to this endpoint's").clicked() {
                            self.cfg.mode = r.mode.to_string();
                            self.cfg.policy = if r.mode == "None" { String::new() } else { r.policy.clone() };
                        }
                        ui.label(RichText::new(&r.text).monospace().size(11.5));
                    });
                }
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("Endpoints: {e}")).color(Color32::from_rgb(210, 80, 60)));
            }
            None => {}
        }
        ui.add_space(2.0);
    }

    fn tree_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong("Browse");
            if ui.add_enabled(self.up(), egui::Button::new("⟳").small()).on_hover_text("Browse again").clicked() {
                let open: Vec<NodeId> = self.open.iter().cloned().collect();
                self.kids.clear();
                for n in open {
                    self.kids.insert(n.clone(), Kids::Loading);
                    self.send(Cmd::Browse(n));
                }
            }
        });
        ui.horizontal(|ui| {
            let r = ui.add(TextEdit::singleline(&mut self.goto).desired_width(200.0).hint_text("ns=2;s=Tags.Speed"));
            let go = ui.add_enabled(self.up(), egui::Button::new("Go")).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if go {
                match ua::parse_node_id(self.goto.trim(), 2) {
                    Ok(id) => self.select(id),
                    Err(e) => self.log.error(format!("{e:#}")),
                }
            }
        })
        .response
        .on_hover_text("Open a node by its id: ns=2;s=Name, ns=3;i=1001, i=2258 …");
        ui.separator();
        if !self.up() {
            ui.label(RichText::new("Connect to browse the server.").weak());
            return;
        }
        let root: NodeId = ObjectId::ObjectsFolder.into();
        let mut actions = Vec::new();
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            self.node_row(ui, &root, "Objects", NodeClass::Object, 0, &mut actions);
        });
        for a in actions {
            match a {
                TreeAction::Toggle(id) => {
                    if !self.open.remove(&id) {
                        self.open.insert(id.clone());
                        if !matches!(self.kids.get(&id), Some(Kids::Loaded(_))) {
                            self.kids.insert(id.clone(), Kids::Loading);
                            self.send(Cmd::Browse(id));
                        }
                    }
                }
                TreeAction::Select(id) => self.select(id),
                TreeAction::Watch(id, name) => self.add_watch(id, name),
            }
        }
    }

    fn node_row(&self, ui: &mut egui::Ui, id: &NodeId, name: &str, class: NodeClass, depth: usize, actions: &mut Vec<TreeAction>) {
        let open = self.open.contains(id);
        let leaf = matches!(class, NodeClass::Variable | NodeClass::Method) && !open;
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * 14.0);
            if depth < 24 && !matches!(class, NodeClass::Method) {
                if ui.add(egui::Button::new(if open { "⏷" } else { "⏵" }).small().frame(false)).clicked() {
                    actions.push(TreeAction::Toggle(id.clone()));
                }
            } else {
                ui.add_space(14.0);
            }
            let icon = match class {
                NodeClass::Object => "📁",
                NodeClass::Variable => "🔢",
                NodeClass::Method => "⚙",
                _ => "•",
            };
            let sel = self.selected.as_ref() == Some(id);
            let r = ui.selectable_label(sel, format!("{icon} {name}"));
            if r.clicked() {
                actions.push(TreeAction::Select(id.clone()));
            }
            r.on_hover_text(id.to_string());
            if class == NodeClass::Variable && ui.small_button("👁").on_hover_text("Watch (subscribe to changes)").clicked() {
                actions.push(TreeAction::Watch(id.clone(), name.to_string()));
            }
            let _ = leaf;
        });
        if !open {
            return;
        }
        match self.kids.get(id) {
            Some(Kids::Loaded(v)) => {
                if v.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(depth as f32 * 14.0 + 30.0);
                        ui.label(RichText::new("(empty)").weak());
                    });
                }
                for c in v {
                    self.node_row(ui, &c.id, &c.name, c.class, depth + 1, actions);
                }
            }
            Some(Kids::Failed(e)) => {
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * 14.0 + 30.0);
                    ui.label(RichText::new(e).color(Color32::from_rgb(210, 80, 60)));
                });
            }
            Some(Kids::Loading) | None => {
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * 14.0 + 30.0);
                    ui.spinner();
                });
            }
        }
    }

    fn details_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Node");
        let Some(sel) = self.selected.clone() else {
            ui.label(RichText::new("Pick a node in the tree (or type its id above the tree).").weak());
            return;
        };
        let d = match &self.details {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(sel.to_string());
                });
                return;
            }
            Some(Err(e)) => {
                ui.label(RichText::new(sel.to_string()).monospace());
                ui.label(RichText::new(e).color(Color32::from_rgb(210, 80, 60)));
                return;
            }
            Some(Ok(d)) => d.clone(),
        };
        egui::Grid::new("ua_details").num_columns(2).spacing([12.0, 5.0]).striped(true).show(ui, |ui| {
            ui.label("NodeId");
            ui.horizontal(|ui| {
                ui.label(RichText::new(d.id.to_string()).monospace());
                if ui.small_button("📋").on_hover_text("Copy the node id").clicked() {
                    ui.ctx().copy_text(d.id.to_string());
                }
            });
            ui.end_row();
            for (k, v) in [("Display name", &d.display_name), ("Browse name", &d.browse_name), ("Class", &d.class), ("Description", &d.description)] {
                if !v.is_empty() {
                    ui.label(k);
                    ui.label(v);
                    ui.end_row();
                }
            }
            if d.variable {
                ui.label("Data type");
                ui.label(&d.data_type);
                ui.end_row();
                ui.label("Access");
                ui.label(if d.writable { "read, write" } else { "read only" });
                ui.end_row();
                let v = d.value.clone().unwrap_or_default();
                ui.label("Value");
                ui.label(RichText::new(v.value.as_ref().map(format_variant).unwrap_or_else(|| "<no value>".into())).monospace().strong());
                ui.end_row();
                ui.label("Status");
                let st = v.status.unwrap_or(StatusCode::Good);
                ui.label(RichText::new(st.to_string()).color(if st.is_good() { Color32::from_rgb(60, 170, 80) } else { Color32::from_rgb(210, 80, 60) }));
                ui.end_row();
                for (k, t) in [("Source time", &v.source_timestamp), ("Server time", &v.server_timestamp)] {
                    if let Some(t) = t {
                        ui.label(k);
                        ui.label(t.as_chrono().with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S%.3f").to_string());
                        ui.end_row();
                    }
                }
                ui.label("Read in");
                ui.label(format!("{:.1} ms", d.ms));
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(self.up(), egui::Button::new("⟳ Read")).clicked() {
                self.send(Cmd::Details(sel.clone()));
            }
            if d.variable && ui.add_enabled(self.up(), egui::Button::new("👁 Watch")).clicked() {
                let name = if d.display_name.is_empty() { d.id.to_string() } else { d.display_name.clone() };
                self.add_watch(sel.clone(), name);
            }
        });
        if d.variable {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Write");
                let r = ui.add_enabled(self.up(), TextEdit::singleline(&mut self.write_text).desired_width(160.0).hint_text("new value"));
                let shown = self.write_type.map(|t| t.name().to_string()).unwrap_or_else(|| format!("as {}", d.plc_type.map(|t| t.name()).unwrap_or("its type")));
                egui::ComboBox::from_id_salt("ua_wtype").width(110.0).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.write_type, None, "its own type");
                    for t in PlcType::ALL {
                        ui.selectable_value(&mut self.write_type, Some(t), t.name());
                    }
                })
                .response
                .on_hover_text("The type to send. Normally the variable's own; pick one if the server's data type isn't a PLC type.");
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.add_enabled(self.up() && !self.write_text.trim().is_empty(), egui::Button::new("⬆ Write")).clicked() || (enter && self.up())) && !self.write_text.trim().is_empty() {
                    self.write_result = None;
                    self.log.info(format!("write {} := {}", sel, self.write_text.trim()));
                    self.send(Cmd::Write { node: sel.clone(), text: self.write_text.trim().to_string(), ty: self.write_type });
                }
            });
            if !d.writable {
                ui.label(RichText::new("The server says this variable is read only for this login; a write will most likely be refused.").weak().small());
            }
            match &self.write_result {
                Some(Ok(m)) => {
                    ui.label(RichText::new(format!("✔ {m}")).color(Color32::from_rgb(60, 170, 80)));
                }
                Some(Err(m)) => {
                    ui.label(RichText::new(format!("✖ {m}")).color(Color32::from_rgb(210, 80, 60)));
                }
                None => {}
            }
        }
    }

    fn watch_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Watch");
            ui.label("every");
            let r = ui.add(egui::DragValue::new(&mut self.cfg.interval_ms).range(10..=60_000).suffix(" ms"));
            if r.drag_stopped() || r.lost_focus() {
                self.send(Cmd::Interval(self.cfg.interval_ms));
            }
            if !self.watch.is_empty() && ui.small_button("Clear").clicked() {
                for w in self.watch.drain(..) {
                    let _ = self.tx.send(Cmd::Unwatch(w.id));
                }
            }
        });
        if self.watch.is_empty() {
            ui.label(RichText::new("Add variables with 👁 in the tree or on a node's page: their changes come in by subscription.").weak());
            return;
        }
        let mut remove = None;
        let mut select = None;
        egui::Grid::new("ua_watch").num_columns(6).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
            for h in ["Name", "Value", "Status", "Source time", "Changes", ""] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            for (i, w) in self.watch.iter().enumerate() {
                if ui.link(&w.name).on_hover_text(w.id.to_string()).clicked() {
                    select = Some(w.id.clone());
                }
                match (&w.error, &w.value) {
                    (Some(e), _) => {
                        ui.label(RichText::new(first_line(e)).color(Color32::from_rgb(210, 80, 60))).on_hover_text(e);
                        ui.label("");
                        ui.label("");
                    }
                    (None, None) => {
                        ui.label(RichText::new(if self.up() { "waiting…" } else { "not connected" }).weak());
                        ui.label("");
                        ui.label("");
                    }
                    (None, Some(v)) => {
                        ui.label(RichText::new(v.value.as_ref().map(format_variant).unwrap_or_else(|| "<no value>".into())).monospace().strong());
                        let st = v.status.unwrap_or(StatusCode::Good);
                        ui.label(RichText::new(if st.is_good() { "Good".to_string() } else { st.to_string() }).color(if st.is_good() {
                            Color32::from_rgb(60, 170, 80)
                        } else {
                            Color32::from_rgb(210, 80, 60)
                        }));
                        ui.label(v.source_timestamp.as_ref().map(|t| t.as_chrono().with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string()).unwrap_or_default());
                    }
                }
                ui.label(format!("{}", w.changes));
                if ui.small_button("✖").on_hover_text("Stop watching").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            let w = self.watch.remove(i);
            self.send(Cmd::Unwatch(w.id));
        }
        if let Some(id) = select {
            self.select(id);
        }
    }
}

enum TreeAction {
    Toggle(NodeId),
    Select(NodeId),
    Watch(NodeId, String),
}

fn first_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or("");
    if l.chars().count() > 90 { format!("{}…", l.chars().take(89).collect::<String>()) } else { l.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pi_opcua::config::ServerConfig;
    use pi_opcua::server::PlcServer;

    fn frame(ctx: &egui::Context, tab: &mut OpcUaTab) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| tab.ui(ui));
        out.textures_delta.clear();
    }

    fn until(ctx: &egui::Context, tab: &mut OpcUaTab, what: &str, secs: u64, ok: impl Fn(&OpcUaTab) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            frame(ctx, tab);
            if ok(tab) {
                return;
            }
            assert!(Instant::now() < end, "timed out waiting for {what}; link {:?}", match &tab.link {
                Link::Down(m) => m.clone(),
                Link::Up(_) => "up".into(),
                _ => "off/connecting".into(),
            });
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The tab against pi_opcua's demo server: endpoints, an encrypted session with
    /// a login, browsing, attributes, a write, a watch, a wrong password.
    #[test]
    fn against_a_local_server() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("commtest-ua-{port}"));
        let mut cfg = ServerConfig::demo();
        cfg.host = "127.0.0.1".into();
        cfg.port = port;
        cfg.security.pki_dir = dir.join("pki-server").to_string_lossy().into_owned();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            rt.block_on(async { PlcServer::build(cfg).unwrap().run().await.unwrap() });
        });
        let end = Instant::now() + Duration::from_secs(30);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < end, "the server did not start");
            std::thread::sleep(Duration::from_millis(50));
        }

        let ctx = egui::Context::default();
        let mut tab = OpcUaTab::new(&ctx, Settings { url: format!("opc.tcp://127.0.0.1:{port}/"), ..Default::default() });
        tab.pki = dir.join("pki-client");
        frame(&ctx, &mut tab);

        tab.send(Cmd::Endpoints(tab.options()));
        until(&ctx, &mut tab, "endpoints", 30, |t| matches!(&t.endpoints, Some(Ok(v)) if v.len() >= 3));
        let Some(Ok(rows)) = &tab.endpoints else { unreachable!() };
        assert!(rows.iter().any(|r| r.mode == "SignAndEncrypt"), "{:?}", rows.iter().map(|r| r.text.clone()).collect::<Vec<_>>());

        // Encrypted, with a login.
        tab.cfg.mode = "SignAndEncrypt".into();
        tab.cfg.login = true;
        tab.cfg.user = "operator".into();
        tab.password = "plc123".into();
        tab.link = Link::Connecting;
        tab.send(Cmd::Connect(tab.options()));
        until(&ctx, &mut tab, "the session", 30, |t| t.up());
        let ns = tab.namespaces.iter().position(|n| n == pi_opcua::DEFAULT_NAMESPACE_URI).expect("namespace") as u16;

        // The tree shows the PLC folder under Objects.
        let objects: NodeId = ObjectId::ObjectsFolder.into();
        until(&ctx, &mut tab, "Objects", 10, |t| matches!(t.kids.get(&objects), Some(Kids::Loaded(v)) if v.iter().any(|c| c.name == "PI_PLC")));

        // A writable Real: its attributes, a write, and the value read back.
        let sp = NodeId::new(ns, "Commands.Speed_Setpoint");
        tab.select(sp.clone());
        until(&ctx, &mut tab, "the details", 10, |t| matches!(&t.details, Some(Ok(_))));
        let Some(Ok(d)) = tab.details.clone() else { unreachable!() };
        assert!(d.variable && d.writable, "{} {}", d.class, d.writable);
        assert_eq!(d.data_type, "Real");
        tab.write_text = "42.5".into();
        tab.send(Cmd::Write { node: sp.clone(), text: "42.5".into(), ty: None });
        until(&ctx, &mut tab, "the write", 10, |t| t.write_result.is_some());
        assert!(matches!(&tab.write_result, Some(Ok(m)) if m.starts_with("wrote 42.5")), "{:?}", tab.write_result);
        until(&ctx, &mut tab, "the value read back", 10, |t| {
            matches!(&t.details, Some(Ok(d)) if d.value.as_ref().and_then(|v| v.value.as_ref()).map(format_variant) == Some("42.5".into()))
        });
        // Text that isn't a Real is refused before sending.
        tab.send(Cmd::Write { node: sp.clone(), text: "fast".into(), ty: None });
        until(&ctx, &mut tab, "the refusal", 10, |t| matches!(&t.write_result, Some(Err(_))));

        // A watched counter: changes come in by subscription.
        let counter = NodeId::new(ns, "Simulation.Counter");
        tab.add_watch(counter.clone(), "Counter".into());
        until(&ctx, &mut tab, "changes", 15, |t| t.watch.iter().any(|w| w.id == counter && w.changes >= 3));
        // A faster rate: a new subscription with the same item.
        tab.cfg.interval_ms = 100;
        tab.send(Cmd::Interval(100));
        let before = tab.watch[0].changes;
        until(&ctx, &mut tab, "changes after the new rate", 15, |t| t.watch[0].changes >= before + 3 && t.watch[0].error.is_none());

        // A node that doesn't exist.
        tab.select(NodeId::new(ns, "No.Such.Tag"));
        until(&ctx, &mut tab, "the unknown node", 10, |t| matches!(&t.details, Some(Err(_))));

        tab.send(Cmd::Disconnect);
        until(&ctx, &mut tab, "the disconnect", 10, |t| t.link == Link::Off);

        // A wrong password is refused, with a reason.
        tab.password = "wrong".into();
        tab.link = Link::Connecting;
        tab.send(Cmd::Connect(tab.options()));
        until(&ctx, &mut tab, "the refusal", 30, |t| matches!(&t.link, Link::Down(_)));
        let Link::Down(m) = &tab.link else { unreachable!() };
        assert!(m.contains("Bad"), "{m}");
        assert!(tab.settings().watch.contains(&counter.to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Against a real device, when COMMTEST_UA_URL is set (read only):
/// COMMTEST_UA_URL=opc.tcp://10.0.0.96:4840/ COMMTEST_UA_USER=operator COMMTEST_UA_PASSWORD=… cargo test -p plc-commtest live_ -- --nocapture
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    fn live_opcua_device() {
        let Ok(url) = std::env::var("COMMTEST_UA_URL") else { return };
        let ctx = egui::Context::default();
        let mut tab = OpcUaTab::new(&ctx, Settings { url, mode: "SignAndEncrypt".into(), ..Default::default() });
        tab.pki = std::env::temp_dir().join("commtest-live-pki");
        if let Ok(u) = std::env::var("COMMTEST_UA_USER") {
            tab.cfg.login = true;
            tab.cfg.user = u;
            tab.password = std::env::var("COMMTEST_UA_PASSWORD").unwrap_or_default();
        }
        let step = |tab: &mut OpcUaTab, what: &str, ok: &dyn Fn(&OpcUaTab) -> bool| {
            let end = Instant::now() + Duration::from_secs(30);
            while !ok(tab) {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| tab.ui(ui));
                out.textures_delta.clear();
                assert!(Instant::now() < end, "timed out: {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
            println!("ok: {what}");
        };
        tab.send(Cmd::Endpoints(tab.options()));
        step(&mut tab, "endpoints", &|t| matches!(&t.endpoints, Some(Ok(_))));
        for r in tab.endpoints.clone().unwrap().unwrap() {
            println!("   {}", r.text);
        }
        tab.link = Link::Connecting;
        tab.send(Cmd::Connect(tab.options()));
        step(&mut tab, "encrypted session", &|t| t.up() || matches!(t.link, Link::Down(_)));
        assert!(tab.up(), "{:?}", match &tab.link { Link::Down(m) => m.clone(), _ => String::new() });
        let objects: NodeId = ObjectId::ObjectsFolder.into();
        step(&mut tab, "browse Objects", &|t| matches!(t.kids.get(&objects), Some(Kids::Loaded(_))));
        if let Some(Kids::Loaded(v)) = tab.kids.get(&objects) {
            println!("   Objects: {}", v.iter().map(|c| c.name.clone()).collect::<Vec<_>>().join(", "));
        }
        for name in ["Tags.Speed_SP", "Tags.Motor_Running", "Tags.Level"] {
            tab.select(NodeId::new(2, name));
            step(&mut tab, name, &|t| t.details.is_some());
            match tab.details.clone().unwrap() {
                Ok(d) => println!("   {name}: {} {} = {} ({:.1} ms)", d.data_type, if d.writable { "RW" } else { "R" }, d.value.as_ref().map(|v| ua::ShowValue(v).to_string()).unwrap_or_default(), d.ms),
                Err(e) => println!("   {name}: {e}"),
            }
        }
        let counter = NodeId::new(2, "Tags.Counter");
        tab.add_watch(counter.clone(), "Counter".into());
        step(&mut tab, "Counter changes by subscription", &|t| t.watch.iter().any(|w| w.id == counter && w.changes >= 5));
        tab.send(Cmd::Disconnect);
        step(&mut tab, "disconnect", &|t| t.link == Link::Off);
    }
}
