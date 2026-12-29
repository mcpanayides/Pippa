//! Leaves nothing behind. winget downloads each installer to its own folder in the temporary files, and often
//! forgets it there. Pippa removes the folders she caused, whether the update worked or not, and no others.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub struct Tidy {
    /// The folder for temporary files.
    temp: PathBuf,
    /// Remembers what is still to be removed, in case Pippa is closed or a file is still in use.
    list: PathBuf,
}

impl Tidy {
    pub fn new(temp: PathBuf, data: &Path) -> Self {
        Self { temp, list: data.join("to-remove.json") }
    }

    fn downloads(&self) -> PathBuf {
        self.temp.join("WinGet")
    }

    /// The names of winget's download folders right now.
    pub fn folders(&self) -> BTreeSet<String> {
        names(&self.downloads())
    }

    fn remembered(&self) -> BTreeSet<String> {
        std::fs::read_to_string(&self.list).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn save(&self, names: &BTreeSet<String>) {
        if names.is_empty() {
            let _ = std::fs::remove_file(&self.list);
        } else if let Ok(t) = serde_json::to_string(names) {
            let _ = std::fs::write(&self.list, t);
        }
    }

    pub fn remember(&self, more: impl IntoIterator<Item = String>) {
        let mut all = self.remembered();
        all.extend(more);
        self.save(&all);
    }

    /// Which new folders belong to this update. winget names every package it handles as "[Some.Id]", so apps
    /// that came along with this one are found too, and another winget at work on something else is left alone.
    pub fn remember_new(&self, before: &BTreeSet<String>, id: &str, said: &str) {
        let mut ids: Vec<String> = said.split('[').skip(1).filter_map(|p| p.split_once(']')).map(|(i, _)| i.to_lowercase() + ".").collect();
        ids.push(id.to_lowercase() + ".");
        self.remember(self.folders().into_iter().filter(|n| !before.contains(n) && ids.iter().any(|i| n.to_lowercase().starts_with(i))));
    }

    /// Removes what is on the list. Anything still in use stays on it for the next time.
    pub fn sweep(&self) {
        let dir = self.downloads();
        // Only names that are really in winget's folder count, so nothing outside it can ever be touched.
        let here = names(&dir);
        let mut left = BTreeSet::new();
        for name in self.remembered().into_iter().filter(|n| here.contains(n) && n != "cache") {
            left.extend(remove(&dir, &name));
        }
        self.save(&left);
        // Pippa's own updates: her installer can't remove itself while it runs.
        for name in names(&self.temp).iter().filter(|n| n.starts_with("Pippa-") && n.contains("-updater-")) {
            remove(&self.temp, name);
        }
    }
}

fn names(dir: &Path) -> BTreeSet<String> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).filter_map(|e| e.file_name().into_string().ok()).collect()
}

/// Gives back the name the folder still has, if it could not be removed.
fn remove(dir: &Path, name: &str) -> Option<String> {
    // Windows refuses to rename a folder that has a file in use, so an installer still at work never loses half its files.
    let gone = if name.ends_with(".removing") { name.to_owned() } else { format!("{name}.removing") };
    if gone != name && std::fs::rename(dir.join(name), dir.join(&gone)).is_err() {
        return Some(name.into());
    }
    std::fs::remove_dir_all(dir.join(&gone)).err().map(|_| gone)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn removes_only_its_own_and_waits_for_files_in_use() {
        let temp = std::env::temp_dir().join(format!("pippa-test-{}-tidy", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let make = |n: &str| {
            std::fs::create_dir_all(temp.join(n)).unwrap();
            std::fs::write(temp.join(n).join("setup.exe"), "x").unwrap();
        };
        let _ = ["WinGet/cache", "WinGet/Old.App.1.0", "Pippa-9.9.9-updater-abc", "Pippa-notes", "Precious"].map(make);
        let t = Tidy::new(temp.clone(), &temp);
        let before = t.folders();
        let _ = ["WinGet/My.App.2.0", "WinGet/Its.Helper.1.1", "WinGet/Someone.Else.3.0"].map(make);
        t.remember_new(&before, "My.App", "Found Helper [Its.Helper] Version 1.1");
        t.remember(["..\\Precious".into(), "cache".into()]);
        let busy = std::fs::OpenOptions::new().read(true).share_mode(1).open(temp.join("WinGet/My.App.2.0/setup.exe")).unwrap();
        t.sweep();
        assert_eq!(t.folders(), set(&["My.App.2.0", "Old.App.1.0", "Someone.Else.3.0", "cache"]));
        assert_eq!(names(&temp), set(&["Pippa-notes", "Precious", "WinGet"]));
        assert_eq!(t.remembered(), set(&["My.App.2.0"]));
        drop(busy);
        t.sweep();
        assert_eq!(t.folders(), set(&["Old.App.1.0", "Someone.Else.3.0", "cache"]));
        assert!(!t.list.exists());
        std::fs::remove_dir_all(temp).unwrap();
    }
}
