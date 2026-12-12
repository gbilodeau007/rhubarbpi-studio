extern crate std;

use crate::layout::*;
use crate::*;
use alloc::vec;
use alloc::vec::Vec;

const MB0: u32 = M_START * 8; // bit address of %MB0
const MW2: u32 = (M_START + 2) * 8;
const DB: u32 = DB_START * 8;

fn program(code: Vec<Op>, functions: Vec<Function>, tasks: Vec<Task>) -> Program {
    let stack_base = DB_START + 256;
    Program {
        code,
        functions,
        tasks,
        init_image: vec![0; stack_base as usize],
        retain: vec![],
        stack_base,
        mem_size: stack_base + 4096,
        trace_slots: 4,
    }
}

fn single(code: Vec<Op>, frame: u32) -> Program {
    program(code, vec![Function { entry: 0, frame_size: frame }], vec![Task { kind: TaskKind::Cycle, func: 0, number: 1 }])
}

fn run(p: &Program) -> (Vm, Result<u64, FaultAt>) {
    let mut vm = Vm::new(p);
    let r = vm.run(p, 0, 10_000);
    (vm, r)
}

#[test]
fn int_overflow_wraps_like_a_plc() {
    use Op::*;
    let p = single(vec![PushI(32767), PushI(1), AddI, Wrap(Ty::I16), Store(Ty::I16, Base::Abs, MW2), Ret], 0);
    let (vm, r) = run(&p);
    r.unwrap();
    assert_eq!(vm.read(Ty::I16, MW2).unwrap() as i64, -32768);
}

#[test]
fn bits_in_m_area() {
    use Op::*;
    let p = single(vec![PushI(1), Store(Ty::Bool, Base::Abs, MB0 + 3), Load(Ty::Bool, Base::Abs, MB0 + 3), Not, Store(Ty::Bool, Base::Abs, MB0 + 4), Ret], 0);
    let (vm, r) = run(&p);
    r.unwrap();
    assert_eq!(vm.mem[M_START as usize], 0b0000_1000);
}

#[test]
fn real_arithmetic_and_conversion() {
    use Op::*;
    // pct := INT_TO_REAL(13824) / 27648.0 * 100.0  → 50.0
    let p = single(
        vec![PushI(13824), I2F, PushF(27648.0), DivF, ToF32, PushF(100.0), MulF, ToF32, Store(Ty::F32, Base::Abs, DB), Ret],
        0,
    );
    let (vm, r) = run(&p);
    r.unwrap();
    assert_eq!(f64::from_bits(vm.read(Ty::F32, DB).unwrap()), 50.0);
}

#[test]
fn division_by_zero_faults_with_pc() {
    use Op::*;
    let p = single(vec![PushI(1), PushI(0), DivI, Ret], 0);
    let (_, r) = run(&p);
    assert_eq!(r, Err(FaultAt { fault: Fault::DivisionByZero, pc: 2 }));
}

#[test]
fn array_indexing_with_bounds_check() {
    use Op::*;
    // arr: Array[1..3] of Int at DB; arr[i] := 7 with i = 2, then i = 4 faults.
    let mut code = vec![Addr(Base::Abs, DB), PushI(2), Index { lo: 1, hi: 3, stride: 16 }, PushI(7), StoreInd(Ty::I16)];
    code.extend([Addr(Base::Abs, DB), PushI(4), Index { lo: 1, hi: 3, stride: 16 }, Ret]);
    let p = single(code, 0);
    let (vm, r) = run(&p);
    assert_eq!(vm.read(Ty::I16, DB + 16).unwrap(), 7);
    assert_eq!(r.unwrap_err().fault, Fault::IndexOutOfRange { index: 4, lo: 1, hi: 3 });
}

#[test]
fn calls_pass_arguments_through_frames() {
    use Op::*;
    // f0 (OB): push 20, 22; call f1; store result to %MW2.
    // f1 (FC add(a, b): Int): prologue stores b then a; pushes a + b.
    let code = vec![
        PushI(20),
        PushI(22),
        Call(1),
        Store(Ty::I16, Base::Abs, MW2),
        Ret,
        // f1 at 5
        Store(Ty::I16, Base::Frame, 16),
        Store(Ty::I16, Base::Frame, 0),
        Load(Ty::I16, Base::Frame, 0),
        Load(Ty::I16, Base::Frame, 16),
        AddI,
        Wrap(Ty::I16),
        Ret,
    ];
    let p = program(
        code,
        vec![Function { entry: 0, frame_size: 0 }, Function { entry: 5, frame_size: 4 }],
        vec![Task { kind: TaskKind::Cycle, func: 0, number: 1 }],
    );
    let (vm, r) = run(&p);
    r.unwrap();
    assert_eq!(vm.read(Ty::I16, MW2).unwrap(), 42);
}

