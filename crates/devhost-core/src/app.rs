//! Helpers used by the desktop app: things a terminal user does by hand, such
//! as picking a folder, opening a page or reading logs.

use crate::mysql::Db;
use crate::components::{self, ComponentStatus, Progress};
use crate::config::SUPPORTED_PHP;
use crate::engine;
use crate::paths::Paths;
use crate::proc;
use crate::runtime::Runner;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MAIL_URL: &str = "http://127.0.0.1:8025";

#[derive(Debug, Clone, Serialize, Default)]
pub struct Services {
    /// Apache is serving sites.
    pub web: bool,
    /// At least one PHP version is running.
    pub php: bool,
    pub db: bool,
    /// Each MySQL version: is it running.
    pub dbs: std::collections::BTreeMap<String, bool>,
    pub mail: bool,
    /// The mail catcher is switched on (it can be running or not).
    pub mail_enabled: bool,
    pub search: bool,
    /// The search engine is switched on (it can be running or not).
    pub search_enabled: bool,
    pub opensearch: bool,
    /// OpenSearch is switched on (it can be running or not).
    pub opensearch_enabled: bool,
    /// Every program DevHost needs has been downloaded.
    pub ready: bool,
    /// Each search engine (elasticsearch, elasticsearch7, opensearch, opensearch3): is it running?
    pub engines: std::collections::BTreeMap<String, bool>,
}

/// What the menu bar icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TrayState {
    /// Nothing is running: the plain white logo.
    Off,
    /// Everything that should be running is: green.
    Ok,
    /// Only some services are running: orange.
    Warning,
    /// The last start failed, or a site could not start: red.
    Error,
}

/// Decide the menu bar colour. `had_error` is set when the last start or stop failed.
pub fn tray_state(s: &Services, wants_php: bool, db_wanted: bool, had_error: bool) -> TrayState {
    if had_error {
        return TrayState::Error;
    }
    if !(s.web || s.php || s.db || s.mail || s.search || s.opensearch) {
        return TrayState::Off;
    }
    let all = s.web && (!wants_php || s.php) && (!db_wanted || s.db) && (!s.mail_enabled || s.mail) && (!s.search_enabled || s.search) && (!s.opensearch_enabled || s.opensearch);
    if all { TrayState::Ok } else { TrayState::Warning }
}

/// Current state from what is running on this Mac.
pub fn current_tray_state(paths: &Paths, had_error: bool) -> TrayState {
    let s = services(paths);
    let has_sites = crate::registry::Registry::load(paths).map(|r| !r.sites.is_empty()).unwrap_or(false);
    let db_wanted = crate::settings::Settings::load(paths).mysql_enabled;
    tray_state(&s, has_sites, db_wanted, had_error)
}

/// Apps started from Finder do not get the shell's PATH. DevHost mostly uses full paths,
/// but tools like `open`, `tar`, `curl` and `security` must be found.
pub fn fix_path() {
    let mut parts: Vec<String> = vec!["/usr/bin".into(), "/bin".into(), "/usr/sbin".into(), "/sbin".into(), "/usr/local/bin".into(), "/opt/homebrew/bin".into()];
    let current = std::env::var("PATH").unwrap_or_default();
    for p in current.split(':').filter(|p| !p.is_empty()) {
        if !parts.iter().any(|x| x == p) {
            parts.push(p.to_string());
        }
    }
    std::env::set_var("PATH", parts.join(":"));
}

/// Which background programs are running.
pub fn services(paths: &Paths) -> Services {
    let php = SUPPORTED_PHP.iter().any(|v| proc::is_running(paths, &format!("php-{v}")));
    Services {
        web: proc::is_running(paths, "apache"),
        php,
        db: {
            // "Database is up" means every version that the sites use is up.
            let reg = crate::registry::Registry::load(paths).unwrap_or_default();
            engine::used_dbs(&reg).into_iter().all(|v| proc::is_running(paths, v.proc()))
        },
        dbs: engine::running_dbs(paths),
        mail: proc::is_running(paths, "mailpit"),
        mail_enabled: engine::mail_enabled(paths),
        search: proc::is_running(paths, "search") || proc::is_running(paths, "search7"),
        search_enabled: engine::search_enabled(paths),
        opensearch: proc::is_running(paths, "opensearch") || proc::is_running(paths, "opensearch3"),
        opensearch_enabled: engine::opensearch_enabled(paths),
        ready: engine::is_ready(paths),
        engines: engine::running_engines(paths),
    }
}

/// Programs that can be downloaded, and whether each is installed.
pub fn component_list(paths: &Paths) -> Vec<ComponentStatus> {
    components::status(paths, SUPPORTED_PHP)
}

