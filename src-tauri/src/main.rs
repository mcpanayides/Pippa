//! Pippa: Politely Installs Program Patches, After asking.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod schedule;
mod tidy;
mod winget;

use schedule::Schedule;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;
use winget::{Outcome, Problem, Update};

const REPO: &str = "https://github.com/mcpanayides/Pippa";
const SCHEDULED: &str = "--scheduled";
const APP_INSTALLER: &str = "ms-windows-store://pdp/?productid=9NBLGGH4NNS1";

#[derive(Clone, Copy, PartialEq, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
enum Step {
    Ready,
    Waiting,
    Installing,
    Installed,
    Restart,
    Failed,
}

#[derive(Clone, Serialize)]
struct Row {
    #[serde(flatten)]
    update: Update,
    picked: bool,
    caution: Option<&'static str>,
    step: Step,
    /// What is happening, or what went wrong.
    detail: String,
}

#[derive(Clone, Copy, PartialEq, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
enum Busy {
    No,
    Checking,
    Installing,
}

/// How the last scheduled round went, for whoever opens Pippa next.
#[derive(Clone, Serialize, Deserialize)]
struct Last {
    /// Seconds since 1970.
    at: u64,
    updated: usize,
    failed: usize,
    problem: String,
}

#[derive(Clone, Serialize)]
struct State {
    version: &'static str,
    busy: Busy,
    rows: Vec<Row>,
    /// winget is not on this PC.
    missing: bool,
    problem: String,
    /// Finish the app being installed, then stop.
    stopping: bool,
    /// The window was asked to close during an installation.
    closing: bool,
    /// A newer Pippa, and how far its download is.
    newer: Option<String>,
    renewing: Option<u8>,
    /// Run without being installed: a newer Pippa is then fetched from the website.
    portable: bool,
    schedule: Schedule,
    last: Option<Last>,
}

struct Pippa {
    state: Mutex<State>,
    exe: PathBuf,
    data: PathBuf,
    tidy: tidy::Tidy,
    notify: Box<dyn Fn(&State) + Send + Sync>,
}

impl Pippa {
    fn new(exe: PathBuf, data: PathBuf, temp: PathBuf, portable: bool, notify: Box<dyn Fn(&State) + Send + Sync>) -> Self {
        let _ = std::fs::create_dir_all(&data);
        let state = State {
            version: env!("CARGO_PKG_VERSION"),
            busy: Busy::No,
            rows: vec![],
            missing: false,
            problem: String::new(),
            stopping: false,
            closing: false,
            newer: None,
            renewing: None,
            portable,
            schedule: read(&data.join("schedule.json")).unwrap_or_default(),
            last: read(&data.join("last.json")),
        };
        Self { state: Mutex::new(state), exe, tidy: tidy::Tidy::new(temp, &data), data, notify }
    }

