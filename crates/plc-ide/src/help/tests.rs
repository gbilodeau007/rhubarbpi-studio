use super::topics::*;
use super::*;
use crate::app::Tab;
use crate::editors::ladder::{Sel, Target};
use crate::editors::EditorState;
use plc_compiler::functions::STD_FUNCTIONS;
use plc_core::io::Device;
use plc_core::ladder::*;
use plc_core::project::VarDecl;
use plc_core::st_lexer::{lex, TokenKind, BUILTINS, KEYWORDS, TYPE_NAMES};
use plc_core::tpo::TpoType;
use plc_core::*;
use plc_vm::StdFb;
use std::collections::HashSet;

fn topic(id: &str) -> &'static Topic {
    topics::find(id).unwrap_or_else(|| panic!("no help topic for {id}"))
}

fn rows(t: &Topic) -> Vec<&Row> {
    t.tables.iter().flat_map(|t| &t.rows).collect()
}

/// Every one of `pins` is in the topic's tables, with a type and a meaning.
fn describes(t: &Topic, pins: impl IntoIterator<Item = String>) {
    for pin in pins {
        let r = rows(t).into_iter().find(|r| r.name == pin).unwrap_or_else(|| panic!("{}: {pin} is missing", t.id));
        assert!(!r.ty.is_empty() && !r.text.is_empty(), "{}: {pin} has no type or meaning", t.id);
    }
}

fn vars(list: &[(&str, &str)]) -> Vec<VarDecl> {
    list.iter().map(|(n, t)| VarDecl::new(n, t)).collect()
}

const STATICS: &[(&str, &str)] = &[
    ("tmr", "TON"),
    ("off_tmr", "TOF"),
    ("pulse", "TP"),
    ("up", "CTU"),
    ("down", "CTD"),
    ("both", "CTUD"),
    ("edge", "R_TRIG"),
    ("fall", "F_TRIG"),
    ("step", "Int"),
    ("i", "Int"),
    ("sum", "Int"),
    ("list", "Array[0..9] of Int"),
    ("odd", "Bool"),
    ("t", "Time"),
    ("w", "Word"),
    ("x", "Real"),
];

const TAG_TYPES: &[(&str, &str)] = &[
    ("Start Stop Start_Mem Fault Guard_Closed Motor Standstill_Lamp Fan Part_Sensor Ejector Reset Batch_Done Car_In Car_Out Full Alarm Alarm_Lamp Set_Button Set_Mem", "Bool"),
    ("Starts Stops Parts Cars Level Level_Raw Speed_SP Clock_Status Com_Status", "Int"),
    ("Total", "DInt"),
    ("Speed Pressure Level_Norm Angle", "Real"),
    ("Status_Word Result_Word", "Word"),
    ("Set_Date", "Date"),
    ("Set_Time", "Time_Of_Day"),
];

/// A project with the variables that the examples use, and the example in an FB.
fn fixture(body: Body) -> Project {
    let mut p = Project::new("help", Device::RaspberryPi4);
    let mut at = 0;
    for (names, ty) in TAG_TYPES {
        for n in names.split(' ') {
            add_tag(&mut p, n, ty, &mut at);
        }
    }
    let mut code = CodeBlock { interface: Interface::default(), body: Body::new(body.language()) };
    code.interface.stat = vars(STATICS);
    code.body = body;
    p.add_block("Example", 1, BlockKind::Fb { code });
    for (name, fb) in [("Start_Delay", "TON"), ("Fan_Run_On", "TOF"), ("Eject_Pulse", "TP"), ("Part_Counter", "CTU"), ("Parts_Left", "CTD"), ("Example_DB", "Example")] {
        let n = p.free_number(BlockType::Db, 1);
        p.add_block(name, n, BlockKind::Db(DataBlock::instance(fb)));
    }
    let n = p.free_number(BlockType::Db, 1);
    p.add_block("Drive_DB", n, BlockKind::Db(DataBlock::Global { vars: vars(&[("status", "Word"), ("speed", "Int"), ("pos", "DInt"), ("rest", "DInt")]) }));
    p.add_block("Plant", n + 1, BlockKind::Db(DataBlock::Global { vars: vars(&[("level", "Int")]) }));
    p
}

