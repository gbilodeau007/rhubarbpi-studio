//! The projects opened or saved last, for Project ▸ Open Recent Project. The list is
//! kept beside the list of open libraries.

use std::path::{Path, PathBuf};

/// Most projects in the list.
pub const MAX_RECENT: usize = 10;

/// The recent projects, the latest first. Without a file nothing is stored.
#[derive(Default)]
pub struct Recent {
    paths: Vec<PathBuf>,
    file: Option<PathBuf>,
}

/// Whether two paths name the same file, as far as their text tells.
fn same(a: &Path, b: &Path) -> bool {
    // Windows and (as Macs are set up) macOS don't tell upper from lower case.
    if cfg!(any(windows, target_os = "macos")) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

impl Recent {
    /// The list of the last session, from the user's configuration folder.
    pub fn load() -> Recent {
        Recent::from_file(crate::library::config_file("recent.json"))
    }

    fn from_file(file: Option<PathBuf>) -> Recent {
        let mut r = Recent { paths: Vec::new(), file };
        r.refresh();
        r
    }

    /// Reads the list again: another window of the IDE may have changed it. A missing or
    /// damaged file leaves the list as it is.
    pub fn refresh(&mut self) {
        let text = self.file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        if let Some(mut paths) = text.and_then(|t| serde_json::from_str::<Vec<PathBuf>>(&t).ok()) {
            paths.truncate(MAX_RECENT);
            self.paths = paths;
        }
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Puts a project that was just opened or saved at the top.
    pub fn add(&mut self, path: &Path) {
        // The IDE may be started from another folder next time.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        // A name the list can't store would keep the whole list from being stored.
        if path.to_str().is_none() {
            return;
        }
        self.refresh();
        self.paths.retain(|p| !same(p, &path));
        self.paths.insert(0, path);
        self.paths.truncate(MAX_RECENT);
        self.store();
    }

    pub fn remove(&mut self, path: &Path) {
        self.refresh();
        self.paths.retain(|p| !same(p, path));
        self.store();
    }

    pub fn clear(&mut self) {
        self.paths.clear();
        self.store();
    }

    /// Losing the list is no reason to disturb the user: failures are ignored.
    fn store(&self) {
        let Some(file) = &self.file else { return };
        let Ok(text) = serde_json::to_string_pretty(&self.paths) else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Whole or not at all, also when two windows store at once.
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, file)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// A folder for the menu: the home folder as ~, and the middle of a long one left out.
pub fn short_folder(path: &Path, home: Option<&Path>) -> String {
    const MOST: usize = 44;
    let dir = path.parent().unwrap_or(Path::new(""));
    let text = match home.and_then(|h| dir.strip_prefix(h).ok()) {
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => dir.display().to_string(),
    };
    // Joining an empty path leaves a separator at the end.
    let text = if text.len() > 1 { text.trim_end_matches(['/', '\\']).to_string() } else { text };
    let n = text.chars().count();
    if n <= MOST {
        return text;
    }
    let (head, tail) = (12, MOST - 13);
    text.chars().take(head).chain(['…']).chain(text.chars().skip(n - tail)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("rhubarbpi-recent-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            Dir(d)
        }
        fn list(&self) -> Recent {
            // The folder doesn't exist yet the first time.
            Recent::from_file(Some(self.0.join("config").join("recent.json")))
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn latest_first_without_doubles_and_kept() {
        let d = Dir::new("order");
        let mut r = d.list();
        assert!(r.paths().is_empty());
        for i in 0..MAX_RECENT + 2 {
            r.add(&d.0.join(format!("p{i}.piproj")));
        }
        assert_eq!(r.paths().len(), MAX_RECENT);
        assert_eq!(r.paths()[0], d.0.join("p11.piproj"));
        r.add(&d.0.join("p5.piproj"));
        assert_eq!(r.paths()[0], d.0.join("p5.piproj"));
        assert_eq!(r.paths().iter().filter(|p| p.ends_with("p5.piproj")).count(), 1);
        assert_eq!(d.list().paths(), r.paths(), "the next session has the same list");
        r.remove(&d.0.join("p5.piproj"));
        assert!(!d.list().paths().contains(&d.0.join("p5.piproj")));
        r.clear();
        assert!(d.list().paths().is_empty());
        let left: Vec<_> = std::fs::read_dir(d.0.join("config")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["recent.json"], "no temporary file stays");
    }

    #[test]
    fn relative_paths_are_made_whole() {
        let d = Dir::new("relative");
        let mut r = d.list();
        r.add(Path::new("x.piproj"));
        assert_eq!(r.paths(), [std::env::current_dir().unwrap().join("x.piproj")]);
    }

    #[test]
    fn two_windows_share_the_list() {
        let d = Dir::new("windows");
        let (mut a, mut b) = (d.list(), d.list());
        a.add(&d.0.join("a.piproj"));
        b.add(&d.0.join("b.piproj"));
        a.refresh();
        assert_eq!(a.paths(), [d.0.join("b.piproj"), d.0.join("a.piproj")]);
    }

    #[test]
    fn damaged_file() {
        let d = Dir::new("damaged");
        let mut r = d.list();
        r.add(&d.0.join("a.piproj"));
        std::fs::write(d.0.join("config").join("recent.json"), "[\"cut o").unwrap();
        assert!(d.list().paths().is_empty());
        r.add(&d.0.join("b.piproj"));
        assert_eq!(d.list().paths().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn folders_in_the_menu() {
        let home = Some(Path::new("/home/me"));
        assert_eq!(short_folder(Path::new("/home/me/plc/a.piproj"), home), "~/plc");
        assert_eq!(short_folder(Path::new("/home/me/a.piproj"), home), "~");
        assert_eq!(short_folder(Path::new("/home/melissa/a.piproj"), home), "/home/melissa");
        assert_eq!(short_folder(Path::new("/a.piproj"), home), "/");
        let long = short_folder(&Path::new("/srv").join("é".repeat(90)).join("machines/a.piproj"), home);
        assert_eq!(long.chars().count(), 44);
        assert!(long.starts_with("/srv/é") && long.ends_with("é/machines"), "{long}");
    }
}
