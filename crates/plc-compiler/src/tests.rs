//! End-to-end tests: compile projects and run them on the VM.

use crate::compile::*;
use crate::ctypes::CType;
use plc_core::example::example_project;
use plc_core::*;
use plc_vm::Plc;

struct Sim {
    c: Compiled,
    plc: Plc,
    now: i64,
}

impl Sim {
    fn new(p: &Project) -> Sim {
        let c = compile(p).unwrap_or_else(|e| panic!("compile errors: {e:#?}"));
        let mut plc = Plc::new(c.program.clone());
        plc.start(0, false).unwrap();
        Sim { c, plc, now: 0 }
    }

    fn get(&self, op: &str) -> f64 {
        let (addr, ty) = self.c.resolve(op, None).unwrap_or_else(|e| panic!("{op}: {e}"));
        let vt = ty.vm_ty().unwrap();
        let raw = self.plc.vm.read(vt, addr).unwrap();
        if vt.is_float() { f64::from_bits(raw) } else { raw as i64 as f64 }
    }

    fn set(&mut self, op: &str, v: f64) {
        let (addr, ty) = self.c.resolve(op, None).unwrap();
        let vt = ty.vm_ty().unwrap();
        let raw = if vt.is_float() { if ty == CType::REAL { (v as f32 as f64).to_bits() } else { v.to_bits() } } else { v as i64 as u64 };
        self.plc.vm.write(vt, addr, raw).unwrap();
    }

    fn on(&self, op: &str) -> bool {
        self.get(op) != 0.0
    }

    /// Runs cycles for `ms` milliseconds, one every 10 ms.
    fn run(&mut self, ms: i64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            self.plc.cycle(self.now).unwrap_or_else(|f| panic!("PLC fault: {f:?}"));
        }
    }
}

fn tag(p: &mut Project, name: &str, ty: &str, addr: &str) {
    p.tags.push(Tag { name: name.into(), data_type: ty.into(), address: addr.into(), retain: false, comment: String::new() });
}

/// A project whose Main OB is the given ST code, with temps declared.
fn st_project(temps: &[(&str, &str)], src: &str) -> Project {
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    let main = p.blocks.iter_mut().find(|b| b.name == "Main").unwrap();
    let code = main.code_mut().unwrap();
    code.interface.temp = temps.iter().map(|(n, t)| VarDecl::new(n, t)).collect();
    code.body = Body::St(src.into());
    p
}

fn errors(p: &Project) -> Vec<CompileError> {
    match compile(p) {
        Ok(_) => panic!("expected compile errors"),
        Err(e) => e,
    }
}

#[test]
fn example_project_runs() {
    let p = example_project();
    let mut s = Sim::new(&p);
    s.set("\"Stop\"", 1.0); // NC stop button, not pressed
    s.run(20);
    assert!(!s.on("\"Motor\""));
    s.set("\"Start\"", 1.0);
    s.run(20);
    assert!(s.on("\"Motor\""));
    assert!(s.on("\"Conveyor_DB\".data.running"));
    s.set("\"Start\"", 0.0);
    s.run(1000);
    assert!(s.on("\"Motor\""), "latched");
    let runtime = s.get("\"Conveyor_DB\".data.runtime");
    assert!((990.0..=1020.0).contains(&runtime), "runtime {runtime}");
    s.set("\"Stop\"", 0.0);
    s.run(20);
    assert!(!s.on("\"Motor\""));
    assert_eq!(s.get("\"Conveyor_DB\".tmr.ET"), 0.0);

    // Analog scaling.
    s.set("\"Level\"", 13824.0);
    s.run(10);
    assert_eq!(s.get("\"Data\".level_pct"), 50.0);

    // Blink every 500 ms in OB30, shown on the LED.
    let mut toggles = 0;
    let mut last = s.on("\"Led\"");
    for _ in 0..300 {
        s.run(10);
        if s.on("\"Led\"") != last {
            toggles += 1;
            last = !last;
        }
    }
    assert_eq!(toggles, 6, "3 s of 500 ms blinking");
    assert_eq!(s.on("\"Led\""), s.on("\"Blink\""));
}

