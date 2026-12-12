//! Undo/redo by project snapshots.
//!
//! After each frame the app hands the current project to [`History::track`]. A burst of
//! edits (typing) within [`COALESCE_SECS`] becomes one undo step; editors mark structural
//! commands (insert a contact, delete a block) as discrete so each gets its own step.

use plc_core::Project;

const COALESCE_SECS: f64 = 1.0;
const MAX_STEPS: usize = 200;

pub struct History {
    undo: Vec<Project>,
    redo: Vec<Project>,
    last: Project,
    last_edit: f64,
}

impl History {
    pub fn new(p: &Project) -> Self {
        History { undo: Vec::new(), redo: Vec::new(), last: p.clone(), last_edit: f64::NEG_INFINITY }
    }

    /// Records `current` if it changed since the last call.
    pub fn track(&mut self, current: &Project, now: f64, discrete: bool) {
        if *current == self.last {
            return;
        }
        if discrete || now - self.last_edit > COALESCE_SECS {
            self.undo.push(std::mem::replace(&mut self.last, current.clone()));
            if self.undo.len() > MAX_STEPS {
                self.undo.remove(0);
            }
        } else {
            self.last = current.clone();
        }
        self.redo.clear();
        // After a discrete command, the next edit starts a new step.
        self.last_edit = if discrete { f64::NEG_INFINITY } else { now };
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, current: &mut Project) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(current, prev.clone()));
        self.last = prev;
        self.last_edit = f64::NEG_INFINITY;
        true
    }

    pub fn redo(&mut self, current: &mut Project) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(current, next.clone()));
        self.last = next;
        self.last_edit = f64::NEG_INFINITY;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_core::io::Device;

    #[test]
    fn coalesces_typing_and_separates_commands() {
        let mut p = Project::new("A", Device::Pico);
        let mut h = History::new(&p);
        // Typing "ABC" quickly is one step.
        for (t, name) in [(0.0, "AB"), (0.2, "ABC")] {
            p.name = name.into();
            h.track(&p, t, false);
        }
        // A discrete command right after is its own step.
        p.comment = "x".into();
        h.track(&p, 0.3, true);
        assert!(h.undo(&mut p));
        assert_eq!((p.name.as_str(), p.comment.as_str()), ("ABC", ""));
        assert!(h.undo(&mut p));
        assert_eq!(p.name, "A");
        assert!(!h.undo(&mut p));
        assert!(h.redo(&mut p));
        assert!(h.redo(&mut p));
        assert_eq!(p.comment, "x");
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut p = Project::new("A", Device::Pico);
        let mut h = History::new(&p);
        p.name = "B".into();
        h.track(&p, 0.0, true);
        h.undo(&mut p);
        p.name = "C".into();
        h.track(&p, 5.0, false);
        assert!(!h.can_redo());
    }
}
