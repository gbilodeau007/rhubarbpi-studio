//! Checks of the SINAMICS G210 on the Pi (program G210_test.piproj), without running
//! the motor: nothing here can write ON, the enables or the speed setpoint.

use plc_compiler::Compiled;
use plc_core::Project;
use plc_link::{client::Client, msg::*};
use std::{net::TcpStream, path::Path, thread::sleep, time::{Duration, Instant}};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "Usage: cargo run -- [--pi ADDR] [--project FILE] COMMAND
  watch [SECONDS]   show the drive's state and every change (default 10)
  bit NAME 0|1      write a command bit: PLC_Control, EStop, QuickStop or Ack_Faults
  ack               acknowledge a drive fault
  zero              set those four bits to 0 at the drive
  stop | run        PLC to STOP / RUN (warm)
  stop-test         does PLC STOP stop the drive? (ON stays 0)
  download          compile the project, load it into the Pi and start it (cold)";

const BITS: [&str; 4] = ["PLC_Control", "EStop", "QuickStop", "Ack_Faults"];
/// Status word (ZSW1) bits.
const READY_ON: u16 = 1 << 0;
const FAULT: u16 = 1 << 3;
const INHIBITED: u16 = 1 << 6;

struct Pi {
    k: Client<TcpStream>,
    c: Compiled,
    p: Project,
    image: Vec<u8>,
}

impl Pi {
    fn connect(addr: &str, project: &str) -> Res<Pi> {
        let p = Project::load(Path::new(project))?;
        let c = plc_compiler::compile(&p).map_err(|e| format!("{e:?}"))?;
        let image = plc_compiler::build_image(&p, &c)?.encode();
        let s = TcpStream::connect(addr)?;
        s.set_read_timeout(Some(Duration::from_millis(50)))?;
        let mut k = Client::new(s);
        k.timeout = Duration::from_secs(8);
        println!("{} at {addr}", k.hello()?.runtime);
        Ok(Pi { k, c, p, image })
    }

    /// The addresses come from the project, so the Pi must run exactly that program.
    fn check_program(&mut self) -> Res<()> {
        let want = plc_vm::image::checksum(&self.image);
        match self.k.status()?.program {
            Some(p) if p.id == want => Ok(()),
            Some(p) => Err(format!("the Pi runs \"{}\", not this version of the project: download it first", p.name).into()),
            None => Err("the Pi has no program: download it first".into()),
        }
    }

    fn at(&self, operand: &str) -> Res<u32> {
        Ok(self.c.resolve(operand, None)?.0)
    }

    fn word(&mut self, operand: &str) -> Res<u16> {
        let addr = self.at(operand)? / 8;
        let v = self.k.data(&Request::Read { addr, len: 2 })?;
        Ok(u16::from_le_bytes([v[0], v[1]]))
    }

    fn bit(&mut self, name: &str, on: bool) -> Res<()> {
        if !BITS.contains(&name) {
            return Err(format!("{name} can't be written with this tool (only {})", BITS.join(", ")).into());
        }
        let addr = self.at(&format!("\"Drive1_CMD\".CMD.{name}"))?;
        self.k.ok(&Request::WriteValue { addr, ty: plc_vm::Ty::Bool, value: on as u64 })?;
        sleep(Duration::from_millis(400)); // the drive's answer needs a few 8 ms cycles
        Ok(())
    }

    /// ON (bit 0) and the setpoint must be 0 before anything is written.
    fn check_off(&mut self) -> Res<()> {
        let q = self.k.data(&Request::Read { addr: plc_vm::layout::Q_START, len: 4 })?;
        if q[0] & 1 != 0 || q[2] != 0 || q[3] != 0 {
            return Err("ON or the speed setpoint is not 0: not touching the drive".into());
        }
        Ok(())
    }

    /// The drive's status word as last received (%IW0), and whether it is current.
    fn zsw(&mut self) -> Res<u16> {
        let ok = matches!(self.k.profinet_status()?, Ok(v) if v.first().is_some_and(|d| d.state == pn_state::RUNNING && d.inputs_good));
        if !ok {
            return Err("the drive is not connected (see `watch`)".into());
        }
        let v = self.k.data(&Request::Read { addr: plc_vm::layout::I_START, len: 2 })?;
        Ok(u16::from_le_bytes([v[0], v[1]]))
    }

    fn ack(&mut self) -> Res<()> {
        self.bit("PLC_Control", true)?;
        self.bit("Ack_Faults", true)?;
        self.bit("Ack_Faults", false)
    }

    /// PLC_Control goes last: with it off the drive ignores the word and keeps the rest.
    fn zero(&mut self) -> Res<()> {
        self.bit("PLC_Control", true)?;
        for b in ["Ack_Faults", "QuickStop", "EStop", "PLC_Control"] {
            self.bit(b, false)?;
        }
        Ok(())
    }

