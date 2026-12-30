//! The OPC UA server of a program's TPO_OPCUA, for the Raspberry Pi runtime and the
//! IDE's simulator.
//!
//! [`Bridge`] runs a pi_opcua [`TagServer`] with the program's tags on its own tokio
//! runtime. The caller, between two PLC cycles, takes the values clients wrote
//! ([`Bridge::take_writes`]), puts them into the PLC with
//! `plc_vm::runtime::Runtime::opcua_exchange` (or `plc_vm::opcua::write`), and
//! publishes the PLC's values ([`Bridge::publish`]).

use pi_opcua::config::{ServerConfig, UserConfig};
use pi_opcua::opcua::types::Variant;
use pi_opcua::plc_types::PlcType;
use pi_opcua::provider::{ProviderTag, TagServer};
use plc_vm::Ty;
use plc_vm::opcua::OpcUaServer;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The folder of the tags: their NodeIds are `ns=2;s=Tags.<name>`.
pub const FOLDER: &str = "Tags";

/// Longest time between two updates of the server's `_Diagnostics`, also when no tag
/// changes.
const DIAG_PERIOD: Duration = Duration::from_secs(1);

/// Where and as what the server runs.
#[derive(Debug, Clone)]
pub struct Options {
    /// Address to listen on: `0.0.0.0` (all) on a device, `127.0.0.1` in the simulator.
    pub host: String,
    /// Overrides the program's port (the simulator, when it is taken).
    pub port: Option<u16>,
    /// Folder for the server's certificate and the clients' certificates.
    pub pki_dir: PathBuf,
    /// The PLC's name, shown as the top folder (the project name).
    pub plc_name: String,
}

/// A running OPC UA server for a program.
pub struct Bridge {
    server: Option<TagServer>,
    tokio: Option<tokio::runtime::Runtime>,
    tys: Vec<Ty>,
    /// The values last published, to send only the ones that changed, and when the
    /// server was last updated.
    last: Mutex<(Vec<Option<u64>>, Instant)>,
    /// The endpoint URL clients use.
    pub url: String,
    pub port: u16,
}

impl Bridge {
    /// Starts the server for `cfg`. Creating its certificate the first time takes a
    /// few seconds.
    pub fn start(cfg: &OpcUaServer, opts: &Options) -> Result<Bridge, String> {
        let port = opts.port.unwrap_or(cfg.port);
        // The server binds its port in the background: check first that it is free,
        // for a clear error.
        std::net::TcpListener::bind((opts.host.as_str(), port)).map_err(|e| {
            let hint = if port < 1024 { " (ports below 1024 need root)" } else { "" };
            format!("cannot listen on port {port}: {e}{hint}")
        })?;
        let mut sc = ServerConfig { plc_name: plc_name(&opts.plc_name), host: opts.host.clone(), port, ..Default::default() };
        sc.security.allow_none = cfg.security == 0;
        sc.security.pki_dir = opts.pki_dir.display().to_string();
        sc.security.trust_client_certs = true;
        let user = cfg.user.trim();
        sc.security.anonymous = user.is_empty();
        if !user.is_empty() {
            sc.security.users = vec![UserConfig { name: user.to_string(), password: cfg.password.clone() }];
        }
        let tags: Vec<ProviderTag> = cfg
            .tags
            .iter()
            .map(|t| {
                let mut p = ProviderTag::new(&t.name, plc_type(t.ty, &t.type_name), t.writable);
                p.description = t.type_name.clone();
                p
            })
            .collect();
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("opcua")
            .enable_all()
            .build()
            .map_err(|e| format!("cannot start the OPC UA runtime: {e}"))?;
        let server = {
            let _guard = tokio.enter();
            TagServer::start(sc, FOLDER, tags).map_err(|e| format!("{e:#}"))?
        };
        let url = if opts.host == "0.0.0.0" { server.endpoint_url().to_string() } else { format!("opc.tcp://{}:{port}/", opts.host) };
        Ok(Bridge {
            server: Some(server),
            tokio: Some(tokio),
            tys: cfg.tags.iter().map(|t| t.ty).collect(),
            last: Mutex::new((Vec::new(), Instant::now())),
            url,
            port,
        })
    }

