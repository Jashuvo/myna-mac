//! Sees to it that Myna is never gone without a word. A tiny shell waits, asleep, on a pipe from Myna. If Myna
//! goes down by a fault, it leaves one letter in the pipe on its way out, and the shell opens it again, which
//! then goes on with the recording. However Myna goes, Force Quit included, the shell first has a window that
//! was out of sight put back.
//!
//! While Myna starts, a second one, the minder, waits for the word that it is up. If that word never comes, it
//! opens Myna once more, and if that fails too, it says so in a message with a Copy Report button.
use crate::util::{data_dir, log, log_handle, now, VERSION};
use std::io::Write;
use std::os::fd::IntoRawFd;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::SeqCst};
use std::sync::Mutex;

static PIPE: AtomicI32 = AtomicI32::new(-1);
/// The log, open from the start, so that even a crash can leave a line in it.
static LAST_WORDS: AtomicI32 = AtomicI32::new(-1);
/// The start before this one never got to its end. This one leaves out what could have stopped it.
static PLAIN: AtomicBool = AtomicBool::new(false);
static MINDER: Mutex<Option<Child>> = Mutex::new(None);
static STAGE: Mutex<String> = Mutex::new(String::new());
/// How often it was opened again in the last week, for the report.
pub static REVIVED: AtomicU32 = AtomicU32::new(0);
const FAULTS: [i32; 6] = [4, 5, 6, 8, 10, 11];
const TEN_MINUTES: i64 = 600_000;
const WEEK: i64 = 7 * 86_400_000;

extern "C" {
    fn signal(what: i32, how: usize) -> usize;
    fn raise(what: i32) -> i32;
    fn write(to: i32, what: *const std::ffi::c_void, n: usize) -> isize;
}

/// Runs in the middle of a crash, so it may only do the very simplest things.
extern "C" fn going_down(what: i32) {
    unsafe {
        let p = PIPE.load(SeqCst);
        if p >= 0 {
            write(p, b"C".as_ptr().cast(), 1);
        }
        let l = LAST_WORDS.load(SeqCst);
        if l >= 0 {
            let mut t = *b"went down, signal 00\n";
            t[18] += (what / 10 % 10) as u8;
            t[19] += (what % 10) as u8;
            write(l, t.as_ptr().cast(), t.len());
        }
        // Then macOS deals with it as usual, crash report included.
        signal(what, 0);
        raise(what);
    }
}

/// Myna is being closed on purpose, so nothing that goes wrong from here on counts as a crash.
pub fn rest() {
    started();
    PIPE.store(-1, SeqCst);
}

fn starting() -> std::path::PathBuf {
    data_dir().join("starting")
}

/// The very first thing Myna does. Leaves a note on disk that the start is under way, and reads the one a
/// start before this may have left behind.
pub fn begin() {
    let path = std::env::current_exe().unwrap_or_default();
    let place = if path.starts_with("/Applications") { "Applications" } else if path.starts_with("/Volumes") { "another drive" } else if path.to_string_lossy().contains("AppTranslocation") { "a hidden copy macOS made" } else { "another folder" };
    log(&format!("---- Myna {VERSION} starting, from {place}"));
    if let Some(f) = log_handle() {
        LAST_WORDS.store(f.into_raw_fd(), SeqCst);
        for f in FAULTS {
            unsafe { signal(f, going_down as extern "C" fn(i32) as usize) };
        }
    }
    if let Ok(at) = std::fs::read_to_string(starting()) {
        PLAIN.store(true, SeqCst);
        *STAGE.lock().unwrap_or_else(|e| e.into_inner()) = at.trim().to_string();
        log(&format!("the last start stopped at: {}", at.trim()));
    }
    stage("the beginning");
    mind(&path);
}