    fn change<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let (out, now) = {
            let mut s = self.state.lock().unwrap();
            let out = f(&mut s);
            (out, s.clone())
        };
        (self.notify)(&now);
        out
    }

    fn output(&self) -> PathBuf {
        self.data.join("winget-output.txt")
    }

    fn log(&self, text: &str) {
        let path = self.data.join("pippa.log");
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
            let _ = std::fs::rename(&path, self.data.join("pippa.old.log"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{} {text}", utc(now()));
        }
    }

    /// Removes downloads that are no longer needed, unless winget is still busy with one, which happens
    /// when Pippa was closed in the middle of an installation.
    fn clean_up(&self) {
        let _ = std::fs::remove_file(self.output());
        if !winget::running() {
            self.tidy.sweep();
        }
    }

    /// Ticks the person changed themselves, by app. Everything else follows the default.
    fn picks(&self) -> BTreeMap<String, bool> {
        read(&self.data.join("picks.json")).unwrap_or_default()
    }

    fn pick(&self, ids: &[String], on: bool) {
        let mut picks = self.picks();
        for id in ids {
            picks.insert(id.clone(), on);
        }
        let _ = write(&self.data.join("picks.json"), &picks);
        self.change(|s| s.rows.iter_mut().filter(|r| ids.contains(&r.update.id)).for_each(|r| r.picked = on));
    }

    /// False if something is already going on.
    fn begin(&self, what: Busy) -> bool {
        self.change(|s| {
            let free = s.busy == Busy::No && s.renewing.is_none();
            if free {
                s.busy = what;
                s.problem.clear();
            }
            free
        })
    }

    fn check(&self) {
        if !self.begin(Busy::Checking) {
            return;
        }
        self.clean_up();
        let found = winget::list(&self.exe, &self.output());
        self.clean_up();
        let picks = self.picks();
        self.change(|s| {
            s.busy = Busy::No;
            s.missing = matches!(found, Err(Problem::Missing));
            match found {
                Ok(list) => s.rows = list.into_iter().map(|u| row(u, &picks)).collect(),
                Err(Problem::Missing) => s.rows.clear(),
                Err(Problem::Other(e)) => s.problem = e,
            }
        });
    }

    /// Installs the ticked updates, one after another.
    fn install(&self) {
        if !self.begin(Busy::Installing) {
            return;
        }
        let _awake = Awake::new();
        let queue: Vec<Update> = self.change(|s| {
            s.stopping = false;
            let wanted = |r: &&mut Row| r.picked && matches!(r.step, Step::Ready | Step::Failed);
            s.rows.iter_mut().filter(wanted).map(|r| { r.step = Step::Waiting; r.detail.clear(); r.update.clone() }).collect()
        });
        for u in queue {
            if self.state.lock().unwrap().stopping {
                break;
            }
            self.set(&u.id, Step::Installing, String::new());
            let mut shown = String::new();
            // Written down first, so that the download is found again even if Pippa or the PC stops halfway.
            let before = self.tidy.folders();
            self.tidy.remember([format!("{}.{}", u.id, u.to)]);
            let r = winget::install(&self.exe, &u, &self.output(), |text| {
                let line = winget::last_line(text);
                if line != shown {
                    shown = line.clone();
                    self.set(&u.id, Step::Installing, line);
                }
            });
            let said = std::fs::read(self.output()).unwrap_or_default();
            self.tidy.remember_new(&before, &u.id, &String::from_utf8_lossy(&said));
            self.clean_up();
            let (step, detail) = match r {
                Ok(Outcome::Installed) => (Step::Installed, String::new()),
                Ok(Outcome::Restart) => (Step::Restart, String::new()),
                Ok(Outcome::Failed(e)) | Err(Problem::Other(e)) => (Step::Failed, e),
                Err(Problem::Missing) => (Step::Failed, "Windows' App Installer has gone missing.".into()),
            };
            self.log(&format!("{} {} -> {}: {:?} {}", u.id, u.from, u.to, step, detail));
            self.set(&u.id, step, detail);
        }
        self.change(|s| {
            s.rows.iter_mut().filter(|r| r.step == Step::Waiting).for_each(|r| r.step = Step::Ready);
            s.busy = Busy::No;
            s.stopping = false;
        });
    }

    /// The round Windows starts at a chosen time: look, install what is ticked, and leave a note.
    fn scheduled(&self) {
        let _awake = Awake::new();
        self.log("A scheduled round");
        self.check();
        self.install();
        let s = self.state.lock().unwrap().clone();
        let count = |step| s.rows.iter().filter(|r| r.step == step).count();
        let problem = if s.missing { "Windows' App Installer isn't on this PC.".into() } else { s.problem };
        if !problem.is_empty() {
            self.log(&problem);
        }
        let last = Last { at: now(), updated: count(Step::Installed) + count(Step::Restart), failed: count(Step::Failed), problem };
        let _ = write(&self.data.join("last.json"), &last);
        self.change(|s| s.last = Some(last));
    }

    fn set(&self, id: &str, step: Step, detail: String) {
        self.change(|s| {
            if let Some(r) = s.rows.iter_mut().find(|r| r.update.id == id) {
                r.step = step;
                r.detail = detail;
            }
        });
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn write(path: &Path, what: &impl Serialize) -> std::io::Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(what)?)
}