    /// The values clients wrote since the last call: (tag index, stack slot).
    /// Values that don't fit the tag (out of range) are dropped.
    pub fn take_writes(&self) -> Vec<(usize, u64)> {
        let Some(s) = &self.server else { return Vec::new() };
        s.take_writes().into_iter().filter_map(|(i, v)| Some((i, slot(*self.tys.get(i)?, &v)?))).collect()
    }

    /// Publishes the PLC's values (by tag index) and whether writes are taken. Only
    /// changed values are sent; every update also brings `_Diagnostics` up to date, so
    /// there is one at least every [`DIAG_PERIOD`].
    pub fn publish(&self, values: &[Option<u64>], accepting: bool) {
        let Some(s) = &self.server else { return };
        s.set_accepting(accepting);
        let Ok(mut guard) = self.last.lock() else { return };
        let (last, updated) = &mut *guard;
        let first = last.len() != values.len();
        let changed: Vec<(usize, Variant)> = values
            .iter()
            .enumerate()
            .filter(|(i, v)| first || last[*i] != **v)
            .filter_map(|(i, v)| Some((i, variant(*self.tys.get(i)?, s.types()[i], (*v)?))))
            .collect();
        *last = values.to_vec();
        if !changed.is_empty() || first || updated.elapsed() >= DIAG_PERIOD {
            *updated = Instant::now();
            s.set_values(changed);
        }
    }

    /// Whether the server still runs; if not, why.
    pub fn status(&self) -> Result<(), String> {
        self.server.as_ref().map_or(Err("stopped".into()), |s| s.status())
    }
}

impl Drop for Bridge {
    /// Stops the server and frees its port.
    fn drop(&mut self) {
        if let (Some(s), Some(rt)) = (self.server.take(), self.tokio.take()) {
            rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(3), s.stop()).await.ok() });
            rt.shutdown_timeout(std::time::Duration::from_secs(1));
        }
    }
}

/// A name usable in the server's URI and as a NodeId.
fn plc_name(name: &str) -> String {
    let n: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if n.is_empty() { "RhubarbPi_PLC".into() } else { n }
}

/// The OPC UA type of a PLC value: bit strings by name (Byte, Word…), the rest by
/// size (a Time is a DInt of ms, a Date a UInt of days…).
pub fn plc_type(ty: Ty, type_name: &str) -> PlcType {
    let by_name = match type_name.to_ascii_lowercase().as_str() {
        "byte" => Some(PlcType::Byte),
        "word" => Some(PlcType::Word),
        "dword" => Some(PlcType::DWord),
        "lword" => Some(PlcType::LWord),
        _ => None,
    };
    by_name.filter(|t| ty.bytes() == width(*t)).unwrap_or(match ty {
        Ty::Bool => PlcType::Bool,
        Ty::I8 => PlcType::SInt,
        Ty::I16 => PlcType::Int,
        Ty::I32 => PlcType::DInt,
        Ty::I64 => PlcType::LInt,
        Ty::U8 => PlcType::USInt,
        Ty::U16 => PlcType::UInt,
        Ty::U32 => PlcType::UDInt,
        Ty::U64 => PlcType::ULInt,
        Ty::F32 => PlcType::Real,
        Ty::F64 => PlcType::LReal,
    })
}

fn width(t: PlcType) -> u32 {
    match t {
        PlcType::Byte => 1,
        PlcType::Word => 2,
        PlcType::DWord => 4,
        _ => 8,
    }
}

/// A stack slot of type `ty` as a value of `to`.
pub fn variant(ty: Ty, to: PlcType, v: u64) -> Variant {
    match ty {
        Ty::Bool => Variant::Boolean(v != 0),
        Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 => to.from_i128(v as i64 as i128).unwrap_or_else(|| to.default_value()),
        Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 => to.from_i128(v as i128).unwrap_or_else(|| to.default_value()),
        Ty::F32 | Ty::F64 => to.from_f64(f64::from_bits(v)),
    }
}