/// Current download, for the progress line.
pub fn download_progress() -> Option<Progress> {
    components::progress()
}

fn osascript(script: &str) -> Result<Option<String>> {
    let out = Command::new("osascript")
        .args(["-e", script])
        .output()
        .context("could not open the file dialog")?;
    if out.status.success() {
        return Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string()));
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("-128") {
        return Ok(None); // the person pressed Cancel
    }
    bail!("the file dialog failed: {}", err.trim())
}

/// Ask for a folder with the standard macOS dialog. `None` means Cancel.
pub fn choose_folder(prompt: &str) -> Result<Option<String>> {
    let prompt = prompt.replace('"', "");
    let got = osascript(&format!(r#"POSIX path of (choose folder with prompt "{prompt}")"#))?;
    Ok(got.map(|p| {
        let t = p.trim_end_matches('/');
        if t.is_empty() { "/".to_string() } else { t.to_string() }
    }))
}

/// Ask for a file with the standard macOS dialog. `None` means Cancel.
pub fn choose_file(prompt: &str) -> Result<Option<String>> {
    let prompt = prompt.replace('"', "");
    osascript(&format!(r#"POSIX path of (choose file with prompt "{prompt}")"#))
}

/// Ask where to save a file (the standard macOS "name and location" dialog). `None` means Cancel.
pub fn choose_save_file(prompt: &str, default_name: &str) -> Result<Option<String>> {
    let prompt = prompt.replace('"', "");
    let name = default_name.replace('"', "");
    osascript(&format!(r#"POSIX path of (choose file name with prompt "{prompt}" default name "{name}")"#))
}

/// A program that can browse the database, and whether it is installed.
#[derive(Debug, Clone, Serialize)]
pub struct DbTool {
    pub name: String,
    pub installed: bool,
}

const DB_TOOLS: [&str; 4] = ["Sequel Ace", "Sequel Pro", "TablePlus", "MySQL Workbench"];

pub fn db_tools() -> Vec<DbTool> {
    let home = std::env::var("HOME").unwrap_or_default();
    DB_TOOLS
        .iter()
        .map(|n| DbTool {
            name: n.to_string(),
            installed: Path::new(&format!("/Applications/{n}.app")).exists()
                || Path::new(&format!("{home}/Applications/{n}.app")).exists(),
        })
        .collect()
}

pub fn open_db_tool(name: &str) -> Result<()> {
    if !DB_TOOLS.contains(&name) {
        bail!("unknown program");
    }
    Command::new("open").args(["-a", name]).status().context("could not open the program")?;
    Ok(())
}

/// Open a web address in the default browser. Only http(s) is allowed.
pub fn open_web(url: &str) -> Result<()> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        bail!("only web addresses can be opened");
    }
    Command::new("open").arg(url).status().context("could not open the browser")?;
    Ok(())
}

pub fn open_path(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("{} does not exist", path.display());
    }
    Command::new("open").arg(path).status().context("could not open the folder")?;
    Ok(())
}

pub fn reveal(path: &Path) -> Result<()> {
    Command::new("open").arg("-R").arg(path).status().context("could not show the file in Finder")?;
    Ok(())
}

/// Open Terminal in the site's folder.
pub fn open_terminal(path: &Path) -> Result<()> {
    Command::new("open").args(["-a", "Terminal"]).arg(path).status().context("could not open Terminal")?;
    Ok(())
}

fn tail(path: &Path, lines: usize) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Recent output of the web server and PHP for a site.
pub fn site_logs(paths: &Paths, name: &str) -> Result<String> {
    let root = engine::site_root(paths, name)?;
    let cfg = engine::load_site(&root)?;
    let mut all = String::new();
    for (title, file) in [
        ("web server".to_string(), paths.apache_error_log(&engine::apache_settings(paths))),
        (format!("PHP {} errors", cfg.php), paths.log_file(&format!("php-{}-errors", cfg.php))),
        (format!("PHP {} server", cfg.php), paths.log_file(&format!("php-{}", cfg.php))),
        (format!("MySQL {}", cfg.mysql), crate::mysql::Db::parse(&cfg.mysql).unwrap_or(crate::mysql::Db::V84).error_log(paths)),
    ] {
        let t = tail(&file, 80);
        if !t.trim().is_empty() {
            all.push_str(&format!("── {title} ──\n{t}\n\n"));
        }
    }
    if all.is_empty() {
        return Ok("No log output yet. Start the site and load a page.".into());
    }
    Ok(all)
}

/// The window names a database on another version as "5.7:name"; a bare name is on 8.4.
pub fn db_key(key: &str) -> (Db, &str) {
    match key.split_once(':').and_then(|(v, name)| Db::parse(v).map(|v| (v, name))) {
        Some(found) => found,
        None => (Db::V84, key),
    }
}

/// Where database exports go: the Downloads folder.
pub fn export_path(db: &str) -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join("Downloads").join(format!("{db}.sql")))
}

/// Export a site's database to ~/Downloads and return the file.
pub fn export_db(paths: &Paths, r: &Runner, name: &str) -> Result<PathBuf> {
    let root = engine::site_root(paths, name)?;
    let cfg = engine::load_site(&root)?;
    let file = export_path(&cfg.db_name())?;
    engine::db_export(paths, r, &cfg, &file)?;
    Ok(file)
}

/// Export one database (by name) to ~/Downloads and return the file.
pub fn export_db_named(paths: &Paths, r: &Runner, db: &str) -> Result<PathBuf> {
    let file = export_path(db)?;
    let (v, db) = db_key(db);
    engine::db_export_from(paths, r, v, db, &file)?;
    Ok(file)
}

/// Export several databases into a new folder in ~/Downloads and return the folder.
pub fn export_dbs(paths: &Paths, r: &Runner, names: &[String]) -> Result<PathBuf> {
    if names.is_empty() {
        bail!("choose at least one database");
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let stamp = Command::new("date").arg("+%Y%m%d-%H%M%S").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "export".into());
    let dir = PathBuf::from(home).join("Downloads").join(format!("devhost-databases-{stamp}"));
    fs::create_dir_all(&dir)?;
    let mut failed = Vec::new();
    for (at, db) in names.iter().enumerate() {
        crate::components::copy_batch(at, names.len());
        let (v, name) = db_key(db);
        let file = if v == Db::V84 { format!("{name}.sql") } else { format!("{name}-mysql-{}.sql", v.id()) };
        if let Err(e) = engine::db_export_from(paths, r, v, name, &dir.join(file)) {
            failed.push(format!("{db}: {e:#}"));
        }
    }
    crate::components::copy_batch(0, 1);
    if !failed.is_empty() {
        bail!("{} of {} failed. {}", failed.len(), names.len(), failed.join("; "));
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_colours() {
        let on = Services { web: true, php: true, db: true, mail: true, mail_enabled: true, ready: true, ..Default::default() };
        assert_eq!(tray_state(&on, true, true, false), TrayState::Ok);
        assert_eq!(tray_state(&Services::default(), true, true, false), TrayState::Off);
        let partial = Services { web: true, php: true, db: false, mail: true, mail_enabled: true, ready: true, ..Default::default() };
        assert_eq!(tray_state(&partial, true, true, false), TrayState::Warning);
        // MySQL switched off on purpose does not make it a warning
        assert_eq!(tray_state(&partial, true, false, false), TrayState::Ok);
        // mail switched off on purpose
        let no_mail = Services { mail: false, mail_enabled: false, ..on.clone() };
        assert_eq!(tray_state(&no_mail, true, true, false), TrayState::Ok);
        // search engine switched on but not running: warning; running: ok; switched off: ignored
        let wants_search = Services { search_enabled: true, ..on.clone() };
        assert_eq!(tray_state(&wants_search, true, true, false), TrayState::Warning);
        let search_up = Services { search_enabled: true, search: true, ..on.clone() };
        assert_eq!(tray_state(&search_up, true, true, false), TrayState::Ok);
        assert_eq!(tray_state(&on, true, true, true), TrayState::Error);
        assert_eq!(tray_state(&Services::default(), true, true, true), TrayState::Error);
    }

    #[test]
    fn fix_path_keeps_existing_entries_once() {
        std::env::set_var("PATH", "/custom/bin:/usr/bin");
        fix_path();
        let p = std::env::var("PATH").unwrap();
        assert!(p.contains("/custom/bin"));
        assert_eq!(p.matches("/usr/bin").count(), 1);
    }

    #[test]
    fn open_web_rejects_other_schemes() {
        assert!(open_web("file:///etc/passwd").is_err());
        assert!(open_web("javascript:alert(1)").is_err());
    }

    #[test]
    fn nothing_runs_in_an_empty_home() {
        let dir = tempfile::tempdir().unwrap();
        let s = services(&Paths::new(dir.path().to_path_buf()));
        assert!(!s.web && !s.php && !s.db && !s.mail && !s.ready);
    }
}

/// The Apache error log in use, for the settings page.
pub fn apache_log_path(paths: &Paths) -> String {
    paths.apache_error_log(&engine::apache_settings(paths)).display().to_string()
}