/// Keeps the PC from falling asleep halfway through an installation, for as long as it exists.
/// Windows ties this to the thread, so it must end on the one it began on.
struct Awake;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
}

impl Awake {
    fn new() -> Self {
        #[cfg(windows)]
        // SAFETY: takes a plain number and only changes this thread's power request.
        unsafe { SetThreadExecutionState(0x8000_0001) };
        Self
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: as above.
        unsafe { SetThreadExecutionState(0x8000_0000) };
    }
}

fn row(update: Update, picks: &BTreeMap<String, bool>) -> Row {
    let caution = winget::caution(&update.id);
    Row { picked: picks.get(&update.id).copied().unwrap_or(caution.is_none()), caution, step: Step::Ready, detail: String::new(), update }
}

/// Seconds since 1970 as a date and time, in UTC.
fn utc(secs: u64) -> String {
    let (days, s) = ((secs / 86400) as i64 + 719_468, secs % 86400);
    let era = days / 146_097;
    let doe = days % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{:02} {:02}:{:02}:{:02} UTC", doy - (153 * mp + 2) / 5 + 1, s / 3600, s / 60 % 60, s % 60)
}

type Shared<'a> = tauri::State<'a, Arc<Pippa>>;

#[tauri::command]
fn state(p: Shared) -> State {
    p.state.lock().unwrap().clone()
}

#[tauri::command]
fn check(p: Shared) {
    let p = p.inner().clone();
    std::thread::spawn(move || p.check());
}

#[tauri::command]
fn install(p: Shared, app: AppHandle) {
    let p = p.inner().clone();
    std::thread::spawn(move || {
        p.install();
        if p.state.lock().unwrap().closing {
            app.exit(0);
        }
    });
}

#[tauri::command]
fn pick(p: Shared, ids: Vec<String>, on: bool) {
    p.pick(&ids, on);
}

#[tauri::command]
fn stop(p: Shared) {
    p.change(|s| s.stopping = s.busy == Busy::Installing);
}

#[tauri::command]
fn open(p: Shared, app: AppHandle, what: &str) {
    let _ = match what {
        "winget" => app.opener().open_url(APP_INSTALLER, None::<&str>),
        "website" => app.opener().open_url(REPO, None::<&str>),
        "release" => app.opener().open_url(format!("{REPO}/releases/latest"), None::<&str>),
        "log" => app.opener().open_path(p.data.to_string_lossy(), None::<&str>),
        _ => Ok(()),
    };
}

#[tauri::command(async)]
fn plan(p: Shared, schedule: Schedule) -> Result<(), String> {
    schedule.check()?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    schedule.apply(&schedule::task_name(), &exe, &p.data)?;
    write(&p.data.join("schedule.json"), &schedule).map_err(|e| e.to_string())?;
    p.change(|s| s.schedule = schedule);
    Ok(())
}

/// The note about the last scheduled round has been read.
#[tauri::command]
fn seen(p: Shared) {
    let _ = std::fs::remove_file(p.data.join("last.json"));
    p.change(|s| s.last = None);
}

/// Runs a scheduled round. Pippa closes afterwards, unless someone has opened her window by then.
fn run_scheduled(app: AppHandle, close: bool) {
    let p = app.state::<Arc<Pippa>>().inner().clone();
    std::thread::spawn(move || {
        p.scheduled();
        let hidden = app.get_webview_window("main").is_none_or(|w| w.is_minimized().unwrap_or(false));
        if p.state.lock().unwrap().closing || (close && hidden) {
            app.exit(0);
        }
    });
}

/// Asks GitHub whether there is a newer Pippa. Only ever says so; it installs when told to.
async fn look_for_newer(app: AppHandle) {
    let Ok(updater) = app.updater() else { return };
    if let Ok(Some(u)) = updater.check().await {
        app.state::<Arc<Pippa>>().change(|s| s.newer = Some(u.version.clone()));
    }
}

