//! A small demo project: a conveyor with start/stop latch, a blinking LED driven by a
//! cyclic interrupt, and an analog level scaled to percent.

use crate::io::{assign_addresses, Device, IoChannel, IoMode, Pull};
use crate::ladder::{BoxKind, BoxPin, CoilKind, ContactKind, FuncBox, LadElem, Network, PinDir};
use crate::project::*;

pub fn example_project() -> Project {
    let mut p = Project::new("Conveyor demo", Device::Pico);
    p.comment = "Example project: start/stop latch, blink, analog scaling.".into();

    p.io = vec![
        IoChannel::new(2, IoMode::DigitalIn { pull: Pull::Up, inverted: true }),
        IoChannel::new(3, IoMode::DigitalIn { pull: Pull::Up, inverted: false }),
        IoChannel::new(15, IoMode::DigitalOut),
        IoChannel::new(25, IoMode::DigitalOut),
        IoChannel::new(26, IoMode::AnalogIn),
    ];
    assign_addresses(&mut p.io);

    let tag = |name: &str, ty: &str, addr: &str, comment: &str| Tag {
        name: name.into(),
        data_type: ty.into(),
        address: addr.into(),
        retain: false,
        comment: comment.into(),
    };
    p.tags = vec![
        tag("Start", "Bool", "%I0.0", "Start button (NO, active low, inverted)"),
        tag("Stop", "Bool", "%I0.1", "Stop button (NC wiring: TRUE = not pressed)"),
        tag("Motor", "Bool", "%Q0.0", "Conveyor motor contactor"),
        tag("Led", "Bool", "%Q0.1", "Onboard LED"),
        tag("Level", "Int", "%IW64", "Tank level, 0..27648"),
        tag("Blink", "Bool", "%M0.0", "Toggled by the 500 ms interrupt"),
    ];

    let udt = p.add_udt("MotorData");
    p.udt_mut(udt).unwrap().members = vec![
        VarDecl { comment: "Motor is running".into(), ..VarDecl::new("running", "Bool") },
        VarDecl { comment: "Run time of the current start".into(), ..VarDecl::new("runtime", "Time") },
    ];

    // FB Conveyor: latch with stop, and a timer measuring run time.
    let latch = Network {
        title: "Start/stop latch".into(),
        comment: String::new(),
        elements: vec![
            LadElem::Parallel(vec![
                vec![LadElem::contact(ContactKind::No, "#start")],
                vec![LadElem::contact(ContactKind::No, "#run")],
            ]),
            LadElem::contact(ContactKind::No, "#stop"),
            LadElem::Parallel(vec![
                vec![LadElem::coil(CoilKind::Normal, "#run")],
                vec![LadElem::coil(CoilKind::Normal, "#data.running")],
            ]),
        ],
    };
    let mut ton = FuncBox::new(BoxKind::Ton);
    ton.instance = "#tmr".into();
    set_pin(&mut ton, "PT", "T#24h");
    set_pin(&mut ton, "ET", "#data.runtime");
    let timer = Network {
        title: "Run time".into(),
        comment: String::new(),
        elements: vec![LadElem::contact(ContactKind::No, "#run"), LadElem::Box(ton)],
    };
    let fb_iface = Interface {
        input: vec![VarDecl::new("start", "Bool"), VarDecl::new("stop", "Bool")],
        output: vec![VarDecl::new("run", "Bool")],
        stat: vec![VarDecl::new("data", "\"MotorData\""), VarDecl::new("tmr", "TON")],
        ..Default::default()
    };
    p.add_block("Conveyor", 1, BlockKind::Fb { code: CodeBlock { interface: fb_iface, body: Body::Lad(vec![latch, timer]) } });
    p.add_block("Conveyor_DB", 1, BlockKind::Db(DataBlock::Instance { fb: "Conveyor".into(), start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));

    // FC Scale in ST.
    let fc_iface = Interface {
        input: vec![VarDecl::new("raw", "Int")],
        output: vec![VarDecl::new("pct", "Real")],
        return_type: "Void".into(),
        ..Default::default()
    };
    let scale_src = "// Scale a raw analog value (0..27648) to percent\n#pct := INT_TO_REAL(#raw) / 27648.0 * 100.0;\n";
    p.add_block("Scale", 1, BlockKind::Fc { code: CodeBlock { interface: fc_iface, body: Body::St(scale_src.into()) } });

    p.add_block(
        "Data",
        2,
        BlockKind::Db(DataBlock::Global {
            vars: vec![VarDecl { comment: "Tank level in %".into(), ..VarDecl::new("level_pct", "Real") }],
        }),
    );

    // OB30: blink.
    p.add_block(
        "Blink_500ms",
        30,
        BlockKind::Ob {
            event: ObEvent::CyclicInterrupt { interval_ms: 500, phase_ms: 0 },
            code: CodeBlock { interface: Interface::default(), body: Body::St("\"Blink\" := NOT \"Blink\";\n".into()) },
        },
    );

    // OB1 Main: call the conveyor FB, scale the level, show the blink on the LED.
    let mut conveyor = FuncBox::new(BoxKind::Call("Conveyor".into()));
    conveyor.instance = "\"Conveyor_DB\"".into();
    conveyor.pins = p.call_pins("Conveyor");
    set_pin(&mut conveyor, "start", "\"Start\"");
    set_pin(&mut conveyor, "stop", "\"Stop\"");
    set_pin(&mut conveyor, "run", "\"Motor\"");
    let mut scale = FuncBox::new(BoxKind::Call("Scale".into()));
    scale.pins = p.call_pins("Scale");
    set_pin(&mut scale, "raw", "\"Level\"");
    set_pin(&mut scale, "pct", "\"Data\".level_pct");

    let main = p.blocks.iter_mut().find(|b| b.name == "Main").unwrap();
    main.comment = "Program cycle".into();
    main.code_mut().unwrap().body = Body::Lad(vec![
        Network { title: "Conveyor".into(), comment: String::new(), elements: vec![LadElem::Box(conveyor)] },
        Network { title: "Level in %".into(), comment: String::new(), elements: vec![LadElem::Box(scale)] },
        Network {
            title: "Heartbeat LED".into(),
            comment: String::new(),
            elements: vec![LadElem::contact(ContactKind::No, "\"Blink\""), LadElem::coil(CoilKind::Normal, "\"Led\"")],
        },
    ]);
    p
}

fn set_pin(b: &mut FuncBox, name: &str, operand: &str) {
    match b.pins.iter_mut().find(|p| p.name == name) {
        Some(p) => p.operand = operand.into(),
        None => b.pins.push(BoxPin { name: name.into(), dir: PinDir::In, operand: operand.into() }),
    }
}