    fn watch(&mut self, secs: u64) -> Res<()> {
        let names: Vec<String> = self.p.udts.iter().find(|u| u.name == "Status_Word_UDT").ok_or("no Status_Word_UDT")?.members.iter().map(|m| m.name.clone()).collect();
        let (t, mut last) = (Instant::now(), String::new());
        loop {
            let st = self.k.status()?;
            let mut l = format!("PLC {:?}", st.state);
            if let Some(f) = &st.fault {
                l += &format!(" fault: {}", f.text);
            }
            let mut frames = String::new();
            match self.k.profinet_status()? {
                Ok(v) => {
                    for d in v {
                        l += &format!(" | {} {}{}{}", d.station_name, pn_state::label(d.state), if d.inputs_good { "" } else { ", inputs bad" }, if d.detail.is_empty() { String::new() } else { format!(" ({})", d.detail) });
                        frames = format!("{} frames in, {} out", d.rx_frames, d.tx_frames);
                    }
                }
                Err(e) => l += &format!(" | Profinet state: {e}"),
            }
            let q = self.k.data(&Request::Read { addr: plc_vm::layout::Q_START, len: 4 })?;
            let i = self.k.data(&Request::Read { addr: plc_vm::layout::I_START, len: 4 })?;
            let w = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
            l += &format!(" | sent {:04X} {:04X}, received {:04X} {:04X}", w(&q), w(&q[2..]), w(&i), w(&i[2..]));
            l += &format!(" | RET_VAL read {:04X} write {:04X}", self.word("\"Block_DB\".Ret_Val_Read")?, self.word("\"Block_DB\".Ret_Val_Write")?);
            // Members are in the order bits 8-15, then 0-7.
            let z = w(&i);
            let on: Vec<&str> = names.iter().enumerate().filter(|(n, _)| z >> ((n + 8) % 16) & 1 == 1).map(|(_, s)| s.as_str()).collect();
            l += &format!(" | {}", on.join(" "));
            if l != last {
                println!("[{:6.1} s] {l}", t.elapsed().as_secs_f32());
                last = l;
            }
            if t.elapsed().as_secs() >= secs {
                println!("{frames}; {} cycles, {} overruns, longest {} µs", st.cycle_count, st.overruns, st.max_cycle_us);
                return Ok(());
            }
            sleep(Duration::from_millis(100));
        }
    }

    /// Releases OFF2/OFF3 (drive ready to switch on, ON still 0), stops the PLC, and
    /// checks that the drive faults or goes to "switching on inhibited".
    fn stop_test(&mut self) -> Res<bool> {
        if self.k.status()?.state != PlcState::Run {
            return Err("the PLC is not in RUN".into());
        }
        self.zsw()?;
        self.ack()?;
        self.bit("EStop", true)?;
        self.bit("QuickStop", true)?;
        let before = self.zsw()?;
        println!("before STOP: status word {before:04X}");
        let result = if before & READY_ON == 0 || before & (FAULT | INHIBITED) != 0 {
            Err("the drive is not ready to switch on (fault, or no power?), so STOP can't be judged".into())
        } else {
            self.k.ok(&Request::Stop)?;
            sleep(Duration::from_millis(1000));
            let after = self.zsw();
            self.k.ok(&Request::Start { warm: true })?;
            sleep(Duration::from_millis(400));
            after.map(|a| {
                println!("in STOP:     status word {a:04X}");
                a & READY_ON == 0 && a & (FAULT | INHIBITED) != 0
            })
        };
        // Whatever happened: fault acknowledged, everything back to 0.
        self.ack()?;
        self.zero()?;
        println!("afterwards:  status word {:04X}, command word 0", self.zsw()?);
        result
    }
}

fn main() -> Res<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut option = |name: &str, default: &str| -> Res<String> {
        let Some(i) = args.iter().position(|a| a == name) else { return Ok(default.into()) };
        if i + 1 >= args.len() {
            return Err(format!("{name} needs a value").into());
        }
        let v = args.remove(i + 1);
        args.remove(i);
        Ok(v)
    };
    let mut addr = option("--pi", "10.0.0.94")?;
    let project = option("--project", concat!(env!("CARGO_MANIFEST_DIR"), "/../../G210_test.piproj"))?;
    if !addr.contains(':') {
        addr += ":7878";
    }
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if !matches!(a[..], ["watch"] | ["watch", _] | ["bit", _, "0" | "1"] | ["ack" | "zero" | "stop" | "run" | "stop-test" | "download"]) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut pi = Pi::connect(&addr, &project)?;
    if a[0] == "download" {
        let image = pi.image.clone();
        pi.k.download(&image, |_, _| {})?;
        pi.k.ok(&Request::Start { warm: false })?;
        sleep(Duration::from_secs(1));
        return pi.watch(3);
    }
    pi.check_program()?;
    if matches!(a[0], "bit" | "ack" | "zero" | "stop-test") {
        pi.check_off()?;
    }
    match a[..] {
        ["watch"] => return pi.watch(10),
        ["watch", s] => return pi.watch(s.parse()?),
        ["bit", name, v] => pi.bit(name, v == "1")?,
        ["ack"] => pi.ack()?,
        ["zero"] => pi.zero()?,
        ["stop"] => pi.k.ok(&Request::Stop)?,
        ["run"] => pi.k.ok(&Request::Start { warm: true })?,
        _ => {
            let ok = pi.stop_test()?;
            println!("{}", if ok { "PASS: the drive stops when the PLC goes to STOP" } else { "FAIL: the drive kept its last command in STOP. Do not run a motor." });
            if !ok {
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    pi.watch(1)
}