#[test]
fn fb_calls_use_instance_base() {
    use Op::*;
    // FB increments its static counter (Int at instance offset 0). Called on two instances.
    let code = vec![
        Addr(Base::Abs, DB),
        CallFb(1),
        Addr(Base::Abs, DB + 64),
        CallFb(1),
        Addr(Base::Abs, DB + 64),
        CallFb(1),
        Ret,
        // f1 at 7
        Load(Ty::I16, Base::Inst, 0),
        PushI(1),
        AddI,
        Wrap(Ty::I16),
        Store(Ty::I16, Base::Inst, 0),
        Ret,
    ];
    let p = program(
        code,
        vec![Function { entry: 0, frame_size: 0 }, Function { entry: 7, frame_size: 0 }],
        vec![Task { kind: TaskKind::Cycle, func: 0, number: 1 }],
    );
    let (vm, r) = run(&p);
    r.unwrap();
    assert_eq!(vm.read(Ty::I16, DB).unwrap(), 1);
    assert_eq!(vm.read(Ty::I16, DB + 64).unwrap(), 2);
    assert_eq!(vm.last_instance[1], DB + 64);
}

#[test]
fn endless_loop_hits_the_watchdog() {
    let p = single(vec![Op::Jmp(0)], 0);
    let (_, r) = run(&p);
    assert_eq!(r.unwrap_err().fault, Fault::CycleTimeExceeded);
}

#[test]
fn shifts_and_rotates() {
    use Op::*;
    let p = single(
        vec![
            PushI(0x81),
            PushI(1),
            Rol(Ty::U8),
            Store(Ty::U8, Base::Abs, MB0),
            PushI(0x00F0),
            PushI(4),
            Shl(Ty::U16),
            Store(Ty::U16, Base::Abs, MW2),
            Ret,
        ],
        0,
    );
    let (vm, r) = run(&p);
    r.unwrap();
    assert_eq!(vm.read(Ty::U8, MB0).unwrap(), 0x03);
    assert_eq!(vm.read(Ty::U16, MW2).unwrap(), 0x0F00);
}

/// Timer program: TON instance at DB; IN from %M0.0, PT = 1000 ms; Q to %M0.1.
fn timer_plc(fb: StdFb) -> Plc {
    use Op::*;
    let code = vec![
        Load(Ty::Bool, Base::Abs, MB0),
        Store(Ty::Bool, Base::Abs, DB),
        PushI(1000),
        Store(Ty::I32, Base::Abs, DB + 32),
        Addr(Base::Abs, DB),
        StdFb(fb),
        Load(Ty::Bool, Base::Abs, DB + 64),
        Store(Ty::Bool, Base::Abs, MB0 + 1),
        Ret,
    ];
    let mut plc = Plc::new(single(code, 0));
    plc.start(0, false).unwrap();
    plc
}

fn set_in(plc: &mut Plc, v: bool) {
    plc.vm.write(Ty::Bool, MB0, v as u64).unwrap();
}

fn q(plc: &Plc) -> bool {
    plc.vm.read(Ty::Bool, MB0 + 1).unwrap() != 0
}

fn et(plc: &Plc) -> i64 {
    plc.vm.read(Ty::I32, DB + 96).unwrap() as i64
}

#[test]
fn ton_on_delay() {
    let mut plc = timer_plc(StdFb::Ton);
    set_in(&mut plc, true);
    plc.cycle(100).unwrap();
    assert!(!q(&plc));
    plc.cycle(1099).unwrap();
    assert!(!q(&plc));
    assert_eq!(et(&plc), 999);
    plc.cycle(1100).unwrap();
    assert!(q(&plc));
    assert_eq!(et(&plc), 1000);
    set_in(&mut plc, false);
    plc.cycle(1200).unwrap();
    assert!(!q(&plc));
    assert_eq!(et(&plc), 0);
}

#[test]
fn tof_off_delay() {
    let mut plc = timer_plc(StdFb::Tof);
    plc.cycle(0).unwrap();
    assert!(!q(&plc));
    set_in(&mut plc, true);
    plc.cycle(10).unwrap();
    assert!(q(&plc));
    set_in(&mut plc, false);
    plc.cycle(20).unwrap();
    assert!(q(&plc));
    plc.cycle(1019).unwrap();
    assert!(q(&plc));
    plc.cycle(1020).unwrap();
    assert!(!q(&plc));
    assert_eq!(et(&plc), 1000);
}