/// At an address of its own, eight bytes apart.
fn add_tag(p: &mut Project, name: &str, ty: &str, at: &mut u32) {
    let Ok(types::DataType::Elementary(e)) = ty.parse::<types::DataType>() else { panic!("{ty}") };
    let bits = e.bits();
    let size = match bits {
        1 => format!("%M{at}.0"),
        8 => format!("%MB{at}"),
        16 => format!("%MW{at}"),
        32 => format!("%MD{at}"),
        _ => format!("%ML{at}"),
    };
    *at += 8;
    p.tags.push(Tag { name: name.into(), data_type: ty.into(), address: size, retain: false, comment: String::new() });
}

fn compiles(id: &str, p: &Project) {
    let errors: Vec<_> = validate::check(p).into_iter().filter(|d| d.severity == validate::Severity::Error).map(|d| format!("{}: {}", d.detail, d.message)).collect();
    assert!(errors.is_empty(), "{id}: {errors:?}");
    if let Err(e) = plc_compiler::compile(p) {
        panic!("{id}: {:?}", e.iter().map(|e| format!("{}: {}", e.detail, e.message)).collect::<Vec<_>>());
    }
}

// ---- Nothing is missing ------------------------------------------------------------------

#[test]
fn every_ladder_element_has_a_topic() {
    for k in ContactKind::ALL {
        topic(contact_id(k));
    }
    for k in CoilKind::ALL {
        topic(coil_id(k));
    }
    topic(BRANCH);
    let mut boxes = BoxKind::builtins();
    boxes.extend(TpoType::ALL.map(BoxKind::Tpo));
    for k in boxes {
        let t = topic(&box_id(&k));
        let fb_power: Vec<String> = match k.title() {
            n if StdFb::from_name(&n).is_some() => StdFb::from_name(&n).unwrap().fields().iter().filter(|f| f.3 != plc_vm::stdfb::Param::Config).map(|f| f.0.to_string()).collect(),
            _ => Vec::new(),
        };
        describes(t, k.default_pins().into_iter().map(|p| p.name).chain(fb_power));
        assert!(t.lad.is_some() && t.st.is_some(), "{} has no example", t.id);
    }
}

#[test]
fn every_standard_fb_and_function_has_a_topic() {
    for fb in StdFb::ALL.iter().filter(|fb| !fb.name().contains('$')) {
        let t = topic(fb.name());
        describes(t, fb.fields().iter().map(|f| f.0.to_string()));
        assert!(t.st.is_some(), "{} has no example", t.id);
    }
    for f in STD_FUNCTIONS {
        let t = topic(f.name);
        if f.supported {
            describes(t, f.params.iter().map(|p| p.to_string()));
            assert!(t.st.is_some(), "{} has no example", f.name);
            let out = rows(t).iter().any(|r| matches!(r.name.as_str(), "OUT" | "Result" | "RET_VAL"));
            assert!(out, "{} doesn't tell its result", f.name);
        } else {
            assert!(t.text[0].contains("not supported yet"), "{}", f.name);
        }
    }
}

#[test]
fn every_word_of_the_language_has_a_topic() {
    for w in KEYWORDS {
        topic(keyword_id(w).unwrap_or_else(|| panic!("no topic for {w}")));
    }
    for w in BUILTINS {
        topic(w);
    }
    let types = topic(TYPES);
    for w in TYPE_NAMES {
        assert!(types.search.contains(&w.to_lowercase()), "{w}");
    }
    for t in system::SYSTEM_TAGS {
        describes(topic(SYSTEM), [t.name.to_string()]);
    }
}

