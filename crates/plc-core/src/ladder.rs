//! Ladder (LAD) networks.
//!
//! A network is a series of elements from the left power rail to the right one.
//! A [`LadElem::Parallel`] holds branches, each itself a series, so any
//! series/parallel rung can be expressed as a tree.
//!
//! Elements are addressed by a [`Path`]: `[i]` is element `i` of the network's
//! series; `[i, b, j]` is element `j` of branch `b` of the parallel element at `i`,
//! and so on down the tree.

use serde::{Deserialize, Serialize};

pub type Path = Vec<usize>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Network {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub elements: Vec<LadElem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LadElem {
    Contact { kind: ContactKind, operand: String, /** Edge memory bit, P/N contacts only. */ #[serde(default)] edge_mem: String },
    Coil { kind: CoilKind, operand: String },
    Box(FuncBox),
    /// Branches in parallel; each branch is a series. An empty branch is a plain wire.
    Parallel(Vec<Vec<LadElem>>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContactKind {
    /// Normally open --| |--
    No,
    /// Normally closed --|/|--
    Nc,
    /// Positive edge --|P|--
    Pos,
    /// Negative edge --|N|--
    Neg,
}

impl ContactKind {
    pub const ALL: [ContactKind; 4] = [ContactKind::No, ContactKind::Nc, ContactKind::Pos, ContactKind::Neg];
    pub fn symbol(self) -> &'static str {
        match self {
            ContactKind::No => "",
            ContactKind::Nc => "/",
            ContactKind::Pos => "P",
            ContactKind::Neg => "N",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ContactKind::No => "Normally open",
            ContactKind::Nc => "Normally closed",
            ContactKind::Pos => "Positive edge (P)",
            ContactKind::Neg => "Negative edge (N)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CoilKind {
    Normal,
    Negated,
    Set,
    Reset,
}

impl CoilKind {
    pub const ALL: [CoilKind; 4] = [CoilKind::Normal, CoilKind::Negated, CoilKind::Set, CoilKind::Reset];
    pub fn symbol(self) -> &'static str {
        match self {
            CoilKind::Normal => "",
            CoilKind::Negated => "/",
            CoilKind::Set => "S",
            CoilKind::Reset => "R",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            CoilKind::Normal => "Assignment",
            CoilKind::Negated => "Negated assignment",
            CoilKind::Set => "Set",
            CoilKind::Reset => "Reset",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PinDir {
    In,
    Out,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoxPin {
    pub name: String,
    pub dir: PinDir,
    /// The connected operand, e.g. `"Start"`, `#count`, `T#5s`. Empty if unconnected.
    #[serde(default)]
    pub operand: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuncBox {
    pub kind: BoxKind,
    /// Instance data for timers, counters and FB calls (an instance DB or a `#static` multi-instance).
    #[serde(default)]
    pub instance: String,
    pub pins: Vec<BoxPin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CmpOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

impl CmpOp {
    pub const ALL: [CmpOp; 6] = [CmpOp::Eq, CmpOp::Ne, CmpOp::Gt, CmpOp::Ge, CmpOp::Lt, CmpOp::Le];
    pub fn symbol(self) -> &'static str {
        match self {
            CmpOp::Eq => "==",
            CmpOp::Ne => "<>",
            CmpOp::Gt => ">",
            CmpOp::Ge => ">=",
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BoxKind {
    Ton,
    Tof,
    Tp,
    Ctu,
    Ctd,
    Cmp(CmpOp),
    Move,
    /// CONV: OUT = IN converted to OUT's type (Real to integer rounds).
    Conv,
    Add,
    Sub,
    Mul,
    Div,
    /// LIMIT: OUT = IN limited to MN..MX.
    Limit,
    /// NORM_X: OUT = (VALUE - MIN) / (MAX - MIN).
    NormX,
    /// SCALE_X: OUT = VALUE * (MAX - MIN) + MIN.
    ScaleX,
    /// SHL: OUT = IN shifted left by N bits (zeros come in).
    Shl,
    /// SHR: OUT = IN shifted right by N bits (signed types keep their sign).
    Shr,
    /// SWAP: OUT = IN with its bytes in reverse order (high byte first ↔ low byte first).
    Swap,
    /// SET_CLOCK: sets the device's date and time (local) when it has no network time.
    SetClock,
    /// COM_Read: copies LEN bytes of the inputs from LADDR on into RECORD (a DB).
    ComRead,
    /// COM_Write: copies LEN bytes of RECORD (a DB) to the outputs from LADDR on.
    ComWrite,
    /// A call of an FC or FB of the project, by name.
    Call(String),
    /// A technology object (its instance is the object's DB).
    Tpo(crate::tpo::TpoType),
}

impl BoxKind {
    /// The built-in boxes offered in the editor's palette.
    pub fn builtins() -> Vec<BoxKind> {
        let mut v = vec![BoxKind::Ton, BoxKind::Tof, BoxKind::Tp, BoxKind::Ctu, BoxKind::Ctd];
        v.extend(CmpOp::ALL.into_iter().map(BoxKind::Cmp));
        v.extend([BoxKind::Move, BoxKind::Conv, BoxKind::Add, BoxKind::Sub, BoxKind::Mul, BoxKind::Div, BoxKind::Limit, BoxKind::NormX, BoxKind::ScaleX]);
        v.extend([BoxKind::Shl, BoxKind::Shr, BoxKind::Swap, BoxKind::SetClock, BoxKind::ComRead, BoxKind::ComWrite]);
        v.extend(crate::tpo::TpoType::ALL.map(BoxKind::Tpo));
        v
    }

    pub fn title(&self) -> String {
        match self {
            BoxKind::Ton => "TON".into(),
            BoxKind::Tof => "TOF".into(),
            BoxKind::Tp => "TP".into(),
            BoxKind::Ctu => "CTU".into(),
            BoxKind::Ctd => "CTD".into(),
            BoxKind::Cmp(op) => format!("CMP {}", op.symbol()),
            BoxKind::Move => "MOVE".into(),
            BoxKind::Conv => "CONV".into(),
            BoxKind::Add => "ADD".into(),
            BoxKind::Sub => "SUB".into(),
            BoxKind::Mul => "MUL".into(),
            BoxKind::Div => "DIV".into(),
            BoxKind::Limit => "LIMIT".into(),
            BoxKind::NormX => "NORM_X".into(),
            BoxKind::ScaleX => "SCALE_X".into(),
            BoxKind::Shl => "SHL".into(),
            BoxKind::Shr => "SHR".into(),
            BoxKind::Swap => "SWAP".into(),
            BoxKind::SetClock => "SET_CLOCK".into(),
            BoxKind::ComRead => "COM_Read".into(),
            BoxKind::ComWrite => "COM_Write".into(),
            BoxKind::Call(name) => format!("\"{name}\""),
            BoxKind::Tpo(t) => t.fb_name().into(),
        }
    }

    /// A one-line description for tooltips (empty for the self-explanatory ones).
    pub fn help(&self) -> &'static str {
        match self {
            BoxKind::Shl => "Shift left: OUT = IN shifted N bits to the left; zeros come in from the right (Int, DInt, Word, DWord…)",
            BoxKind::Shr => "Shift right: OUT = IN shifted N bits to the right; Int and DInt keep their sign, unsigned types get zeros",
            BoxKind::Swap => "Swap bytes: OUT = IN with its bytes reversed, to turn high-byte-first data into low-byte-first and back (Word, DWord, Int, DInt…)",
            BoxKind::SetClock => "Set the device's clock to DATE and TOD (local time, project time zone). Only when the device has no network time; RET_VAL 0 = set, 1 = network time in use, 2 = invalid. Use a one-shot (P contact): a rung that stays on sets the clock every scan and stops it",
            BoxKind::ComRead => "Read a block of input bytes (Profinet or other IO) into a DB, like DPRD_DAT. LADDR: first input byte, a constant (%IB4 or 4). LEN: number of bytes, a constant; empty = the whole RECORD. RECORD: a DB, or part of one. RET_VAL (optional): 0 = OK, 16#80A0 = the Profinet device's inputs are not valid",
            BoxKind::ComWrite => "Write a DB to a block of output bytes (Profinet or other IO), like DPWR_DAT. LADDR: first output byte, a constant (%QB4 or 4). LEN: number of bytes, a constant; empty = the whole RECORD. RECORD: a DB, or part of one. RET_VAL (optional): 0 = OK, 16#80A1 = the Profinet device is not connected",
            _ => "",
        }
    }

    /// Timers, counters and FB calls keep state between scans in an instance.
    pub fn needs_instance(&self) -> bool {
        matches!(self, BoxKind::Ton | BoxKind::Tof | BoxKind::Tp | BoxKind::Ctu | BoxKind::Ctd | BoxKind::Tpo(_))
    }

    /// Default pins of a built-in box. The power-flow input (IN / EN / CU / CD) is the
    /// rung itself and is not listed. Calls get their pins from the callee's interface.
    pub fn default_pins(&self) -> Vec<BoxPin> {
        let pin = |name: &str, dir| BoxPin { name: name.into(), dir, operand: String::new() };
        use PinDir::{In, Out};
        match self {
            BoxKind::Ton | BoxKind::Tof | BoxKind::Tp => vec![pin("PT", In), pin("Q", Out), pin("ET", Out)],
            BoxKind::Ctu => vec![pin("R", In), pin("PV", In), pin("Q", Out), pin("CV", Out)],
            BoxKind::Ctd => vec![pin("LD", In), pin("PV", In), pin("Q", Out), pin("CV", Out)],
            BoxKind::Cmp(_) => vec![pin("IN1", In), pin("IN2", In)],
            BoxKind::Move => vec![pin("IN", In), pin("OUT1", Out)],
            BoxKind::Conv => vec![pin("IN", In), pin("OUT", Out)],
            BoxKind::Add | BoxKind::Sub | BoxKind::Mul | BoxKind::Div => {
                vec![pin("IN1", In), pin("IN2", In), pin("OUT", Out)]
            }
            BoxKind::Limit => vec![pin("MN", In), pin("IN", In), pin("MX", In), pin("OUT", Out)],
            BoxKind::NormX | BoxKind::ScaleX => vec![pin("MIN", In), pin("VALUE", In), pin("MAX", In), pin("OUT", Out)],
            BoxKind::Shl | BoxKind::Shr => vec![pin("IN", In), pin("N", In), pin("OUT", Out)],
            BoxKind::Swap => vec![pin("IN", In), pin("OUT", Out)],
            BoxKind::SetClock => vec![pin("DATE", In), pin("TOD", In), pin("RET_VAL", Out)],
            BoxKind::ComRead => vec![pin("LADDR", In), pin("LEN", In), pin("RET_VAL", Out), pin("RECORD", Out)],
            BoxKind::ComWrite => vec![pin("LADDR", In), pin("LEN", In), pin("RECORD", In), pin("RET_VAL", Out)],
            BoxKind::Call(_) => vec![],
            // Every parameter but the power-flow input, which is the rung.
            BoxKind::Tpo(t) => t
                .inputs()
                .iter()
                .filter(|p| p.name != t.power_input())
                .map(|p| pin(p.name, In))
                .chain(t.outputs().iter().map(|p| pin(p.name, Out)))
                .collect(),
        }
    }
}

impl FuncBox {
    pub fn new(kind: BoxKind) -> Self {
        let pins = kind.default_pins();
        FuncBox { kind, instance: String::new(), pins }
    }

    /// Whether a pin of this box may be left unconnected.
    pub fn pin_optional(&self, pin: &BoxPin) -> bool {
        let com = matches!(self.kind, BoxKind::ComRead | BoxKind::ComWrite);
        match pin.dir {
            PinDir::In => matches!(pin.name.as_str(), "R" | "LD") || (com && pin.name == "LEN"),
            PinDir::Out => !(com && pin.name == "RECORD"),
        }
    }
}

impl LadElem {
    pub fn contact(kind: ContactKind, operand: &str) -> Self {
        LadElem::Contact { kind, operand: operand.into(), edge_mem: String::new() }
    }

    pub fn coil(kind: CoilKind, operand: &str) -> Self {
        LadElem::Coil { kind, operand: operand.into() }
    }

    pub fn is_output(&self) -> bool {
        matches!(self, LadElem::Coil { .. })
    }
}

impl Network {
    /// The series that contains the element at `path`, and the element's index in it.
    fn parent_series_mut(&mut self, path: &[usize]) -> Option<(&mut Vec<LadElem>, usize)> {
        let (&last, prefix) = path.split_last()?;
        let series = series_at_mut(&mut self.elements, prefix)?;
        (last <= series.len()).then_some((series, last))
    }

    pub fn get(&self, path: &[usize]) -> Option<&LadElem> {
        let (&last, prefix) = path.split_last()?;
        series_at(&self.elements, prefix)?.get(last)
    }

    pub fn get_mut(&mut self, path: &[usize]) -> Option<&mut LadElem> {
        let (&last, prefix) = path.split_last()?;
        series_at_mut(&mut self.elements, prefix)?.get_mut(last)
    }

    /// Inserts `elem` right after the element at `path` and returns the new element's path.
    /// An empty path appends to the network's main series.
    pub fn insert_after(&mut self, path: &[usize], elem: LadElem) -> Option<Path> {
        if path.is_empty() {
            self.elements.push(elem);
            return Some(vec![self.elements.len() - 1]);
        }
        let (series, i) = self.parent_series_mut(path)?;
        series.insert(i + 1, elem);
        let mut p = path.to_vec();
        *p.last_mut().unwrap() += 1;
        Some(p)
    }

    /// Inserts `elem` right before the element at `path` and returns the new element's path.
    pub fn insert_before(&mut self, path: &[usize], elem: LadElem) -> Option<Path> {
        if path.is_empty() {
            self.elements.insert(0, elem);
            return Some(vec![0]);
        }
        let (series, i) = self.parent_series_mut(path)?;
        series.insert(i, elem);
        Some(path.to_vec())
    }

    /// Appends `elem` to branch `branch` of the parallel element at `par`.
    pub fn push_into_branch(&mut self, par: &[usize], branch: usize, elem: LadElem) -> Option<Path> {
        let LadElem::Parallel(branches) = self.get_mut(par)? else { return None };
        let b = branches.get_mut(branch)?;
        b.push(elem);
        let mut p = par.to_vec();
        p.extend([branch, b.len() - 1]);
        Some(p)
    }

    /// Puts the element at `path` into a parallel group with a new, empty branch below it.
    /// If it already sits in a parallel group, a new branch is added to that group instead.
    /// Returns the path of the parallel element and the index of the new branch.
    pub fn add_parallel_branch(&mut self, path: &[usize]) -> Option<(Path, usize)> {
        if let Some(LadElem::Parallel(branches)) = self.get_mut(path) {
            branches.push(Vec::new());
            return Some((path.to_vec(), branches.len() - 1));
        }
        let (series, i) = self.parent_series_mut(path)?;
        let elem = series.get(i)?.clone();
        series[i] = LadElem::Parallel(vec![vec![elem], Vec::new()]);
        Some((path.to_vec(), 1))
    }

    /// Removes the element at `path`. A parallel group left with a single branch is
    /// dissolved into its parent series, and empty branches are dropped from groups
    /// that keep other branches.
    pub fn remove(&mut self, path: &[usize]) -> Option<LadElem> {
        let (series, i) = self.parent_series_mut(path)?;
        if i >= series.len() {
            return None;
        }
        let removed = series.remove(i);
        if path.len() >= 3 {
            self.tidy_parallel(&path[..path.len() - 2]);
        }
        Some(removed)
    }

    /// Removes branch `branch` from the parallel element at `par`.
    pub fn remove_branch(&mut self, par: &[usize], branch: usize) -> bool {
        let Some(LadElem::Parallel(branches)) = self.get_mut(par) else { return false };
        if branch >= branches.len() {
            return false;
        }
        branches.remove(branch);
        self.tidy_parallel(par);
        true
    }

    /// Dissolves the parallel element at `par` into its parent series if it has fewer than
    /// two branches, and drops it entirely if nothing is left in it.
    fn tidy_parallel(&mut self, par: &[usize]) {
        let Some(LadElem::Parallel(branches)) = self.get_mut(par) else { return };
        // Keep at most one empty branch (a bypass wire); more than one would be redundant.
        let mut seen_empty = false;
        branches.retain(|b| {
            if b.is_empty() {
                let keep = !seen_empty;
                seen_empty = true;
                keep
            } else {
                true
            }
        });
        if branches.len() >= 2 {
            return;
        }
        let inner = branches.pop().unwrap_or_default();
        let (series, i) = self.parent_series_mut(par).expect("parallel exists");
        series.splice(i..=i, inner);
    }

    /// Visits every element mutably, depth first.
    pub fn walk_mut(&mut self, f: &mut dyn FnMut(&mut LadElem)) {
        fn go(series: &mut [LadElem], f: &mut dyn FnMut(&mut LadElem)) {
            for e in series {
                f(e);
                if let LadElem::Parallel(branches) = e {
                    for branch in branches {
                        go(branch, f);
                    }
                }
            }
        }
        go(&mut self.elements, f);
    }

    /// Visits every element, depth first, with its path.
    pub fn walk(&self, f: &mut dyn FnMut(&Path, &LadElem)) {
        fn go(series: &[LadElem], prefix: &mut Path, f: &mut dyn FnMut(&Path, &LadElem)) {
            for (i, e) in series.iter().enumerate() {
                prefix.push(i);
                f(prefix, e);
                if let LadElem::Parallel(branches) = e {
                    for (b, branch) in branches.iter().enumerate() {
                        prefix.push(b);
                        go(branch, prefix, f);
                        prefix.pop();
                    }
                }
                prefix.pop();
            }
        }
        go(&self.elements, &mut Vec::new(), f);
    }
}

/// The series at `prefix`, where `prefix` alternates element index and branch index.
fn series_at<'a>(mut series: &'a Vec<LadElem>, prefix: &[usize]) -> Option<&'a Vec<LadElem>> {
    for pair in prefix.chunks(2) {
        let [i, b] = pair else { return None };
        match series.get(*i)? {
            LadElem::Parallel(branches) => series = branches.get(*b)?,
            _ => return None,
        }
    }
    Some(series)
}

fn series_at_mut<'a>(mut series: &'a mut Vec<LadElem>, prefix: &[usize]) -> Option<&'a mut Vec<LadElem>> {
    for pair in prefix.chunks(2) {
        let [i, b] = pair else { return None };
        match series.get_mut(*i)? {
            LadElem::Parallel(branches) => series = branches.get_mut(*b)?,
            _ => return None,
        }
    }
    Some(series)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no(op: &str) -> LadElem {
        LadElem::contact(ContactKind::No, op)
    }

    fn net() -> Network {
        Network {
            elements: vec![no("A"), no("B"), LadElem::coil(CoilKind::Normal, "Q")],
            ..Default::default()
        }
    }

    #[test]
    fn insert_after_and_before() {
        let mut n = net();
        assert_eq!(n.insert_after(&[0], no("X")), Some(vec![1]));
        assert_eq!(n.get(&[1]), Some(&no("X")));
        assert_eq!(n.insert_before(&[0], no("Y")), Some(vec![0]));
        assert_eq!(n.elements.len(), 5);
        assert_eq!(n.insert_after(&[], no("Z")), Some(vec![5]));
    }

    #[test]
    fn parallel_branch_then_fill_it() {
        let mut n = net();
        let (par, b) = n.add_parallel_branch(&[0]).unwrap();
        assert_eq!((par.clone(), b), (vec![0], 1));
        let p = n.push_into_branch(&par, b, no("Seal")).unwrap();
        assert_eq!(p, vec![0, 1, 0]);
        assert_eq!(n.get(&[0, 0, 0]), Some(&no("A")));
        assert_eq!(n.get(&[0, 1, 0]), Some(&no("Seal")));
        // Adding a branch to an element already in a group adds to that group.
        let (par2, b2) = n.add_parallel_branch(&[0]).unwrap();
        assert_eq!((par2, b2), (vec![0], 2));
    }

    #[test]
    fn removing_last_branch_element_dissolves_group() {
        let mut n = net();
        let (par, b) = n.add_parallel_branch(&[0]).unwrap();
        n.push_into_branch(&par, b, no("Seal")).unwrap();
        // Remove "Seal": the group now has [A] and an empty bypass; keep it (A || wire).
        n.remove(&[0, 1, 0]).unwrap();
        assert!(matches!(n.get(&[0]), Some(LadElem::Parallel(br)) if br.len() == 2));
        // Remove the bypass branch: only [A] is left, so the group dissolves.
        assert!(n.remove_branch(&[0], 1));
        assert_eq!(n.get(&[0]), Some(&no("A")));
        assert_eq!(n.elements.len(), 3);
    }

    #[test]
    fn nested_paths() {
        let mut n = net();
        let (par, b) = n.add_parallel_branch(&[1]).unwrap();
        let inner = n.push_into_branch(&par, b, no("C")).unwrap();
        let (par2, b2) = n.add_parallel_branch(&inner).unwrap();
        let deep = n.push_into_branch(&par2, b2, no("D")).unwrap();
        assert_eq!(deep, vec![1, 1, 0, 1, 0]);
        assert_eq!(n.get(&deep), Some(&no("D")));
        let mut count = 0;
        n.walk(&mut |_, _| count += 1);
        assert_eq!(count, 7); // A, par, B, par2, C, D, Q
    }

    #[test]
    fn bad_paths_are_none() {
        let mut n = net();
        assert!(n.get(&[9]).is_none());
        assert!(n.get(&[0, 0, 0]).is_none());
        assert!(n.remove(&[7]).is_none());
        assert!(n.push_into_branch(&[0], 0, no("X")).is_none());
    }
}
