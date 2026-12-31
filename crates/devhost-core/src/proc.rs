//! Starting and stopping DevHost's background programs (Apache, PHP-FPM, MySQL, Mailpit).
//!
//! Each program runs detached from DevHost, with its process id saved in
//! `run/<name>.pid`. That way the command line and the app see the same state,
//! and sites keep running if the terminal that started them is closed.

use crate::paths::Paths;
use crate::runtime::Runner;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

/// Children started by this process. Keeping the handle lets us notice (and clean up)
/// a program that crashed, instead of leaving a zombie that still looks alive.
static CHILDREN: Mutex<Option<HashMap<String, Child>>> = Mutex::new(None);

fn with_children<T>(f: impl FnOnce(&mut HashMap<String, Child>) -> T) -> T {
    let mut guard = CHILDREN.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// The pid file holds "<pid> <program file name>". Older files hold only the pid.
fn read_pid_file(paths: &Paths, name: &str) -> Option<(i32, Option<String>)> {
    let text = fs::read_to_string(paths.pid_file(name)).ok()?;
    let mut parts = text.split_whitespace();
    let pid = parts.next()?.parse().ok()?;
    Some((pid, parts.next().map(|s| s.to_string())))
}

fn read_pid(paths: &Paths, name: &str) -> Option<i32> {
    read_pid_file(paths, name).map(|(p, _)| p)
}

/// Is `pid` still the program we started? After a reboot the number can belong to anything,
/// and we must never stop an unrelated program.
fn is_ours(pid: i32, program: &Option<String>) -> bool {
    let Some(expected) = program else { return true };
    let Ok(out) = Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output() else {
        return true; // cannot tell; trust the pid file
    };
    let comm = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if comm.is_empty() {
        return true;
    }
    let base = comm.rsplit('/').next().unwrap_or(&comm);
    base == expected || expected.starts_with(base) || base.starts_with(expected.as_str())
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Is the named program running right now?
pub fn is_running(paths: &Paths, name: &str) -> bool {
    // Reap our own finished children first.
    let exited = with_children(|m| match m.get_mut(name) {
        Some(child) => matches!(child.try_wait(), Ok(Some(_))),
        None => false,
    });
    if exited {
        with_children(|m| m.remove(name));
        let _ = fs::remove_file(paths.pid_file(name));
        return false;
    }
    match read_pid_file(paths, name) {
        Some((pid, prog)) if alive(pid) && is_ours(pid, &prog) => true,
        Some(_) => {
            let _ = fs::remove_file(paths.pid_file(name));
            false
        }
        None => false,
    }
}

/// Start a program in the background unless it is already running.
pub fn start(
    r: &Runner,
    paths: &Paths,
    name: &str,
    program: &Path,
    args: &[String],
    env: &[(String, String)],
) -> Result<()> {
    if r.dry_run {
        println!("$ (background) {} {}", program.display(), args.join(" "));
        return Ok(());
    }
    if is_running(paths, name) {
        return Ok(());
    }
    if !program.exists() {
        bail!("{} is not installed yet", program.display());
    }
    fs::create_dir_all(paths.run_dir())?;
    fs::create_dir_all(paths.logs_dir())?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.log_file(name))
        .with_context(|| format!("could not open the {name} log"))?;
    let child = Command::new(program)
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        // Its own process group, so closing the terminal does not stop it.
        .process_group(0)
        .spawn()
        .with_context(|| format!("could not start {name}"))?;
    let file_name = program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    fs::write(paths.pid_file(name), format!("{} {}", child.id(), file_name))?;
    with_children(|m| m.insert(name.to_string(), child));
    Ok(())
}

/// Stop a program: ask nicely, then force it if it does not leave (MySQL gets 90 seconds).
/// The search engines run through a start script, so they are stopped as a group and given time.
fn is_search(name: &str) -> bool {
    matches!(name, "search" | "search7" | "opensearch" | "opensearch3")
}

pub fn stop(r: &Runner, paths: &Paths, name: &str) -> Result<()> {
    if r.dry_run {
        println!("$ (stop) {name}");
        return Ok(());
    }
    let Some((pid, prog)) = read_pid_file(paths, name) else { return Ok(()) };
    if alive(pid) && is_ours(pid, &prog) {
        // The search engine is started through a shell script: stop the whole group so Java gets the signal.
        let target = if is_search(name) { -pid } else { pid };
        // SAFETY: plain signal to a process we started.
        unsafe { libc::kill(target, libc::SIGTERM) };
        // A database needs time to write everything to disk. Never force it early.
        let secs = match name {
            n if n.starts_with("mysql") => 90,
            n if is_search(n) => 30,
            _ => 8,
        };
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline && is_running(paths, name) {
            thread::sleep(Duration::from_millis(100));
        }
        if is_running(paths, name) {
            unsafe { libc::kill(target, libc::SIGKILL) };
            thread::sleep(Duration::from_millis(200));
        }
    }
    with_children(|m| {
        if let Some(mut c) = m.remove(name) {
            let _ = c.wait();
        }
    });
    let _ = fs::remove_file(paths.pid_file(name));
    Ok(())
}

/// Ask a running PHP-FPM to reload its settings without dropping requests (SIGUSR2).
pub fn reload_graceful(paths: &Paths, name: &str) {
    if is_running(paths, name) {
        let Some(pid) = read_pid(paths, name) else { return };
        // SAFETY: plain signal.
        unsafe { libc::kill(pid, libc::SIGUSR2) };
    }
}

/// Wait until `ready` is true, or fail with `what` after `secs`.
pub fn wait_until(r: &Runner, what: &str, secs: u64, mut ready: impl FnMut() -> bool) -> Result<()> {
    if r.dry_run {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if ready() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(250));
    }
    bail!("{what} did not start in time. See the log in ~/devhost/logs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_detects_run_and_stop() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_path_buf());
        let r = Runner::new(false);
        let sleep = Path::new("/bin/sleep");
        if !sleep.exists() {
            return;
        }
        assert!(!is_running(&paths, "t-sleep"));
        start(&r, &paths, "t-sleep", sleep, &["30".to_string()], &[]).unwrap();
        assert!(is_running(&paths, "t-sleep"));
        // starting again does nothing
        start(&r, &paths, "t-sleep", sleep, &["30".to_string()], &[]).unwrap();
        stop(&r, &paths, "t-sleep").unwrap();
        assert!(!is_running(&paths, "t-sleep"));
        assert!(!paths.pid_file("t-sleep").exists());
    }

    #[test]
    fn crashed_program_is_not_reported_running() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_path_buf());
        let r = Runner::new(false);
        let truth = Path::new("/bin/true");
        if !truth.exists() {
            return;
        }
        start(&r, &paths, "t-true", truth, &[], &[]).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(!is_running(&paths, "t-true"));
    }
}

/// Ask a running Apache to load its new site list without dropping requests (SIGUSR1).
pub fn reload_graceful_apache(paths: &Paths, name: &str) {
    if is_running(paths, name) {
        let Some(pid) = read_pid(paths, name) else { return };
        // SAFETY: plain signal.
        unsafe { libc::kill(pid, libc::SIGUSR1) };
    }
}