#[test]
fn st_control_flow_and_arrays() {
    let src = r#"
        // Sum of squares of 1..10 into an array, with CASE and loops.
        FOR #i := 1 TO 10 DO
            "Data".arr[#i] := #i * #i;
        END_FOR;
        #sum := 0;
        #i := 10;
        WHILE #i > 0 DO
            IF #i = 5 THEN
                #i := #i - 1;
                CONTINUE;
            END_IF;
            #sum := #sum + "Data".arr[#i];
            #i := #i - 1;
        END_WHILE;
        "Data".sum := #sum;   // 385 - 25 = 360
        REPEAT
            #i := #i + 3;
        UNTIL #i > 10 END_REPEAT;
        "Data".i := #i;       // 12
        CASE "Data".sel OF
            1: "Data".res := 10;
            2, 3: "Data".res := 20;
            4..9: "Data".res := 30;
        ELSE
            "Data".res := -1;
        END_CASE;
        "Data".r := SQRT(16.0) + INT_TO_REAL(7) / 2.0;   // 7.5
        "Data".lim := LIMIT(MN := 0, IN := "Data".sum, MX := 100);
        "Data".w := SHL(IN := WORD#16#00F0, N := 4) OR 16#000F;
        "Data".b := "Data".sum > 300 AND NOT ("Data".i <> 12);
        "Data".t := T#1s * 3 + T#500ms;
        "Data".neg := -32768;
        "Data".wrap := "Data".neg - 1;
        "Data".round := REAL_TO_INT(2.5);
        FOR #i := 10 TO 1 BY -3 DO
            "Data".count := "Data".count + 1;    // 10, 7, 4, 1
            IF "Data".count > 100 THEN EXIT; END_IF;
        END_FOR;
    "#;
    let mut p = st_project(&[("i", "Int"), ("sum", "DInt")], src);
    let vars = [
        ("arr", "Array[1..10] of DInt"),
        ("sum", "DInt"),
        ("i", "Int"),
        ("sel", "Int"),
        ("res", "Int"),
        ("r", "Real"),
        ("lim", "DInt"),
        ("w", "Word"),
        ("b", "Bool"),
        ("t", "Time"),
        ("neg", "Int"),
        ("wrap", "Int"),
        ("round", "Int"),
        ("count", "Int"),
    ];
    p.add_block("Data", 1, BlockKind::Db(DataBlock::Global { vars: vars.iter().map(|(n, t)| VarDecl::new(n, t)).collect() }));
    let mut s = Sim::new(&p);
    for (sel, want) in [(1, 10.0), (3, 20.0), (7, 30.0), (12, -1.0)] {
        s.set("\"Data\".sel", sel as f64);
        s.set("\"Data\".count", 0.0);
        s.run(10);
        assert_eq!(s.get("\"Data\".res"), want, "CASE {sel}");
    }
    assert_eq!(s.get("\"Data\".arr[7]"), 49.0);
    assert_eq!(s.get("\"Data\".sum"), 360.0);
    assert_eq!(s.get("\"Data\".i"), 12.0);
    assert_eq!(s.get("\"Data\".r"), 7.5);
    assert_eq!(s.get("\"Data\".lim"), 100.0);
    assert_eq!(s.get("\"Data\".w"), 0x0F0F as f64);
    assert!(s.on("\"Data\".b"));
    assert_eq!(s.get("\"Data\".t"), 3500.0);
    assert_eq!(s.get("\"Data\".wrap"), 32767.0, "Int wraps like a PLC");
    assert_eq!(s.get("\"Data\".round"), 3.0);
    assert_eq!(s.get("\"Data\".count"), 4.0);
}

#[test]
fn fc_with_return_value_and_outputs_by_reference() {
    let mut p = st_project(&[], "\"Out\" := \"Clamp\"(v := \"In\", lo := 10, hi := 20, hit => \"Hit\");\n\"Out2\" := Clamp(5, 1, 3);\n");
    tag(&mut p, "In", "Int", "%MW0");
    tag(&mut p, "Out", "Int", "%MW2");
    tag(&mut p, "Out2", "Int", "%MW4");
    tag(&mut p, "Hit", "Bool", "%M6.0");
    let iface = Interface {
        input: vec![VarDecl::new("v", "Int"), VarDecl::new("lo", "Int"), VarDecl::new("hi", "Int")],
        output: vec![VarDecl::new("hit", "Bool")],
        return_type: "Int".into(),
        ..Default::default()
    };
    let src = "#hit := #v < #lo OR #v > #hi;\nIF #v < #lo THEN #Clamp := #lo; RETURN; END_IF;\n#Clamp := MIN(#v, #hi);\n";
    p.add_block("Clamp", 1, BlockKind::Fc { code: CodeBlock { interface: iface, body: Body::St(src.into()) } });
    let mut s = Sim::new(&p);
    for (v, out, hit) in [(15, 15.0, false), (3, 10.0, true), (99, 20.0, true)] {
        s.set("\"In\"", v as f64);
        s.run(10);
        assert_eq!(s.get("\"Out\""), out);
        assert_eq!(s.on("\"Hit\""), hit);
    }
    assert_eq!(s.get("\"Out2\""), 3.0, "positional arguments, unconnected output");
}

#[test]
fn fb_multi_instances_and_timers_in_st() {
    // An FB with a TON multi-instance, called on two instances from ST.
    let mut p = st_project(&[], "\"Dly1\"(trig := \"A\", t := T#100ms, q => \"QA\");\n\"Dly2\"(trig := \"B\", t := T#300ms);\n\"QB\" := \"Dly2\".q;\n");
    for (n, a) in [("A", "%I0.0"), ("B", "%I0.1"), ("QA", "%Q0.0"), ("QB", "%Q0.1")] {
        tag(&mut p, n, "Bool", a);
    }
    let iface = Interface {
        input: vec![VarDecl::new("trig", "Bool"), VarDecl::new("t", "Time")],
        output: vec![VarDecl::new("q", "Bool")],
        stat: vec![VarDecl::new("tmr", "TON"), VarDecl { initial: "7".into(), ..VarDecl::new("calls", "Int") }],
        ..Default::default()
    };
    let src = "#tmr(IN := #trig, PT := #t, Q => #q);\n#calls := #calls + 1;\n";
    p.add_block("Delay", 1, BlockKind::Fb { code: CodeBlock { interface: iface, body: Body::St(src.into()) } });
    p.add_block("Dly1", 1, BlockKind::Db(DataBlock::Instance { fb: "Delay".into(), start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    p.add_block("Dly2", 2, BlockKind::Db(DataBlock::Instance { fb: "Delay".into(), start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let mut s = Sim::new(&p);
    assert_eq!(s.get("\"Dly1\".calls"), 7.0, "initial value of a static");
    s.set("\"A\"", 1.0);
    s.set("\"B\"", 1.0);
    s.run(150);
    assert!(s.on("\"QA\""));
    assert!(!s.on("\"QB\""));
    s.run(200);
    assert!(s.on("\"QB\""));
    assert_eq!(s.get("\"Dly1\".calls"), 7.0 + 35.0);
}

#[test]
fn ladder_contacts_coils_edges_and_boxes() {
    use plc_core::ladder::*;
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    for (n, t, a) in [
        ("A", "Bool", "%I0.0"),
        ("B", "Bool", "%I0.1"),
        ("Q1", "Bool", "%Q0.0"),
        ("Q2", "Bool", "%Q0.1"),
        ("Latch", "Bool", "%Q0.2"),
        ("Edge", "Bool", "%M0.0"),
        ("Pulses", "Int", "%MW2"),
        ("Cnt", "Int", "%MW4"),
        ("Big", "Bool", "%M0.1"),
        ("Done", "Bool", "%M0.2"),
    ] {
        tag(&mut p, n, t, a);
    }
    p.add_block("Ctr_DB", 1, BlockKind::Db(DataBlock::Instance { fb: "CTU".into(), start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let mut add = FuncBox::new(BoxKind::Add);
    for (pin, op) in [("IN1", "\"Pulses\""), ("IN2", "1"), ("OUT", "\"Pulses\"")] {
        add.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
    }
    let mut ctu = FuncBox::new(BoxKind::Ctu);
    ctu.instance = "\"Ctr_DB\"".into();
    for (pin, op) in [("PV", "3"), ("CV", "\"Cnt\""), ("R", "\"B\"")] {
        ctu.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
    }
    let mut cmp = FuncBox::new(BoxKind::Cmp(CmpOp::Ge));
    for (pin, op) in [("IN1", "\"Cnt\""), ("IN2", "2")] {
        cmp.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
    }
    let networks = vec![
        // Q1 = A AND NOT B; Q2 = A OR B.
        Network {
            elements: vec![LadElem::contact(ContactKind::No, "\"A\""), LadElem::contact(ContactKind::Nc, "\"B\""), LadElem::coil(CoilKind::Normal, "\"Q1\"")],
            ..Default::default()
        },
        Network {
            elements: vec![
                LadElem::Parallel(vec![vec![LadElem::contact(ContactKind::No, "\"A\"")], vec![LadElem::contact(ContactKind::No, "\"B\"")]]),
                LadElem::coil(CoilKind::Normal, "\"Q2\""),
            ],
            ..Default::default()
        },
        // Set on A, reset on B.
        Network { elements: vec![LadElem::contact(ContactKind::No, "\"A\""), LadElem::coil(CoilKind::Set, "\"Latch\"")], ..Default::default() },
        Network { elements: vec![LadElem::contact(ContactKind::No, "\"B\""), LadElem::coil(CoilKind::Reset, "\"Latch\"")], ..Default::default() },
        // Count rising edges of A with an ADD box, and with a CTU.
        Network {
            elements: vec![
                LadElem::Contact { kind: ContactKind::Pos, operand: "\"A\"".into(), edge_mem: "\"Edge\"".into() },
                LadElem::Box(add),
            ],
            ..Default::default()
        },
        Network { elements: vec![LadElem::contact(ContactKind::No, "\"A\""), LadElem::Box(ctu), LadElem::coil(CoilKind::Normal, "\"Done\"")], ..Default::default() },
        Network { elements: vec![LadElem::Box(cmp), LadElem::coil(CoilKind::Normal, "\"Big\"")], ..Default::default() },
    ];
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(networks);
    let mut s = Sim::new(&p);

    s.set("\"A\"", 1.0);
    s.run(10);
    assert!(s.on("\"Q1\"") && s.on("\"Q2\"") && s.on("\"Latch\""));
    s.set("\"B\"", 1.0);
    s.run(10);
    assert!(!s.on("\"Q1\"") && s.on("\"Q2\"") && !s.on("\"Latch\""));
    s.set("\"A\"", 0.0);
    s.set("\"B\"", 0.0);
    s.run(10);
    assert!(!s.on("\"Q2\""));
    assert!(!s.on("\"Latch\""), "reset stays reset");

    for _ in 0..3 {
        s.set("\"A\"", 1.0);
        s.run(30);
        s.set("\"A\"", 0.0);
        s.run(30);
    }
    assert_eq!(s.get("\"Pulses\""), 4.0, "one per rising edge (the first was in the A/B test)");
    // CTU was reset by B in the second cycle, then counted 3 more edges.
    assert_eq!(s.get("\"Cnt\""), 3.0);
    assert!(s.on("\"Done\""));
    assert!(s.on("\"Big\""));

    // Power-flow traces: network 1 with A on, B off: all three elements powered.
    s.set("\"A\"", 1.0);
    s.run(10);
    let main = p.blocks.iter().find(|b| b.name == "Main").unwrap().id;
    let trace = |path: &[usize]| s.plc.vm.traces[s.c.debug.traces[&(main, 0, path.to_vec())] as usize];
    assert_eq!(trace(&[0]), 1);
    assert_eq!(trace(&[1]), 1);
    let trace2 = |path: &[usize]| s.plc.vm.traces[s.c.debug.traces[&(main, 1, path.to_vec())] as usize];
    assert_eq!(trace2(&[0, 0, 0]), 1, "branch A conducts");
    assert_eq!(trace2(&[0, 1, 0]), 0, "branch B does not");
}

#[test]
fn compile_errors_are_located() {
    let p = st_project(&[("x", "Int"), ("r", "Real")], "#x := 1;\n#x := #r;\n#y := 2;\n#x := 70000;\n#x := 'a';\n");
    let e = errors(&p);
    // Parse errors stop at the first one.
    assert_eq!(e.len(), 1, "{e:#?}");
    assert!(e[0].message.contains("strings"));

    let p = st_project(&[("x", "Int"), ("r", "Real")], "#x := 1;\n#x := #r;\n#y := 2;\n#x := 70000;\nIF #x THEN END_IF;\n");
    let e = errors(&p);
    let msgs: Vec<(&str, &str)> = e.iter().map(|e| (e.detail.as_str(), e.message.as_str())).collect();
    assert_eq!(e.len(), 4, "{msgs:#?}");
    assert!(e[0].detail.starts_with("line 2") && e[0].message.contains("REAL_TO_INT"), "{msgs:?}");
    assert!(e[1].detail.starts_with("line 3") && e[1].message.contains("#y"), "{msgs:?}");
    assert!(e[2].detail.starts_with("line 4") && e[2].message.contains("outside the range"), "{msgs:?}");
    assert!(e[3].detail.starts_with("line 5") && e[3].message.contains("Bool"), "{msgs:?}");
}

#[test]
fn runtime_faults_map_to_source_lines() {
    let mut p = st_project(&[], "\"A\" := 1;\n\"Q\" := 10 / \"A\";\n\"Arr\".v[\"A\" + 5] := 1;\n");
    tag(&mut p, "A", "Int", "%MW0");
    tag(&mut p, "Q", "Int", "%MW2");
    p.add_block("Arr", 1, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("v", "Array[0..3] of Int")] }));
    let c = compile(&p).unwrap();
    let mut plc = Plc::new(c.program.clone());
    plc.start(0, false).unwrap();
    let f = plc.cycle(10).unwrap_err();
    assert!(matches!(f.at.fault, plc_vm::Fault::IndexOutOfRange { index: 6, .. }), "{f:?}");
    let (_, loc) = c.debug.locate(f.at.pc).unwrap();
    assert_eq!(loc, SrcLoc::Line(3));
}

#[test]
fn image_round_trips_and_detects_corruption() {
    use plc_vm::image::{Image, ImageError};
    let p = example_project();
    let c = compile(&p).unwrap();
    let image = build_image(&p, &c).unwrap();
    let bytes = image.encode();
    let back = Image::decode(&bytes).unwrap();
    assert_eq!(back, image);
    assert_eq!(back.io.len(), 5);
    let (name, _, device, id) = Image::peek(&bytes).unwrap();
    assert_eq!((name.as_str(), device.as_str()), ("Conveyor demo", "Raspberry Pi Pico (RP2040)"));
    assert_eq!(id, plc_vm::image::checksum(&bytes));

    let mut bad = bytes.clone();
    bad[bytes.len() / 2] ^= 0x40;
    assert_eq!(Image::decode(&bad), Err(ImageError::BadChecksum));
    assert_eq!(Image::decode(&bytes[..bytes.len() - 9]), Err(ImageError::BadChecksum));
    assert_eq!(Image::decode(b"hello world!"), Err(ImageError::BadMagic));
}

#[test]
fn runtime_drives_gpio_from_the_program() {
    use plc_vm::image::{Image, IoPoint};
    use plc_vm::runtime::{Gpio, Runtime};
    use std::collections::HashMap;

    #[derive(Default)]
    struct Board {
        pins: HashMap<u8, bool>,
        adc: HashMap<u8, u16>,
        configured: usize,
    }
    impl Gpio for Board {
        fn configure(&mut self, io: &[IoPoint]) {
            self.configured = io.len();
        }
        fn read(&mut self, g: u8) -> bool {
            self.pins.get(&g).copied().unwrap_or(false)
        }
        fn read_analog(&mut self, g: u8) -> u16 {
            self.adc.get(&g).copied().unwrap_or(0)
        }
        fn write(&mut self, g: u8, on: bool) {
            self.pins.insert(g, on);
        }
        fn write_pwm(&mut self, _: u8, _: u16) {}
    }

    let p = example_project();
    let c = compile(&p).unwrap();
    let bytes = build_image(&p, &c).unwrap().encode();
    let mut rt = Runtime::load(Image::decode(&bytes).unwrap(), 1, 256 * 1024).unwrap();
    let mut hw = Board::default();
    hw.configure(&rt.io);
    // Start: GPIO2, pull-up, inverted (pressed = low). Stop: GPIO3, NC (high = not pressed).
    hw.pins.insert(2, true);
    hw.pins.insert(3, true);
    hw.adc.insert(26, 4095);
    rt.start(0, false, &mut hw).unwrap();
    let mut now = 0;
    let mut run = |rt: &mut Runtime, hw: &mut Board, ms: i64| {
        let end = now + ms;
        while now < end {
            now = rt.poll(now, hw).min(end);
        }
    };
    run(&mut rt, &mut hw, 50);
    assert_eq!(hw.pins.get(&15), Some(&false), "motor off");
    hw.pins.insert(2, false); // press Start
    run(&mut rt, &mut hw, 50);
    hw.pins.insert(2, true);
    run(&mut rt, &mut hw, 50);
    assert_eq!(hw.pins.get(&15), Some(&true), "motor latched on");
    let (addr, _) = c.resolve("\"Level\"", None).unwrap();
    assert_eq!(rt.plc.vm.read(plc_vm::Ty::I16, addr).unwrap(), 27648, "full-scale analog");
    // The LED blinks from OB30.
    let mut seen = std::collections::HashSet::new();
    for _ in 0..20 {
        run(&mut rt, &mut hw, 100);
        seen.insert(hw.pins.get(&25).copied());
    }
    assert!(seen.contains(&Some(true)) && seen.contains(&Some(false)));
    rt.stop(&mut hw);
    assert_eq!(hw.pins.get(&15), Some(&false), "outputs off at STOP");
    assert_eq!(hw.pins.get(&25), Some(&false));
}

#[test]
fn bit_strings_take_negative_values() {
    use crate::codegen::{const_value, ConstVal};
    use plc_core::types::Elementary as E;
    let word = CType::Elem(E::Word);
    let dword = CType::Elem(E::DWord);
    // Watch table values and initial values: stored as two's complement.
    assert_eq!(const_value("-1", &word), Ok(ConstVal::Int(0xFFFF)));
    assert_eq!(const_value("-50000", &dword), Ok(ConstVal::Int(0xFFFF_3CB0)));
    assert_eq!(const_value("-128", &CType::Elem(E::Byte)), Ok(ConstVal::Int(0x80)));
    assert_eq!(const_value("65535", &word), Ok(ConstVal::Int(0xFFFF)));
    assert!(const_value("-32769", &word).unwrap_err().contains("-32768..65535"));
    // Unsigned integers still refuse negatives; signed ones keep their sign.
    assert!(const_value("-1", &CType::Elem(E::UInt)).is_err());
    assert_eq!(const_value("-1", &CType::Elem(E::Int)), Ok(ConstVal::Int(-1)));

    // In code: assigning and comparing a negative literal works on the bit pattern.
    let mut p = st_project(&[], "\"W\" := -1;\n\"D\" := DWORD#-2;\n\"Same\" := \"W\" = -1;\n");
    tag(&mut p, "W", "Word", "%MW0");
    tag(&mut p, "D", "DWord", "%MD2");
    tag(&mut p, "Same", "Bool", "%M6.0");
    let mut s = Sim::new(&p);
    s.run(10);
    assert_eq!(s.get("\"W\""), 65535.0);
    assert_eq!(s.get("\"D\""), 4294967294.0);
    assert!(s.on("\"Same\""));
}

fn start(name: &str, value: &str) -> StartValue {
    StartValue { name: name.into(), value: value.into() }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.05
}

#[test]
fn rfg_ramps_at_its_rates_and_limits() {
    let mut p = st_project(&[], "\"RFG_1\"(SP := \"SP\", Run := \"Run\", Disable := \"Dis\", SP_Out => \"Out\", At_SP => \"At\");\n");
    for (n, t, a) in [("SP", "Real", "%MD0"), ("Run", "Bool", "%M4.0"), ("Dis", "Bool", "%M4.1"), ("At", "Bool", "%M4.2"), ("Out", "Real", "%MD8")] {
        tag(&mut p, n, t, a);
    }
    let rfg = DataBlock::Instance {
        fb: "TPO_RFG".into(),
        start: vec![start("AccRate", "10.0"), start("DecRate", "20.0"), start("MaxValue", "50.0"), start("MinValue", "-50.0")],
        web: None,
        opcua: None,
        modbus: None,
        logix: None,
        csv: None,
        pndev: None,
    };
    p.add_block("RFG_1", 1, BlockKind::Db(rfg));
    p.add_block("RFG_2", 2, BlockKind::Db(DataBlock::instance("TPO_RFG")));
    let mut s = Sim::new(&p);
    // Defaults where there is no start value.
    assert_eq!(s.get("\"RFG_2\".MaxValue"), 100.0);
    assert_eq!(s.get("\"RFG_2\".AccRate"), 10.0);
    assert_eq!(s.get("\"RFG_1\".DecRate"), 20.0);

    // The first call only starts the clock.
    s.run(10);
    // Away from 0 at AccRate (10/s).
    s.set("\"SP\"", 30.0);
    s.set("\"Run\"", 1.0);
    s.run(1000);
    assert!(close(s.get("\"Out\""), 10.0), "{}", s.get("\"Out\""));
    assert!(!s.on("\"At\""));
    s.run(2100);
    assert!(close(s.get("\"Out\""), 30.0) && s.on("\"At\""));
    // The setpoint is limited to MaxValue.
    s.set("\"SP\"", 100.0);
    s.run(2100);
    assert!(close(s.get("\"Out\""), 50.0) && s.on("\"At\""));
    // Run off: down to 0 at DecRate (20/s).
    s.set("\"Run\"", 0.0);
    s.run(1000);
    assert!(close(s.get("\"Out\""), 30.0), "{}", s.get("\"Out\""));
    assert!(!s.on("\"At\""));
    s.run(1600);
    assert_eq!(s.get("\"Out\""), 0.0);
    // Negative setpoints ramp away from 0 at AccRate too.
    s.set("\"SP\"", -20.0);
    s.set("\"Run\"", 1.0);
    s.run(1000);
    assert!(close(s.get("\"Out\""), -10.0), "{}", s.get("\"Out\""));
    // Disable: no ramp.
    s.set("\"Dis\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"Out\""), -20.0);
    // Through 0: towards it at DecRate, then away at AccRate.
    s.set("\"Dis\"", 0.0);
    s.set("\"SP\"", 20.0);
    s.run(1000);
    assert!(close(s.get("\"Out\""), 0.0), "{}", s.get("\"Out\""));
    s.run(1000);
    assert!(close(s.get("\"Out\""), 10.0), "{}", s.get("\"Out\""));
    // Configuration can be changed by the program or a watch table.
    s.set("\"RFG_1\".AccRate", 0.0);
    s.run(10);
    assert_eq!(s.get("\"Out\""), 20.0, "a rate of 0 jumps");
}

#[test]
fn rc_servo_ramps_and_drives_a_servo_output() {
    use plc_core::ladder::*;
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    for (n, t, a) in [("Move", "Bool", "%M0.0"), ("Done", "Bool", "%M0.1"), ("Pos", "Real", "%MD4"), ("Servo", "Int", "%QW64")] {
        tag(&mut p, n, t, a);
    }
    p.io.push(plc_core::io::IoChannel::new(16, plc_core::io::IoMode::ServoOut));
    p.reassign_io();
    p.add_block("Servo_1", 1, BlockKind::Db(DataBlock::instance("TPO_RCServo")));
    let mut b = FuncBox::new(BoxKind::Tpo(plc_core::tpo::TpoType::RcServo));
    b.instance = "\"Servo_1\"".into();
    for (pin, op) in [("Position", "\"Pos\""), ("Pulse", "\"Servo\"")] {
        b.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
    }
    let net = Network {
        elements: vec![LadElem::contact(ContactKind::No, "\"Move\""), LadElem::Box(b), LadElem::coil(CoilKind::Normal, "\"Done\"")],
        ..Default::default()
    };
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(vec![net]);
    let mut s = Sim::new(&p);
    s.run(10);
    assert_eq!(s.get("\"Servo\""), 1000.0, "position 0 = MinPulse");
    // 90° at the default 90°/s.
    s.set("\"Pos\"", 90.0);
    s.set("\"Move\"", 1.0);
    s.run(500);
    assert!(close(s.get("\"Servo_1\".ActPos"), 45.0), "{}", s.get("\"Servo_1\".ActPos"));
    assert!((s.get("\"Servo\"") - 1250.0).abs() <= 1.0);
    assert!(!s.on("\"Done\""));
    s.run(600);
    assert_eq!(s.get("\"Servo\""), 1500.0);
    assert!(s.on("\"Done\""), "InPos drives the rung");
    // Move off: hold.
    s.set("\"Move\"", 0.0);
    s.set("\"Pos\"", 0.0);
    s.run(500);
    assert_eq!(s.get("\"Servo\""), 1500.0);
    // Beyond the range: limited to 180°.
    s.set("\"Pos\"", 400.0);
    s.set("\"Move\"", 1.0);
    s.run(1100);
    assert_eq!(s.get("\"Servo\""), 2000.0);
    // In percent, 0..100 % spans the pulse range.
    s.set("\"Servo_1\".Unit", 1.0);
    s.set("\"Pos\"", 25.0);
    s.set("\"Servo_1\".DecRate", 0.0);
    s.run(10);
    assert_eq!(s.get("\"Servo\""), 1250.0);
    // A servo output turns the pulse width into a 50 Hz duty cycle.
    assert_eq!(plc_vm::runtime::servo_duty(1500), 2073);
    assert_eq!(plc_vm::runtime::servo_duty(0), 0);
}

#[test]
fn tpo_parameters_match_the_vm_layout() {
    use plc_core::tpo::TpoType;
    use plc_vm::stdfb::Param;
    use plc_vm::StdFb;
    for t in TpoType::ALL {
        let s = StdFb::from_name(t.fb_name()).unwrap();
        let ty_of = |n: &str| crate::ctypes::std_field_type(s, s.field(n).unwrap_or_else(|| panic!("{n}")).1);
        for prm in t.params() {
            let f = s.field(prm.name).unwrap();
            assert_eq!(f.3, Param::Config, "{}", prm.name);
            assert_eq!(ty_of(prm.name), crate::ctypes::CType::Elem(prm.data_type.parse::<plc_core::types::DataType>().map(|d| match d {
                plc_core::types::DataType::Elementary(e) => e,
                _ => unreachable!(),
            }).unwrap()));
        }
        for pin in t.inputs() {
            assert_eq!(s.field(pin.name).unwrap().3, Param::In, "{}", pin.name);
        }
        for pin in t.outputs() {
            assert_eq!(s.field(pin.name).unwrap().3, Param::Out, "{}", pin.name);
        }
        assert_eq!(s.fields().len(), t.params().len() + t.inputs().len() + t.outputs().len());
        assert_eq!(s.power_input(), t.power_input());
        assert_eq!(s.power_output(), t.power_output());
    }
}

#[test]
fn bad_start_values_are_reported() {
    let mut p = st_project(&[], "");
    p.add_block("RFG_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_RFG".into(), start: vec![start("AccRate", "fast")], web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let e = errors(&p);
    assert!(e.iter().any(|e| e.detail.contains("AccRate")), "{e:?}");
    let mut p = st_project(&[], "");
    p.add_block("RFG_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_RFG".into(), start: vec![start("Speed", "1.0")], web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let d = plc_core::validate::check(&p);
    assert!(d.iter().any(|d| d.message.contains("'Speed'")), "{d:?}");
}

/// Board stand-in for fast I/O: encoder counts set by the test, steppers that step
/// like the runtimes' step generator.
#[derive(Default)]
struct FastHw {
    counts: std::collections::HashMap<u8, i32>,
    steppers: std::collections::HashMap<u8, plc_vm::hsio::StepGen>,
    pixels: std::collections::HashMap<u8, Vec<u8>>,
    /// Serial ports: what was sent, and what waits to be received.
    sent: std::collections::HashMap<u8, Vec<u8>>,
    incoming: std::collections::HashMap<u8, std::collections::VecDeque<u8>>,
    /// Sent telegrams come back on the same port, as with TX wired to RX.
    loopback: bool,
}

impl plc_vm::runtime::Gpio for FastHw {
    fn configure(&mut self, _: &[plc_vm::image::IoPoint]) {}
    fn read(&mut self, _: u8) -> bool {
        false
    }
    fn read_analog(&mut self, _: u8) -> u16 {
        0
    }
    fn write(&mut self, _: u8, _: bool) {}
    fn write_pwm(&mut self, _: u8, _: u16) {}
    fn read_count(&mut self, gpio: u8) -> i32 {
        match self.steppers.get(&gpio) {
            Some(g) => g.pos,
            None => self.counts.get(&gpio).copied().unwrap_or(0),
        }
    }
    fn write_stepper(&mut self, gpio: u8, target: i32, speed: u32) {
        self.steppers.entry(gpio).or_default().set(target, speed);
    }
    fn write_pixels(&mut self, gpio: u8, bytes: &[u8]) {
        self.pixels.insert(gpio, bytes.to_vec());
    }
    fn serial_read(&mut self, gpio: u8, buf: &mut [u8]) -> Option<usize> {
        let q = self.incoming.entry(gpio).or_default();
        let n = q.len().min(buf.len());
        for b in buf.iter_mut().take(n) {
            *b = q.pop_front().unwrap();
        }
        Some(n)
    }
    fn serial_write(&mut self, gpio: u8, bytes: &[u8]) -> bool {
        self.sent.entry(gpio).or_default().extend_from_slice(bytes);
        if self.loopback {
            self.incoming.entry(gpio).or_default().extend(bytes);
        }
        true
    }
}

impl Sim {
    /// Runs like a device: inputs, cycle, outputs every 10 ms, with the step
    /// generators running in between at 1 µs resolution.
    fn run_hw(&mut self, ms: i64, io: &[plc_vm::image::IoPoint], hw: &mut FastHw) {
        let end = self.now + ms;
        while self.now < end {
            plc_vm::runtime::read_inputs(&mut self.plc, io, hw, self.now + 10);
            self.plc.cycle(self.now + 10).unwrap_or_else(|f| panic!("PLC fault: {f:?}"));
            plc_vm::runtime::write_outputs(&mut self.plc, io, hw);
            for us in 0..10_000u64 {
                for g in hw.steppers.values_mut() {
                    g.poll(self.now as u64 * 1000 + us);
                }
            }
            self.now += 10;
        }
    }
}

#[test]
fn stepper_positions_exactly_jogs_and_homes() {
    use plc_core::io::{IoChannel, IoMode};
    let mut p = st_project(
        &[],
        "\"Stepper_1\"(Move := \"Go\", Jog_Fwd := \"Fwd\", Home := \"Home\", Position := \"Pos_SP\", ActSteps := \"St_pos\",\n    Target => \"St_target\", Speed => \"St_speed\", ActPos => \"Act\", InPos => \"InPos\", Busy => \"Busy\");\n",
    );
    p.io.push(IoChannel::new(2, IoMode::Stepper { dir: 3 }));
    p.reassign_io();
    let addrs = p.io[0].addresses();
    assert_eq!(addrs[0].0, "%QD128");
    for (n, a) in [("St_target", &addrs[0].0), ("St_speed", &addrs[1].0), ("St_pos", &addrs[2].0)] {
        tag(&mut p, n, "DInt", a);
    }
    for (n, t, a) in [("Go", "Bool", "%M0.0"), ("Fwd", "Bool", "%M0.1"), ("Home", "Bool", "%M0.2"), ("InPos", "Bool", "%M0.3"), ("Busy", "Bool", "%M0.4"), ("Pos_SP", "Real", "%MD4"), ("Act", "Real", "%MD8")] {
        tag(&mut p, n, t, a);
    }
    let cfg = ["StepsPerUnit=100.0", "MaxSpeed=10.0", "Acc=20.0", "Dec=20.0", "JogSpeed=1.0", "HomePos=2.0"];
    let start = cfg.iter().map(|kv| kv.split_once('=').map(|(k, v)| start(k, v)).unwrap()).collect();
    p.add_block("Stepper_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_Stepper".into(), start, web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let mut s = Sim::new(&p);
    let image = crate::build_image(&p, &s.c).unwrap();
    let mut hw = FastHw::default();
    s.run_hw(50, &image.io, &mut hw);
    assert_eq!(s.get("\"Act\""), 2.0, "starts at HomePos");

    // 5 units forward: 500 steps, at most 1000 steps/s.
    s.set("\"Pos_SP\"", 7.0);
    s.set("\"Go\"", 1.0);
    let mut top = 0.0f64;
    for _ in 0..30 {
        s.run_hw(100, &image.io, &mut hw);
        top = top.max(s.get("\"St_speed\""));
    }
    assert_eq!(hw.steppers[&2].pos, 500);
    assert!(top <= 1000.0 && top > 500.0, "top speed {top}");
    s.run_hw(20, &image.io, &mut hw);
    assert!(s.on("\"InPos\"") && !s.on("\"Busy\""));
    assert_eq!(s.get("\"Act\""), 7.0);

    // Back past the start: negative steps.
    s.set("\"Pos_SP\"", 1.5);
    s.run_hw(3000, &image.io, &mut hw);
    assert_eq!(hw.steppers[&2].pos, -50);
    assert!(s.on("\"InPos\""));
    assert_eq!(s.get("\"St_pos\""), -50.0);

    // Jog forward for a second at 1 unit/s (100 steps/s), then stop.
    s.set("\"Go\"", 0.0);
    s.set("\"Fwd\"", 1.0);
    s.run_hw(1000, &image.io, &mut hw);
    s.set("\"Fwd\"", 0.0);
    s.run_hw(200, &image.io, &mut hw);
    let jogged = hw.steppers[&2].pos + 50;
    assert!((90..=105).contains(&jogged), "jogged {jogged} steps");
    assert!(!s.on("\"Busy\"") && !s.on("\"InPos\""));

    // Home: here becomes HomePos (2.0), without moving.
    let here = hw.steppers[&2].pos;
    s.set("\"Home\"", 1.0);
    s.run_hw(20, &image.io, &mut hw);
    assert_eq!(s.get("\"Act\""), 2.0);
    assert_eq!(hw.steppers[&2].pos, here);
    s.set("\"Home\"", 0.0);
    s.set("\"Pos_SP\"", 3.0);
    s.set("\"Go\"", 1.0);
    s.run_hw(2000, &image.io, &mut hw);
    assert_eq!(hw.steppers[&2].pos, here + 100);

    // Turning the reverse round mid-move: it slows down before reversing.
    s.set("\"Pos_SP\"", 13.0);
    s.run_hw(400, &image.io, &mut hw);
    let ahead = hw.steppers[&2].pos;
    s.set("\"Pos_SP\"", 3.0);
    s.run_hw(100, &image.io, &mut hw);
    assert!(hw.steppers[&2].pos > ahead, "still going forward while braking");
    s.run_hw(3000, &image.io, &mut hw);
    assert_eq!(hw.steppers[&2].pos, here + 100);

    // STOP switches the step output off.
    plc_vm::runtime::outputs_off(&image.io, &mut hw);
    s.set("\"Pos_SP\"", 50.0);
    for us in 0..100_000 {
        hw.steppers.get_mut(&2).unwrap().poll(10_000_000_000 + us);
    }
    assert_eq!(hw.steppers[&2].pos, here + 100);
}

#[test]
fn encoder_dial_steps_a_value() {
    use plc_core::io::{IoChannel, IoMode};
    let mut p = st_project(&[], "\"Dial_1\"(Enable := \"En\", Set := \"Set\", SetValue := 50.0, Count := \"Knob\", Value => \"Val\", Changed => \"Chg\");\n");
    p.io.push(IoChannel::new(4, IoMode::Encoder { b: 5 }));
    p.reassign_io();
    assert_eq!(p.io[0].address, "%ID128");
    for (n, t, a) in [("Knob", "DInt", "%ID128"), ("En", "Bool", "%M0.0"), ("Set", "Bool", "%M0.1"), ("Chg", "Bool", "%M0.2"), ("Val", "Real", "%MD4")] {
        tag(&mut p, n, t, a);
    }
    let start = vec![start("Step", "0.5"), start("MinValue", "-1.0"), start("MaxValue", "2.0"), start("Initial", "1.0")];
    p.add_block("Dial_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_EncDial".into(), start, web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let mut s = Sim::new(&p);
    let image = crate::build_image(&p, &s.c).unwrap();
    let mut hw = FastHw::default();
    hw.counts.insert(4, 1000);
    s.run_hw(20, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), 1.0, "Initial");
    assert_eq!(s.get("\"Knob\""), 1000.0);
    // Disabled: turns are ignored.
    hw.counts.insert(4, 1008);
    s.run_hw(20, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), 1.0);
    // Two clicks up (8 counts), with 3 counts left over that make no click.
    s.set("\"En\"", 1.0);
    hw.counts.insert(4, 1019);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), 2.0);
    assert!(s.on("\"Chg\""));
    s.run_hw(10, &image.io, &mut hw);
    assert!(!s.on("\"Chg\""), "for one cycle");
    // The leftover counts complete the next click; at MaxValue it stops.
    hw.counts.insert(4, 1020);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), 2.0);
    // Down through the bottom: stops at MinValue.
    hw.counts.insert(4, 1020 - 40);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), -1.0);
    // Wrapping: one click down from the bottom goes to the top.
    s.set("\"Dial_1\".AtLimit", 1.0);
    hw.counts.insert(4, 1020 - 44);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), 2.0);
    hw.counts.insert(4, 1020 - 40);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), -1.0);
    // Set, limited to the range.
    s.set("\"Set\"", 1.0);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), 2.0);
    // The count wraps around at 32 bits without a jump.
    s.set("\"Set\"", 0.0);
    s.set("\"Dial_1\".AtLimit", 0.0);
    s.set("\"Dial_1\".MinValue", -100.0);
    hw.counts.insert(4, i32::MAX - 1);
    s.run_hw(10, &image.io, &mut hw);
    let v = s.get("\"Val\"");
    hw.counts.insert(4, (i32::MAX - 1).wrapping_add(4));
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(s.get("\"Val\""), (v + 0.5).min(2.0));
}

#[test]
fn encoder_position_and_speed() {
    let mut p = st_project(&[], "\"EncPos_1\"(Enable := TRUE, Home := \"Home\", Count := \"Cnt\", Position => \"Pos\", Velocity => \"Vel\", Homed => \"Homed\");\n");
    for (n, t, a) in [("Cnt", "DInt", "%MD0"), ("Home", "Bool", "%M4.0"), ("Homed", "Bool", "%M4.1"), ("Pos", "Real", "%MD8"), ("Vel", "Real", "%MD12")] {
        tag(&mut p, n, t, a);
    }
    let start = vec![start("CountsPerUnit", "100.0"), start("HomePos", "10.0"), start("VelFilter", "0.0")];
    p.add_block("EncPos_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_EncPos".into(), start, web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let mut s = Sim::new(&p);
    s.set("\"Cnt\"", -500.0);
    s.run(10);
    assert_eq!(s.get("\"Pos\""), 10.0, "starts at HomePos");
    assert!(!s.on("\"Homed\""));
    // 2 units/s: 2 counts per 10 ms cycle.
    for _ in 0..50 {
        s.set("\"Cnt\"", s.get("\"Cnt\"") + 2.0);
        s.run(10);
    }
    assert!(close(s.get("\"Pos\""), 11.0), "{}", s.get("\"Pos\""));
    assert!(close(s.get("\"Vel\""), 2.0), "{}", s.get("\"Vel\""));
    // Home here.
    s.set("\"Home\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"Pos\""), 10.0);
    assert!(s.on("\"Homed\""));
    assert_eq!(s.get("\"Vel\""), 0.0);
    // Reversed counting.
    s.set("\"EncPos_1\".Direction", 1.0);
    s.set("\"Cnt\"", s.get("\"Cnt\"") + 100.0);
    s.run(10);
    assert_eq!(s.get("\"Pos\""), 9.0);
}