#[test]
fn every_technology_object_has_its_configuration() {
    for t in TpoType::ALL {
        describes(topic(t.fb_name()), t.params().iter().map(|p| p.name.to_string()));
    }
}

#[test]
fn topics_are_complete_and_linked() {
    let mut ids = HashSet::new();
    for t in topics::all() {
        assert!(ids.insert(t.id.to_uppercase()), "{} is there twice", t.id);
        assert_eq!(t.id, t.id.to_uppercase());
        assert!(!t.text.is_empty(), "{} says nothing", t.id);
        for text in t.text.iter().chain(&t.notes).chain(rows(t).iter().map(|r| &r.text)) {
            assert!(text.matches('`').count().is_multiple_of(2), "{}: {text}", t.id);
        }
        for id in &t.see {
            assert_ne!(*id, t.id, "{} links to itself", t.id);
            topic(id);
        }
    }
}

// ---- The examples are right ----------------------------------------------------------------

#[test]
fn st_examples_compile() {
    for t in topics::all() {
        let Some(st) = &t.st else { continue };
        let mut p = fixture(Body::St(st.clone()));
        if let Some(tpo) = TpoType::from_fb(&t.id) {
            let n = p.free_number(BlockType::Db, 1);
            let mut db = DataBlock::instance(tpo.fb_name());
            if let DataBlock::Instance { modbus: Some(m), .. } = &mut db {
                m.host = "192.168.1.20".into();
                m.port = "/dev/ttyUSB0".into();
                m.jobs.push(ModbusJob { unit: 1, function: ModbusFunction::ReadCoils, address: 0, count: 1, operand: "%M900.0".into() });
            }
            if let DataBlock::Instance { logix: Some(m), .. } = &mut db {
                m.host = "192.168.1.10".into();
                m.jobs.push(LogixJob { tag: "Speed".into(), operand: "%MD900".into(), ..Default::default() });
            }
            if let DataBlock::Instance { csv: Some(c), .. } = &mut db {
                c.operand = "\"Data\"".into();
            }
            p.add_block(&format!("{}_1", tpo.short_name()), n, BlockKind::Db(db));
            declare_tags(&mut p, tpo, st);
            // What still depends on the configuration (a page without tags, ...) is not
            // the example's matter.
            if let Err(e) = plc_compiler::compile(&p) {
                panic!("{}: {:?}", t.id, e.iter().map(|e| format!("{}: {}", e.detail, e.message)).collect::<Vec<_>>());
            }
        } else {
            compiles(&t.id, &p);
        }
    }
}

/// Tags for `Pin := "Tag"` and `Pin => "Tag"`, with the pin's type.
fn declare_tags(p: &mut Project, tpo: TpoType, st: &str) {
    let toks: Vec<_> = lex(st).into_iter().filter(|t| t.kind != TokenKind::Whitespace).collect();
    let mut at = 1000;
    for w in toks.windows(3) {
        let [pin, op, tag] = [w[0].text(st), w[1].text(st), w[2].text(st)];
        let name = tag.trim_matches('"');
        if matches!(op, ":=" | "=>") && w[2].kind == TokenKind::GlobalRef && system::system_tag(name).is_none() && p.tag(name).is_none() {
            let ty = tpo.inputs().iter().chain(tpo.outputs()).find(|p| p.name == pin).unwrap_or_else(|| panic!("{tpo:?} has no {pin}")).data_type;
            add_tag(p, name, ty, &mut at);
        }
    }
}

#[test]
fn ladder_examples_compile() {
    for t in topics::all() {
        let Some((_, net)) = &t.lad else { continue };
        if TpoType::from_fb(&t.id).is_none() {
            compiles(&t.id, &fixture(Body::Lad(vec![net.clone()])));
        }
    }
}