#[tauri::command]
async fn renew(app: AppHandle) {
    let p = app.state::<Arc<Pippa>>().inner().clone();
    // Never while something is being installed: updating Pippa closes her.
    let free = p.change(|s| {
        let free = s.busy == Busy::No && s.renewing.is_none() && !s.portable;
        if free {
            s.renewing = Some(0);
            s.problem.clear();
        }
        free
    });
    if !free {
        return;
    }
    let work = async {
        let u = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
        let u = u.ok_or("There is no newer version any more.")?;
        let mut got = 0u64;
        let step = |n: usize, total: Option<u64>| {
            got += n as u64;
            let part = total.filter(|t| *t > 0).map_or(0, |t| (got * 100 / t).min(100) as u8);
            if p.state.lock().unwrap().renewing != Some(part) {
                p.change(|s| s.renewing = Some(part));
            }
        };
        // The plugin checks the signature against the key built into this copy, and refuses anything else.
        u.download_and_install(step, || {}).await.map_err(|e| e.to_string())
    };
    let done: Result<(), String> = work.await;
    match done {
        Ok(()) => app.restart(),
        Err(e) => p.change(|s| {
            s.renewing = None;
            s.problem = format!("Pippa could not update herself: {e}");
        }),
    }
}

/// The installer leaves its uninstaller next to the program.
fn is_portable(exe: &Path) -> bool {
    !exe.with_file_name("uninstall.exe").exists()
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.iter().any(|a| a == SCHEDULED) {
                // She is open already, so she does it there, without getting in the way.
                if app.state::<Arc<Pippa>>().state.lock().unwrap().busy == Busy::No {
                    run_scheduled(app.clone(), false);
                }
                return;
            }
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let h = app.handle().clone();
            let h2 = h.clone();
            let portable = is_portable(&std::env::current_exe()?);
            let data = app.path().app_local_data_dir()?;
            let p = Arc::new(Pippa::new(winget::exe(), data, std::env::temp_dir(), portable, Box::new(move |s| {
                let _ = h.emit("state", s);
            })));
            app.manage(p.clone());
            let w = app.get_webview_window("main").ok_or("no window")?;
            if std::env::args().any(|a| a == SCHEDULED) {
                // On the taskbar, so she can be seen and stopped, but not in the way.
                w.minimize()?;
                w.show()?;
                run_scheduled(h2, true);
            } else {
                w.show()?;
                w.set_focus()?;
                std::thread::spawn(move || {
                    // Pippa may have been moved, or Windows may have lost the schedule.
                    let s = p.state.lock().unwrap().schedule.clone();
                    if let (true, Ok(exe)) = (s.on, std::env::current_exe()) {
                        let _ = s.apply(&schedule::task_name(), &exe, &p.data);
                    }
                    p.check();
                });
            }
            let h = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                std::thread::sleep(Duration::from_secs(2));
                look_for_newer(h).await;
            });
            Ok(())
        })
        .on_window_event(|w, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                let p = w.state::<Arc<Pippa>>();
                // The first try finishes the app being installed. The second closes at once; winget still finishes.
                let wait = p.change(|s| {
                    let wait = s.busy == Busy::Installing && !s.closing;
                    if wait {
                        s.closing = true;
                        s.stopping = true;
                    }
                    wait
                });
                if wait {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![state, check, install, pick, stop, open, renew, plan, seen])
        .run(tauri::generate_context!())
        .expect("Pippa could not start");
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A pretend winget: a batch file that lists four apps and "installs" them with different endings.
    fn pretend(name: &str, script: &str) -> Pippa {
        let dir = std::env::temp_dir().join(format!("pippa-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("winget.cmd");
        std::fs::write(&exe, script.replace('\n', "\r\n")).unwrap();
        Pippa::new(exe, dir.join("data"), dir, true, Box::new(|_| {}))
    }

    const FOUR: &str = r#"@echo off
echo %*>> "%~dp0calls.txt"
if "%2"=="--id" goto install
echo Name      Id             Version Available Source
echo --------------------------------------------------
echo Good      Test.Good      1.0     2.0       winget
echo Busy      Test.Busy      1.0     2.0       winget
echo Reboot    Test.Reboot    1.0     2.0       winget
echo Linux     Microsoft.WSL  1.0     2.0       winget
echo 4 upgrades available.
exit /b 0
:install
mkdir "%~dp0WinGet\%3.2.0"
echo x> "%~dp0WinGet\%3.2.0\setup.exe"
if "%3"=="Test.Busy" exit /b -1978334975
if "%3"=="Test.Reboot" exit /b -1978334967
exit /b 0
"#;

    fn steps(p: &Pippa) -> Vec<Step> {
        p.state.lock().unwrap().rows.iter().map(|r| r.step).collect()
    }

    #[test]
    fn installs_what_is_ticked_and_says_how_it_went() {
        let p = pretend("install", FOUR);
        p.check();
        {
            let s = p.state.lock().unwrap();
            assert_eq!(s.rows.iter().map(|r| r.picked).collect::<Vec<_>>(), [true, true, true, false]);
            assert!(s.rows[3].caution.is_some());
        }
        p.install();
        assert_eq!(steps(&p), [Step::Installed, Step::Failed, Step::Restart, Step::Ready]);
        assert_eq!(p.state.lock().unwrap().rows[1].detail, "It's in use. Close it, then try again.");
        let calls = std::fs::read_to_string(p.exe.with_file_name("calls.txt")).unwrap();
        assert!(!calls.contains("Microsoft.WSL"), "an unticked app was touched");
        assert!(calls.contains("--id Test.Good --exact --source winget"));
        assert!(p.tidy.folders().is_empty(), "downloads were left behind: {:?}", p.tidy.folders());
        assert!(!p.output().exists());
        // A second round only repeats what failed.
        p.install();
        let calls = std::fs::read_to_string(p.exe.with_file_name("calls.txt")).unwrap();
        assert_eq!((calls.matches("Test.Good").count(), calls.matches("Test.Busy").count()), (1, 2));
        assert!(std::fs::read_to_string(p.data.join("pippa.log")).unwrap().contains("Test.Busy 1.0 -> 2.0: Failed"));
    }

    #[test]
    fn a_scheduled_round_leaves_a_note() {
        let p = pretend("scheduled", FOUR);
        p.scheduled();
        let last: Last = read(&p.data.join("last.json")).unwrap();
        assert_eq!((last.updated, last.failed, last.problem.as_str()), (2, 1, ""));
        assert_eq!(steps(&p)[3], Step::Ready, "an app that needs care was updated");
    }

    #[test]
    fn remembers_ticks() {
        let p = pretend("ticks", FOUR);
        p.check();
        p.pick(&["Test.Good".into()], false);
        p.pick(&["Microsoft.WSL".into()], true);
        p.check();
        let picked: Vec<bool> = p.state.lock().unwrap().rows.iter().map(|r| r.picked).collect();
        assert_eq!(picked, [false, true, true, true]);
    }

    #[test]
    fn stops_after_the_app_it_is_on() {
        let p = Arc::new(pretend("stop", &FOUR.replace(":install", ":install\nping -n 3 127.0.0.1 >nul")));
        p.check();
        let q = p.clone();
        let t = std::thread::spawn(move || q.install());
        std::thread::sleep(Duration::from_millis(900));
        p.change(|s| s.stopping = true);
        t.join().unwrap();
        assert_eq!(steps(&p), [Step::Installed, Step::Ready, Step::Ready, Step::Ready]);
        assert_eq!(p.state.lock().unwrap().busy, Busy::No);
    }

    #[test]
    fn says_when_winget_is_missing_or_broken() {
        let mut p = pretend("missing", FOUR);
        p.exe = p.exe.with_file_name("not-there.exe");
        p.check();
        assert!(p.state.lock().unwrap().missing);
        let p = pretend("broken", "@echo off\necho Something odd happened\nexit /b 5\n");
        p.check();
        let s = p.state.lock().unwrap();
        assert!(s.problem.contains("Something odd happened") && !s.missing);
    }

    #[test]
    fn dates() {
        assert_eq!(utc(1_709_210_096), "2024-02-29 12:34:56 UTC");
    }
}
