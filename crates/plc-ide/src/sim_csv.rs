//! The simulated PLC's CSV files: a TPO_CSV writes and reads real files in a folder of
//! this computer. The work is done in a thread, as on a device, so a slow disk doesn't
//! hold up the simulation or the window.

use plc_csv::Store;
use plc_vm::csv::{status_text, CsvObject, Job, Outcome};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Where the simulation keeps its files, for every project.
pub fn folder() -> Option<PathBuf> {
    crate::library::config_file("simulation-csv")
}

/// A finished request: the run of the program and the object it is from, its number, the
/// result, and a line about it.
type Finished = (u32, usize, i32, Outcome, String);

pub struct SimCsv {
    objects: Arc<Vec<CsvObject>>,
    dir: PathBuf,
    jobs: Sender<(u32, Job)>,
    finished: Receiver<Finished>,
    /// Counts the starts of the program: results from before the last one are dropped.
    run: u32,
    /// What the last request did, for the panel.
    pub last: String,
}

impl SimCsv {
    pub fn start(objects: Vec<CsvObject>, dir: PathBuf) -> SimCsv {
        let (jobs, todo) = channel::<(u32, Job)>();
        let (done, finished) = channel();
        let objects = Arc::new(objects);
        let (objs, store) = (objects.clone(), Store::new(&dir));
        // It ends when the simulation, which holds the other end of the queue, does.
        std::thread::spawn(move || {
            for (run, job) in todo {
                let o = &objs[job.object];
                let r = store.run(o, &job);
                let name = plc_csv::file_name(o, &job).unwrap_or_else(|_| "?".into());
                let text = match r.status {
                    0 => format!("{name}: OK, {} record{}", r.rows, if r.rows == 1 { "" } else { "s" }),
                    s => format!("{name}: {}", status_text(s)),
                };
                if done.send((run, job.object, job.request, r, text)).is_err() {
                    return;
                }
            }
        });
        SimCsv { objects, dir, jobs, finished, run: 0, last: "no request yet".into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The program starts again.
    pub fn restart(&mut self) {
        self.run += 1;
    }

    /// After a cycle: takes the requests the program made in it.
    pub fn requests(&mut self, mem: &mut [u8]) {
        for i in 0..self.objects.len() {
            if let Some(job) = plc_vm::csv::take(mem, &self.objects, i) {
                let _ = self.jobs.send((self.run, job));
            }
        }
    }

    /// Between cycles: gives the program the results that came in.
    pub fn results(&mut self, mem: &mut [u8]) {
        for (run, object, request, r, text) in self.finished.try_iter() {
            if run == self.run {
                plc_vm::csv::finish(mem, &self.objects[object], request, &r);
            }
            self.last = text;
        }
    }
}

/// Shows a folder in the system's file manager.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let program = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let mut child = std::process::Command::new(program).arg(dir).spawn().map_err(|e| format!("{program}: {e}"))?;
    // Waited for, or it stays as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_core::project::{CsvSettings, VarDecl};
    use plc_core::*;
    use std::time::{Duration, Instant};

    /// A program in the simulator logs a counter, reads the file back and deletes it.
    #[test]
    fn a_simulated_program_writes_and_reads_a_file() {
        let mut p = Project::new("t", io::Device::RaspberryPi4);
        let vars = vec![VarDecl::new("n", "Int"), VarDecl::new("level", "Real")];
        p.add_block("Data", 1, BlockKind::Db(DataBlock::Global { vars }));
        let mut db = DataBlock::instance("TPO_CSV");
        if let DataBlock::Instance { csv: Some(c), .. } = &mut db {
            **c = CsvSettings { file: "sim {no}".into(), operand: "\"Data\"".into(), ..Default::default() };
        }
        p.add_block("File", 2, BlockKind::Db(db));
        let c = plc_compiler::compile(&p).ok().unwrap();
        let at = |op: &str| c.resolve(op, None).unwrap().0;
        let objects = plc_compiler::build_image(&p, &c).unwrap().csv;
        let dir = std::env::temp_dir().join(format!("plc-sim-csv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut sim = SimCsv::start(objects, dir.clone());
        sim.restart();
        let mut vm = plc_vm::Vm::new(&c.program);
        vm.now_ms = 0;
        // The block's part, called by hand: one request, then its result.
        let mut ask = |mode: u64, n: u64| {
            use plc_vm::Ty;
            vm.write(Ty::I16, at("\"File\".Mode"), mode).unwrap();
            vm.write(Ty::I32, at("\"File\".FileNo"), 5).unwrap();
            vm.write(Ty::I16, at("\"Data\".n"), n).unwrap();
            for req in [0, 1] {
                vm.write(Ty::Bool, at("\"File\".Req"), req).unwrap();
                plc_vm::stdfb::execute(plc_vm::StdFb::Csv, &mut vm, at("\"File\"") / 8, 0);
            }
            sim.requests(&mut vm.mem);
            let end = Instant::now() + Duration::from_secs(5);
            while vm.read(Ty::Bool, at("\"File\".Busy")).unwrap() == 1 {
                assert!(Instant::now() < end, "no result");
                std::thread::sleep(Duration::from_millis(2));
                sim.results(&mut vm.mem);
                plc_vm::stdfb::execute(plc_vm::StdFb::Csv, &mut vm, at("\"File\"") / 8, 0);
            }
            (vm.read(Ty::U32, at("\"File\".Status")).unwrap(), vm.read(Ty::I16, at("\"Data\".n")).unwrap())
        };
        assert_eq!(ask(2, 12), (0, 12));
        assert_eq!(ask(2, 34), (0, 34));
        assert_eq!(std::fs::read_to_string(dir.join("sim 5.csv")).unwrap(), "n,level\r\n12,0\r\n34,0\r\n");
        assert_eq!(ask(4, 99), (0, 12));
        assert_eq!(ask(5, 99).0, 0);
        assert_eq!(ask(4, 99), (plc_vm::csv::STATUS_NOT_FOUND as u64, 99));
        assert_eq!(sim.last, "sim 5.csv: there is no such file");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