#[test]
fn tp_pulse_ignores_input_while_running() {
    let mut plc = timer_plc(StdFb::Tp);
    set_in(&mut plc, true);
    plc.cycle(0).unwrap();
    assert!(q(&plc));
    set_in(&mut plc, false);
    plc.cycle(500).unwrap();
    assert!(q(&plc));
    set_in(&mut plc, true);
    plc.cycle(600).unwrap();
    assert!(q(&plc), "a new edge during the pulse does not restart it");
    plc.cycle(1000).unwrap();
    assert!(!q(&plc));
    plc.cycle(1100).unwrap();
    assert!(!q(&plc), "IN still high: no new pulse without a new edge");
    assert_eq!(et(&plc), 1000);
}

#[test]
fn ctu_counts_rising_edges() {
    use Op::*;
    // CTU at DB: CU from %M0.0, PV = 3, Q to %M0.1, CV to %MW2.
    let code = vec![
        Load(Ty::Bool, Base::Abs, MB0),
        Store(Ty::Bool, Base::Abs, DB),
        PushI(3),
        Store(Ty::I16, Base::Abs, DB + 32),
        Addr(Base::Abs, DB),
        StdFb(crate::ops::StdFb::Ctu),
        Load(Ty::Bool, Base::Abs, DB + 48),
        Store(Ty::Bool, Base::Abs, MB0 + 1),
        Load(Ty::I16, Base::Abs, DB + 64),
        Store(Ty::I16, Base::Abs, MW2),
        Ret,
    ];
    let mut plc = Plc::new(single(code, 0));
    plc.start(0, false).unwrap();
    for (i, v) in [true, true, false, true, false, true].into_iter().enumerate() {
        set_in(&mut plc, v);
        plc.cycle(i as i64).unwrap();
    }
    assert_eq!(plc.vm.read(Ty::I16, MW2).unwrap(), 3);
    assert!(q(&plc));
}

#[test]
fn cyclic_interrupts_run_on_schedule() {
    use Op::*;
    // OB30 every 100 ms increments %MW2; OB1 does nothing.
    let code = vec![Ret, Load(Ty::I16, Base::Abs, MW2), PushI(1), AddI, Wrap(Ty::I16), Store(Ty::I16, Base::Abs, MW2), Ret];
    let p = program(
        code,
        vec![Function { entry: 0, frame_size: 0 }, Function { entry: 1, frame_size: 0 }],
        vec![
            Task { kind: TaskKind::Cycle, func: 0, number: 1 },
            Task { kind: TaskKind::Cyclic { interval_ms: 100, phase_ms: 0 }, func: 1, number: 30 },
        ],
    );
    let mut plc = Plc::new(p);
    plc.start(0, false).unwrap();
    for t in (0..=1000).step_by(10) {
        plc.cycle(t).unwrap();
    }
    assert_eq!(plc.vm.read(Ty::I16, MW2).unwrap(), 10);
    // A long pause: missed interrupts are skipped, not replayed.
    plc.cycle(5000).unwrap();
    assert_eq!(plc.vm.read(Ty::I16, MW2).unwrap(), 11);
    assert!(plc.overruns > 0);
}

#[test]
fn fault_stops_the_plc() {
    let mut plc = Plc::new(single(vec![Op::PushI(1), Op::PushI(0), Op::ModI, Op::Ret], 0));
    plc.start(0, false).unwrap();
    assert!(plc.cycle(1).is_err());
    assert_eq!(plc.mode, Mode::Stop);
    assert_eq!(plc.fault.unwrap().at.fault, Fault::DivisionByZero);
}

#[test]
fn warm_restart_keeps_retain_and_inputs() {
    let mut p = single(vec![Op::Ret], 0);
    p.init_image[DB_START as usize] = 5;
    p.retain = vec![(DB_START + 1, DB_START + 2)];
    let mut plc = Plc::new(p);
    plc.vm.mem[DB_START as usize] = 9;
    plc.vm.mem[DB_START as usize + 1] = 9;
    plc.vm.mem[I_START as usize] = 1;
    plc.start(0, true).unwrap();
    assert_eq!(plc.vm.mem[DB_START as usize], 5, "non-retain reset to its initial value");
    assert_eq!(plc.vm.mem[DB_START as usize + 1], 9, "retain kept");
    assert_eq!(plc.vm.mem[I_START as usize], 1, "inputs kept");
}
