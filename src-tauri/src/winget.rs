//! Talks to winget, Windows' own package manager.
use serde::Serialize;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Update {
    pub id: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub source: String,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Installed,
    /// Installed, but Windows needs a restart to finish.
    Restart,
    Failed(String),
}

/// What winget said, and the code it ended with.
pub struct Reply {
    pub code: u32,
    pub text: String,
}

pub enum Problem {
    /// winget itself is not on this PC.
    Missing,
    Other(String),
}

/// Runs winget without a window. Its output goes to a file, not a pipe, so that an installation
/// carries on undisturbed even if Pippa is closed. `tick` sees the output so far, about twice a second.
pub fn run(exe: &Path, args: &[&str], out: &Path, mut tick: impl FnMut(&str)) -> Result<Reply, Problem> {
    let other = |e: std::io::Error| Problem::Other(e.to_string());
    let file = File::create(out).map_err(other)?;
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stderr(file.try_clone().map_err(other)?).stdout(file);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // no console window
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Problem::Missing,
        _ => Problem::Other(e.to_string()),
    })?;
    let read = || String::from_utf8_lossy(&std::fs::read(out).unwrap_or_default()).into_owned();
    loop {
        if let Some(status) = child.try_wait().map_err(other)? {
            return Ok(Reply { code: status.code().unwrap_or(-1) as u32, text: read() });
        }
        tick(&read());
        std::thread::sleep(Duration::from_millis(400));
    }
}

const BAD_ARGUMENTS: u32 = 0x8A15_0002;

/// Every app that has an update waiting.
pub fn list(exe: &Path, out: &Path) -> Result<Vec<Update>, Problem> {
    let base = ["upgrade", "--include-unknown", "--accept-source-agreements", "--disable-interactivity"];
    let mut reply = run(exe, &[&base[..], &["--output-locale", "en-US"]].concat(), out, |_| {})?;
    if reply.code == BAD_ARGUMENTS {
        // Older versions of winget can't be asked for a language. The table is read the same way in any of them.
        reply = run(exe, &base, out, |_| {})?;
    }
    let found = parse(&reply.text);
    match reply.code {
        // "Nothing to update" and "nothing installed matches" are answers, not faults.
        0 | 0x8A15_002B | 0x8A15_0014 => Ok(found),
        _ if !found.is_empty() => Ok(found),
        code => Err(Problem::Other(explain(code, &reply.text))),
    }
}

/// Installs one update.
pub fn install(exe: &Path, u: &Update, out: &Path, tick: impl FnMut(&str)) -> Result<Outcome, Problem> {
    let args = [
        "upgrade", "--id", &u.id, "--exact", "--source", &u.source, "--include-unknown", "--silent",
        "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity",
    ];
    let r = run(exe, &args, out, tick)?;
    Ok(match r.code {
        0 => Outcome::Installed,
        0x8A15_0109 | 0x8A15_010B => Outcome::Restart,
        code => Outcome::Failed(explain(code, &r.text)),
    })
}

/// The last thing winget wrote that is worth showing. It draws spinners and progress bars, which are not.
pub fn last_line(text: &str) -> String {
    text.split(['\r', '\n'])
        .rev()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || ('\u{2580}'..='\u{259F}').contains(&c) || "-\\|/".contains(c)))
        .find(|l| l.chars().any(|c| c.is_alphanumeric()))
        .unwrap_or("")
        .chars()
        .take(160)
        .collect()
}

fn explain(code: u32, text: &str) -> String {
    match code {
        0x8A15_0008 => "The download failed. Check your internet connection, then try again.".into(),
        0x8A15_0011 => "The download didn't match its published fingerprint, so it was not installed. Try again in a day or two.".into(),
        0x8A15_002B | 0x8A15_004F => "Windows found no update that fits this PC.".into(),
        0x8A15_0101 | 0x8A15_0103 | 0x8A15_0111 => "It's in use. Close it, then try again.".into(),
        0x8A15_0102 => "Another installation is running. Wait for it to finish, then try again.".into(),
        0x8A15_0105 => "There isn't enough free space. Make some room, then try again.".into(),
        0x8A15_0107 => "It needs an internet connection. Connect, then try again.".into(),
        0x8A15_010A => "Restart your PC, then try again.".into(),
        0x8A15_010C => "You chose not to install it.".into(),
        0x8A15_010F => "Your organisation doesn't allow this update.".into(),
        0x8A15_0114 => "This app can't be updated this way. Update it from the app itself.".into(),
        _ => match last_line(text) {
            l if l.is_empty() => format!("It didn't work (code 0x{code:08X})."),
            l => format!("{l} (code 0x{code:08X})"),
        },
    }
}

/// The part of `s` between two display columns. Some characters, such as Chinese ones, take up two.
fn cut(s: &str, from: usize, to: usize) -> String {
    let mut at = 0;
    let mut o = String::new();
    for c in s.chars() {
        if at >= from && at < to {
            o.push(c);
        }
        at += c.width().unwrap_or(0);
    }
    o.trim().into()
}

fn blank_at(s: &str, col: usize) -> bool {
    let mut at = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if col >= at && col < at + w {
            return c == ' ';
        }
        at += w;
    }
    true
}