/// A client's value as a stack slot of type `ty`; None when it doesn't fit.
pub fn slot(ty: Ty, v: &Variant) -> Option<u64> {
    let int: Option<i128> = match v {
        Variant::Boolean(b) => Some(*b as i128),
        Variant::SByte(x) => Some(*x as i128),
        Variant::Byte(x) => Some(*x as i128),
        Variant::Int16(x) => Some(*x as i128),
        Variant::UInt16(x) => Some(*x as i128),
        Variant::Int32(x) => Some(*x as i128),
        Variant::UInt32(x) => Some(*x as i128),
        Variant::Int64(x) => Some(*x as i128),
        Variant::UInt64(x) => Some(*x as i128),
        _ => None,
    };
    let float = || pi_opcua::plc_types::variant_as_f64(v).filter(|f| f.is_finite());
    let range = |lo: i128, hi: i128| int.filter(|n| (lo..=hi).contains(n)).map(|n| n as i64 as u64);
    match ty {
        Ty::Bool => match v {
            Variant::Boolean(b) => Some(*b as u64),
            _ => range(0, 1),
        },
        Ty::I8 => range(i8::MIN as i128, i8::MAX as i128),
        Ty::I16 => range(i16::MIN as i128, i16::MAX as i128),
        Ty::I32 => range(i32::MIN as i128, i32::MAX as i128),
        Ty::I64 => range(i64::MIN as i128, i64::MAX as i128),
        Ty::U8 => range(0, u8::MAX as i128),
        Ty::U16 => range(0, u16::MAX as i128),
        Ty::U32 => range(0, u32::MAX as i128),
        Ty::U64 => int.filter(|n| (0..=u64::MAX as i128).contains(n)).map(|n| n as u64),
        Ty::F32 => float().filter(|f| f.abs() <= f32::MAX as f64).map(|f| (f as f32 as f64).to_bits()),
        Ty::F64 => float().map(f64::to_bits),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_and_values() {
        assert_eq!(plc_type(Ty::U16, "Word"), PlcType::Word);
        assert_eq!(plc_type(Ty::U16, "Date"), PlcType::UInt);
        assert_eq!(plc_type(Ty::I32, "Time"), PlcType::DInt);
        assert_eq!(plc_type(Ty::F32, "Real"), PlcType::Real);
        assert_eq!(variant(Ty::I16, PlcType::Int, (-5i64) as u64), Variant::Int16(-5));
        assert_eq!(variant(Ty::F32, PlcType::Real, 2.5f64.to_bits()), Variant::Float(2.5));
        assert_eq!(variant(Ty::Bool, PlcType::Bool, 1), Variant::Boolean(true));
        assert_eq!(slot(Ty::I16, &Variant::Int16(-5)), Some((-5i64) as u64));
        assert_eq!(slot(Ty::I16, &Variant::Int32(40000)), None);
        assert_eq!(slot(Ty::F32, &Variant::Float(1.25)), Some(1.25f64.to_bits()));
        assert_eq!(slot(Ty::Bool, &Variant::Boolean(true)), Some(1));
        assert_eq!(slot(Ty::U64, &Variant::UInt64(u64::MAX)), Some(u64::MAX));
        assert_eq!(plc_name("My line #2"), "My_line__2");
    }
}

#[cfg(test)]
mod bridge_tests {
    use super::*;
    use pi_opcua::client::{ConnectOptions, Connection, SecurityMode};
    use pi_opcua::opcua::types::{NodeId, StatusCode};
    use plc_vm::web::WebTag;

    /// The diagnostics go on while no tag changes, and stop when the PLC no longer
    /// publishes, so clients can see that it is alive.
    #[test]
    fn diagnostics_go_on_without_changes() {
        let dir = std::env::temp_dir().join(format!("plc_opcua_diag_{}", std::process::id()));
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let cfg = OpcUaServer {
            addr: 0,
            port,
            security: 0,
            user: String::new(),
            password: String::new(),
            tags: vec![WebTag { name: "Run".into(), type_name: "Bool".into(), ty: Ty::Bool, addr: 8, writable: false }],
        };
        let opts = Options { host: "127.0.0.1".into(), port: None, pki_dir: dir.join("server"), plc_name: "Test PLC".into() };
        let b = Bridge::start(&cfg, &opts).unwrap();
        // The same value again and again, like the runtime does it.
        let publish_for = |time: Duration| {
            let end = Instant::now() + time;
            while Instant::now() < end {
                b.publish(&[Some(0)], true);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        publish_for(Duration::from_millis(100));

        let client = tokio::runtime::Runtime::new().unwrap();
        let mut o = ConnectOptions::new(b.url.clone());
        o.mode = SecurityMode::None;
        o.pki_dir = dir.join("client");
        let conn = client.block_on(Connection::connect(&o)).unwrap();
        let read = || {
            let ids = [NodeId::new(2, "_Diagnostics.Uptime_s"), NodeId::new(2, "Tags.Run")];
            let r = client.block_on(conn.read_values(&ids)).unwrap();
            let Some(Variant::Double(uptime)) = r[0].value else { panic!("{r:?}") };
            (uptime, r[1].source_timestamp)
        };
        let (up1, tag1) = read();
        publish_for(DIAG_PERIOD * 2);
        let (up2, tag2) = read();
        assert!(up2 - up1 >= DIAG_PERIOD.as_secs_f64() * 0.9, "{up1} s, then {up2} s");
        assert_eq!(tag1, tag2, "a tag that did not change keeps its time");
        // Nothing published: the PLC hangs.
        std::thread::sleep(DIAG_PERIOD * 3 / 2);
        assert_eq!(read().0, up2);
        client.block_on(conn.disconnect());
        drop(b);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clients_read_and_write_plc_memory() {
        let dir = std::env::temp_dir().join(format!("plc_opcua_bridge_{}", std::process::id()));
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let cfg = OpcUaServer {
            addr: 8 * 100,
            port,
            security: 0,
            user: "op".into(),
            password: "pw".into(),
            tags: vec![
                WebTag { name: "Speed".into(), type_name: "Int".into(), ty: Ty::I16, addr: 8 * 12, writable: true },
                WebTag { name: "Data.Level".into(), type_name: "Real".into(), ty: Ty::F32, addr: 8 * 16, writable: false },
            ],
        };
        let opts = Options { host: "127.0.0.1".into(), port: None, pki_dir: dir.join("server"), plc_name: "Test PLC".into() };
        let b = Bridge::start(&cfg, &opts).unwrap();
        assert_eq!(b.url, format!("opc.tcp://127.0.0.1:{port}/"));
        let mut mem = vec![0u8; 256];
        mem[100] = 1; // Enable
        mem[12..14].copy_from_slice(&(-42i16).to_le_bytes());
        mem[16..20].copy_from_slice(&1.5f32.to_le_bytes());
        let publish = |b: &Bridge, mem: &[u8]| {
            let v: Vec<Option<u64>> = (0..2).map(|i| plc_vm::opcua::value(mem, &cfg, i)).collect();
            b.publish(&v, true);
        };
        publish(&b, &mem);

        let client = tokio::runtime::Runtime::new().unwrap();
        client.block_on(async {
            let mut o = ConnectOptions::new(b.url.clone());
            o.mode = SecurityMode::None;
            o.pki_dir = dir.join("client");
            o.user = Some(("op".into(), "pw".into()));
            let conn = Connection::connect(&o).await.unwrap();
            let ids = [NodeId::new(2, "Tags.Speed"), NodeId::new(2, "Tags.Data.Level")];
            let r = conn.read_values(&ids).await.unwrap();
            assert_eq!(r[0].value, Some(Variant::Int16(-42)));
            assert_eq!(r[1].value, Some(Variant::Float(1.5)));
            let st = conn.write_values(&[(ids[0].clone(), Variant::Int16(1200))]).await.unwrap();
            assert_eq!(st[0], StatusCode::Good);
            let st = conn.write_values(&[(ids[1].clone(), Variant::Float(2.0))]).await.unwrap();
            assert_eq!(st[0], StatusCode::BadNotWritable);
            conn.disconnect().await;
        });
        let w = b.take_writes();
        assert_eq!(w, vec![(0, 1200i64 as u64)]);
        for (i, v) in w {
            plc_vm::opcua::write(&mut mem, &cfg, true, i, v).unwrap();
        }
        assert_eq!(i16::from_le_bytes([mem[12], mem[13]]), 1200);
        publish(&b, &mem);
        drop(b);
        // The port is free again for the next program.
        std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
