//! Global libraries: `.pilib` files that keep blocks and data types for reuse in any
//! project, like TIA Portal's global libraries.
//!
//! Adding an item to a library also adds what it needs to compile: the data types it
//! uses and the FCs and FBs it calls or declares. Tags and global DBs it refers to
//! are not copied; the project it is used in has to provide them.

use crate::ladder::{BoxKind, LadElem};
use crate::types::DataType;
use crate::{Block, BlockKind, BlockType, Body, DataBlock, ObEvent, Project, ProjectError, Udt};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

pub const LIBRARY_EXTENSION: &str = "pilib";
pub const LIBRARY_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub format_version: u32,
    pub name: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub udts: Vec<Udt>,
    #[serde(default)]
    pub blocks: Vec<Block>,
}

/// What copying a library item into a project does to each name involved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportPlan {
    /// Not in the project yet: added.
    pub add: Vec<String>,
    /// Already in the project, identical: left alone.
    pub same: Vec<String>,
    /// In the project with different content: replaced only if asked to.
    pub conflicts: Vec<String>,
}

impl Library {
    pub fn new(name: &str) -> Self {
        Library { format_version: LIBRARY_FORMAT_VERSION, name: name.to_string(), comment: String::new(), udts: Vec::new(), blocks: Vec::new() }
    }

    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        let lib: Library = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        if lib.format_version > LIBRARY_FORMAT_VERSION {
            return Err(ProjectError::TooNew(lib.format_version));
        }
        Ok(lib)
    }

    /// Writes to a temporary file first, so a failed save never truncates the library.
    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        let json = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("pilib.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.udts.iter().any(|u| u.name.eq_ignore_ascii_case(name)) || self.blocks.iter().any(|b| b.name.eq_ignore_ascii_case(name))
    }

    /// Copies `name` from the project into the library, with everything it depends on.
    /// Items already in the library under the same names are updated. Returns the
    /// names stored, the item first.
    pub fn add_from(&mut self, p: &Project, name: &str) -> Result<Vec<String>, String> {
        if p.block_by_name(name).is_none() && p.udt_by_name(name).is_none() {
            return Err(format!("\"{name}\" is not a block or data type of the project"));
        }
        let names = dependencies(&p.udts, &p.blocks, name);
        for n in &names {
            if let Some(u) = p.udt_by_name(n) {
                match self.udts.iter_mut().find(|x| x.name.eq_ignore_ascii_case(n)) {
                    Some(x) => *x = u.clone(),
                    None => self.udts.push(u.clone()),
                }
            } else if let Some(b) = p.block_by_name(n) {
                match self.blocks.iter_mut().find(|x| x.name.eq_ignore_ascii_case(n)) {
                    Some(x) => *x = b.clone(),
                    None => self.blocks.push(b.clone()),
                }
            }
        }
        Ok(names)
    }

    pub fn remove(&mut self, name: &str) {
        self.udts.retain(|u| !u.name.eq_ignore_ascii_case(name));
        self.blocks.retain(|b| !b.name.eq_ignore_ascii_case(name));
    }

    /// The library items `name` needs, not counting itself.
    pub fn needs(&self, name: &str) -> Vec<String> {
        dependencies(&self.udts, &self.blocks, name).into_iter().skip(1).collect()
    }

    /// Library items that need `name`.
    pub fn used_by(&self, name: &str) -> Vec<String> {
        let all = self.udts.iter().map(|u| u.name.clone()).chain(self.blocks.iter().map(|b| b.name.clone()));
        all.filter(|n| !n.eq_ignore_ascii_case(name) && self.needs(n).iter().any(|d| d.eq_ignore_ascii_case(name))).collect()
    }

    /// What [`Library::copy_into`] would do.
    pub fn plan(&self, p: &Project, name: &str) -> ImportPlan {
        let mut plan = ImportPlan::default();
        for n in dependencies(&self.udts, &self.blocks, name) {
            let target = match (self.udts.iter().find(|u| u.name == n), self.blocks.iter().find(|b| b.name == n)) {
                (Some(u), _) => match (p.udt_by_name(&n), p.block_by_name(&n)) {
                    (Some(x), _) => Some(x.comment == u.comment && x.members == u.members),
                    (None, Some(_)) => Some(false),
                    (None, None) => None,
                },
                (None, Some(b)) => match (p.block_by_name(&n), p.udt_by_name(&n)) {
                    (Some(x), _) => Some(x.comment == b.comment && x.kind == b.kind),
                    (None, Some(_)) => Some(false),
                    (None, None) => None,
                },
                (None, None) => continue,
            };
            match target {
                None => plan.add.push(n),
                Some(true) => plan.same.push(n),
                Some(false) => plan.conflicts.push(n),
            }
        }
        plan
    }

    /// Copies `name` and what it needs into the project. Items that differ from the
    /// project's are replaced only when `replace` is set; otherwise nothing is copied
    /// and the conflicting names are returned as the error.
    pub fn copy_into(&self, p: &mut Project, name: &str, replace: bool) -> Result<ImportPlan, Vec<String>> {
        let plan = self.plan(p, name);
        if !plan.conflicts.is_empty() && !replace {
            return Err(plan.conflicts);
        }
        for n in plan.add.iter().chain(&plan.conflicts) {
            if let Some(u) = self.udts.iter().find(|u| &u.name == n) {
                // A conflicting block of the same name gives way to the data type.
                p.blocks.retain(|b| !b.name.eq_ignore_ascii_case(n));
                let id = match p.udt_by_name(n) {
                    Some(x) => x.id,
                    None => p.add_udt(&u.name),
                };
                let x = p.udt_mut(id).unwrap();
                x.comment = u.comment.clone();
                x.members = u.members.clone();
            } else if let Some(b) = self.blocks.iter().find(|b| &b.name == n) {
                p.udts.retain(|u| !u.name.eq_ignore_ascii_case(n));
                let id = match p.block_by_name(n) {
                    Some(x) if x.block_type() == b.block_type() => x.id,
                    existing => {
                        if let Some(x) = existing {
                            let old = x.id;
                            p.blocks.retain(|x| x.id != old);
                        }
                        let ty = b.block_type();
                        let taken = p.blocks.iter().any(|x| x.block_type() == ty && x.number == b.number);
                        let first = match &b.kind {
                            BlockKind::Ob { event: ObEvent::CyclicInterrupt { .. }, .. } => 30,
                            _ => 1,
                        };
                        let number = if taken { p.free_number(ty, first) } else { b.number };
                        p.add_block(&b.name, number, b.kind.clone())
                    }
                };
                let x = p.block_mut(id).unwrap();
                x.comment = b.comment.clone();
                x.kind = b.kind.clone();
            }
        }
        Ok(plan)
    }
}