#[test]
fn reserved_functions_are_still_reserved() {
    for f in STD_FUNCTIONS.iter().filter(|f| !f.supported) {
        let p = fixture(Body::St(format!("#i := {}(#i);", f.name)));
        let e = plc_compiler::compile(&p).err().unwrap_or_else(|| panic!("{} works now: write its help", f.name));
        assert!(e.iter().any(|e| e.message.contains("is not supported yet")), "{}", f.name);
    }
}

// ---- F1 ------------------------------------------------------------------------------------

/// The topic at `|` in the text, or for the text between two `|`.
fn at(p: &Project, marked: &str) -> String {
    let marks: Vec<usize> = marked.chars().enumerate().filter(|(_, c)| *c == '|').map(|(i, _)| i).collect();
    let sel = (marks[0], marks.get(1).map_or(marks[0], |m| m - 1));
    let iface = &p.block_by_name("Example").unwrap().code().unwrap().interface;
    find::at_st(p, iface, &marked.replace('|', ""), sel).unwrap_or("-".into())
}

fn user_project() -> Project {
    let mut p = fixture(Body::St(String::new()));
    let mut fc = CodeBlock { interface: Interface::default(), body: Body::new(Language::St) };
    fc.interface.input = vars(&[("Raw", "Int")]);
    fc.interface.input[0].comment = "Value from the sensor".into();
    fc.interface.input[0].initial = "5".into();
    fc.interface.output = vars(&[("Ok", "Bool")]);
    fc.interface.return_type = "Real".into();
    p.add_block("Scale", 1, BlockKind::Fc { code: fc });
    let id = p.block_by_name("Scale").unwrap().id;
    p.block_mut(id).unwrap().comment = "Turns the raw level into metres.".into();
    p.add_block("Ramp", 50, BlockKind::Db(DataBlock::instance("TPO_RFG")));
    p
}

#[test]
fn f1_in_structured_text() {
    let p = user_project();
    for (text, want) in [
        ("#x := LIM|IT(MN := 0, IN := #i, MX := 5);", "LIMIT"),
        ("#x := |LIMIT(MN := 0, IN := #i, MX := 5);", "LIMIT"),
        ("#x := LIMIT|(MN := 0, IN := #i, MX := 5);", "LIMIT"),
        ("|#x := LIMIT|(MN := 0);", TYPES),
        ("#x := |LIMIT|(MN := 0);", "LIMIT"),
        ("#x := limit(MN := 0, |IN := #i, MX := 5);", "LIMIT"),
        ("#x := NORM_X(M|IN := 0, VALUE := MAX(1, 2), MAX := 5);", "NORM_X"),
        ("#x := NORM_X(MIN := 0, VALUE := MA|X(1, 2), MAX := 5);", "MAX"),
        ("#x := NORM_X(MIN := 0, VALUE := MAX(1, 2), MA|X := 5);", "NORM_X"),
        ("#t|mr(IN := TRUE, PT := T#5s);", "TON"),
        ("#tmr(IN := TRUE, P|T := T#5s);", "TON"),
        ("#tmr(IN := TRUE, PT := T#|5s);", LITERALS),
        ("\"Motor\" := #tmr.|Q;", "TON"),
        ("#x := EXP|T(2.0, 3.0);", "EXPT"),
        ("#i := REAL_TO|_INT(#x);", CONVERSIONS),
        ("\"Motor\" := _Clock|_1s;", SYSTEM),
        ("\"Motor\" := \"_Clock|_1s\";", SYSTEM),
        ("\"Mo|tor\" := TRUE;", TAGS),
        ("\"Ra|mp\"(SP := 5);", "TPO_RFG"),
        ("\"Ramp\"(S|P := 5);", "TPO_RFG"),
        ("\"Start_|Delay\".Q", "TON"),
        ("\"Plant\".le|vel", DATA_BLOCKS),
        ("#x := \"Sc|ale\"(Raw := 5);", "BLOCK:SCALE"),
        ("#x := \"Scale\"(R|aw := 5);", "BLOCK:SCALE"),
        ("\"Exam|ple_DB\"();", "BLOCK:EXAMPLE"),
        ("#list[#i].spe|ed", TYPES),
        ("#x := %M|W10;", ADDRESSES),
        ("#x := 1 |>= 2;", OPERATORS),
        ("#x := 1 MO|D 2;", OPERATORS),
        ("IF a THEN b; EL|SE c; END_IF;", "IF"),
        ("CASE #i OF 1: IF a THEN b; ELSE c; END_IF; EL|SE d; END_CASE;", "CASE"),
        ("CASE #i OF 1: IF a THEN b; EL|SE c; END_IF; END_CASE;", "IF"),
        ("FOR #i := 0 TO 5 D|O", "FOR"),
        ("WHILE #i < 5 D|O", "WHILE"),
        ("// just | text", "-"),
        ("|", "-"),
        ("// é ü\n#x := AB|S(#x);", "ABS"),
    ] {
        assert_eq!(at(&p, text), want, "{text}");
    }
}

