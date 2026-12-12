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
    p.add_block("Dly1", 1, BlockKind::Db(DataBlock::Instance { fb: "Delay".into(), start: Vec::new() }));
    p.add_block("Dly2", 2, BlockKind::Db(DataBlock::Instance { fb: "Delay".into(), start: Vec::new() }));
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
    p.add_block("Ctr_DB", 1, BlockKind::Db(DataBlock::Instance { fb: "CTU".into(), start: Vec::new() }));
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
        let ty_of = |n: &str| crate::ctypes::std_field_type(s.field(n).unwrap_or_else(|| panic!("{n}")).1);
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
    p.add_block("RFG_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_RFG".into(), start: vec![start("AccRate", "fast")] }));
    let e = errors(&p);
    assert!(e.iter().any(|e| e.detail.contains("AccRate")), "{e:?}");
    let mut p = st_project(&[], "");
    p.add_block("RFG_1", 1, BlockKind::Db(DataBlock::Instance { fb: "TPO_RFG".into(), start: vec![start("Speed", "1.0")] }));
    let d = plc_core::validate::check(&p);
    assert!(d.iter().any(|d| d.message.contains("'Speed'")), "{d:?}");
}
