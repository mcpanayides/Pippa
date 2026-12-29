//! Lets Windows' Task Scheduler open Pippa at the times someone picked, so she needn't run in the background.
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Schedule {
    pub on: bool,
    pub times: Vec<Time>,
    /// Wake the PC if it is asleep.
    pub wake: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Time {
    /// Monday first.
    pub days: [bool; 7],
    /// "20:00", in the PC's own time.
    pub at: String,
}

const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

impl Schedule {
    pub fn check(&self) -> Result<(), &'static str> {
        if !self.on {
            return Ok(());
        }
        if self.times.is_empty() || self.times.len() > 20 {
            return Err("Pick between 1 and 20 times.");
        }
        for t in &self.times {
            if !t.days.contains(&true) {
                return Err("Pick at least one day for every time.");
            }
            let b = t.at.as_bytes();
            let ok = b.len() == 5 && b[2] == b':' && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit()) && &t.at[..2] < "24" && &t.at[3..] < "60";
            if !ok {
                return Err("Pick a time of day.");
            }
        }
        Ok(())
    }

    /// The task as Windows wants it. It runs as this person, without extra rights, only while they are signed in.
    fn xml(&self, exe: &str) -> String {
        let exe = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let triggers: String = self
            .times
            .iter()
            .map(|t| {
                let days: String = DAYS.iter().zip(t.days).filter(|(_, on)| *on).map(|(d, _)| format!("<{d}/>")).collect();
                format!(
                    "<CalendarTrigger><StartBoundary>2026-01-01T{}:00</StartBoundary><ScheduleByWeek><DaysOfWeek>{days}</DaysOfWeek><WeeksInterval>1</WeeksInterval></ScheduleByWeek></CalendarTrigger>",
                    t.at
                )
            })
            .collect();
        format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Author>Pippa</Author><Description>Updates your apps at the times you chose in Pippa.</Description></RegistrationInfo>
<Triggers>{triggers}</Triggers>
<Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>true</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><RunOnlyIfNetworkAvailable>true</RunOnlyIfNetworkAvailable><WakeToRun>{}</WakeToRun><ExecutionTimeLimit>PT0S</ExecutionTimeLimit></Settings>
<Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--scheduled</Arguments></Exec></Actions>
</Task>"#,
            self.wake
        )
    }

    /// Hands the schedule to Windows, or takes it back when it is off.
    pub fn apply(&self, name: &str, exe: &Path, data: &Path) -> Result<(), String> {
        if !self.on {
            // Fails when there is nothing to delete, which is fine as long as nothing is there afterwards.
            let _ = schtasks(&["/delete", "/tn", name, "/f"]);
            return match schtasks(&["/query", "/tn", name]) {
                Ok(()) => Err("Windows would not remove the schedule.".into()),
                Err(_) => Ok(()),
            };
        }
        let file = data.join("schedule.xml");
        let utf16: Vec<u8> = std::iter::once(0xFEFF).chain(self.xml(&exe.to_string_lossy()).encode_utf16()).flat_map(u16::to_le_bytes).collect();
        std::fs::write(&file, utf16).map_err(|e| e.to_string())?;
        let done = schtasks(&["/create", "/tn", name, "/xml", &file.to_string_lossy(), "/f"]);
        let _ = std::fs::remove_file(file);
        done
    }
}

/// One for each person on the PC. The uninstaller removes it by the same name.
pub fn task_name() -> String {
    format!("Pippa {}", std::env::var("USERNAME").unwrap_or_default())
}

fn schtasks(args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new("schtasks");
    cmd.args(args);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // no console window
    let o = cmd.output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().into()) }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn time(days: [u8; 7], at: &str) -> Time {
        Time { days: days.map(|d| d == 1), at: at.into() }
    }

    #[test]
    fn refuses_nonsense() {
        let with = |times| Schedule { on: true, times, wake: false }.check().is_ok();
        assert!(with(vec![time([1, 1, 1, 1, 1, 0, 0], "20:00"), time([0, 0, 0, 0, 0, 1, 1], "03:00")]));
        assert!(!with(vec![]));
        assert!(!with(vec![time([0; 7], "20:00")]));
        for bad in ["24:00", "12:60", "8:00", "", "12:00<", "1é:0"] {
            assert!(!with(vec![time([1; 7], bad)]), "{bad}");
        }
    }

    #[test]
    fn windows_accepts_it_and_forgets_it() {
        let name = format!("Pippa test {}", std::process::id());
        let mut s = Schedule { on: true, times: vec![time([1, 1, 1, 1, 1, 0, 0], "20:00"), time([0, 0, 0, 0, 0, 1, 1], "03:00")], wake: true };
        s.apply(&name, Path::new(r"C:\Nowhere & é\pippa.exe"), &std::env::temp_dir()).unwrap();
        let o = Command::new("schtasks").args(["/query", "/tn", &name, "/xml"]).output().unwrap();
        s.on = false;
        s.apply(&name, Path::new(""), &std::env::temp_dir()).unwrap();
        let x = String::from_utf8_lossy(&o.stdout);
        for want in ["T20:00:00", "T03:00:00", "<Friday", "<Sunday", "<WakeToRun>true", "--scheduled", "Nowhere &amp;"] {
            assert!(x.contains(want), "{want} is missing from {x}");
        }
    }
}