/// $0: how long to wait. $1: Myna's own number. $2: the app. $3: the note on how far it came. $4: the log.
/// $5: "again" when this is already the second try.
const MINDER_SCRIPT: &str = r#"
IFS= read -r -t "$0" word && [ "$word" = ok ] && exit 0
sleep 1
if kill -0 "$1" 2>/dev/null; then how="It got stuck"; kill -9 "$1"; sleep 1; else how="It stopped"; fi
at=$(cat "$3" 2>/dev/null)
echo "$how while starting, at: ${at:-an unknown place}" >> "$4"
/usr/bin/pgrep -x Myna >/dev/null && exit 0
if [ "$5" != again ]; then exec /usr/bin/open "$2"; fi
said=$(/usr/bin/osascript -e 'on run a' -e 'set r to display alert "Myna Could Not Start" message (item 1 of a) buttons {"Close", "Copy Report"} default button "Copy Report"' -e 'return button returned of r' -e 'end run' "$how at “${at:-an unknown place}”, twice. Press Copy Report and paste it in a bug report, so that it can be fixed. It holds nothing you recorded." 2>/dev/null)
if [ "$said" = "Copy Report" ]; then { /usr/bin/sw_vers; /usr/bin/tail -n 80 "$4"; } | LC_ALL=en_US.UTF-8 /usr/bin/pbcopy; fi
"#;

/// Myna.app, when this runs from inside one.
pub fn bundle() -> Option<std::path::PathBuf> {
    let p = std::env::current_exe().ok()?;
    p.ancestors().nth(3).filter(|b| b.extension().is_some_and(|e| e == "app")).map(|b| b.to_path_buf())
}

fn mind(_program: &std::path::Path) {
    let Some(bundle) = bundle() else { return };
    let c = Command::new("/bin/bash")
        .args(["-c", MINDER_SCRIPT, "25", &std::process::id().to_string()])
        .args([&bundle, &starting(), &crate::util::log_file()])
        .arg(if PLAIN.load(SeqCst) { "again" } else { "first" })
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match c {
        Ok(c) => *MINDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(c),
        Err(e) => log(&format!("nobody to mind the start: {:?}", e.kind())),
    }
}

/// Notes how far the start has come, on disk, since a crash leaves no time for it.
pub fn stage(at: &str) {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(starting(), at);
    log(&format!("start: {at}"));
}

/// The start is over, and all is well.
pub fn started() {
    if let Some(mut c) = MINDER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        if let Some(mut p) = c.stdin.take() {
            let _ = p.write_all(b"ok\n");
        }
        crate::util::in_background("the minder", move || {
            let _ = c.wait();
        });
    }
    let _ = std::fs::remove_file(starting());
}

/// Where the last start stopped, when it did.
pub fn stopped_at() -> Option<String> {
    PLAIN.load(SeqCst).then(|| STAGE.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

fn notes() -> std::path::PathBuf {
    data_dir().join("restarts")
}

/// `revived`: this start is the shell's doing. False when it keeps crashing and should be left alone.
pub fn watch(revived: bool) -> bool {
    let Some(bundle) = bundle() else { return true };
    let t = now();
    let mut times: Vec<i64> = std::fs::read_to_string(notes()).unwrap_or_default().lines().filter_map(|l| l.parse().ok()).filter(|x| t - x < WEEK && *x <= t).collect();
    if revived {
        log("opened again after a crash");
        times.push(t);
        let _ = std::fs::create_dir_all(data_dir());
        let _ = std::fs::write(notes(), times.iter().map(|t| format!("{t}\n")).collect::<String>());
    }
    REVIVED.store(times.len() as u32, SeqCst);
    // Something that fails again and again is better left closed than opened for ever.
    let calm = times.iter().filter(|x| t - **x < TEN_MINUTES).count() < 3;
    if !calm {
        log("crashed three times in ten minutes, so it will not be opened by itself again");
    }
    // $0: the app. $1: the note about a window that is out of sight. $2: whether to open it again.
    // It waits in one tiny process, for a letter that only a crash leaves there or for the end of the pipe.
    let wait = r#"IFS= read -r x
case "$x$2" in *Cyes) /bin/sleep 1; exec /usr/bin/open "$0" --args --revived;; esac
if [ -e "$1" ]; then "$0/Contents/MacOS/Myna" --window-home || exec /usr/bin/open -g -n "$0" --args --window-home; fi"#;
    let child = Command::new("/bin/sh").args(["-c", wait]).arg(&bundle).arg(data_dir().join("window-away")).arg(if calm { "yes" } else { "no" }).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match child {
        Ok(mut c) => {
            if let Some(p) = c.stdin.take() {
                PIPE.store(p.into_raw_fd(), SeqCst);
            }
        }
        Err(e) => log(&format!("nobody to open Myna again after a crash: {:?}", e.kind())),
    }
    calm
}