/// `name` followed by every data type, FC and FB it needs, directly or not.
fn dependencies(udts: &[Udt], blocks: &[Block], name: &str) -> Vec<String> {
    let canonical = |n: &str| -> Option<String> {
        udts.iter().find(|u| u.name.eq_ignore_ascii_case(n)).map(|u| u.name.clone()).or_else(|| {
            blocks.iter().find(|b| b.name.eq_ignore_ascii_case(n)).map(|b| b.name.clone())
        })
    };
    // Only data types and callable code are carried along.
    let is_dep = |n: &str| {
        udts.iter().any(|u| u.name.eq_ignore_ascii_case(n))
            || blocks.iter().any(|b| b.name.eq_ignore_ascii_case(n) && matches!(b.block_type(), BlockType::Fc | BlockType::Fb))
    };
    let Some(first) = canonical(name) else { return Vec::new() };
    let mut out = vec![first.clone()];
    let mut seen: BTreeSet<String> = BTreeSet::from([first.to_ascii_lowercase()]);
    let mut i = 0;
    while i < out.len() {
        let cur = out[i].clone();
        i += 1;
        let mut refs = Vec::new();
        if let Some(u) = udts.iter().find(|u| u.name == cur) {
            for m in &u.members {
                type_refs(&m.data_type, &mut refs);
            }
        } else if let Some(b) = blocks.iter().find(|b| b.name == cur) {
            block_refs(b, &mut refs);
        }
        for r in refs {
            if is_dep(&r) && seen.insert(r.to_ascii_lowercase()) {
                out.push(canonical(&r).unwrap());
            }
        }
    }
    out
}

fn type_refs(data_type: &str, out: &mut Vec<String>) {
    fn walk(t: &DataType, out: &mut Vec<String>) {
        match t {
            DataType::Named(n) => out.push(n.clone()),
            DataType::Array { elem, .. } => walk(elem, out),
            DataType::Elementary(_) => {}
        }
    }
    if let Ok(t) = data_type.parse::<DataType>() {
        walk(&t, out);
    }
}