#[test]
fn neopixel_effects_reach_the_string() {
    use plc_core::io::{IoChannel, IoMode};
    let mut p = st_project(
        &[("i", "Int")],
        "IF \"Mode\" = 6 THEN\n    FOR #i := 0 TO 3 DO\n        \"Strip_1\"(Enable := \"En\", Mode := 6, Index := #i, Color := SHL(IN := DWORD#16#10, N := #i), Set := TRUE);\n    END_FOR;\nELSE\n    \"Strip_1\"(Enable := \"En\", Mode := \"Mode\", Color := 16#FF8000, Color2 := 16#000010, Value := \"Val\");\nEND_IF;\n",
    );
    for (n, t, a) in [("En", "Bool", "%M0.0"), ("Mode", "Int", "%MW2"), ("Val", "Real", "%MD4")] {
        tag(&mut p, n, t, a);
    }
    p.io.push(IoChannel::new(4, IoMode::NeoPixel));
    p.reassign_io();
    let start = vec![start("Count", "4"), start("Brightness", "100.0"), start("Speed", "2.0"), start("Pin", "4")];
    p.add_block("Strip_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_NeoPixel".into(), start, web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    assert!(plc_core::validate::check(&p).iter().all(|d| d.severity != plc_core::validate::Severity::Error), "{:?}", plc_core::validate::check(&p));
    let mut s = Sim::new(&p);
    let image = crate::build_image(&p, &s.c).unwrap();
    assert!(image.io.iter().any(|io| io.kind == plc_vm::image::IoKind::NeoPixel));
    let mut hw = FastHw::default();
    let px = |hw: &FastHw| hw.pixels[&4].chunks(3).map(|c| [c[0], c[1], c[2]]).collect::<Vec<_>>();
    // Disabled: dark.
    s.set("\"Mode\"", 1.0);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(px(&hw), vec![[0, 0, 0]; 4]);
    // Solid orange, sent as GRB.
    s.set("\"En\"", 1.0);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(px(&hw), vec![[0x80, 0xFF, 0]; 4]);
    // RGB order, half brightness.
    s.set("\"Strip_1\".ColorOrder", 1.0);
    s.set("\"Strip_1\".Brightness", 50.0);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(px(&hw), vec![[128, 64, 0]; 4]);
    s.set("\"Strip_1\".ColorOrder", 0.0);
    s.set("\"Strip_1\".Brightness", 100.0);
    // Bar graph: 62.5 % of 4 LEDs is two and a half.
    s.set("\"Mode\"", 3.0);
    s.set("\"Val\"", 62.5);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(px(&hw), vec![[0x80, 0xFF, 0], [0x80, 0xFF, 0], [0x40, 0x80, 8], [0, 0, 0x10]]);
    // Chase at 2 LEDs/s: the head moves two LEDs a second, with a tail.
    s.set("\"Mode\"", 4.0);
    s.run_hw(10, &image.io, &mut hw);
    let head = |hw: &FastHw| px(hw).iter().position(|c| *c == [0x80, 0xFF, 0]).unwrap();
    let h0 = head(&hw);
    s.run_hw(500, &image.io, &mut hw);
    assert_eq!(head(&hw), (h0 + 1) % 4);
    assert_eq!(px(&hw)[(h0 + 4) % 4], [0x33, 0x66, 0x0A], "tail: 40 % of the way to Color");
    // Blink at 2 Hz: Color, then Color2, a quarter second apart.
    s.set("\"Mode\"", 2.0);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..10 {
        s.run_hw(50, &image.io, &mut hw);
        seen.insert(px(&hw)[0]);
    }
    assert_eq!(seen.len(), 2);
    // Rainbow: every LED a different colour.
    s.set("\"Mode\"", 5.0);
    s.run_hw(10, &image.io, &mut hw);
    let c = px(&hw);
    assert!(c[0] != c[1] && c[1] != c[2] && c[2] != c[3]);
    // Manual: LED i gets 16#10 << i.
    s.set("\"Mode\"", 6.0);
    s.run_hw(10, &image.io, &mut hw);
    assert_eq!(px(&hw), vec![[0, 0, 0x10], [0, 0, 0x20], [0, 0, 0x40], [0, 0, 0x80]]);
    // STOP switches the string off.
    plc_vm::runtime::outputs_off(&image.io, &mut hw);
    assert!(hw.pixels[&4].is_empty());
}

#[test]
fn neopixel_pins_are_checked() {
    use plc_core::io::{IoChannel, IoMode};
    use plc_core::validate::{check as validate, Severity};
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    p.io.push(IoChannel::new(4, IoMode::NeoPixel));
    let errors = |p: &Project| validate(p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| d.message).collect::<Vec<_>>();
    assert!(errors(&p).iter().any(|m| m.contains("no TPO_NeoPixel has Pin = 4")));
    p.add_block("Strip_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_NeoPixel".into(), start: vec![start("Pin", "4")], web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    assert!(errors(&p).is_empty(), "{:?}", errors(&p));
    p.add_block("Strip_2", 2, BlockKind::Db(DataBlock::Instance { fb: "TPO_NeoPixel".into(), start: vec![start("Pin", "4")], web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    assert!(errors(&p).iter().any(|m| m.contains("2 TPO_NeoPixel objects")));
    // On a Pi, only SPI0 MOSI (GPIO10) can drive a string.
    let pi = plc_core::io::Device::RaspberryPi4;
    assert!(IoMode::NeoPixel.supported_by(&pi.pin(10).unwrap()));
    assert!(!IoMode::NeoPixel.supported_by(&pi.pin(4).unwrap()));
}

/// A project with a serial port on GPIO0/1, sending DB1 "Tx" and receiving into DB2
/// "Rx" (3 Ints each).
fn serial_project(settings: &[(&str, &str)]) -> Project {
    use plc_core::io::{IoChannel, IoMode};
    let mut p = st_project(
        &[],
        "\"Link\"(Enable := \"En\", Send := \"Go\", Reset := \"Clear\", Valid => \"Ok\", NewData => \"New\",\n    GoodCount => \"Good\", BadCount => \"Bad\", SentCount => \"Sent\");\n",
    );
    for (n, t, a) in [
        ("En", "Bool", "%M0.0"),
        ("Go", "Bool", "%M0.1"),
        ("Clear", "Bool", "%M0.2"),
        ("Ok", "Bool", "%M0.3"),
        ("New", "Bool", "%M0.4"),
        ("Good", "DInt", "%MD4"),
        ("Bad", "DInt", "%MD8"),
        ("Sent", "DInt", "%MD12"),
    ] {
        tag(&mut p, n, t, a);
    }
    p.io.push(IoChannel::new(0, IoMode::Serial { rx: 1 }));
    p.reassign_io();
    for (name, n) in [("Tx", 1), ("Rx", 2)] {
        p.add_block(name, n, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("w", "Array[1..3] of Int")] }));
    }
    let mut sv = vec![start("Pin", "0"), start("Words", "3"), start("SendDB", "1"), start("RecvDB", "2")];
    sv.extend(settings.iter().map(|(n, v)| start(n, v)));
    p.add_block("Link", 3, BlockKind::Db(DataBlock::Instance { fb: "TPO_Serial".into(), start: sv, web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let diags = plc_core::validate::check(&p);
    assert!(diags.iter().all(|d| d.severity != plc_core::validate::Severity::Error), "{diags:?}");
    p
}

#[test]
fn serial_telegrams_go_between_dbs() {
    for (bits, check) in [("8", "0"), ("8", "2"), ("7", "1")] {
        let p = serial_project(&[("DataBits", bits), ("Checksum", check), ("Timeout", "200")]);
        let mut s = Sim::new(&p);
        let image = crate::build_image(&p, &s.c).unwrap();
        let mut hw = FastHw { loopback: true, ..Default::default() };
        for (i, v) in [1234.0, -2.0, 32767.0].iter().enumerate() {
            s.set(&format!("\"Tx\".w[{}]", i + 1), *v);
        }
        // Disabled: nothing goes out.
        s.set("\"Go\"", 1.0);
        s.run_hw(20, &image.io, &mut hw);
        assert!(hw.sent.get(&0).is_none_or(|v| v.is_empty()));
        s.set("\"Go\"", 0.0);
        s.set("\"En\"", 1.0);
        s.run_hw(20, &image.io, &mut hw);
        assert!(!s.on("\"Ok\""));
        // A rising edge of Send sends one telegram; it comes back and lands in Rx.
        s.set("\"Go\"", 1.0);
        s.run_hw(50, &image.io, &mut hw);
        let line = plc_vm::serial::Line::of(&image.io[0]).unwrap();
        assert_eq!(hw.sent[&0].len(), line.telegram_len(), "{bits} bits");
        assert_eq!([s.get("\"Rx\".w[1]"), s.get("\"Rx\".w[2]"), s.get("\"Rx\".w[3]")], [1234.0, -2.0, 32767.0]);
        assert!(s.on("\"Ok\""));
        assert_eq!([s.get("\"Good\""), s.get("\"Bad\""), s.get("\"Sent\"")], [1.0, 0.0, 1.0]);
        // A corrupted telegram is counted and drops Valid; Rx keeps the good data.
        let mut t = hw.sent[&0].clone();
        t[3] ^= 0x10;
        hw.incoming.entry(0).or_default().extend(t);
        s.run_hw(20, &image.io, &mut hw);
        assert!(!s.on("\"Ok\""));
        assert_eq!([s.get("\"Good\""), s.get("\"Bad\"")], [1.0, 1.0]);
        assert_eq!(s.get("\"Rx\".w[1]"), 1234.0);
        // Half a telegram, then nothing: counted as bad once the line goes quiet.
        let t = hw.sent[&0].clone();
        hw.incoming.entry(0).or_default().extend(&t[..t.len() / 2]);
        s.run_hw(200, &image.io, &mut hw);
        assert_eq!(s.get("\"Bad\""), 2.0);
        // Good again; then Valid times out after 200 ms without telegrams.
        s.set("\"Go\"", 0.0);
        s.run_hw(10, &image.io, &mut hw);
        s.set("\"Go\"", 1.0);
        s.run_hw(20, &image.io, &mut hw);
        assert!(s.on("\"Ok\""));
        s.run_hw(250, &image.io, &mut hw);
        assert!(!s.on("\"Ok\""), "timeout");
        assert_eq!(s.get("\"Sent\""), 2.0);
        s.set("\"Clear\"", 1.0);
        s.run_hw(10, &image.io, &mut hw);
        assert_eq!([s.get("\"Good\""), s.get("\"Bad\""), s.get("\"Sent\"")], [0.0, 0.0, 0.0]);
    }
}

#[test]
fn serial_settings_are_checked() {
    use plc_core::validate::{check as validate, Severity};
    let errors = |p: &Project| validate(p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{} {}", d.detail, d.message)).collect::<Vec<_>>();
    let p = serial_project(&[]);
    assert!(errors(&p).is_empty());
    for (k, v, msg) in [("Words", "51", "Words must be 1 to 50"), ("DataBits", "6", "DataBits must be 7 or 8"), ("SendDB", "9", "SendDB there is no DB9"), ("RecvDB", "3", "RecvDB DB3 is an instance DB")] {
        let mut p = serial_project(&[]);
        let BlockKind::Db(DataBlock::Instance { start, .. }) = &mut p.blocks.iter_mut().find(|b| b.name == "Link").unwrap().kind else { panic!() };
        start.retain(|s| s.name != k);
        start.push(super::tests::start(k, v));
        assert!(errors(&p).iter().any(|m| m.contains(msg)), "{k}: {:?}", errors(&p));
    }
    // The DBs must hold Words words.
    let p = serial_project(&[("Words", "4")]);
    let s = Sim::new(&p);
    let e = crate::build_image(&p, &s.c).unwrap_err();
    assert!(e.contains("has 6 bytes; 4 words need 8"), "{e}");
    // RX is the pin after TX; a port without an object is an error.
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    p.io.push(plc_core::io::IoChannel::new(4, plc_core::io::IoMode::Serial { rx: 7 }));
    let e = errors(&p);
    assert!(e.iter().any(|m| m.contains("the RX pin of this serial port is GPIO5")), "{e:?}");
    assert!(e.iter().any(|m| m.contains("no TPO_Serial has Pin = 4")), "{e:?}");
}

#[test]
fn system_tags_tick_and_are_read_only() {
    let mut p = st_project(
        &[],
        "IF \"_Clock_100ms\" AND NOT \"Prev\" THEN\n    \"Count\" := \"Count\" + 1;\nEND_IF;\n\"Prev\" := _Clock_100ms;\n\"On\" := \"_Always_On\";\n\"Off\" := \"_Always_Off\";\n\"Slow\" := \"_Clock_2s\";\n",
    );
    for (n, t, a) in [("Prev", "Bool", "%M0.0"), ("On", "Bool", "%M0.1"), ("Off", "Bool", "%M0.2"), ("Slow", "Bool", "%M0.3"), ("Count", "Int", "%MW2")] {
        tag(&mut p, n, t, a);
    }
    let diags = plc_core::validate::check(&p);
    assert!(diags.iter().all(|d| d.severity != plc_core::validate::Severity::Error), "{diags:?}");
    let mut s = Sim::new(&p);
    s.set("\"Off\"", 1.0);
    s.run(10);
    assert!(s.on("\"On\"") && !s.on("\"Off\""));
    // 10 Hz: ten rising edges a second (eleven counting the first cycle at t = 10 ms).
    s.run(990);
    assert!((10.0..=11.0).contains(&s.get("\"Count\"")), "{}", s.get("\"Count\""));
    // 2 s period: on from 0 to 999 ms, off from 1000 to 1999 ms.
    assert!(!s.on("\"Slow\""), "t = 1000 ms");
    s.run(990);
    assert!(!s.on("\"Slow\""), "t = 1990 ms");
    s.run(10);
    assert!(s.on("\"Slow\""), "t = 2000 ms");
    // Watchable, read-only.
    assert!(s.on("\"_Always_On\"") && s.on("_Always_On"));
    let mut w = p.clone();
    w.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::St("\"_Always_On\" := FALSE;\n".into());
    assert!(errors(&w).iter().any(|e| e.message.contains("read-only")));
}

#[test]
fn system_tags_in_ladder_and_checks() {
    use plc_core::ladder::{CoilKind, ContactKind, LadElem, Network};
    use plc_core::validate::{check, Severity};
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    tag(&mut p, "Lamp", "Bool", "%Q0.0");
    let net = |c: &str, q: &str| Network { elements: vec![LadElem::contact(ContactKind::No, c), LadElem::coil(CoilKind::Normal, q)], ..Default::default() };
    let set = |p: &mut Project, n: Network| p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(vec![n]);
    let errs = |p: &Project| check(p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| d.message).collect::<Vec<_>>();
    // A program without system tags compiles as before, for older firmware.
    set(&mut p, net("\"Lamp\"", "\"Lamp\""));
    assert!(!compile(&p).unwrap().program.code.iter().any(|o| matches!(o, plc_vm::Op::StdFb(plc_vm::StdFb::System))));
    set(&mut p, net("_Clock_1s", "\"Lamp\""));
    assert!(errs(&p).is_empty(), "{:?}", errs(&p));
    let mut s = Sim::new(&p);
    s.run(100);
    assert!(s.on("\"Lamp\""));
    s.run(500);
    assert!(!s.on("\"Lamp\""));
    set(&mut p, net("\"_Always_On\"", "\"_Clock_1s\""));
    assert!(errs(&p).iter().any(|m| m.contains("system tag and can only be read")), "{:?}", errs(&p));
    // The names are reserved.
    set(&mut p, net("\"Lamp\"", "\"Lamp\""));
    tag(&mut p, "_Always_On", "Bool", "%M0.0");
    assert!(errs(&p).iter().any(|m| m.contains("reserved for a system tag")));
}

#[test]
fn norm_x_and_scale_x() {
    use plc_core::ladder::*;
    // ST: raw analog 0..27648 to 0.0..1.0 to 0..100 % and to an Int 0..1000.
    let mut p = st_project(
        &[],
        r#"
        "Norm" := NORM_X(MIN := 0, VALUE := "Raw", MAX := 27648);
        "Pct" := SCALE_X(MIN := 0.0, VALUE := "Norm", MAX := 100.0);
        "Permil" := SCALE_X(MIN := 0, VALUE := "Norm", MAX := 1000);
        "Clamped" := SCALE_X(MIN := 0, VALUE := 2.0, MAX := 30000);
        "Mixed" := SCALE_X(0, NORM_X(10, "Raw", 20), 10) + 1;
        "LNorm" := NORM_X(MIN := 0, VALUE := "Raw", MAX := LREAL#27648.0);
        "Pct2" := SCALE_X(MIN := 0, VALUE := 0.25, MAX := 10);
        "#,
    );
    for (n, t, a) in [
        ("Raw", "Int", "%IW0"),
        ("Norm", "Real", "%MD0"),
        ("Pct", "Real", "%MD4"),
        ("Permil", "Int", "%MW8"),
        ("Clamped", "Int", "%MW10"),
        ("Mixed", "Real", "%MD12"),
        ("LNorm", "LReal", "%MD16"),
        ("Pct2", "Real", "%MD24"),
        ("BoxOut", "Int", "%MW30"),
        ("BoxNorm", "Real", "%MD32"),
        ("En", "Bool", "%M40.0"),
    ] {
        tag(&mut p, n, t, a);
    }
    let mut s = Sim::new(&p);
    s.set("\"Raw\"", 6912.0);
    s.run(10);
    assert_eq!(s.get("\"Norm\""), 0.25);
    assert_eq!(s.get("\"Pct\""), 25.0);
    assert_eq!(s.get("\"Permil\""), 250.0);
    assert_eq!(s.get("\"Clamped\""), 32767.0);
    assert_eq!(s.get("\"LNorm\""), 0.25);
    assert_eq!(s.get("\"Pct2\""), 2.5);
    s.set("\"Raw\"", 15.0);
    s.run(10);
    assert_eq!(s.get("\"Mixed\""), 6.0);

    // Ladder boxes, enabled by En.
    let mut norm = FuncBox::new(BoxKind::NormX);
    for (pin, op) in [("MIN", "0"), ("VALUE", "\"Raw\""), ("MAX", "27648"), ("OUT", "\"BoxNorm\"")] {
        norm.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
    }
    let mut scale = FuncBox::new(BoxKind::ScaleX);
    for (pin, op) in [("MIN", "-50"), ("VALUE", "\"BoxNorm\""), ("MAX", "150"), ("OUT", "\"BoxOut\"")] {
        scale.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
    }
    let main = p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap();
    main.body = Body::Lad(vec![Network {
        elements: vec![LadElem::contact(ContactKind::No, "\"En\""), LadElem::Box(norm), LadElem::Box(scale)],
        ..Default::default()
    }]);
    let mut s = Sim::new(&p);
    s.set("\"Raw\"", 13824.0);
    s.run(10);
    assert_eq!(s.get("\"BoxOut\""), 0.0);
    s.set("\"En\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"BoxNorm\""), 0.5);
    assert_eq!(s.get("\"BoxOut\""), 50.0);

    // NORM_X needs numbers.
    let p = st_project(&[("b", "Bool"), ("r", "Real")], "#r := NORM_X(MIN := 0, VALUE := #b, MAX := 10);");
    assert!(errors(&p).iter().any(|e| e.message.contains("NORM_X needs a number")));
}

#[test]
fn ladder_limit_box() {
    use plc_core::ladder::*;
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    for (n, t, a) in [("In", "Int", "%IW0"), ("Out", "Int", "%MW0"), ("R", "Real", "%MD4"), ("ROut", "Real", "%MD8"), ("En", "Bool", "%M20.0")] {
        tag(&mut p, n, t, a);
    }
    let mk = |pins: [(&str, &str); 4]| {
        let mut b = FuncBox::new(BoxKind::Limit);
        for (pin, op) in pins {
            b.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
        }
        LadElem::Box(b)
    };
    let int_box = mk([("MN", "-10"), ("IN", "\"In\""), ("MX", "100"), ("OUT", "\"Out\"")]);
    let real_box = mk([("MN", "0.5"), ("IN", "\"R\""), ("MX", "1.5"), ("OUT", "\"ROut\"")]);
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(vec![
        Network { elements: vec![LadElem::contact(ContactKind::No, "\"En\""), int_box], ..Default::default() },
        Network { elements: vec![real_box], ..Default::default() },
    ]);
    let mut s = Sim::new(&p);
    s.set("\"In\"", 500.0);
    s.set("\"R\"", 0.25);
    s.run(10);
    assert_eq!(s.get("\"Out\""), 0.0); // not enabled
    assert_eq!(s.get("\"ROut\""), 0.5);
    s.set("\"En\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"Out\""), 100.0);
    s.set("\"In\"", -50.0);
    s.run(10);
    assert_eq!(s.get("\"Out\""), -10.0);
    s.set("\"In\"", 42.0);
    s.run(10);
    assert_eq!(s.get("\"Out\""), 42.0);
}

#[test]
fn ladder_conv_box() {
    use plc_core::ladder::*;
    let mut p = Project::new("t", plc_core::io::Device::Pico);
    for (n, t, a) in [
        ("R", "Real", "%MD0"),
        ("I", "Int", "%MW4"),
        ("D", "DInt", "%MD8"),
        ("R2", "Real", "%MD12"),
        ("B", "Bool", "%M16.0"),
        ("W", "Word", "%MW18"),
        ("K", "Int", "%MW20"),
        ("En", "Bool", "%M16.1"),
    ] {
        tag(&mut p, n, t, a);
    }
    let conv = |inp: &str, out: &str| {
        let mut b = FuncBox::new(BoxKind::Conv);
        b.pins[0].operand = inp.into();
        b.pins[1].operand = out.into();
        LadElem::Box(b)
    };
    let net = |e| Network { elements: vec![LadElem::contact(ContactKind::No, "\"En\""), e], ..Default::default() };
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(vec![
        net(conv("\"R\"", "\"I\"")),  // Real -> Int, rounded
        net(conv("\"D\"", "\"R2\"")), // DInt -> Real
        net(conv("\"B\"", "\"W\"")),  // Bool -> Word
        net(conv("2.6", "\"K\"")),    // constant Real -> Int
    ]);
    let mut s = Sim::new(&p);
    s.set("\"R\"", 41.6);
    s.set("\"D\"", 123456.0);
    s.set("\"B\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"I\""), 0.0); // not enabled
    s.set("\"En\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"I\""), 42.0);
    assert_eq!(s.get("\"R2\""), 123456.0);
    assert_eq!(s.get("\"W\""), 1.0);
    assert_eq!(s.get("\"K\""), 3.0);
    s.set("\"R\"", -41.4);
    s.run(10);
    assert_eq!(s.get("\"I\""), -41.0);

    // A constant that does not fit is an error, as with MOVE.
    let mut b = FuncBox::new(BoxKind::Conv);
    b.pins[0].operand = "100000".into();
    b.pins[1].operand = "\"I\"".into();
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body =
        Body::Lad(vec![Network { elements: vec![LadElem::Box(b)], ..Default::default() }]);
    assert!(!errors(&p).is_empty());
}

fn web_project(device: plc_core::io::Device) -> Project {
    let mut p = st_project(&[], "\"Web\"(Enable := \"En\", Active => \"Up\", Writes => \"Count\");\n\"Speed_x2\" := \"Data\".speed * 2;\n");
    p.device = device;
    for (n, t, a) in [("En", "Bool", "%M0.0"), ("Up", "Bool", "%M0.1"), ("Count", "DInt", "%MD4"), ("Speed_x2", "Int", "%MW8")] {
        tag(&mut p, n, t, a);
    }
    p.add_block("Data", 1, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("speed", "Int"), VarDecl::new("level", "Real"), VarDecl::new("arr", "Array[1..3] of Int")] }));
    let page = plc_core::project::WebPage {
        tags: vec![
            plc_core::project::WebTag { operand: "\"Data\".speed".into(), label: "Speed".into(), writable: true },
            plc_core::project::WebTag { operand: "\"Speed_x2\"".into(), label: String::new(), writable: false },
            plc_core::project::WebTag { operand: "\"Data\".level".into(), label: String::new(), writable: true },
            plc_core::project::WebTag { operand: "\"En\"".into(), label: "Enabled".into(), writable: false },
        ],
        ssid: "Plant".into(),
        password: "secret123".into(),
        fixed_ip: None,
    };
    p.add_block("Web", 2, BlockKind::Db(DataBlock::Instance { fb: "TPO_WebServer".into(), start: vec![start("PinCode", "4321")], web: Some(page), opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    p
}

#[test]
fn web_server_shows_and_writes_tags() {
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::image::Image;
    let p = web_project(plc_core::io::Device::PicoW);
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    let s = Sim::new(&p);
    let image = build_image(&p, &s.c).unwrap();
    let bytes = image.encode();
    let back = Image::decode(&bytes).unwrap();
    assert_eq!(back, image);
    let web = back.web.clone().unwrap();
    assert_eq!((web.port, web.pin, web.ssid.as_str(), web.password.as_str()), (80, 4321, "Plant", "secret123"));
    let names: Vec<_> = web.tags.iter().map(|t| (t.name.as_str(), t.type_name.as_str(), t.writable)).collect();
    assert_eq!(names, [("Speed", "Int", true), ("Speed_x2", "Int", false), ("Data.level", "Real", true), ("Enabled", "Bool", false)]);

    // On a device runtime.
    let mut hw = plc_vm::runtime::NoGpio;
    let mut rt = plc_vm::runtime::Runtime::load(back, 1, 1 << 20).unwrap();
    rt.start(0, false, &mut hw).unwrap();
    rt.set_network(true, 0xC0A8_0105);
    let poke = |rt: &mut plc_vm::runtime::Runtime, op: &str, v: u64| {
        let (a, ty) = s.c.resolve(op, None).unwrap();
        rt.plc.vm.write(ty.vm_ty().unwrap(), a, v).unwrap();
    };
    let peek = |rt: &plc_vm::runtime::Runtime, op: &str| {
        let (a, ty) = s.c.resolve(op, None).unwrap();
        rt.plc.vm.read(ty.vm_ty().unwrap(), a).unwrap()
    };
    poke(&mut rt, "\"En\"", 1);
    rt.poll(10, &mut hw);
    assert_eq!(peek(&rt, "\"Up\""), 1);
    assert_eq!(peek(&rt, "\"Web\".Address"), 0xC0A8_0105);
    let post = |body: &str| format!("POST /api/write HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let ask = |rt: &mut plc_vm::runtime::Runtime, req: &str| String::from_utf8(rt.web_request(req.as_bytes(), 20)).unwrap();
    assert!(ask(&mut rt, &post("tag=Speed&value=21&pin=1")).starts_with("HTTP/1.1 403"));
    assert!(ask(&mut rt, &post("tag=Speed&value=21&pin=4321")).starts_with("HTTP/1.1 200"));
    assert!(ask(&mut rt, &post("tag=Data.level&value=2.5&pin=4321")).starts_with("HTTP/1.1 200"));
    assert!(ask(&mut rt, &post("tag=Speed_x2&value=1&pin=4321")).starts_with("HTTP/1.1 403"));
    rt.poll(20, &mut hw);
    assert_eq!(peek(&rt, "\"Speed_x2\""), 42);
    assert_eq!(peek(&rt, "\"Count\""), 2);
    let json = ask(&mut rt, "GET /api/tags HTTP/1.1\r\n\r\n");
    assert!(json.ends_with(r#""tags":[{"name":"Speed","type":"Int","value":21,"writable":true},{"name":"Speed_x2","type":"Int","value":42,"writable":false},{"name":"Data.level","type":"Real","value":2.5,"writable":true},{"name":"Enabled","type":"Bool","value":true,"writable":false}]}"#), "{json}");
}

fn page(p: &mut Project) -> &mut plc_core::project::WebPage {
    let BlockKind::Db(DataBlock::Instance { web: Some(w), .. }) = &mut p.blocks.iter_mut().find(|b| b.name == "Web").unwrap().kind else { panic!() };
    w
}

#[test]
fn web_server_settings_are_checked() {
    use plc_core::validate::{check as validate, Severity};
    let errors = |p: &Project| validate(p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{} {}", d.detail, d.message)).collect::<Vec<_>>();
    // A plain Pico has no network; a Raspberry Pi needs no Wi-Fi settings.
    let e = errors(&web_project(plc_core::io::Device::Pico));
    assert!(e.iter().any(|m| m.contains("has no network")), "{e:?}");
    let mut p = web_project(plc_core::io::Device::RaspberryPi4);
    page(&mut p).ssid.clear();
    assert!(errors(&p).is_empty(), "{:?}", errors(&p));
    let s = Sim::new(&p);
    assert_eq!(build_image(&p, &s.c).unwrap().web.unwrap().ssid, "", "a Pi joins no Wi-Fi");
    // Pico W: Wi-Fi name and password length.
    let mut p = web_project(plc_core::io::Device::PicoW);
    page(&mut p).ssid.clear();
    page(&mut p).password = "short".into();
    let e = errors(&p);
    assert!(e.iter().any(|m| m.contains("SSID")) && e.iter().any(|m| m.contains("8 to 63")), "{e:?}");
    // Duplicate names, operands that aren't single values or don't exist.
    let mut p = web_project(plc_core::io::Device::PicoW);
    page(&mut p).tags.push(plc_core::project::WebTag { operand: "%MW20".into(), label: "speed".into(), writable: false });
    assert!(errors(&p).iter().any(|m| m.contains("already has a tag called speed")));
    for (op, msg) in [("\"Data\".arr", "not a single value"), ("\"Nope\"", "unknown tag")] {
        let mut p = web_project(plc_core::io::Device::PicoW);
        page(&mut p).tags.push(plc_core::project::WebTag { operand: op.into(), label: String::new(), writable: false });
        let s = Sim::new(&p);
        let e = build_image(&p, &s.c).unwrap_err();
        assert!(e.contains(msg), "{e}");
    }
    // Renaming a DB follows into the page.
    let mut p = web_project(plc_core::io::Device::PicoW);
    p.rename("Data", "Values");
    assert_eq!(page(&mut p).tags[0].operand, "\"Values\".speed");
}

#[test]
fn shift_and_swap() {
    use plc_core::ladder::*;
    // ST: SHL/SHR on Int and DInt (SHR keeps the sign), SWAP on 16- and 32-bit values.
    let mut p = st_project(
        &[],
        r#"
        "A" := SHL(IN := "I", N := 2);
        "B" := SHR(IN := "I", N := 2);
        "C" := SHR(IN := "D", N := 4);
        "E" := SHL(IN := "D", N := 8);
        "F" := SWAP("W");
        "G" := SWAP("DW");
        "H" := SWAP("I");
        "J" := SWAP("D");
        "K" := SHR(IN := "W", N := 4);
        "#,
    );
    for (n, t, a) in [
        ("I", "Int", "%MW0"),
        ("D", "DInt", "%MD2"),
        ("W", "Word", "%MW6"),
        ("DW", "DWord", "%MD8"),
        ("A", "Int", "%MW12"),
        ("B", "Int", "%MW14"),
        ("C", "DInt", "%MD16"),
        ("E", "DInt", "%MD20"),
        ("F", "Word", "%MW24"),
        ("G", "DWord", "%MD26"),
        ("H", "Int", "%MW30"),
        ("J", "DInt", "%MD32"),
        ("K", "Word", "%MW36"),
        ("BoxL", "Int", "%MW40"),
        ("BoxR", "DInt", "%MD42"),
        ("BoxS", "Word", "%MW46"),
        ("En", "Bool", "%M50.0"),
    ] {
        tag(&mut p, n, t, a);
    }
    let mut s = Sim::new(&p);
    s.set("\"I\"", -100.0);
    s.set("\"D\"", -4096.0);
    s.set("\"W\"", 0x1234 as f64);
    s.set("\"DW\"", 0x1234_5678u32 as i64 as f64);
    s.run(10);
    assert_eq!(s.get("\"A\""), -400.0);
    assert_eq!(s.get("\"B\""), -25.0, "SHR keeps the sign of an Int");
    assert_eq!(s.get("\"C\""), -256.0);
    assert_eq!(s.get("\"E\""), -1_048_576.0);
    assert_eq!(s.get("\"F\"") as u16, 0x3412);
    assert_eq!(s.get("\"G\"") as u32, 0x7856_3412);
    assert_eq!(s.get("\"H\"") as i16, i16::from_be_bytes((-100i16).to_le_bytes()));
    assert_eq!(s.get("\"J\"") as i32, i32::from_be_bytes((-4096i32).to_le_bytes()));
    assert_eq!(s.get("\"K\"") as u16, 0x0123);
    s.set("\"DW\"", 0xFF00_0080u32 as f64);
    s.set("\"D\"", 0x0102_03F0 as f64);
    s.run(10);
    assert_eq!(s.get("\"G\"") as u32, 0x8000_00FF);
    assert_eq!(s.get("\"J\"") as i32 as u32, 0xF003_0201);

    // Ladder boxes, enabled by En.
    let mk = |kind: BoxKind, pins: &[(&str, &str)]| {
        let mut b = FuncBox::new(kind);
        for (pin, op) in pins {
            b.pins.iter_mut().find(|p| p.name == *pin).unwrap().operand = (*op).into();
        }
        LadElem::Box(b)
    };
    let net = |e| Network { elements: vec![LadElem::contact(ContactKind::No, "\"En\""), e], ..Default::default() };
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(vec![
        net(mk(BoxKind::Shl, &[("IN", "\"I\""), ("N", "3"), ("OUT", "\"BoxL\"")])),
        net(mk(BoxKind::Shr, &[("IN", "\"D\""), ("N", "1"), ("OUT", "\"BoxR\"")])),
        net(mk(BoxKind::Swap, &[("IN", "\"W\""), ("OUT", "\"BoxS\"")])),
    ]);
    let mut s = Sim::new(&p);
    s.set("\"I\"", 5.0);
    s.set("\"D\"", -7.0);
    s.set("\"W\"", 0xABCD as f64);
    s.run(10);
    assert_eq!(s.get("\"BoxL\""), 0.0, "not enabled");
    s.set("\"En\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"BoxL\""), 40.0);
    assert_eq!(s.get("\"BoxR\""), -4.0);
    assert_eq!(s.get("\"BoxS\"") as u16, 0xCDAB);

    // SWAP needs a 16- or 32-bit integer.
    let p = st_project(&[("b", "Byte"), ("r", "Real")], "#b := SWAP(#b); #r := SWAP(#r);");
    assert_eq!(errors(&p).iter().filter(|e| e.message.contains("SWAP needs")).count(), 2);
}

#[test]
fn date_and_time_of_day() {
    // Literals, comparisons, conversions and the clock tags.
    let mut p = st_project(
        &[],
        r#"
        "Open" := "_Time_Valid" AND "_TOD" >= TOD#08:00:00 AND "_TOD" < TOD#17:30;
        "Today" := "_Date";
        "Now" := "_TOD";
        "Day" := "_Weekday";
        "After" := "_Date" > D#2025-06-30;
        "Ms" := TOD_TO_DINT("_TOD");
        "Tod2" := DINT_TO_TOD(3600000 * 25);
        "Days" := DATE_TO_UINT(D#1990-01-11);
        "#,
    );
    for (n, t, a) in [
        ("Open", "Bool", "%M0.0"),
        ("After", "Bool", "%M0.1"),
        ("Today", "Date", "%MW2"),
        ("Now", "Time_Of_Day", "%MD4"),
        ("Day", "Int", "%MW8"),
        ("Ms", "DInt", "%MD10"),
        ("Tod2", "TOD", "%MD14"),
        ("Days", "UInt", "%MW18"),
        ("Start", "Time_Of_Day", "%MD20"),
    ] {
        tag(&mut p, n, t, a);
    }
    p.clock = ClockSettings { utc_offset_min: -300, dst: DstRule::NorthAmerica };
    let mut s = Sim::new(&p);
    s.run(10);
    assert!(!s.on("\"_Time_Valid\""), "no wall clock yet");
    assert!(!s.on("\"Open\""));
    // 2025-07-04 13:15:30 UTC = 09:15:30 EDT, a Friday.
    let utc = 1_751_634_930_000i64;
    s.plc.vm.wall_offset = Some(utc - (s.now + 10));
    s.run(10);
    assert!(s.on("\"_Time_Valid\""));
    assert_eq!(s.get("\"Now\""), (9 * 3600 + 15 * 60 + 30) as f64 * 1000.0);
    assert_eq!(s.get("\"Today\""), plc_core::datetime::parse_date("2025-07-04").unwrap() as f64);
    assert_eq!(s.get("\"Day\""), 6.0);
    assert!(s.on("\"Open\""));
    assert!(s.on("\"After\""));
    assert_eq!(s.get("\"Ms\""), s.get("\"Now\""));
    assert_eq!(s.get("\"Tod2\""), 3_600_000.0);
    assert_eq!(s.get("\"Days\""), 10.0);
    // An evening: closed.
    s.plc.vm.wall_offset = Some(utc + 10 * 3_600_000 - (s.now + 10));
    s.run(10);
    assert!(!s.on("\"Open\""));

    // Start values and type errors.
    let c = compile(&p).unwrap();
    assert!(c.program.code.iter().any(|o| matches!(o, plc_vm::Op::StdFb(plc_vm::StdFb::Clock))));
    let p2 = st_project(&[("t", "Time_Of_Day"), ("d", "Date"), ("i", "Int")], "#t := #d; #i := #t + 1; #t := T#5s;");
    let errs = errors(&p2);
    assert_eq!(errs.len(), 3, "{errs:#?}");
    let p3 = st_project(&[("d", "Date")], "#d := D#2025-02-30;");
    assert!(errors(&p3)[0].message.contains("invalid date"));
    // No clock tags: no clock block, so older firmware still runs the program.
    let p4 = st_project(&[("t", "Time_Of_Day")], "#t := TOD#12:00; \"My_TODay\" := 1;");
    let mut p4 = p4;
    tag(&mut p4, "My_TODay", "Int", "%MW0");
    assert!(!compile(&p4).unwrap().program.code.iter().any(|o| matches!(o, plc_vm::Op::StdFb(plc_vm::StdFb::Clock))));
}

#[test]
fn web_server_fixed_ip() {
    use plc_core::project::FixedIp;
    use plc_core::validate::{check as validate, Severity};
    let fixed = |a: &str, m: &str, g: &str, d: &str| FixedIp { address: a.into(), netmask: m.into(), gateway: g.into(), dns: d.into() };
    assert_eq!(fixed("192.168.1.50", "255.255.255.0", "192.168.1.1", "").parse(), Ok((0xC0A8_0132, 24, 0xC0A8_0101, 0xC0A8_0101)));
    assert_eq!(fixed("10.0.0.37", "/8", "10.0.0.1", "8.8.8.8").parse().unwrap().3, 0x0808_0808);
    for (f, msg) in [
        (fixed("192.168.1.300", "24", "192.168.1.1", ""), "not an IPv4"),
        (fixed("192.168.1.50", "255.0.255.0", "192.168.1.1", ""), "not valid"),
        (fixed("192.168.1.50", "24", "192.168.2.1", ""), "not on the address's subnet"),
        (fixed("192.168.1.255", "24", "192.168.1.1", ""), "broadcast"),
    ] {
        assert!(f.parse().unwrap_err().contains(msg), "{f:?}");
    }
    let mut p = web_project(plc_core::io::Device::PicoW);
    page(&mut p).fixed_ip = Some(fixed("192.168.1.50", "24", "192.168.9.1", ""));
    assert!(validate(&p).iter().any(|d| d.severity == Severity::Error && d.detail == "Fixed IP"));
    page(&mut p).fixed_ip = Some(fixed("192.168.1.50", "24", "192.168.1.1", ""));
    let s = Sim::new(&p);
    let image = build_image(&p, &s.c).unwrap();
    let decoded = plc_vm::image::Image::decode(&image.encode()).unwrap();
    let f = decoded.web.unwrap().fixed_ip.unwrap();
    assert_eq!((f.address, f.prefix, f.gateway), (0xC0A8_0132, 24, 0xC0A8_0101));
    // DHCP: no fixed IP section.
    page(&mut p).fixed_ip = None;
    let s = Sim::new(&p);
    assert!(build_image(&p, &s.c).unwrap().web.unwrap().fixed_ip.is_none());
}

fn opcua_project(device: plc_core::io::Device) -> Project {
    let mut p = st_project(&[], "\"OPCUA\"(Enable := \"En\", Active => \"Up\", Writes => \"Count\");\n\"Speed_x2\" := \"Data\".speed * 2;\n");
    p.device = device;
    for (n, t, a) in [("En", "Bool", "%M0.0"), ("Up", "Bool", "%M0.1"), ("Count", "DInt", "%MD4"), ("Speed_x2", "Int", "%MW8")] {
        tag(&mut p, n, t, a);
    }
    p.add_block("Data", 1, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("speed", "Int"), VarDecl::new("level", "Real")] }));
    let cfg = plc_core::project::OpcUaSettings {
        tags: vec![
            plc_core::project::WebTag { operand: "\"Data\".speed".into(), label: "Speed".into(), writable: true },
            plc_core::project::WebTag { operand: "\"Speed_x2\"".into(), label: String::new(), writable: false },
            plc_core::project::WebTag { operand: "\"Data\".level".into(), label: String::new(), writable: true },
        ],
        user: "operator".into(),
        password: "plc123".into(),
    };
    p.add_block("OPCUA", 2, BlockKind::Db(DataBlock::Instance { fb: "TPO_OPCUA".into(), start: vec![start("Security", "1")], web: None, opcua: Some(cfg), modbus: None, logix: None, csv: None, pndev: None }));
    p
}

#[test]
fn opcua_server_shows_and_writes_tags() {
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::image::Image;
    let p = opcua_project(plc_core::io::Device::RaspberryPi4);
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    let s = Sim::new(&p);
    let image = build_image(&p, &s.c).unwrap();
    let back = Image::decode(&image.encode()).unwrap();
    assert_eq!(back, image);
    let o = back.opcua.clone().unwrap();
    assert_eq!((o.port, o.security, o.user.as_str(), o.password.as_str()), (4840, 1, "operator", "plc123"));
    let names: Vec<_> = o.tags.iter().map(|t| (t.name.as_str(), t.type_name.as_str(), t.writable)).collect();
    assert_eq!(names, [("Speed", "Int", true), ("Speed_x2", "Int", false), ("Data.level", "Real", true)]);

    let mut hw = plc_vm::runtime::NoGpio;
    let mut rt = plc_vm::runtime::Runtime::load(back, 1, 1 << 20).unwrap();
    rt.start(0, false, &mut hw).unwrap();
    rt.set_opcua_network(true, 0xC0A8_0105);
    let (a, ty) = s.c.resolve("\"En\"", None).unwrap();
    // Enable is FALSE: refused.
    let x = rt.opcua_exchange(&[(0, 21)]).unwrap();
    assert!(!x.accepting);
    assert_eq!(x.results, [Err(plc_vm::opcua::WriteError::NotAccepting)]);
    rt.plc.vm.write(ty.vm_ty().unwrap(), a, 1).unwrap();
    rt.poll(10, &mut hw);
    let x = rt.opcua_exchange(&[(0, 21), (2, 2.5f64.to_bits()), (1, 7)]).unwrap();
    assert!(x.accepting);
    assert_eq!(x.results, [Ok(()), Ok(()), Err(plc_vm::opcua::WriteError::ReadOnly)]);
    rt.poll(20, &mut hw);
    let x = rt.opcua_exchange(&[]).unwrap();
    assert_eq!(x.values, [Some(21), Some(42), Some(2.5f64.to_bits())]);
    let peek = |op: &str| {
        let (a, ty) = s.c.resolve(op, None).unwrap();
        rt.plc.vm.read(ty.vm_ty().unwrap(), a).unwrap()
    };
    assert_eq!(peek("\"Up\""), 1);
    assert_eq!(peek("\"Count\""), 2);
    assert_eq!(peek("\"OPCUA\".Address"), 0xC0A8_0105);
}

#[test]
fn opcua_server_settings_are_checked() {
    use plc_core::validate::{check as validate, Severity};
    let errors = |p: &Project| validate(p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{} {}", d.detail, d.message)).collect::<Vec<_>>();
    let e = errors(&opcua_project(plc_core::io::Device::PicoW));
    assert!(e.iter().any(|m| m.contains("needs a Raspberry Pi")), "{e:?}");
    fn cfg(p: &mut Project) -> &mut plc_core::project::OpcUaSettings {
        let BlockKind::Db(DataBlock::Instance { opcua: Some(o), .. }) = &mut p.blocks.iter_mut().find(|b| b.name == "OPCUA").unwrap().kind else { panic!() };
        o
    }
    let mut p = opcua_project(plc_core::io::Device::RaspberryPi4);
    cfg(&mut p).password.clear();
    assert!(errors(&p).iter().any(|m| m.contains("set a password")), "{:?}", errors(&p));
    let mut p = opcua_project(plc_core::io::Device::RaspberryPi4);
    cfg(&mut p).tags[1].label = "Speed".into();
    assert!(errors(&p).iter().any(|m| m.contains("already has a tag called Speed")), "{:?}", errors(&p));
    let mut p = opcua_project(plc_core::io::Device::RaspberryPi4);
    p.connection.port = 4840;
    assert!(errors(&p).iter().any(|m| m.contains("the IDE connects to")), "{:?}", errors(&p));
}

fn modbus_project(device: plc_core::io::Device) -> Project {
    use plc_core::project::{ModbusClientSettings, ModbusFunction as F, ModbusJob};
    let mut p = st_project(
        &[],
        "\"MBS\"(Enable := \"En\", Active => \"Up\", Writes => \"W\");\n\"MBC\"(Enable := \"En\", Connected => \"Conn\", Status => \"St\");\n\"Speed_x2\" := \"Data\".speed * 2.0;\n",
    );
    p.device = device;
    for (n, t, a) in [("En", "Bool", "%M0.0"), ("Up", "Bool", "%M0.1"), ("Conn", "Bool", "%M0.2"), ("W", "DInt", "%MD4"), ("St", "DWord", "%MD8"), ("Speed_x2", "Real", "%MD12"), ("Out_Bits", "Byte", "%MB20")] {
        tag(&mut p, n, t, a);
    }
    let vars = vec![VarDecl::new("setpoint", "Int"), VarDecl::new("speed", "Real"), VarDecl::new("total", "DInt"), VarDecl::new("flags", "Array[0..3] of Bool")];
    p.add_block("Data", 1, BlockKind::Db(DataBlock::Global { vars }));
    let remote = vec![VarDecl::new("count", "Int"), VarDecl::new("level", "Real"), VarDecl::new("lamps", "Array[0..2] of Bool")];
    p.add_block("Remote", 4, BlockKind::Db(DataBlock::Global { vars: remote }));
    p.add_block("MBS", 2, BlockKind::Db(DataBlock::Instance { fb: "TPO_ModbusServer".into(), start: vec![start("HoldDB", "1")], web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
    let jobs = vec![
        ModbusJob { unit: 1, function: F::ReadHoldingRegisters, address: 100, count: 4, operand: "\"Remote\".count".into() },
        ModbusJob { unit: 1, function: F::WriteCoils, address: 0, count: 8, operand: "%M20.0".into() },
        ModbusJob { unit: 1, function: F::ReadCoils, address: 16, count: 3, operand: "\"Remote\".lamps[0]".into() },
    ];
    let cfg = ModbusClientSettings { host: "127.0.0.1".into(), port: String::new(), jobs };
    p.add_block("MBC", 3, BlockKind::Db(DataBlock::Instance { fb: "TPO_ModbusClient".into(), start: vec![start("Interval", "50")], web: None, opcua: None, modbus: Some(Box::new(cfg)), logix: None, csv: None, pndev: None }));
    p
}

#[test]
fn modbus_server_and_client() {
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::image::Image;
    use plc_vm::modbus::{self as mb, Plan};
    let p = modbus_project(plc_core::io::Device::RaspberryPi4);
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    let s = Sim::new(&p);
    let image = build_image(&p, &s.c).unwrap();
    let back = Image::decode(&image.encode()).unwrap();
    assert_eq!(back, image);
    let srv = back.modbus_server.clone().unwrap();
    // Data: setpoint at 0, speed at 4, total at 8, four Bools at 12.
    let (data, _) = s.c.resolve("\"Data\".setpoint", None).unwrap();
    assert_eq!((srv.port, srv.hold, srv.high_first), (502, (data / 8, 16), true));
    assert_eq!(srv.spans, [(2, 2), (4, 2)]);
    let cl = back.modbus_clients[0].clone();
    assert_eq!(cl.host, "127.0.0.1");
    assert_eq!(cl.jobs[0].spans, [(2, 2)], "Remote.level, 2 registers after count");
    assert_eq!(cl.jobs[1].local, s.c.resolve("%M20.0", None).unwrap().0);

    let mut hw = plc_vm::runtime::NoGpio;
    let mut rt = plc_vm::runtime::Runtime::load(back, 1, 1 << 20).unwrap();
    rt.start(0, false, &mut hw).unwrap();
    let set = |rt: &mut plc_vm::runtime::Runtime, op: &str, v: u64| {
        let (a, ty) = s.c.resolve(op, None).unwrap();
        rt.plc.vm.write(ty.vm_ty().unwrap(), a, v).unwrap();
    };
    let peek = |rt: &plc_vm::runtime::Runtime, op: &str| {
        let (a, ty) = s.c.resolve(op, None).unwrap();
        rt.plc.vm.read(ty.vm_ty().unwrap(), a).unwrap()
    };
    set(&mut rt, "\"En\"", 1);
    rt.poll(10, &mut hw);
    // A client writes the speed (Real 12.5 = 16#41480000, high word first) and reads the setpoint.
    set(&mut rt, "\"Data\".setpoint", 300);
    let mem = &mut rt.plc.vm.mem;
    assert_eq!(mb::serve(mem, &srv, true, &[16, 0, 2, 0, 2, 4, 0x41, 0x48, 0, 0]), vec![16, 0, 2, 0, 2]);
    assert_eq!(mb::serve(mem, &srv, true, &[3, 0, 0, 0, 1]), vec![3, 2, 0x01, 0x2C]);
    mb::server_network(mem, &srv, true, 0x0A00_0060);
    rt.poll(20, &mut hw);
    assert_eq!(f64::from_bits(peek(&rt, "\"Speed_x2\"")), 25.0);
    assert_eq!(peek(&rt, "\"Up\""), 1);
    assert_eq!(peek(&rt, "\"W\""), 1);
    assert_eq!(peek(&rt, "\"MBS\".Address"), 0x0A00_0060);

    // The client: a round's requests and answers.
    set(&mut rt, "\"Out_Bits\"", 0b1010_0101);
    let mem = &mut rt.plc.vm.mem;
    let Plan::Round(cfg, reqs) = mb::client_plan(mem, &cl, true, true) else { panic!() };
    assert_eq!((cfg.port, cfg.unit, cfg.interval_ms, cfg.timeout_ms), (502, 1, 50, 1000));
    assert_eq!(reqs, vec![vec![3, 0, 100, 0, 4], vec![15, 0, 0, 0, 8, 1, 0b1010_0101], vec![1, 0, 16, 0, 3]]);
    // count, the padding before level, then level (Real 1.5 = 16#3FC00000).
    let answers = vec![Ok(vec![3, 8, 0, 42, 0xAA, 0xBB, 0x3F, 0xC0, 0, 0]), Ok(vec![15, 0, 0, 0, 8]), Ok(vec![1, 1, 0b101])];
    mb::client_done(mem, &cl, true, &reqs, &answers, true);
    rt.poll(30, &mut hw);
    assert_eq!(peek(&rt, "\"Remote\".count"), 42);
    assert_eq!(f64::from_bits(peek(&rt, "\"Remote\".level")), 1.5);
    let lamps: Vec<u64> = (0..3).map(|i| peek(&rt, &format!("\"Remote\".lamps[{i}]"))).collect();
    assert_eq!(lamps, [1, 0, 1]);
    assert_eq!(peek(&rt, "\"Conn\""), 1);
    assert_eq!(peek(&rt, "\"St\""), 0);
}

#[test]
fn modbus_settings_are_checked() {
    use plc_core::project::{ModbusFunction as F, ModbusJob};
    use plc_core::validate::{check as validate, Severity};
    let errors = |p: &Project| validate(p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{} {}", d.detail, d.message)).collect::<Vec<_>>();
    let e = errors(&modbus_project(plc_core::io::Device::PicoW));
    assert!(e.iter().filter(|m| m.contains("needs a Raspberry Pi")).count() == 2, "{e:?}");
    fn cfg(p: &mut Project) -> &mut plc_core::project::ModbusClientSettings {
        let BlockKind::Db(DataBlock::Instance { modbus: Some(m), .. }) = &mut p.blocks.iter_mut().find(|b| b.name == "MBC").unwrap().kind else { panic!() };
        m
    }
    let mut p = modbus_project(plc_core::io::Device::RaspberryPi4);
    cfg(&mut p).host = " ".into();
    assert!(errors(&p).iter().any(|m| m.contains("set the server's IP address")), "{:?}", errors(&p));
    let mut p = modbus_project(plc_core::io::Device::RaspberryPi4);
    cfg(&mut p).jobs[0].count = 126;
    assert!(errors(&p).iter().any(|m| m.contains("count must be 1 to 125")), "{:?}", errors(&p));
    let mut p = modbus_project(plc_core::io::Device::RaspberryPi4);
    if let Some(BlockKind::Db(DataBlock::Instance { start, .. })) = p.blocks.iter_mut().find(|b| b.name == "MBS").map(|b| &mut b.kind) {
        start[0].value = "7".into();
    }
    assert!(errors(&p).iter().any(|m| m.contains("DB7 is not a global DB")), "{:?}", errors(&p));
    // Type and size errors come from the build.
    let build = |p: &Project| build_image(p, &Sim::new(p).c).err().unwrap_or_default();
    let mut p = modbus_project(plc_core::io::Device::RaspberryPi4);
    cfg(&mut p).jobs.push(ModbusJob { unit: 1, function: F::ReadCoils, address: 0, count: 2, operand: "\"Data\".setpoint".into() });
    assert!(build(&p).contains("coils and discrete inputs go to Bools"), "{}", build(&p));
    let mut p = modbus_project(plc_core::io::Device::RaspberryPi4);
    cfg(&mut p).jobs.push(ModbusJob { unit: 1, function: F::ReadCoils, address: 0, count: 4, operand: "\"Remote\".lamps[0]".into() });
    assert!(build(&p).contains("not all Bools"), "{}", build(&p));
    let mut p = modbus_project(plc_core::io::Device::RaspberryPi4);
    cfg(&mut p).jobs.push(ModbusJob { unit: 1, function: F::ReadHoldingRegisters, address: 0, count: 9, operand: "\"Data\".setpoint".into() });
    assert!(build(&p).contains("go past the end of its DB"), "{}", build(&p));
}

#[test]
fn set_clock_sets_local_time_unless_network_time() {
    use plc_core::ladder::*;
    // ST: set on a rising edge of "Req"; the time is New York local time.
    let mut p = st_project(
        &[],
        r#"
        IF "Req" AND NOT "Prev" THEN
            "Status" := SET_CLOCK(DATE := D#2026-07-04, TOD := TOD#09:15:30);
        END_IF;
        "Prev" := "Req";
        "#,
    );
    for (n, t, a) in [("Req", "Bool", "%M0.0"), ("Prev", "Bool", "%M0.1"), ("Status", "Int", "%MW2")] {
        tag(&mut p, n, t, a);
    }
    p.clock = ClockSettings { utc_offset_min: -300, dst: DstRule::NorthAmerica };
    let c = compile(&p).unwrap();
    assert!(c.program.code.iter().any(|o| matches!(o, plc_vm::Op::SetClock)));
    // The clock area is there even though no clock tag is used.
    assert!(c.program.code.iter().any(|o| matches!(o, plc_vm::Op::StdFb(plc_vm::StdFb::Clock))));
    let mut s = Sim::new(&p);
    s.set("\"Status\"", -1.0);
    s.run(10);
    assert_eq!(s.plc.vm.wall_offset, None);
    s.set("\"Req\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"Status\""), 0.0);
    assert!(std::mem::take(&mut s.plc.vm.clock_set_by_program));
    // 2026-07-04 09:15:30 EDT = 13:15:30 UTC.
    let utc = 1_783_170_930_000i64;
    let set_at = s.now;
    assert_eq!(s.plc.vm.wall_offset, Some(utc - set_at));

    // With network time the program can't change the clock.
    s.set("\"Req\"", 0.0);
    s.run(10);
    s.plc.vm.network_time = true;
    s.plc.vm.wall_offset = Some(42);
    s.set("\"Req\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"Status\""), 1.0);
    assert_eq!(s.plc.vm.wall_offset, Some(42));
    assert!(!s.plc.vm.clock_set_by_program);

    // Ladder: a box with a date before 2024 is refused (status 2); RET_VAL may be left
    // empty; the clock tags show a set time in the same scan.
    let mk = |pins: &[(&str, &str)]| {
        let mut b = FuncBox::new(BoxKind::SetClock);
        for (pin, op) in pins {
            b.pins.iter_mut().find(|p| p.name == *pin).unwrap().operand = (*op).into();
        }
        LadElem::Box(b)
    };
    let net = |en: &str, e| Network { elements: vec![LadElem::contact(ContactKind::No, en), e], ..Default::default() };
    tag(&mut p, "Now", "Time_Of_Day", "%MD4");
    let mut mv = FuncBox::new(BoxKind::Move);
    mv.pins[0].operand = "\"_TOD\"".into();
    mv.pins[1].operand = "\"Now\"".into();
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(vec![
        net("\"Req\"", mk(&[("DATE", "D#2020-01-01"), ("TOD", "TOD#12:00"), ("RET_VAL", "\"Status\"")])),
        net("\"Prev\"", mk(&[("DATE", "D#2026-12-25"), ("TOD", "TOD#18:00")])),
        net("\"_Always_On\"", LadElem::Box(mv)),
    ]);
    let mut s = Sim::new(&p);
    s.set("\"Req\"", 1.0);
    s.run(10);
    assert_eq!(s.get("\"Status\""), 2.0);
    assert_eq!(s.plc.vm.wall_offset, None);
    s.set("\"Req\"", 0.0);
    s.set("\"Prev\"", 1.0);
    s.run(10);
    assert!(s.plc.vm.wall_offset.is_some());
    assert_eq!(s.get("\"Now\""), 18.0 * 3_600_000.0);
    s.set("\"Prev\"", 0.0);
    s.run(1000);
    assert!(s.get("\"Now\"") >= 18.0 * 3_600_000.0 + 990.0, "the clock runs on");
}

#[test]
fn profinet_section() {
    use plc_core::profinet::*;
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::image::Image;
    let mut p = Project::new("pn", plc_core::io::Device::RaspberryPi5);
    let sub = |subslot: u16, i: u16, o: u16| PnSubslot {
        subslot,
        api: 0x3A00,
        ident: 2,
        name: "Standard telegram 1".into(),
        input_len: i,
        output_len: o,
        i_addr: None,
        q_addr: None,
        records: vec![PnRecord { index: 0x100, data: vec![1, 2, 3] }],
        inputs: (0..i / 2).map(|n| PnItem { name: format!("ZSW{n}"), data_type: "Unsigned16".into(), length: 2, bits: vec![] }).collect(),
        outputs: (0..o / 2).map(|n| PnItem { name: format!("STW{n}"), data_type: "Unsigned16".into(), length: 2, bits: vec![] }).collect(),
    };
    let mut cfg = ProfinetConfig::default();
    cfg.devices.push(PnDevice {
        station_name: "drive-1".into(),
        ip: "192.168.0.20".parse().unwrap(),
        netmask: "255.255.255.0".parse().unwrap(),
        gateway: "0.0.0.0".parse().unwrap(),
        gsd: "GSDML-x.xml".into(),
        dap_id: "DAP1".into(),
        type_name: "Drive".into(),
        vendor_id: 0x2a,
        device_id: 0x507,
        send_clock_factor: 32,
        reduction_ratio: 4,
        watchdog_factor: 3,
        rt_class: 2,
        entry: Default::default(),
        slots: vec![PnSlot { slot: 1, module_ident: 0x10, module_id: "M1".into(), name: "DO".into(), subslots: vec![sub(1, 0, 0), sub(2, 4, 4)] }],
    });
    assert!(cfg.assign_addresses(0, &p.io));
    p.profinet = Some(cfg);
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    let s = Sim::new(&p);
    let image = build_image(&p, &s.c).unwrap();
    let back = Image::decode(&image.encode()).unwrap();
    assert_eq!(back, image);
    let pn = back.profinet.clone().unwrap();
    assert_eq!((pn.interface.as_str(), pn.station_name.as_str()), ("eth0", DEFAULT_STATION_NAME));
    let d = &pn.devices[0];
    assert_eq!((d.station_name.as_str(), d.ip, d.vendor_id, d.device_id), ("drive-1", 0xC0A8_0014, 0x2a, 0x507));
    let ss = &d.slots[0].subslots;
    assert_eq!((ss[0].i_addr, ss[0].q_addr), (plc_vm::profinet::NO_ADDR, plc_vm::profinet::NO_ADDR));
    assert_eq!((ss[1].i_addr, ss[1].q_addr), (4, 4));
    assert_eq!(ss[1].records, vec![(0x100, vec![1, 2, 3])]);
    assert_eq!((ss[1].in_swap.clone(), ss[1].out_swap.clone()), (vec![(0, 2), (2, 2)], vec![(0, 2), (2, 2)]));

    // A program reads the device's two input words as %IW4 and %IW6, and writes %QW4, %QW6.
    let mut rt = plc_vm::runtime::Runtime::load(back, 1, 1 << 20).unwrap();
    plc_vm::profinet::put_inputs(&mut rt.plc.vm.mem, &ss[1], Some(&[0x12, 0x34, 0x00, 0x05]));
    let word = |rt: &plc_vm::runtime::Runtime, op: &str| {
        let (a, ty) = s.c.resolve(op, None).unwrap();
        rt.plc.vm.read(ty.vm_ty().unwrap(), a).unwrap()
    };
    assert_eq!((word(&rt, "%IW4"), word(&rt, "%IW6")), (0x1234, 5));
    // Bit 0 of the second word (bit 8 of the first would be %I5.0).
    assert_eq!(word(&rt, "%I6.0"), 1);
    for (op, v) in [("%QW4", 0x047E), ("%QW6", 1500)] {
        let (a, ty) = s.c.resolve(op, None).unwrap();
        rt.plc.vm.write(ty.vm_ty().unwrap(), a, v).unwrap();
    }
    assert_eq!(plc_vm::profinet::outputs(&rt.plc.vm.mem, &ss[1]), Some(vec![0x04, 0x7E, 0x05, 0xDC]));

    // A Pico has no Profinet.
    let mut pico = p.clone();
    pico.device = plc_core::io::Device::Pico;
    assert!(validate(&pico).iter().any(|d| d.severity == Severity::Error && d.message.contains("Raspberry Pi")));
    assert!(build_image(&pico, &Sim::new(&pico).c).is_err());
}

fn decl(n: &str, t: &str, initial: &str) -> VarDecl {
    VarDecl { initial: initial.into(), ..VarDecl::new(n, t) }
}

#[test]
fn db_of_a_data_type() {
    use plc_core::validate::{check as validate, Severity};
    let mut p = st_project(&[], r#""Pump_DB".speed := "Pump_DB".speed + 1; "Pump_DB".sub[2].on := TRUE; "Fill"(p := "Other");"#);
    let sub = p.add_udt("Sub");
    p.udt_mut(sub).unwrap().members = vec![decl("on", "Bool", ""), decl("lvl", "Real", "1.5")];
    let u = p.add_udt("Pump");
    p.udt_mut(u).unwrap().members = vec![decl("speed", "Int", "10"), decl("sub", "Array[1..2] of \"Sub\"", ""), decl("limit", "DInt", "7")];
    let db = p.add_db_of_type("Pump");
    assert_eq!((p.block(db).unwrap().name.as_str(), p.block(db).unwrap().number), ("Pump_DB", 1));
    let other = p.add_db_of_type("Pump");
    p.block_mut(other).unwrap().name = "Other".into();
    let BlockKind::Db(DataBlock::OfType { start, retain, .. }) = &mut p.block_mut(db).unwrap().kind else { panic!() };
    start.push(StartValue { name: "limit".into(), value: "99".into() });
    *retain = true;
    // The whole DB can be handed to an in/out parameter of the type.
    let f = CodeBlock {
        interface: Interface { in_out: vec![VarDecl::new("p", "\"Pump\"")], return_type: "Void".into(), ..Default::default() },
        body: Body::St("#p.speed := 77;".into()),
    };
    p.add_block("Fill", 1, BlockKind::Fc { code: f });

    let check = |p: &Project| validate(p).into_iter().map(|d| (d.severity, d.message)).collect::<Vec<_>>();
    assert_eq!(check(&p), vec![]);
    let mut s = Sim::new(&p);
    assert_eq!((s.get("\"Pump_DB\".limit"), s.get("\"Other\".limit"), s.get("\"Pump_DB\".sub[1].lvl")), (99.0, 7.0, 1.5));
    s.run(20);
    assert_eq!((s.get("\"Pump_DB\".speed"), s.get("\"Other\".speed")), (12.0, 77.0));
    assert!(s.on("\"Pump_DB\".sub[2].on") && !s.on("\"Other\".sub[2].on"));
    s.plc.start(s.now, true).unwrap();
    assert_eq!((s.get("\"Pump_DB\".speed"), s.get("\"Other\".speed")), (12.0, 10.0), "retentive DB, not the other");

    // It is saved with the project, and follows the type: a new member, and a rename.
    let mut p: Project = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
    p.udt_mut(u).unwrap().members.insert(0, decl("name_no", "DInt", "5"));
    p.rename("Pump", "PumpData");
    assert_eq!(check(&p), vec![]);
    assert_eq!(Sim::new(&p).get("\"Pump_DB\".name_no"), 5.0);
    // A start value of a member that is gone is a warning; a missing type is an error.
    p.udt_mut(u).unwrap().members.pop();
    assert!(check(&p).iter().all(|d| d.0 == Severity::Warning && d.1.contains("'limit'")) && check(&p).len() == 1);
    Sim::new(&p);
    p.udts.retain(|x| x.id != u);
    assert!(check(&p).iter().any(|d| d.0 == Severity::Error && d.1.contains("does not exist")));
    assert!(errors(&p).iter().any(|e| e.message.contains("not a data type")));
}

/// A Pi project with one device: 12 input bytes at %IB4 and 12 output bytes at %QB4, as
/// a status word, a Real, a DWord and two plain bytes; and a DB "Tel" that matches.
fn com_project(src: &str) -> Project {
    use plc_core::profinet::*;
    let mut p = st_project(&[("i", "Int"), ("ret", "Int")], src);
    p.device = plc_core::io::Device::RaspberryPi5;
    let items = || {
        [("w", "Unsigned16", 2u16), ("r", "Float32", 4), ("d", "Unsigned32", 4), ("raw", "OctetString", 2)]
            .map(|(n, t, length)| PnItem { name: n.into(), data_type: t.into(), length, bits: vec![] })
            .to_vec()
    };
    let sub = PnSubslot {
        subslot: 1,
        api: 0,
        ident: 1,
        name: "tel".into(),
        input_len: 12,
        output_len: 12,
        i_addr: Some(4),
        q_addr: Some(4),
        records: vec![],
        inputs: items(),
        outputs: items(),
    };
    p.profinet = Some(ProfinetConfig {
        devices: vec![PnDevice {
            station_name: "dev".into(),
            ip: "192.168.0.20".parse().unwrap(),
            netmask: "255.255.255.0".parse().unwrap(),
            gateway: "0.0.0.0".parse().unwrap(),
            gsd: "x.xml".into(),
            dap_id: "D".into(),
            type_name: "D".into(),
            vendor_id: 1,
            device_id: 1,
            send_clock_factor: 32,
            reduction_ratio: 4,
            watchdog_factor: 3,
            rt_class: 2,
            entry: Default::default(),
            slots: vec![PnSlot { slot: 1, module_ident: 1, module_id: "M".into(), name: "M".into(), subslots: vec![sub] }],
        }],
        ..Default::default()
    });
    let u = p.add_udt("Telegram");
    let mut m: Vec<VarDecl> = (0..16).map(|i| VarDecl::new(&format!("b{i}"), "Bool")).collect();
    m.extend([
        VarDecl::new("r", "Real"),
        VarDecl::new("hi", "Int"),
        VarDecl::new("lo", "Word"),
        VarDecl::new("num", "Int"),
    ]);
    p.udt_mut(u).unwrap().members = m;
    p.add_block("Tel", 1, BlockKind::Db(DataBlock::of_type("Telegram")));
    p.add_block("Out", 2, BlockKind::Db(DataBlock::of_type("Telegram")));
    tag(&mut p, "Ret", "Int", "%MW0");
    p
}

#[test]
fn com_read_and_write_move_a_telegram() {
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::profinet::{outputs, put_inputs, IoFaults, COM_READ_FAULT, COM_WRITE_FAULT};
    use plc_vm::runtime::Runtime;
    let p = com_project(
        r#"
        "Ret" := COM_Read(LADDR := 4, LEN := 12, RECORD => "Tel");
        COM_Write(LADDR := %QB4, RECORD := "Tel");
        "#,
    );
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    let c = compile(&p).unwrap();
    let image = build_image(&p, &c).unwrap();
    let image = plc_vm::image::Image::decode(&image.encode()).unwrap();
    let mut rt = Runtime::load(image, 1, 1 << 20).unwrap();
    let ss = rt.profinet.clone().unwrap().devices[0].slots[0].subslots[0].clone();
    // On the wire: 16#8001, 1.5, 16#FFFE1234 (seen as two words), 16#0102 (plain bytes).
    let wire = [0x80, 0x01, 0x3F, 0xC0, 0, 0, 0xFF, 0xFE, 0x12, 0x34, 0x01, 0x02];
    put_inputs(&mut rt.plc.vm.mem, &ss, Some(&wire));
    rt.plc.start(0, false).unwrap();
    put_inputs(&mut rt.plc.vm.mem, &ss, Some(&wire));
    rt.plc.cycle(10).unwrap();
    let get = |rt: &Runtime, op: &str| {
        let (a, ty) = c.resolve(op, None).unwrap();
        let v = rt.plc.vm.read(ty.vm_ty().unwrap(), a).unwrap();
        if ty == CType::REAL { f64::from_bits(v) } else { v as i64 as f64 }
    };
    // Bools as in a Siemens DB: the first byte (the word's high byte) is DBX0.0..0.7.
    let bools: Vec<f64> = (0..16).map(|i| get(&rt, &format!("\"Tel\".b{i}"))).collect();
    assert_eq!(bools.iter().enumerate().filter(|b| *b.1 != 0.0).map(|b| b.0).collect::<Vec<_>>(), vec![7, 8]);
    assert_eq!(
        (get(&rt, "\"Tel\".r"), get(&rt, "\"Tel\".hi"), get(&rt, "\"Tel\".lo"), get(&rt, "\"Tel\".num")),
        (1.5, -2.0, 0x1234 as f64, 0x0102 as f64)
    );
    // Written back out unchanged.
    assert_eq!(outputs(&rt.plc.vm.mem, &ss), Some(wire.to_vec()));

    // RET_VAL: not connected yet at the start, then good, then one device byte bad.
    assert_eq!(get(&rt, "\"Ret\""), COM_READ_FAULT as f64);
    rt.plc.vm.io_faults = IoFaults::default();
    rt.plc.cycle(20).unwrap();
    assert_eq!(get(&rt, "\"Ret\""), 0.0);
    let mut f = IoFaults::default();
    f.set_outputs(&ss);
    assert_eq!((f.status(4, 12), f.status(256 + 15, 1), f.status(256 + 16, 9)), (0, COM_WRITE_FAULT, 0));
    // Without RET_VAL nothing new is asked of the runtime.
    let q = com_project(r#"COM_Read(LADDR := 4, RECORD => "Tel");"#);
    assert!(!compile(&q).unwrap().program.code.iter().any(|o| matches!(o, plc_vm::Op::IoStatus)));
    assert!(c.program.code.iter().any(|o| matches!(o, plc_vm::Op::IoStatus)));
}

#[test]
fn com_lengths_places_and_plain_io() {
    // LEN shorter than the record leaves the rest alone; IO that isn't Profinet reads as
    // tags at the same addresses; records reached through an index or an in/out.
    let mut p = com_project(
        r#"
        COM_Read(LADDR := %IB4, LEN := 6, RECORD => "Tel");
        #i := 2;
        COM_Read(LADDR := 100, RECORD => "Arr".v[#i]);
        "Copy"(t := "Arr".v[#i]);
        "#,
    );
    let u = p.add_udt("Pair");
    p.udt_mut(u).unwrap().members =
        vec![VarDecl::new("flag", "Bool"), VarDecl::new("byte", "Byte"), VarDecl::new("n", "Int"), VarDecl::new("r", "Real")];
    p.add_block("Arr", 3, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("v", "Array[1..2] of \"Pair\"")] }));
    let f = CodeBlock {
        interface: Interface { in_out: vec![VarDecl::new("t", "\"Pair\"")], return_type: "Void".into(), ..Default::default() },
        body: Body::St("COM_Write(LADDR := 200, RECORD := #t);".into()),
    };
    p.add_block("Copy", 1, BlockKind::Fc { code: f });
    let mut s = Sim::new(&p);
    s.set("\"Tel\".hi", 55.0);
    s.set("%ID6", 1.0f32.to_bits() as f64);
    s.set("%I100.0", 1.0);
    s.set("%IB101", 200.0);
    s.set("%IW102", 1234.0);
    s.set("%ID104", (-2.5f32).to_bits() as f64);
    s.run(10);
    assert_eq!((s.get("\"Tel\".r"), s.get("\"Tel\".hi")), (1.0, 55.0));
    assert_eq!((s.get("\"Arr\".v[2].flag"), s.get("\"Arr\".v[2].byte"), s.get("\"Arr\".v[2].n"), s.get("\"Arr\".v[2].r")), (1.0, 200.0, 1234.0, -2.5));
    assert_eq!(s.get("\"Arr\".v[1].n"), 0.0);
    assert_eq!((s.get("%Q200.0"), s.get("%QB201"), s.get("%QW202"), s.get("%QD204")), (1.0, 200.0, 1234.0, (-2.5f32).to_bits() as f64));

    for (src, want) in [
        (r#"COM_Read(LADDR := 4, LEN := 13, RECORD => "Tel");"#, "holds 12 byte(s)"),
        (r#"COM_Read(LADDR := 4, LEN := 0, RECORD => "Tel");"#, "holds 12 byte(s)"),
        (r#"COM_Read(LADDR := 4, LEN := 4, RECORD => "Tel");"#, "ends in the middle of r (bytes 2 to 5)"),
        (r#"COM_Read(LADDR := 250, RECORD => "Tel");"#, "past the end"),
        (r#"COM_Read(LADDR := 256, RECORD => "Tel");"#, "LADDR must be"),
        (r#"COM_Read(LADDR := %QB4, RECORD => "Tel");"#, "like %IB4"),
        (r#"COM_Write(LADDR := "Ret", RECORD := "Tel");"#, "like %QB4"),
        (r#"COM_Read(LADDR := 4);"#, "needs LADDR and RECORD"),
        (r#"COM_Read(4, "Tel");"#, "named parameters"),
        (r#"COM_Read(LADDR := 4, LEN := #i, RECORD => "Tel");"#, "LEN must be a constant"),
        (r#"COM_Read(LADDR := 4, RECORD => "_Always_On");"#, "read-only"),
    ] {
        let e = errors(&com_project(src));
        assert!(e.iter().any(|e| e.message.contains(want)), "{src}: {e:?}");
    }
}

#[test]
fn com_ladder_boxes() {
    use plc_core::ladder::*;
    use plc_core::validate::{check as validate, Severity};
    let mk = |kind, pins: &[(&str, &str)]| {
        let mut b = FuncBox::new(kind);
        for (pin, op) in pins {
            b.pins.iter_mut().find(|p| p.name == *pin).unwrap().operand = (*op).into();
        }
        Network { elements: vec![LadElem::contact(ContactKind::No, "%M10.0"), LadElem::Box(b)], ..Default::default() }
    };
    let mut p = com_project("");
    let set = |p: &mut Project, n| p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(n);
    set(&mut p, vec![
        mk(BoxKind::ComRead, &[("LADDR", "%IB4"), ("LEN", "12"), ("RECORD", "\"Tel\""), ("RET_VAL", "\"Ret\"")]),
        mk(BoxKind::ComWrite, &[("LADDR", "4"), ("RECORD", "\"Tel\"")]),
    ]);
    assert!(validate(&p).iter().all(|d| d.severity != Severity::Error), "{:?}", validate(&p));
    let mut s = Sim::new(&p);
    s.set("\"Ret\"", 9.0);
    s.set("%IW4", 0x0102 as f64);
    s.run(10);
    assert_eq!((s.get("\"Ret\""), s.get("%QW4")), (9.0, 0.0), "not enabled");
    s.set("%M10.0", 1.0);
    s.run(10);
    assert_eq!((s.get("\"Ret\""), s.get("%QW4")), (0.0, 0x0102 as f64));
    // RECORD is required, on either side.
    for kind in [BoxKind::ComRead, BoxKind::ComWrite] {
        set(&mut p, vec![mk(kind, &[("LADDR", "4")])]);
        assert!(validate(&p).iter().any(|d| d.severity == Severity::Error && d.message.contains("RECORD") && d.message.contains("not connected")));
        assert!(!errors(&p).is_empty());
    }
}

/// An FB for a drive, used for two devices and called through another block, with the start
/// bytes passed through the interfaces.
fn hw_io_project(main: &str) -> Project {
    let mut p = com_project(main);
    // A second device after the first, without numeric items: its bytes stay as on the wire.
    let cfg = p.profinet.as_mut().unwrap();
    let mut d = cfg.devices[0].clone();
    d.station_name = "second".into();
    d.ip = "192.168.0.21".parse().unwrap();
    let s = &mut d.slots[0].subslots[0];
    s.i_addr = Some(40);
    s.q_addr = Some(60);
    for i in s.inputs.iter_mut().chain(&mut s.outputs) {
        i.data_type = "OctetString".into();
    }
    cfg.devices.push(d);
    tag(&mut p, "Drive1_In", "Byte", "%IB4");
    tag(&mut p, "Drive2_In", "Byte", "%IB40");
    tag(&mut p, "Drive2_Out", "Byte", "%QB60");
    p.add_block("Tel2", 3, BlockKind::Db(DataBlock::of_type("Telegram")));
    let iface = |ret: &str| Interface {
        input: vec![VarDecl::new("Laddr_In", "HW_IO"), VarDecl::new("Laddr_Out", "HW_IO")],
        in_out: vec![VarDecl::new("data", "\"Telegram\"")],
        return_type: ret.into(),
        ..Default::default()
    };
    let mut fb = iface("");
    fb.output = vec![VarDecl::new("ret", "Int")];
    let src = "#ret := COM_Read(LADDR := #Laddr_In, RECORD => #data);\nCOM_Write(LADDR := #Laddr_Out, RECORD := #data);";
    p.add_block("Drive", 1, BlockKind::Fb { code: CodeBlock { interface: fb, body: Body::St(src.into()) } });
    p.add_block("D1", 4, BlockKind::Db(DataBlock::instance("Drive")));
    p.add_block("D2", 5, BlockKind::Db(DataBlock::instance("Drive")));
    // Passes its addresses on.
    let src = "\"D2\"(Laddr_In := #Laddr_In, Laddr_Out := Laddr_Out, data := #data);";
    p.add_block("Outer", 1, BlockKind::Fc { code: CodeBlock { interface: iface("Void"), body: Body::St(src.into()) } });
    p
}

const HW_IO_MAIN: &str = r#"
    "D1"(Laddr_In := "Drive1_In", Laddr_Out := 4, data := "Tel", ret => "Ret");
    "Outer"(Laddr_In := "Drive2_In", Laddr_Out := "Drive2_Out", data := "Tel2");
"#;

#[test]
fn hw_io_inputs_pass_start_addresses() {
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::profinet::{outputs, put_inputs, IoFaults, COM_ADDRESS_FAULT, COM_READ_FAULT};
    use plc_vm::runtime::Runtime;
    let p = hw_io_project(HW_IO_MAIN);
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    let c = compile(&p).unwrap_or_else(|e| panic!("{e:?}"));
    let image = plc_vm::image::Image::decode(&build_image(&p, &c).unwrap().encode()).unwrap();
    let mut rt = Runtime::load(image, 1, 1 << 20).unwrap();
    let subs: Vec<_> = rt.profinet.clone().unwrap().devices.iter().map(|d| d.slots[0].subslots[0].clone()).collect();
    assert!(!subs[0].in_swap.is_empty() && subs[1].in_swap.is_empty(), "the devices differ in byte order");
    let wire = [
        [0x80, 0x01, 0x3F, 0xC0, 0, 0, 0xFF, 0xFE, 0x12, 0x34, 0x01, 0x02],
        [0x01, 0x80, 0xC0, 0x20, 0, 0, 0x00, 0x07, 0x43, 0x21, 0x02, 0x01],
    ];
    rt.plc.start(0, false).unwrap();
    for (s, w) in subs.iter().zip(&wire) {
        put_inputs(&mut rt.plc.vm.mem, s, Some(w));
    }
    rt.plc.vm.io_faults = IoFaults::default();
    rt.plc.vm.io_faults.set_inputs(&subs[1]);
    rt.plc.cycle(10).unwrap();
    let get = |rt: &Runtime, op: &str| {
        let (a, ty) = c.resolve(op, None).unwrap();
        let v = rt.plc.vm.read(ty.vm_ty().unwrap(), a).unwrap();
        if ty == CType::REAL { f64::from_bits(v) } else { v as i64 as f64 }
    };
    assert_eq!((get(&rt, "\"Tel\".r"), get(&rt, "\"Tel\".hi"), get(&rt, "\"Tel\".num")), (1.5, -2.0, 0x0102 as f64));
    assert_eq!((get(&rt, "\"Tel2\".r"), get(&rt, "\"Tel2\".hi"), get(&rt, "\"Tel2\".num")), (-2.5, 7.0, 0x0201 as f64));
    for (s, w) in subs.iter().zip(&wire) {
        assert_eq!(outputs(&rt.plc.vm.mem, s), Some(w.to_vec()));
    }
    // The instances hold the addresses, and RET_VAL is about the device at each.
    assert_eq!((get(&rt, "\"D1\".Laddr_In"), get(&rt, "\"D2\".Laddr_In"), get(&rt, "\"D2\".Laddr_Out")), (4.0, 40.0, 60.0));
    assert_eq!((get(&rt, "\"D1\".ret"), get(&rt, "\"D2\".ret")), (0.0, COM_READ_FAULT as f64));

    // A block no call reaches still compiles; it copies nothing.
    compile(&hw_io_project("")).unwrap_or_else(|e| panic!("{e:?}"));
    // Any other address would copy nothing and say so.
    assert!(c.program.code.iter().any(|o| matches!(o, plc_vm::Op::PushI(v) if *v == COM_ADDRESS_FAULT as i64)));
}

#[test]
fn hw_io_from_ladder() {
    use plc_core::ladder::*;
    use plc_core::validate::{check as validate, Severity};
    let mut p = hw_io_project("");
    let mut b = FuncBox::new(BoxKind::Call("Drive".into()));
    b.instance = "\"D1\"".into();
    b.pins = p.call_pins("Drive");
    for (pin, op) in [("Laddr_In", "\"Drive2_In\""), ("Laddr_Out", "%QB100"), ("data", "\"Tel\"")] {
        b.pins.iter_mut().find(|p| p.name == pin).unwrap().operand = op.into();
    }
    let n = Network { elements: vec![LadElem::Box(b)], ..Default::default() };
    p.blocks.iter_mut().find(|b| b.name == "Main").unwrap().code_mut().unwrap().body = Body::Lad(vec![n.clone()]);
    assert!(validate(&p).iter().all(|d| d.severity != Severity::Error), "{:?}", validate(&p));
    let mut s = Sim::new(&p);
    s.set("%IB46", 0.0);
    s.set("%IB47", 9.0);
    s.run(10);
    assert_eq!(s.get("\"Tel\".hi"), 9.0);
    // The wrong area is reported at the call.
    let main = p.blocks.iter_mut().find(|b| b.name == "Main").unwrap();
    let id = main.id;
    let mut n = n;
    let LadElem::Box(b) = &mut n.elements[0] else { unreachable!() };
    b.pins.iter_mut().find(|p| p.name == "Laddr_Out").unwrap().operand = "\"Drive1_In\"".into();
    main.code_mut().unwrap().body = Body::Lad(vec![n]);
    let e = errors(&p);
    assert!(e.len() == 1 && e[0].block == Some(id) && e[0].detail == "Network 1" && e[0].message.contains("%IB4"), "{e:?}");
}

#[test]
fn hw_io_mistakes() {
    use plc_core::validate::{check as validate, Severity};
    let call = |a: &str| format!("\"D1\"({a}, data := \"Tel\");");
    for (src, want) in [
        (call("Laddr_In := 4"), "Laddr_Out of \"Drive\" needs an IO address"),
        (call("Laddr_In := \"Ret\", Laddr_Out := 4"), "Laddr_In needs an IO address"),
        (call("Laddr_In := 256, Laddr_Out := 4"), "Laddr_In needs an IO address"),
        (call("Laddr_In := %QB4, Laddr_Out := 4"), "is given %QB4"),
        (call("Laddr_In := 4, Laddr_Out := 250"), "past the end"),
        ("\"Outer\"(Laddr_In := 4, Laddr_Out := %IB4, data := \"Tel\");".into(), "is given %IB4"),
        ("\"Outer\"(Laddr_In := 4, data := \"Tel\");".into(), "needs an IO address"),
        ("\"D1\".Laddr_In := 4;".into(), "expected HW_IO"),
        ("\"D1\".Laddr_In := \"D2\".Laddr_In;".into(), "only gets its address from the call"),
        ("COM_Read(LADDR := \"D1\".Laddr_In, RECORD => \"Tel\");".into(), "LADDR must be"),
    ] {
        let p = hw_io_project(&src);
        let main = p.blocks.iter().find(|b| b.name == "Main").unwrap().id;
        let e = errors(&p);
        assert!(e.iter().any(|e| e.message.contains(want) && e.block == Some(main)), "{src}: {e:?}");
    }
    // Only an Input of an FC or FB can be an HW_IO, without a default value.
    let place = "HW_IO can only be";
    let check = |change: &dyn Fn(&mut Project), want: &str| {
        let mut p = hw_io_project(HW_IO_MAIN);
        change(&mut p);
        let d = validate(&p);
        assert!(d.iter().any(|d| d.severity == Severity::Error && d.message.contains(want)), "{want}: {d:?}");
        assert!(compile(&p).is_err(), "{want}");
    };
    let fb = |p: &mut Project, f: &dyn Fn(&mut Interface)| {
        f(&mut p.blocks.iter_mut().find(|b| b.name == "Drive").unwrap().code_mut().unwrap().interface)
    };
    check(&|p| fb(p, &|i| i.stat.push(VarDecl::new("a", "HW_IO"))), place);
    check(&|p| fb(p, &|i| i.output.push(VarDecl::new("a", "HW_IO"))), place);
    check(&|p| fb(p, &|i| i.input.push(VarDecl::new("a", "Array[0..1] of HW_IO"))), place);
    check(&|p| fb(p, &|i| i.input[0].initial = "4".into()), "default value");
    check(&|p| tag(p, "Hw", "HW_IO", "%MW20"), place);
}

/// The values and limits that the IDE's help states.
#[test]
fn functions_do_what_the_help_says() {
    let exprs: &[(&str, &str, f64)] = &[
        ("USInt", "INT_TO_USINT(#i300)", 44.0),
        ("Int", "ABS(#low)", -32768.0),
        ("Int", "#high + 1", -32768.0),
        ("Int", "LIMIT(MN := 10, IN := 7, MX := 5)", 5.0),
        ("DInt", "TRUNC(-2.9)", -2.0),
        ("DInt", "ROUND(-2.5)", -3.0),
        ("DInt", "ROUND(2.5)", 3.0),
        ("Int", "REAL_TO_INT(2.6)", 3.0),
        ("Int", "7 / 2", 3.0),
        ("Int", "7 MOD 2", 1.0),
        ("Int", "SEL(G := FALSE, IN0 := 3, IN1 := 4)", 3.0),
        ("Real", "LOG(1000.0)", 3.0),
        ("Real", "EXPT(2.0, 3.0)", 8.0),
        ("Real", "2.0 ** 3.0", 8.0),
        ("Real", "LN(#zero)", f64::NEG_INFINITY),
        ("Real", "1.0 / #zero", f64::INFINITY),
        ("Word", "SWAP(16#1234)", 0x3412 as f64),
        ("DWord", "SWAP(16#12345678)", 0x78563412_u32 as f64),
        ("DInt", "TIME_TO_DINT(T#1s)", 1000.0),
        ("DInt", "TOD_TO_DINT(TOD#00:01:00)", 60000.0),
        ("Int", "BOOL_TO_INT(TRUE)", 1.0),
    ];
    let nans = ["SQRT(#zero - 1.0)", "LN(#zero - 1.0)", "ASIN(#zero + 2.0)", "ACOS(#zero + 2.0)"];
    let mut src = String::from("#i300 := 300; #low := -32768; #high := 32767; #zero := 0.0;\n");
    let mut vars = Vec::new();
    for (i, (ty, e, _)) in exprs.iter().enumerate() {
        let e = if e.starts_with("SWAP") { format!("SWAP({}#{}", ty.to_uppercase(), &e[5..]) } else { e.to_string() };
        src.push_str(&format!("\"D\".r{i} := {e};\n"));
        vars.push(VarDecl::new(&format!("r{i}"), ty));
    }
    for (i, e) in nans.iter().enumerate() {
        src.push_str(&format!("\"D\".n{i} := {e};\n"));
        vars.push(VarDecl::new(&format!("n{i}"), "Real"));
    }
    // A CLK that is TRUE from the start counts as an edge.
    src.push_str("\"Edge\"(CLK := TRUE);\nIF \"Edge\".Q THEN \"D\".edges := \"D\".edges + 1; END_IF;\n");
    vars.push(VarDecl::new("edges", "Int"));
    let mut p = st_project(&[("i300", "Int"), ("low", "Int"), ("high", "Int"), ("zero", "Real")], &src);
    p.add_block("D", 1, BlockKind::Db(DataBlock::Global { vars }));
    p.add_block("Edge", 2, BlockKind::Db(DataBlock::instance("R_TRIG")));
    let mut s = Sim::new(&p);
    s.run(30);
    for (i, (_, e, want)) in exprs.iter().enumerate() {
        let got = s.get(&format!("\"D\".r{i}"));
        assert!(got == *want || (got - want).abs() < 1e-5, "{e}: {got}, not {want}");
    }
    for (i, e) in nans.iter().enumerate() {
        assert!(s.get(&format!("\"D\".n{i}")).is_nan(), "{e}");
    }
    assert_eq!(s.get("\"D\".edges"), 1.0);
}

fn logix_project() -> Project {
    use plc_core::project::{LogixJob, LogixSettings, LogixType as T};
    let mut p = st_project(&[], "\"AB\"(Enable := \"En\", Connected => \"Conn\", Status => \"St\", FailedJob => \"Bad\");\n");
    p.device = plc_core::io::Device::RaspberryPi4;
    for (n, t, a) in [("En", "Bool", "%M0.0"), ("Conn", "Bool", "%M0.2"), ("Bad", "Int", "%MW2"), ("St", "DWord", "%MD8"), ("Go", "Bool", "%M20.3")] {
        tag(&mut p, n, t, a);
    }
    let vars = vec![
        VarDecl::new("speed", "Real"),
        VarDecl::new("counts", "Array[0..9] of DInt"),
        VarDecl::new("lamps", "Array[0..39] of Bool"),
        VarDecl::new("a", "Int"),
        VarDecl::new("b", "Int"),
        VarDecl::new("c", "Real"),
    ];
    p.add_block("Data", 1, BlockKind::Db(DataBlock::Global { vars }));
    let job = |write, tag: &str, data_type, count, operand: &str| LogixJob { write, tag: tag.into(), data_type, count, operand: operand.into() };
    let jobs = vec![
        job(false, "Speed", T::Real, 1, "\"Data\".speed"),
        job(false, "Program:Main.Line[2].Counts[300]", T::Dint, 10, "\"Data\".counts"),
        job(true, "Lamps[5]", T::Bool, 40, "\"Data\".lamps[0]"),
        job(true, "Start", T::Bool, 1, "\"Go\""),
        job(true, "Pair", T::Int, 2, "\"Data\".a"),
        job(true, "Flags", T::Bool, 2, "%M30.0"),
    ];
    let cfg = LogixSettings { host: "192.168.1.10".into(), jobs };
    let kind = DataBlock::Instance { fb: "TPO_LogixClient".into(), start: vec![start("Slot", "2")], web: None, opcua: None, modbus: None, logix: Some(cfg), csv: None, pndev: None };
    p.add_block("AB", 3, BlockKind::Db(kind));
    p
}

fn logix_job(p: &mut Project, i: usize) -> &mut plc_core::project::LogixJob {
    let BlockKind::Db(DataBlock::Instance { logix: Some(m), .. }) = &mut p.blocks.iter_mut().find(|b| b.name == "AB").unwrap().kind else { panic!() };
    &mut m.jobs[i]
}

#[test]
fn logix_client() {
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::image::Image;
    use plc_vm::logix::{self as lx, Plan};
    let p = logix_project();
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
    let s = Sim::new(&p);
    let image = build_image(&p, &s.c).unwrap();
    let back = Image::decode(&image.encode()).unwrap();
    assert_eq!(back, image);
    let c = back.logix_clients[0].clone();
    let line = [&[0x91, 12][..], b"Program:Main", &[0x91, 4], b"Line", &[0x28, 2, 0x91, 6], b"Counts", &[0x29, 0, 0x2C, 1]].concat();
    assert_eq!(c.jobs[1].path, line);
    assert_eq!((c.jobs[1].first_bit, c.jobs[2].first_bit, c.jobs[3].first_bit, c.jobs[5].first_bit), (None, Some(5), None, Some(0)));
    assert_eq!(c.jobs[2].path, [&[0x91, 5][..], b"Lamps", &[0]].concat());

    // A round through the block.
    let mut hw = plc_vm::runtime::NoGpio;
    let mut rt = plc_vm::runtime::Runtime::load(back, 1, 1 << 20).unwrap();
    rt.start(0, false, &mut hw).unwrap();
    let at = |op: &str| s.c.resolve(op, None).unwrap();
    rt.plc.vm.write(plc_vm::Ty::Bool, at("\"En\"").0, 1).unwrap();
    rt.poll(10, &mut hw);
    let mem = &mut rt.plc.vm.mem;
    let Plan::Round(cfg, 2, reqs) = lx::plan(mem, &c, true, true) else { panic!() };
    assert_eq!((cfg.port, cfg.interval_ms, cfg.timeout_ms), (44818, 100, 1000));
    // Lamps 5 to 44 take a request for each of two words.
    assert_eq!(reqs.iter().map(|r| r.job).collect::<Vec<_>>(), [0, 1, 2, 2, 3, 4, 5]);
    let answers = [Ok([&[0xCC, 0, 0, 0, 0xCA, 0][..], &2.5f32.to_le_bytes()].concat()), Ok(vec![0xCC, 0, 5, 0])];
    assert_eq!(lx::done(mem, &c, true, &reqs, &answers, true), Some((1, 5)));
    rt.poll(20, &mut hw);
    let peek = |op: &str| rt.plc.vm.read(at(op).1.vm_ty().unwrap(), at(op).0).unwrap();
    assert_eq!(f64::from_bits(peek("\"Data\".speed")), 2.5);
    assert_eq!((peek("\"Conn\""), peek("\"St\""), peek("\"Bad\"")), (1, 5, 2));
}

#[test]
fn logix_settings_are_checked() {
    use plc_core::project::LogixType as T;
    use plc_core::validate::{check as validate, Severity};
    let error = |change: &dyn Fn(&mut Project)| {
        let mut p = logix_project();
        change(&mut p);
        let e: Vec<String> = validate(&p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{} {}", d.detail, d.message)).collect();
        // Type and size errors come from the build.
        if e.is_empty() { build_image(&p, &Sim::new(&p).c).err().unwrap_or_default() } else { e.join("; ") }
    };
    type Case<'a> = (&'a dyn Fn(&mut Project), &'a str);
    let cases: [Case; 11] = [
        (&|p| p.device = plc_core::io::Device::Pico2W, "needs a Raspberry Pi"),
        (&|p| logix_job(p, 0).tag = "Speed.3".into(), "job 1 Speed.3 is one bit of an integer"),
        (&|p| logix_job(p, 0).tag = "".into(), "no AB tag"),
        (&|p| logix_job(p, 2).tag = "Lamps[1,2]".into(), "a BOOL array has one index"),
        (&|p| logix_job(p, 1).count = 101, "count must be 1 to 100 for DINT"),
        (&|p| logix_job(p, 0).data_type = T::Dint, "is a Real; DINT values go to"),
        (&|p| logix_job(p, 1).data_type = T::Real, "REAL values go to or come from Real"),
        (&|p| logix_job(p, 1).count = 11, "not 11 consecutive"),
        (&|p| logix_job(p, 4).count = 3, "not 3 consecutive"),
        (&|p| logix_job(p, 5).count = 3000, ""),
        (&|p| logix_job(p, 5).operand = "%M2047.7".into(), "past the end of its area"),
    ];
    for (change, want) in cases {
        let e = error(change);
        assert!(if want.is_empty() { e.is_empty() } else { e.contains(want) }, "{want:?}: {e}");
    }
    // What the IDE allows is what the runtime takes.
    for (t, v) in T::ALL.into_iter().zip(plc_vm::logix::TagType::ALL) {
        assert_eq!(t.max_count(), v.max_count(), "{t:?}");
    }
    assert_eq!((plc_core::validate::MAX_LOGIX_CLIENTS, plc_core::validate::MAX_LOGIX_JOBS), (plc_vm::logix::MAX_CLIENTS, plc_vm::logix::MAX_JOBS));
    // Renaming a block follows into the operands.
    let mut p = logix_project();
    p.rename("Data", "Values");
    assert_eq!(logix_job(&mut p, 0).operand, "\"Values\".speed");
}

/// A PLC with a TPO_CSV on `"Log".rows`, an array of three records of data type Sample.
fn csv_project() -> Project {
    use plc_core::project::CsvSettings;
    let mut p = st_project(&[], "\"F\"(Req := \"Go\", Mode := \"Mode\", Rows := \"N\", Status => \"St\");\nIF \"F\".Done THEN \"Ok\" := \"Ok\" + 1; END_IF;\n\"Log\".rows[0].n := \"Log\".rows[0].n + 1;");
    p.device = plc_core::io::Device::RaspberryPi4;
    for (n, t, a) in [("Go", "Bool", "%M0.0"), ("Mode", "Int", "%MW2"), ("N", "DInt", "%MD4"), ("St", "DWord", "%MD8"), ("Ok", "Int", "%MW12")] {
        tag(&mut p, n, t, a);
    }
    p.add_udt("Point");
    p.udts[0].members = vec![VarDecl::new("x", "Real"), VarDecl::new("on", "Bool")];
    p.add_udt("Sample");
    p.udts[1].members = vec![
        VarDecl::new("n", "Int"),
        VarDecl::new("at", "\"Point\""),
        VarDecl::new("name", "Array[1..6] of Char"),
        VarDecl::new("v", "Array[1..2] of Byte"),
        VarDecl::new("day", "Date"),
    ];
    p.add_block("Log", 1, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("rows", "Array[0..2] of \"Sample\""), VarDecl::new("file", "Array[0..11] of Char")] }));
    let mut db = DataBlock::instance("TPO_CSV");
    let DataBlock::Instance { csv: Some(c), .. } = &mut db else { panic!() };
    **c = CsvSettings { file: "{name}_{no:2}".into(), name_operand: "\"Log\".file".into(), operand: "\"Log\".rows".into(), ..Default::default() };
    p.add_block("F", 2, BlockKind::Db(db));
    p
}

fn csv_settings(p: &mut Project) -> &mut plc_core::project::CsvSettings {
    let BlockKind::Db(DataBlock::Instance { csv: Some(c), .. }) = &mut p.blocks.iter_mut().find(|b| b.name == "F").unwrap().kind else { panic!() };
    c
}

#[test]
fn csv_object() {
    use plc_core::validate::{check as validate, Severity};
    use plc_vm::csv::{ColType, Mode, NamePart, Outcome, STATUS_BAD_VALUE};
    use plc_vm::image::Image;
    let mut p = csv_project();
    p.clock.utc_offset_min = -300;
    p.clock.dst = plc_core::DstRule::NorthAmerica;
    let diags = validate(&p);
    assert!(diags.iter().all(|d| d.severity != Severity::Error), "{diags:?}");
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
    let c = Sim::new(&p).c;
    let image = build_image(&p, &c).unwrap();
    let back = Image::decode(&image.encode()).unwrap();
    assert_eq!(back, image);
    let o = back.csv[0].clone();
    let columns: Vec<(&str, ColType)> = o.columns.iter().map(|c| (c.name.as_str(), c.ty)).collect();
    use ColType::*;
    assert_eq!(columns, [("n", I16), ("at.x", F32), ("at.on", Bool), ("name", Text(6)), ("v[1]", U8), ("v[2]", U8), ("day", Date)]);
    assert_eq!((o.rows, o.name_chars.1, o.utc_offset_min, o.dst), (3, 12, -300, 2));
    assert_eq!(o.name, [NamePart::Name, NamePart::Text("_".into()), NamePart::No(2)]);

    // Requests through the runtime.
    let mut hw = plc_vm::runtime::NoGpio;
    let mut rt = plc_vm::runtime::Runtime::load(back, 1, 1 << 20).unwrap();
    let at = |op: &str| c.resolve(op, None).unwrap();
    let set = |rt: &mut plc_vm::runtime::Runtime, op: &str, v: u64| rt.plc.vm.write(at(op).1.vm_ty().unwrap(), at(op).0, v).unwrap();
    let get = |rt: &plc_vm::runtime::Runtime, op: &str| rt.plc.vm.read(at(op).1.vm_ty().unwrap(), at(op).0).unwrap();
    rt.start(0, false, &mut hw).unwrap();
    set(&mut rt, "\"Go\"", 1);
    set(&mut rt, "\"Mode\"", 2);
    set(&mut rt, "\"N\"", 2);
    rt.plc.vm.wall_offset = Some(1_783_141_567_000);
    rt.poll(10, &mut hw);
    let (run, jobs) = rt.csv_take();
    let [job] = &jobs[..] else { panic!("{jobs:?}") };
    assert_eq!((job.mode, job.time, job.data.len() as u32), (Some(Mode::Append), Some(1_783_141_567_010), 2 * o.stride));
    // The records are those of the end of that cycle.
    assert_eq!(job.data[..2], [1, 0]);
    // While it is under way, nothing else starts; another edge is counted.
    for (t, go) in [(20, 0), (30, 1), (40, 0)] {
        set(&mut rt, "\"Go\"", go);
        rt.poll(t, &mut hw);
        assert!(rt.csv_take().1.is_empty());
    }
    assert_eq!((get(&rt, "\"F\".Busy"), get(&rt, "\"F\".Missed")), (1, 1));
    rt.csv_finish(run, 0, job.request, &Outcome { rows: 2, ..Default::default() });
    rt.poll(50, &mut hw);
    assert_eq!((get(&rt, "\"F\".Busy"), get(&rt, "\"F\".Done"), get(&rt, "\"F\".RowsDone"), get(&rt, "\"Ok\"")), (0, 1, 2, 1));
    rt.poll(60, &mut hw);
    assert_eq!((get(&rt, "\"F\".Done"), get(&rt, "\"Ok\"")), (0, 1));

    // Reading: the values go into the first record only, and not between its members.
    set(&mut rt, "\"Mode\"", 4);
    set(&mut rt, "\"Go\"", 1);
    set(&mut rt, "\"Log\".rows[1].n", 77);
    rt.poll(70, &mut hw);
    let (run, jobs) = rt.csv_take();
    assert_eq!((jobs[0].mode, jobs[0].data.len()), (Some(Mode::Read), 0));
    let mut data = vec![0xAA; o.stride as usize];
    data[..2].copy_from_slice(&500i16.to_le_bytes());
    rt.csv_finish(run, 0, jobs[0].request, &Outcome { rows: 1, file_rows: 9, data, ..Default::default() });
    let gap = (o.base + 2) as usize;
    assert_eq!((get(&rt, "\"Log\".rows[0].n"), get(&rt, "\"Log\".rows[1].n"), &rt.plc.vm.mem[gap..gap + 2]), (500, 77, &[0, 0][..]));
    rt.poll(80, &mut hw);
    assert_eq!(get(&rt, "\"F\".FileRows"), 9);

    // An error stays until the next request.
    set(&mut rt, "\"Go\"", 0);
    rt.poll(90, &mut hw);
    set(&mut rt, "\"Go\"", 1);
    rt.poll(100, &mut hw);
    let (run, jobs) = rt.csv_take();
    rt.csv_finish(run, 0, jobs[0].request, &Outcome { error_row: 3, ..Outcome::error(STATUS_BAD_VALUE) });
    for t in [110, 120] {
        rt.poll(t, &mut hw);
        assert_eq!((get(&rt, "\"F\".Error"), get(&rt, "\"St\""), get(&rt, "\"F\".ErrorRow")), (1, STATUS_BAD_VALUE as u64, 3));
    }
    set(&mut rt, "\"Go\"", 0);
    rt.poll(130, &mut hw);
    set(&mut rt, "\"Go\"", 1);
    rt.poll(140, &mut hw);
    assert_eq!((get(&rt, "\"F\".Error"), get(&rt, "\"St\""), get(&rt, "\"F\".Busy")), (0, 0, 1));

    // A result from before a restart is dropped, and the object is free again.
    let (run, jobs) = rt.csv_take();
    rt.stop(&mut hw);
    rt.start(200, true, &mut hw).unwrap();
    rt.poll(200, &mut hw);
    let (_, new) = rt.csv_take();
    assert!(new.is_empty(), "Go is in M, which a restart clears: {new:?}");
    set(&mut rt, "\"Go\"", 1);
    rt.poll(210, &mut hw);
    rt.csv_finish(run, 0, jobs[0].request, &Outcome::default());
    rt.poll(220, &mut hw);
    assert_eq!(get(&rt, "\"F\".Busy"), 1);
}

#[test]
fn csv_settings_are_checked() {
    use plc_core::validate::{check as validate, Severity};
    type Case<'a> = (&'a dyn Fn(&mut Project), &'a str);
    let cases: [Case; 10] = [
        (&|_| (), ""),
        (&|p| p.device = plc_core::io::Device::Pico2W, "needs a Raspberry Pi"),
        (&|p| csv_settings(p).file = "../x.csv".into(), "without folders"),
        (&|p| csv_settings(p).name_operand = "".into(), "an Array of Char"),
        (&|p| csv_settings(p).name_operand = "\"Log\".rows".into(), "the text for {name} is an Array of Char"),
        (&|p| csv_settings(p).operand = "".into(), "set the records"),
        (&|p| csv_settings(p).operand = "\"Log\".nope".into(), "no member 'nope'"),
        (&|p| csv_settings(p).operand = "%MW2".into(), "is not in a DB"),
        (&|p| csv_settings(p).operand = "\"F\"".into(), "which can't be in a file"),
        (&|p| csv_settings(p).decimal_comma = true, "can't be a comma too"),
    ];
    for (change, want) in cases {
        let mut p = csv_project();
        change(&mut p);
        let e: Vec<String> = validate(&p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| d.message).collect();
        let e = if e.is_empty() { build_image(&p, &Sim::new(&p).c).err().unwrap_or_default() } else { e.join("; ") };
        assert!(if want.is_empty() { e.is_empty() } else { e.contains(want) }, "{want:?}: {e}");
    }
    let c = Sim::new(&csv_project()).c;
    let names = |op: &str| csv_layout(&c, op).map(|(n, c)| (n, c.into_iter().map(|c| c.name).collect::<Vec<_>>()));
    // One record; one text; single values, one to a row.
    assert_eq!(names("\"Log\".rows[1].at").unwrap(), (1, vec!["x".to_string(), "on".into()]));
    assert_eq!(names("\"Log\".file").unwrap(), (1, vec!["file".to_string()]));
    assert_eq!(names("\"Log\".rows[1].v").unwrap(), (2, vec!["v".to_string()]));
    assert_eq!(plc_core::validate::MAX_CSV_OBJECTS, plc_vm::csv::MAX_OBJECTS);
    let mut p = csv_project();
    p.rename("Log", "Data");
    assert_eq!((csv_settings(&mut p).operand.clone(), csv_settings(&mut p).name_operand.clone()), ("\"Data\".rows".into(), "\"Data\".file".into()));
}

/// A master with two slaves on one port, and a slave on another.
fn rtu_project(device: plc_core::io::Device) -> Project {
    use plc_core::project::{ModbusFunction as F, ModbusJob};
    let mut p = modbus_project(device);
    let mut master = DataBlock::instance("TPO_ModbusRTUMaster");
    if let DataBlock::Instance { modbus: Some(m), start: sv, .. } = &mut master {
        m.port = "/dev/ttyUSB0".into();
        m.jobs = vec![
            ModbusJob { unit: 3, function: F::ReadHoldingRegisters, address: 100, count: 4, operand: "\"Remote\".count".into() },
            ModbusJob { unit: 0, function: F::WriteCoils, address: 0, count: 8, operand: "%M20.0".into() },
        ];
        sv.push(start("Baud", "9600"));
        sv.push(start("Parity", "0"));
    }
    p.add_block("Line", 14, BlockKind::Db(master));
    let mut slave = DataBlock::instance("TPO_ModbusRTUSlave");
    if let DataBlock::Instance { modbus: Some(m), start: sv, .. } = &mut slave {
        m.port = "/dev/ttyUSB1".into();
        sv.push(start("HoldDB", "1"));
        sv.push(start("UnitId", "12"));
    }
    p.add_block("Me", 15, BlockKind::Db(slave));
    let Some(BlockKind::Ob { code, .. }) = p.blocks.iter_mut().find(|b| matches!(b.kind, BlockKind::Ob { .. })).map(|b| &mut b.kind) else { panic!() };
    let Body::St(src) = &mut code.body else { panic!() };
    src.push_str("\n\"Line\"(Enable := TRUE);\n\"Me\"(Enable := TRUE);\n");
    p
}

#[test]
fn modbus_rtu_objects() {
    use plc_vm::rtu::{self, Line, Plan};
    let p = rtu_project(plc_core::io::Device::RaspberryPi4);
    let json = p.to_json().unwrap();
    assert_eq!(Project::from_json(&json).unwrap().to_json().unwrap(), json, "saved and opened again");
    let c = compile(&p).map_err(|e| format!("{e:?}")).unwrap();
    let image = crate::build_image(&p, &c).unwrap();
    let back = plc_vm::image::Image::decode(&image.encode()).unwrap();
    assert_eq!(back.rtu_masters, image.rtu_masters);
    assert_eq!(back.rtu_slaves, image.rtu_slaves);
    let (m, s) = (back.rtu_masters[0].clone(), back.rtu_slaves[0].clone());
    assert_eq!((m.port.as_str(), s.port.as_str()), ("/dev/ttyUSB0", "/dev/ttyUSB1"));
    assert_eq!(m.jobs.iter().map(|j| j.unit).collect::<Vec<_>>(), [3, 0]);
    // The same DB and word order as the TCP server and client of this project.
    assert_eq!((s.server.hold, &s.server.spans), (back.modbus_server.as_ref().unwrap().hold, &back.modbus_server.as_ref().unwrap().spans));
    assert_eq!(m.jobs[0].job, back.modbus_clients[0].jobs[0]);
    // The start values of the line, and the blocks' outputs.
    let mut plc = plc_vm::plc::Plc::new(back.program);
    plc.start(0, false).unwrap();
    plc.cycle(5).unwrap();
    let mem = &mut plc.vm.mem;
    assert_eq!(rtu::slave_settings(mem, &s), (Line { baud: 19_200, parity: 2, stop_bits: 1 }, 12));
    let Plan::Round(line, cfg) = rtu::master_plan(mem, &m, true, true) else { panic!() };
    assert_eq!(line, Line { baud: 9600, parity: 0, stop_bits: 1 });
    assert_eq!((cfg.interval_ms, cfg.timeout_ms), (100, 500));
    assert_eq!(rtu::master_request(mem, &m, 1, true).unwrap()[..5], [15, 0, 0, 0, 8]);
    assert_eq!(rtu::master_request(mem, &m, 1, false), None, "STOP");
    rtu::master_done(mem, &m, rtu::STATUS_CHECKSUM, Some(1), true);
    rtu::slave_status(mem, &s, true, 5);
    plc.cycle(10).unwrap();
    let at = (m.addr / 8) as usize;
    let mem = &plc.vm.mem;
    assert_eq!(mem[at..at + 5], [1, 0, 1, 0, 1], "PortOpen and Error");
    assert_eq!(mem[at + 8..at + 10], [0x07, 0x80]);
    assert_eq!(mem[at + 20], 2, "FailedJob");
    let at = (s.server.addr / 8) as usize;
    assert_eq!((mem[at + 1], mem[at + 12]), (1, 5), "Active, Errors");
}

#[test]
fn modbus_rtu_settings_are_checked() {
    use plc_core::project::{ModbusClientSettings, ModbusFunction as F};
    let pi = plc_core::io::Device::RaspberryPi4;
    let errors = |p: &Project| plc_core::validate::check(p).iter().filter(|d| d.severity == plc_core::validate::Severity::Error).map(|e| format!("{}: {}", e.detail, e.message)).collect::<Vec<_>>().join("\n");
    fn cfg<'a>(p: &'a mut Project, name: &str) -> &'a mut ModbusClientSettings {
        let BlockKind::Db(DataBlock::Instance { modbus: Some(m), .. }) = &mut p.blocks.iter_mut().find(|b| b.name == name).unwrap().kind else { panic!() };
        m
    }
    assert_eq!(errors(&rtu_project(pi)), "");
    let e = errors(&rtu_project(plc_core::io::Device::Pico));
    assert!(e.contains("RTU master; it needs a Raspberry Pi") && e.contains("RTU slave; it needs a Raspberry Pi"), "{e}");
    for bad in ["", "ttyUSB0", "/dev/", "/dev/../etc/passwd", "/etc/passwd", "/dev/tty USB0", "/dev//x"] {
        let mut p = rtu_project(pi);
        cfg(&mut p, "Me").port = bad.into();
        assert!(errors(&p).contains("Serial port: "), "{bad}");
    }
    let mut p = rtu_project(pi);
    cfg(&mut p, "Me").port = " /dev/serial/by-id/usb-FTDI_FT232R-if00-port0 ".into();
    assert_eq!(errors(&p), "");
    cfg(&mut p, "Me").port = "/dev/ttyUSB0".into();
    assert!(errors(&p).contains("uses /dev/ttyUSB0 too"));
    let mut p = rtu_project(pi);
    cfg(&mut p, "Line").jobs[1].function = F::ReadCoils;
    assert!(errors(&p).contains("slave 0 means all"));
    cfg(&mut p, "Line").jobs[1].unit = 248;
    assert!(errors(&p).contains("the slave must be 1 to 247"));
    let mut p = rtu_project(pi);
    p.rename("Remote", "Far");
    assert_eq!(cfg(&mut p, "Line").jobs[0].operand, "\"Far\".count", "a renamed DB is followed");
}

/// The PLC as an EtherNet/IP adapter: 16 bytes to the controller (14 and padding), 8 from it.
fn enip_project(device: plc_core::io::Device) -> Project {
    let mut p = Project::new("t", device);
    p.add_block("ToAB", 1, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("a", "Array[0..2] of DInt"), VarDecl::new("b", "Int")] }));
    p.add_block("FromAB", 2, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("x", "DInt"), VarDecl::new("y", "Real")] }));
    let mut db = DataBlock::instance("TPO_EtherNetIP");
    if let DataBlock::Instance { start: sv, .. } = &mut db {
        sv.extend([start("SendDB", "1"), start("RecvDB", "2")]);
    }
    p.add_block("AB", 3, BlockKind::Db(db));
    let BlockKind::Ob { code, .. } = &mut p.blocks[0].kind else { panic!() };
    code.body = Body::St("\"ToAB\".a[0] := \"ToAB\".a[0] + 1; \"ToAB\".b := 7;\n\"AB\"(Enable := TRUE);".into());
    p
}

#[test]
fn enip_adapter_object() {
    use plc_vm::enip::{self, Net, Received};
    let p = enip_project(plc_core::io::Device::RaspberryPi4);
    let json = p.to_json().unwrap();
    assert_eq!(Project::from_json(&json).unwrap().to_json().unwrap(), json);
    let c = compile(&p).map_err(|e| format!("{e:?}")).unwrap();
    let image = crate::build_image(&p, &c).unwrap();
    let back = plc_vm::image::Image::decode(&image.encode()).unwrap();
    assert_eq!(back.enip, image.enip);
    let a = back.enip.unwrap();
    assert_eq!((a.send.1, a.recv.1), (16, 8));
    let mut plc = plc_vm::plc::Plc::new(back.program);
    plc.start(0, false).unwrap();
    let net = Net { up: true, connected: true, run: true, error: 0x127, peer: 0x0A00_0001, opened: 3 };
    assert_eq!(enip::exchange(&mut plc.vm.mem, &a, true, net, Received::Nothing), None, "before the first call");
    plc.cycle(10).unwrap();
    let y = 2.5f32.to_le_bytes();
    let data = [&[5, 0, 0, 0][..], &y].concat();
    let (s, sent) = enip::exchange(&mut plc.vm.mem, &a, true, net, Received::Data(data.clone())).unwrap();
    assert_eq!((s.send_inst, s.recv_inst, s.vendor), (100, 150, 0));
    assert_eq!(sent, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0]);
    plc.cycle(20).unwrap();
    let at = (a.addr / 8) as usize;
    let recv = a.recv.0 as usize..(a.recv.0 + 8) as usize;
    assert_eq!(plc.vm.mem[recv.clone()], data);
    assert_eq!(plc.vm.mem[at..at + 16], [1, 1, 1, 1, 0x27, 1, 0, 0, 1, 0, 0, 10, 3, 0, 0, 0]);
    // In STOP nothing is written or sent.
    assert_eq!(enip::exchange(&mut plc.vm.mem, &a, false, net, Received::Data(vec![9; 8])), None);
    assert_eq!(plc.vm.mem[recv.clone()], data);
    // Lost: kept with OnLoss 1, else zeros.
    plc.vm.mem[at + 24] = 1;
    enip::exchange(&mut plc.vm.mem, &a, true, Net::default(), Received::Lost);
    assert_eq!(plc.vm.mem[recv.clone()], data);
    plc.vm.mem[at + 24] = 0;
    enip::exchange(&mut plc.vm.mem, &a, true, Net::default(), Received::Lost);
    assert_eq!(plc.vm.mem[recv], [0; 8]);
    plc.cycle(30).unwrap();
    assert_eq!(plc.vm.mem[at..at + 12], [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn enip_settings_are_checked() {
    let pi = plc_core::io::Device::RaspberryPi4;
    let errors = |p: &Project| plc_core::validate::check(p).iter().filter(|d| d.severity == plc_core::validate::Severity::Error).map(|e| format!("{}: {}", e.detail, e.message)).collect::<Vec<_>>().join("\n");
    assert_eq!(errors(&enip_project(pi)), "");
    assert!(errors(&enip_project(plc_core::io::Device::Pico2W)).contains("needs a Raspberry Pi"));
    for (name, value, want) in [
        ("SendDB", "2", "another DB than SendDB"),
        ("SendDB", "3", "DB3 is not a global DB"),
        ("RecvDB", "9", "DB9 is not a global DB"),
        ("SendInst", "150", "must differ"),
        ("RecvInst", "198", "not 192 to 199"),
        ("OnLoss", "2", "must be 0"),
        ("VendorID", "65536", "0 to 65535"),
    ] {
        let mut p = enip_project(pi);
        let Some(BlockKind::Db(DataBlock::Instance { start: sv, .. })) = p.blocks.iter_mut().find(|b| b.name == "AB").map(|b| &mut b.kind) else { panic!() };
        sv.retain(|s| s.name != name);
        sv.push(start(name, value));
        assert!(errors(&p).contains(want), "{name} {value}: {}", errors(&p));
    }
    let mut p = enip_project(pi);
    p.add_block("Two", 8, BlockKind::Db(DataBlock::instance("TPO_EtherNetIP")));
    assert!(errors(&p).contains("only one EtherNet/IP adapter"));
    let mut p = enip_project(pi);
    let Some(BlockKind::Db(DataBlock::Global { vars })) = p.blocks.iter_mut().find(|b| b.name == "ToAB").map(|b| &mut b.kind) else { panic!() };
    vars.push(VarDecl::new("more", "Array[0..200] of DInt"));
    let e = crate::build_image(&p, &compile(&p).ok().unwrap()).err().unwrap();
    assert!(e.contains("at most 496"), "{e}");
}

/// The PLC as a PROFINET device: a Real between a Bool and an Int to the controller, 8 bytes from it.
fn pn_device_project(device: plc_core::io::Device) -> Project {
    let mut p = Project::new("t", device);
    p.add_block("ToPN", 1, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("a", "Bool"), VarDecl::new("b", "Real"), VarDecl::new("c", "Int")] }));
    p.add_block("FromPN", 2, BlockKind::Db(DataBlock::Global { vars: vec![VarDecl::new("x", "DInt"), VarDecl::new("y", "Array[1..4] of Byte")] }));
    let mut db = DataBlock::instance("TPO_Profinet");
    if let DataBlock::Instance { start: sv, pndev, .. } = &mut db {
        sv.extend([start("SendDB", "1"), start("RecvDB", "2")]);
        let cfg = pndev.as_mut().unwrap();
        (cfg.vendor_id, cfg.device_id) = (Some(0x7001), Some(2));
    }
    p.add_block("PN", 3, BlockKind::Db(db));
    let BlockKind::Ob { code, .. } = &mut p.blocks[0].kind else { panic!() };
    code.body = Body::St("\"ToPN\".a := TRUE; \"ToPN\".b := 2.5; \"ToPN\".c := 258;\n\"PN\"(Enable := \"ToPN\".c > 0);".into());
    p
}

fn pn_settings(p: &mut Project) -> &mut plc_core::project::PnDeviceSettings {
    let Some(BlockKind::Db(DataBlock::Instance { pndev: Some(c), .. })) = p.blocks.iter_mut().find(|b| b.name == "PN").map(|b| &mut b.kind) else { panic!() };
    c
}

#[test]
fn pn_device_object() {
    use plc_vm::pndev::{self, error, Net, Received, Want};
    let p = pn_device_project(plc_core::io::Device::RaspberryPi4);
    let json = p.to_json().unwrap();
    assert_eq!(Project::from_json(&json).unwrap().to_json().unwrap(), json);
    let c = compile(&p).map_err(|e| format!("{e:?}")).unwrap();
    let image = crate::build_image(&p, &c).unwrap();
    let back = plc_vm::image::Image::decode(&image.encode()).unwrap();
    assert_eq!(back.pndev, image.pndev);
    let d = back.pndev.unwrap();
    assert_eq!((d.station_name.as_str(), d.interface.as_str(), d.vendor_id, d.device_id), ("rhubarbpi", "eth0", 0x7001, 2));
    assert_eq!((d.send.len, &d.send.swap[..], d.recv.len, &d.recv.swap[..]), (12, &[(4, 4), (8, 2)][..], 8, &[(0, 4)][..]));
    let mut plc = plc_vm::plc::Plc::new(back.program);
    plc.start(0, false).unwrap();
    let net = Net { up: true, connected: true, run: true, error: error::MODULES, peer: 0x0A00_0001, opened: 3 };
    let mem = |plc: &mut plc_vm::plc::Plc, run, r| pndev::exchange(&mut plc.vm.mem, &d, run, net, r);
    // Enable is still FALSE because the program hasn't run: the connection must stay.
    assert_eq!(mem(&mut plc, true, Received::Nothing), Want::Stop);
    plc.cycle(10).unwrap();
    // High byte first, as on the wire.
    let sent = [&[1, 0, 0, 0][..], &2.5f32.to_be_bytes(), &[1, 2, 0, 0]].concat();
    assert_eq!(mem(&mut plc, true, Received::Data(vec![0, 0, 1, 2, 9, 8, 7, 6])), Want::Run(sent));
    let recv = d.recv.at as usize..(d.recv.at + 8) as usize;
    let got = [2, 1, 0, 0, 9, 8, 7, 6];
    assert_eq!(plc.vm.mem[recv.clone()], got);
    plc.cycle(20).unwrap();
    let at = (d.addr / 8) as usize;
    assert_eq!(plc.vm.mem[at..at + 16], [1, 1, 1, 1, 3, 0, 0, 0, 1, 0, 0, 10, 3, 0, 0, 0]);
    // In STOP nothing is taken or sent; the wrong size never is.
    assert_eq!(mem(&mut plc, false, Received::Data(vec![1; 8])), Want::Stop);
    assert!(matches!(mem(&mut plc, true, Received::Data(vec![1; 7])), Want::Run(_)));
    assert_eq!(plc.vm.mem[recv.clone()], got);
    // Lost: kept with OnLoss 1, else zeros, also in STOP.
    plc.vm.mem[at + 20] = 1;
    mem(&mut plc, false, Received::Lost);
    assert_eq!(plc.vm.mem[recv.clone()], got);
    plc.vm.mem[at + 20] = 0;
    mem(&mut plc, false, Received::Lost);
    assert_eq!(plc.vm.mem[recv], [0; 8]);
    // Enable FALSE: off the network.
    plc.vm.mem[at] = 0;
    assert_eq!(mem(&mut plc, true, Received::Nothing), Want::Off);
}

#[test]
fn pn_device_modules_follow_the_data() {
    let ident = |change: fn(&mut Vec<VarDecl>)| {
        let mut p = pn_device_project(plc_core::io::Device::RaspberryPi5);
        let Some(BlockKind::Db(DataBlock::Global { vars })) = p.blocks.iter_mut().find(|b| b.name == "ToPN").map(|b| &mut b.kind) else { panic!() };
        change(vars);
        let BlockKind::Ob { code, .. } = &mut p.blocks[0].kind else { panic!() };
        code.body = Body::St("\"PN\"(Enable := TRUE);".into());
        crate::pn_device(&p, &compile(&p).ok().unwrap()).unwrap().unwrap().device.send.ident(true)
    };
    let as_is = ident(|_| {});
    assert_eq!(ident(|v| v[0].name = "ready".into()), as_is, "a name doesn't matter");
    assert_ne!(ident(|v| v.swap(1, 2)), as_is, "same size, other places");
    assert_ne!(ident(|v| v.push(VarDecl::new("d", "DInt"))), as_is);
}

#[test]
fn pn_device_settings_are_checked() {
    use plc_core::validate::Severity;
    let pi = plc_core::io::Device::RaspberryPi4;
    let of = |p: &Project, s: Severity| plc_core::validate::check(p).iter().filter(|d| d.severity == s).map(|e| format!("{}: {}", e.detail, e.message)).collect::<Vec<_>>().join("\n");
    let errors = |p: &Project| of(p, Severity::Error);
    assert_eq!(errors(&pn_device_project(pi)), "");
    assert!(!of(&pn_device_project(pi), Severity::Warning).contains("vendor ID"));
    assert!(errors(&pn_device_project(plc_core::io::Device::PicoW)).contains("needs a Raspberry Pi"));
    for (name, value, want) in [("SendDB", "2", "another DB than SendDB"), ("SendDB", "3", "DB3 is not a global DB"), ("RecvDB", "9", "DB9 is not a global DB"), ("OnLoss", "2", "must be 0")] {
        let mut p = pn_device_project(pi);
        let Some(BlockKind::Db(DataBlock::Instance { start: sv, .. })) = p.blocks.iter_mut().find(|b| b.name == "PN").map(|b| &mut b.kind) else { panic!() };
        sv.retain(|s| s.name != name);
        sv.push(start(name, value));
        assert!(errors(&p).contains(want), "{name} {value}: {}", errors(&p));
    }
    let with = |f: fn(&mut plc_core::project::PnDeviceSettings)| {
        let mut p = pn_device_project(pi);
        f(pn_settings(&mut p));
        p
    };
    assert!(errors(&with(|c| c.station_name = "My PLC".into())).contains("lower-case"));
    assert!(errors(&with(|c| c.interface = " ".into())).contains("no network interface"));
    assert!(errors(&with(|c| c.product = "x".repeat(26))).contains("1 to 25"));
    // Without its numbers the program still builds, and the runtime is told that they are missing.
    let new = with(|c| *c = Default::default());
    assert_eq!(errors(&new), "");
    assert!(of(&new, Severity::Warning).contains("does not run until its vendor ID and device ID are set"));
    let d = crate::build_image(&new, &compile(&new).ok().unwrap()).unwrap().pndev.unwrap();
    assert!(!d.has_ids() && (d.vendor_id, d.device_id) == (0, 0));
    let mut p = pn_device_project(pi);
    p.add_block("Two", 8, BlockKind::Db(DataBlock::instance("TPO_Profinet")));
    assert!(errors(&p).contains("only one PROFINET device"));
    let mut p = pn_device_project(pi);
    let Some(BlockKind::Db(DataBlock::Global { vars })) = p.blocks.iter_mut().find(|b| b.name == "ToPN").map(|b| &mut b.kind) else { panic!() };
    vars.push(VarDecl::new("more", "Array[0..200] of DInt"));
    let e = crate::build_image(&p, &compile(&p).ok().unwrap()).err().unwrap();
    assert!(e.contains("at most 512"), "{e}");
}