#[test]
fn f1_in_ladder_and_on_the_tree() {
    let mut p = user_project();
    let mut code = CodeBlock { interface: Interface::default(), body: Body::new(Language::Lad) };
    let tpo = LadElem::Box(FuncBox::new(BoxKind::Tpo(TpoType::Rfg)));
    code.body = Body::Lad(vec![Network {
        elements: vec![
            LadElem::Parallel(vec![vec![LadElem::contact(ContactKind::Nc, "\"Stop\"")], vec![]]),
            LadElem::Box(FuncBox::new(BoxKind::Move)),
            LadElem::Box(FuncBox::new(BoxKind::Cmp(CmpOp::Lt))),
            LadElem::Box(FuncBox::new(BoxKind::Call("Scale".into()))),
            tpo,
            LadElem::coil(CoilKind::Set, "\"Motor\""),
            LadElem::Box(FuncBox::new(BoxKind::Call("Gone".into()))),
        ],
        ..Default::default()
    }]);
    let id = p.add_block("Lad", 9, BlockKind::Fc { code });
    let tab = Tab::Block(id);
    let mut st = EditorState::default();
    assert_eq!(find::at_editor(&p, Some(tab), Some(&st)), LADDER);
    for (target, want) in [
        (Target::Elem(vec![0]), BRANCH),
        (Target::Elem(vec![0, 0, 0]), "CONTACT NC"),
        (Target::Branch(vec![0], 1), BRANCH),
        (Target::Elem(vec![1]), "MOVE"),
        (Target::Elem(vec![2]), COMPARE),
        (Target::Elem(vec![3]), "BLOCK:SCALE"),
        (Target::Elem(vec![4]), "TPO_RFG"),
        (Target::Elem(vec![5]), "COIL SET"),
        (Target::Elem(vec![6]), LADDER),
        (Target::Rung, LADDER),
    ] {
        st.ladder.sel = Some(Sel { net: 0, target });
        assert_eq!(find::at_editor(&p, Some(tab), Some(&st)), want);
    }

    let tab_of = |n: &str| Tab::Block(p.block_by_name(n).unwrap().id);
    assert_eq!(find::at_editor(&p, Some(tab_of("Ramp")), None), "TPO_RFG");
    assert_eq!(find::at_editor(&p, Some(tab_of("Start_Delay")), None), "TON");
    assert_eq!(find::at_editor(&p, Some(tab_of("Plant")), None), DATA_BLOCKS);
    assert_eq!(find::at_editor(&p, Some(tab_of("Example")), None), ST_EDITOR);
    assert_eq!(find::at_editor(&p, None, None), CONTENTS);
    for tab in [Tab::Tags, Tab::Io, Tab::Profinet, Tab::Settings, Tab::Watch(0), Tab::Trend(0), Tab::Udt(0)] {
        topic(&find::at_editor(&p, Some(tab), None));
    }
    // Just clicked in the tree, a block is its own topic; an OB leaves it to its editor.
    assert_eq!(find::at_tree(&p, tab_of("Scale")).as_deref(), Some("BLOCK:SCALE"));
    assert_eq!(find::at_tree(&p, tab_of("Ramp")).as_deref(), Some("TPO_RFG"));
    assert_eq!(find::at_tree(&p, Tab::Io), None);
}