/// Reads winget's tables: a heading, a line of dashes, then rows. Nothing here depends on the language of the
/// heading. A column starts where the heading has the start of a word and every row has a space just before it.
pub fn parse(text: &str) -> Vec<Update> {
    // A spinner may sit in front of the heading, on the same line.
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end().rsplit('\r').next().unwrap_or("")).collect();
    let mut all: Vec<Update> = Vec::new();
    for (i, dashes) in lines.iter().enumerate() {
        if dashes.len() < 20 || !dashes.chars().all(|c| c == '-') {
            continue;
        }
        let Some(head) = lines[..i].iter().rev().find(|l| !l.trim().is_empty()) else { continue };
        let mut words = Vec::new();
        let (mut at, mut space) = (0, true);
        for c in head.chars() {
            if c != ' ' && space {
                words.push(at);
            }
            space = c == ' ';
            at += c.width().unwrap_or(0);
        }
        // Rows end at the first line too short to reach the last column, such as "3 upgrades available."
        let Some(&last) = words.last() else { continue };
        let rows: Vec<&str> =
            lines[i + 1..].iter().copied().filter(|l| !l.trim().is_empty()).take_while(|l| l.width() > last && !blank_at(l, last)).collect();
        words.retain(|&w| w == 0 || rows.iter().all(|r| blank_at(r, w - 1)));
        if words.len() != 5 {
            continue;
        }
        for r in rows {
            let part = |n: usize| cut(r, words[n], words.get(n + 1).copied().unwrap_or(usize::MAX));
            let u = Update { name: part(0), id: part(1), from: part(2), to: part(3), source: part(4) };
            // Shortened with "…", an id can't be used to install anything.
            if !u.id.is_empty() && !u.id.contains(['…', ' ']) && !all.iter().any(|x| x.id == u.id) {
                all.push(u);
            }
        }
    }
    all
}

/// Updates that do more than replace a program get a word of warning, and start unticked.
pub fn caution(id: &str) -> Option<&'static str> {
    let id = id.to_lowercase();
    let any = |list: &[&str]| list.iter().any(|p| id.starts_with(p));
    if id == "microsoft.wsl" {
        Some("Shuts down Linux on this PC while it updates.")
    } else if any(&["docker.", "redhat.podman", "suse.rancherdesktop"]) {
        Some("Stops your running containers.")
    } else if any(&["postgresql.", "oracle.mysql", "mariadb.", "mongodb.server", "microsoft.sqlserver", "redis."]) {
        Some("Restarts the database.")
    } else if any(&["oracle.virtualbox", "vmware."]) {
        Some("Close your virtual machines first.")
    } else {
        None
    }
}

/// Whether any winget is at work. If Windows won't say, assume so: tidying up can wait.
pub fn running() -> bool {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/fi", "imagename eq winget.exe", "/fo", "csv", "/nh"]);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd.output().map_or(true, |o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("winget.exe"))
}

pub fn exe() -> PathBuf {
    std::env::var_os("PIPPA_WINGET").map(PathBuf::from).unwrap_or_else(|| "winget".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGLISH: &str = "\r   - \r   \\ \rName               Id                  Version         Available     Source \r\n\
        ----------------------------------------------------------------------------\r\n\
        Example Player     Example.Player      1.0             2.0           winget\r\n\
        \r\n\
        Launcher           Some.Launcher       < 175.4.0.13459 175.4.0.13459 winget\r\n\
        Store App          XP89DCGQ3K6VLD      Unknown         3.1           msstore\r\n\
        3 upgrades available.\r\n\r\n";

    fn ids(t: &str) -> Vec<String> {
        parse(t).into_iter().map(|u| u.id).collect()
    }

    #[test]
    fn reads_the_table() {
        let u = parse(ENGLISH);
        assert_eq!(u.len(), 3);
        assert_eq!((u[1].name.as_str(), u[1].from.as_str(), u[1].to.as_str()), ("Launcher", "< 175.4.0.13459", "175.4.0.13459"));
        assert_eq!((u[2].from.as_str(), u[2].source.as_str()), ("Unknown", "msstore"));
    }

    #[test]
    fn reads_other_languages_and_wide_letters() {
        // The heading in German has a two-word column; Chinese letters take two columns each.
        let t = "Name            ID             Version Verfügbar Quelle\n\
                 -----------------------------------------------------\n\
                 微信 WeChat     Tencent.WeChat 3.9     4.0       winget\n\
                 Größe           Some.Tool      1       2         winget\n\
                 2 Aktualisierungen verfügbar.\n";
        assert_eq!(ids(t), ["Tencent.WeChat", "Some.Tool"]);
        assert_eq!(parse(t)[0].name, "微信 WeChat");
        let two = "Nom       ID        Version Disponible en Source\n----------------------------------------------\n\
                   Outil     Un.Outil  1.0.0.0 2.0.0.0.0.0.0 winget\nAutre     Un.Autre  1.0     2.0.0.0.0.0.0 winget\n";
        assert_eq!(ids(two), ["Un.Outil", "Un.Autre"]);
    }

    #[test]
    fn reads_a_second_table_and_skips_shortened_ids() {
        let t = format!("{ENGLISH}The following packages need to be named:\r\nName   Id           Version Available Source\r\n\
            --------------------------------------------\r\nChat   Some.Chat    1.0     1.1       winget\r\nLong   Some.Very.L… 1.0     1.1       winget\r\n");
        assert_eq!(ids(&t), ["Example.Player", "Some.Launcher", "XP89DCGQ3K6VLD", "Some.Chat"]);
    }

    #[test]
    fn nothing_to_update_is_empty() {
        assert!(parse("No installed package found matching input criteria.\r\n").is_empty());
        assert!(parse("").is_empty());
    }

    #[test]
    fn shows_words_not_spinners() {
        assert_eq!(last_line("Downloading https://x\r\n  ██████▒▒▒▒  12.0 MB / 50.0 MB\r   - \r   \\ \r"), "12.0 MB / 50.0 MB");
    }
}
