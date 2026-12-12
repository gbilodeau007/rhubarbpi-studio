//! A PLC around the VM: operating mode, startup, scan cycle and cyclic interrupts.
//!
//! The owner (simulator or device runtime) writes inputs into the I area, calls
//! [`Plc::cycle`] with the current time, and reads outputs from the Q area.

use crate::layout::{I_SIZE, I_START};
use crate::vm::{FaultAt, Program, TaskKind, Vm};
use alloc::vec::Vec;

/// Instructions one OB may execute per call before the watchdog stops the PLC.
pub const DEFAULT_BUDGET: u64 = 20_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Stop,
    Run,
}

/// Why the PLC went to STOP, and in which function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlcFault {
    pub at: FaultAt,
    pub func: u16,
}

pub struct Plc {
    pub vm: Vm,
    pub program: Program,
    pub mode: Mode,
    pub fault: Option<PlcFault>,
    pub cycle_count: u64,
    /// Instructions executed in the last cycle, all OBs included.
    pub last_steps: u64,
    /// Cyclic interrupts that were skipped because the PLC could not keep up.
    pub overruns: u64,
    pub budget: u64,
    next_due: Vec<i64>,
}

impl Plc {
    pub fn new(program: Program) -> Self {
        let vm = Vm::new(&program);
        let n = program.tasks.len();
        Plc {
            vm,
            program,
            mode: Mode::Stop,
            fault: None,
            cycle_count: 0,
            last_steps: 0,
            overruns: 0,
            budget: DEFAULT_BUDGET,
            next_due: alloc::vec![0; n],
        }
    }

    /// Task indices of a kind, in OB number order.
    fn tasks(&self, pred: impl Fn(&TaskKind) -> bool) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.program.tasks.len()).filter(|&i| pred(&self.program.tasks[i].kind)).collect();
        v.sort_by_key(|&i| self.program.tasks[i].number);
        v
    }

    fn run_task(&mut self, i: usize) -> Result<u64, PlcFault> {
        let func = self.program.tasks[i].func;
        self.vm.run(&self.program, func, self.budget).map_err(|at| PlcFault { at, func })
    }

    fn fail(&mut self, f: PlcFault) -> PlcFault {
        self.mode = Mode::Stop;
        self.fault = Some(f);
        f
    }

    /// STOP → RUN: initializes memory (keeping retentive data when `warm`, and the
    /// inputs), runs the startup OBs and schedules the cyclic interrupts.
    pub fn start(&mut self, now_ms: i64, warm: bool) -> Result<(), PlcFault> {
        let inputs: Vec<u8> = self.vm.mem[I_START as usize..(I_START + I_SIZE) as usize].to_vec();
        self.vm.reset_memory(&self.program, warm);
        self.vm.mem[I_START as usize..(I_START + I_SIZE) as usize].copy_from_slice(&inputs);
        self.vm.now_ms = now_ms;
        self.fault = None;
        self.cycle_count = 0;
        self.overruns = 0;
        self.mode = Mode::Run;
        for (i, t) in self.program.tasks.iter().enumerate() {
            if let TaskKind::Cyclic { interval_ms, phase_ms } = t.kind {
                self.next_due[i] = now_ms + interval_ms as i64 + phase_ms as i64;
            }
        }
        for i in self.tasks(|k| *k == TaskKind::Startup) {
            self.run_task(i).map_err(|f| self.fail(f))?;
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        self.mode = Mode::Stop;
    }

    /// Runs the cyclic interrupts that are due, then one program cycle.
    pub fn cycle(&mut self, now_ms: i64) -> Result<(), PlcFault> {
        if self.mode != Mode::Run {
            return Ok(());
        }
        self.vm.now_ms = now_ms;
        let mut steps = 0;
        for i in self.tasks(|k| matches!(k, TaskKind::Cyclic { .. })) {
            let TaskKind::Cyclic { interval_ms, .. } = self.program.tasks[i].kind else { continue };
            let interval = interval_ms.max(1) as i64;
            if self.next_due[i] <= now_ms {
                steps += self.run_task(i).map_err(|f| self.fail(f))?;
                self.next_due[i] += interval;
                // If we fell more than one interval behind, skip the missed calls.
                if self.next_due[i] <= now_ms {
                    let missed = (now_ms - self.next_due[i]) / interval + 1;
                    self.overruns += missed as u64;
                    self.next_due[i] += missed * interval;
                }
            }
        }
        for i in self.tasks(|k| *k == TaskKind::Cycle) {
            steps += self.run_task(i).map_err(|f| self.fail(f))?;
        }
        self.last_steps = steps;
        self.cycle_count += 1;
        Ok(())
    }

    /// The earliest time a cyclic interrupt is due, so a runtime can sleep until then.
    pub fn next_interrupt(&self) -> Option<i64> {
        self.program
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(t.kind, TaskKind::Cyclic { .. }))
            .map(|(i, _)| self.next_due[i])
            .min()
    }
}