/// Names a block refers to: types in its interface or variables, FCs and FBs it calls.
fn block_refs(b: &Block, out: &mut Vec<String>) {
    match &b.kind {
        BlockKind::Db(DataBlock::Global { vars }) => vars.iter().for_each(|v| type_refs(&v.data_type, out)),
        BlockKind::Db(DataBlock::OfType { udt, .. }) => out.push(udt.clone()),
        BlockKind::Db(DataBlock::Instance { fb, .. }) => out.push(fb.clone()),
        _ => {}
    }
    let Some(code) = b.code() else { return };
    for (_, v) in code.interface.all() {
        type_refs(&v.data_type, out);
    }
    type_refs(&code.interface.return_type, out);
    match &code.body {
        // Calls of FCs are written "Name"(...); quoted names that are not blocks are
        // dropped by the caller.
        Body::St(src) => {
            let mut rest = src.as_str();
            while let Some(start) = rest.find('"') {
                let after = &rest[start + 1..];
                let Some(end) = after.find('"') else { break };
                out.push(after[..end].to_string());
                rest = &after[end + 1..];
            }
        }
        Body::Lad(networks) => {
            for n in networks {
                n.walk(&mut |_, e| {
                    if let LadElem::Box(fb) = e
                        && let BoxKind::Call(c) = &fb.kind
                    {
                        out.push(c.clone());
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::example_project;

    #[test]
    fn adding_an_fb_takes_its_data_types() {
        let p = example_project();
        let mut lib = Library::new("Lib");
        let names = lib.add_from(&p, "Conveyor").unwrap();
        assert_eq!(names, vec!["Conveyor".to_string(), "MotorData".to_string()]);
        assert!(lib.contains("MotorData"));
        assert_eq!(lib.needs("Conveyor"), vec!["MotorData".to_string()]);
        assert_eq!(lib.used_by("MotorData"), vec!["Conveyor".to_string()]);
    }

    #[test]
    fn main_takes_called_blocks_but_not_global_dbs() {
        let p = example_project();
        let mut lib = Library::new("Lib");
        let names = lib.add_from(&p, "Main").unwrap();
        // The FB through its instance call is not a dependency; the FC called by name is.
        assert!(names.contains(&"Scale".to_string()), "{names:?}");
        assert!(!names.iter().any(|n| n == "Data" || n == "Conveyor_DB"), "{names:?}");
    }

    #[test]
    fn copy_into_a_project_adds_skips_and_reports_conflicts() {
        let p = example_project();
        let mut lib = Library::new("Lib");
        lib.add_from(&p, "Conveyor").unwrap();

        // Into an empty project: everything is added, and compiles to the same thing.
        let mut q = Project::new("Q", p.device);
        let plan = lib.copy_into(&mut q, "Conveyor", false).unwrap();
        assert_eq!(plan.add.len(), 2);
        assert_eq!(q.block_by_name("Conveyor").unwrap().kind, p.block_by_name("Conveyor").unwrap().kind);
        assert!(q.udt_by_name("MotorData").is_some());

        // Again: nothing to do.
        let plan = lib.copy_into(&mut q, "Conveyor", false).unwrap();
        assert!(plan.add.is_empty() && plan.conflicts.is_empty());
        assert_eq!(plan.same.len(), 2);

        // A changed data type conflicts, and is only replaced when asked.
        let id = q.udt_by_name("MotorData").unwrap().id;
        q.udt_mut(id).unwrap().members.clear();
        assert_eq!(lib.copy_into(&mut q, "Conveyor", false).unwrap_err(), vec!["MotorData".to_string()]);
        assert!(q.udt(id).unwrap().members.is_empty());
        lib.copy_into(&mut q, "Conveyor", true).unwrap();
        assert_eq!(q.udt(id).unwrap().members, p.udt_by_name("MotorData").unwrap().members);
    }

    #[test]
    fn library_files_round_trip() {
        let p = example_project();
        let mut lib = Library::new("Lib");
        lib.add_from(&p, "Main").unwrap();
        let dir = std::env::temp_dir().join(format!("pilib_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lib.pilib");
        lib.save(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), lib);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