// ---- The project's blocks, the search and the window ------------------------------------------

#[test]
fn a_block_shows_its_comment_and_interface() {
    let p = user_project();
    let t = user_block(&p, p.block_by_name("Scale").unwrap()).unwrap();
    assert_eq!(t.text, ["Turns the raw level into metres."]);
    let raw = rows(&t).into_iter().find(|r| r.name == "Raw").unwrap();
    assert_eq!((raw.ty.as_str(), raw.text.as_str()), ("Int", "Value from the sensor Default: 5."));
    assert!(rows(&t).iter().any(|r| r.name == "Ok") && rows(&t).iter().any(|r| r.ty == "Real"));
    assert_eq!(t.st.as_deref(), Some("#result := \"Scale\"(Raw := , Ok => );"));
    // An FB shows a call of its instance.
    let t = user_block(&p, p.block_by_name("Example").unwrap()).unwrap();
    assert_eq!(t.st.as_deref(), Some("\"Example_DB\"();"));
    assert_eq!(topics::of_project(&p).len(), 2);
}

#[test]
fn search_finds_topics() {
    let first = |q: &str| search(q, topics::all().iter()).first().map(|t| t.id.as_str()).unwrap_or("-").to_string();
    assert_eq!(first("ton"), "TON");
    assert_eq!(first("on-delay"), "TON");
    assert_eq!(first("Limit"), "LIMIT");
    assert_eq!(first("parallel"), BRANCH);
    assert_eq!(first("opc ua"), "TPO_OPCUA");
    assert_eq!(first("zzzz"), "-");
    assert!(search("radians", topics::all().iter()).len() >= 6);
}

#[test]
fn every_page_draws_with_glyphs_for_its_text() {
    let p = user_project();
    let ctx = egui::Context::default();
    let mut help = Help::default();
    let mut missing = HashSet::new();
    let own = topics::of_project(&p);
    for t in topics::all().iter().chain(&own) {
        help.show_topic(&t.id);
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| help.window(ui.ctx(), &p));
            out.textures_delta.clear();
        }
        assert_eq!(help.topic(), t.id);
        let body = t.text.iter().chain(&t.notes).chain([&t.title]).chain(t.tables.iter().flat_map(|t| &t.rows).flat_map(|r| [&r.ty, &r.text]));
        for text in body {
            for c in text.chars() {
                if !ctx.fonts_mut(|f| f.has_glyph(&FontId::proportional(13.0), c)) {
                    missing.insert((t.id.clone(), c));
                }
            }
        }
        for text in t.st.iter().chain(t.tables.iter().flat_map(|t| &t.rows).map(|r| &r.name)) {
            for c in text.chars().filter(|c| *c != '\n') {
                if !ctx.fonts_mut(|f| f.has_glyph(&FontId::monospace(13.0), c)) {
                    missing.insert((t.id.clone(), c));
                }
            }
        }
    }
    assert!(missing.is_empty(), "not in the font: {missing:?}");
}

#[test]
fn back_and_forward() {
    let mut h = Help::default();
    h.show_topic("TON");
    h.show_topic("TOF");
    h.show_topic("TOF");
    h.step(false);
    assert_eq!(h.topic(), "TON");
    h.step(false);
    assert_eq!(h.topic(), CONTENTS);
    h.step(false);
    assert_eq!(h.topic(), CONTENTS);
    h.step(true);
    h.step(true);
    assert_eq!(h.topic(), "TOF");
    h.step(false);
    h.show_topic("TP");
    h.step(true);
    assert_eq!(h.topic(), "TP");
}
