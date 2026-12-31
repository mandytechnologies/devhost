//! The programs DevHost runs (web server, PHP, database, mail catcher) and how
//! they are downloaded. Nothing is installed system-wide: everything lives in
//! `~/devhost/components`.

use crate::paths::Paths;
use crate::runtime::Runner;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// A downloadable program.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Component {
    Mailpit,
    Mysql,
    Mysql80,
    Mysql57,
    WpCli,
    /// Elasticsearch 8.
    Search,
    /// Elasticsearch 7.17.
    Search7,
    /// OpenSearch 2.19.
    OpenSearch,
    /// OpenSearch 3.
    OpenSearch3,
    /// PHP, by minor version such as "8.3" (both php-fpm and the php command).
    Php(String),
}

impl Component {
    pub fn id(&self) -> String {
        match self {
            Component::Mailpit => "mailpit".into(),
            Component::Mysql => "mysql".into(),
            Component::Mysql80 => "mysql80".into(),
            Component::Mysql57 => "mysql57".into(),
            Component::WpCli => "wp-cli".into(),
            Component::Search => "search".into(),
            Component::Search7 => "search7".into(),
            Component::OpenSearch => "opensearch".into(),
            Component::OpenSearch3 => "opensearch3".into(),
            Component::Php(v) => format!("php-{v}"),
        }
    }

    /// Parse an id such as "mysql" or "php-8.3".
    pub fn from_id(id: &str) -> Option<Component> {
        match id {
            "mailpit" => Some(Component::Mailpit),
            "mysql" => Some(Component::Mysql),
            "mysql80" => Some(Component::Mysql80),
            "mysql57" => Some(Component::Mysql57),
            "wp-cli" => Some(Component::WpCli),
            "search" => Some(Component::Search),
            "search7" => Some(Component::Search7),
            "opensearch" => Some(Component::OpenSearch),
            "opensearch3" => Some(Component::OpenSearch3),
            _ => id
                .strip_prefix("php-")
                .filter(|v| crate::config::SUPPORTED_PHP.contains(v))
                .map(|v| Component::Php(v.to_string())),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Component::Mailpit => "Mail catcher (Mailpit)".into(),
            Component::Mysql => "Database (MySQL 8.4)".into(),
            Component::Mysql80 => "Database (MySQL 8.0)".into(),
            Component::Mysql57 => "Database (MySQL 5.7)".into(),
            Component::WpCli => "WP-CLI".into(),
            Component::Search => "Elasticsearch 8".into(),
            Component::Search7 => "Elasticsearch 7".into(),
            Component::OpenSearch => "OpenSearch 2.19".into(),
            Component::OpenSearch3 => "OpenSearch 3".into(),
            Component::Php(v) => format!("PHP {v}"),
        }
    }

    pub fn dir(&self, paths: &Paths) -> PathBuf {
        paths.components_dir().join(self.id())
    }

    /// The file whose presence means "installed".
    pub fn main_binary(&self, paths: &Paths) -> PathBuf {
        let d = self.dir(paths);
        match self {
            Component::Mailpit => d.join("mailpit"),
            Component::Mysql | Component::Mysql80 | Component::Mysql57 => d.join("bin/mysqld"),
            Component::WpCli => d.join("wp-cli.phar"),
            Component::Search | Component::Search7 => d.join("bin/elasticsearch"),
            Component::OpenSearch | Component::OpenSearch3 => d.join("bin/opensearch"),
            Component::Php(_) => d.join("php-fpm"),
        }
    }

    pub fn installed(&self, paths: &Paths) -> bool {
        let main = self.main_binary(paths).exists();
        match self {
            Component::Php(_) => main && self.dir(paths).join("php").exists(),
            _ => main,
        }
    }

    pub fn version(&self, paths: &Paths) -> Option<String> {
        fs::read_to_string(self.dir(paths).join("VERSION"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Rough download size, for the "this will download about…" message.
    pub fn size_hint(&self) -> &'static str {
        match self {
            Component::Mailpit => "15 MB",
            Component::Mysql80 => "about 200 MB",
            Component::Mysql57 => "about 350 MB",
            Component::Mysql => "about 250 MB",
            Component::WpCli => "7 MB",
            Component::Search | Component::Search7 => "about 600 MB",
            Component::OpenSearch | Component::OpenSearch3 => "about 300 MB",
            Component::Php(_) => "30 MB",
        }
    }
}

/// Programs and binaries inside a component.
pub fn php_fpm_bin(paths: &Paths, minor: &str) -> PathBuf {
    Component::Php(minor.into()).dir(paths).join("php-fpm")
}
pub fn php_cli_bin(paths: &Paths, minor: &str) -> PathBuf {
    Component::Php(minor.into()).dir(paths).join("php")
}
pub fn mailpit_bin(paths: &Paths) -> PathBuf {
    Component::Mailpit.main_binary(paths)
}
pub fn mysql_bin(paths: &Paths, name: &str) -> PathBuf {
    Component::Mysql.dir(paths).join("bin").join(name)
}
/// The Java folder inside the OpenSearch component (macOS Java keeps its files in Contents/Home).
pub fn opensearch_java_home(component_dir: &Path) -> PathBuf {
    component_dir.join("jdk/Contents/Home")
}
pub fn wpcli_phar(paths: &Paths) -> PathBuf {
    Component::WpCli.main_binary(paths)
}

// ---------- status for the app ----------

#[derive(Debug, Clone, Serialize)]
pub struct ComponentStatus {
    pub id: String,
    pub label: String,
    pub installed: bool,
    pub version: Option<String>,
    pub size: String,
}

/// The programs every site needs, plus the default PHP.
pub fn base_set(default_php: &str) -> Vec<Component> {
    vec![
        Component::Php(default_php.into()),
        Component::Mysql,
        Component::Mailpit,
        Component::WpCli,
    ]
}

pub fn status(paths: &Paths, php_versions: &[&str]) -> Vec<ComponentStatus> {
    let mut list = vec![Component::Mysql];
    // The older MySQL versions are listed only once they are downloaded.
    list.extend([Component::Mysql80, Component::Mysql57].into_iter().filter(|c| c.installed(paths)));
    list.extend([Component::Mailpit, Component::WpCli]);
    list.extend(php_versions.iter().map(|v| Component::Php((*v).into())));
    list.iter()
        .map(|c| ComponentStatus {
            id: c.id(),
            label: c.label(),
            installed: c.installed(paths),
            version: c.version(paths),
            size: c.size_hint().to_string(),
        })
        .collect()
}

// ---------- download progress ----------

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub label: String,
    pub bytes: u64,
    /// 0 when the size is not known.
    pub total: u64,
    /// 0 to 100, when known.
    pub percent: Option<u8>,
    /// What is happening now, such as "Downloading openjdk".
    pub stage: String,
}

impl Progress {
    fn download(label: &str, bytes: u64, total: u64) -> Progress {
        let percent = (total > 0).then(|| ((bytes.saturating_mul(100)) / total).min(100) as u8);
        Progress { label: label.to_string(), bytes, total, percent, stage: String::new() }
    }
}

static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);

pub fn progress() -> Option<Progress> {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// ---------- database copy progress ----------

/// Which database of the batch is being copied: (position from 0, how many).
static BATCH: Mutex<(usize, usize)> = Mutex::new((0, 1));

pub fn copy_batch(index: usize, count: usize) {
    *BATCH.lock().unwrap_or_else(|e| e.into_inner()) = (index, count.max(1));
}

/// `done` is how far the current database is, from 0.0 to 1.0.
pub fn copy_progress(stage: &str, done: f64) {
    let (index, count) = *BATCH.lock().unwrap_or_else(|e| e.into_inner());
    let percent = (((index as f64 + done.clamp(0.0, 1.0)) / count as f64) * 100.0) as u8;
    let stage = if count > 1 { format!("{} of {count}: {stage}", index + 1) } else { stage.to_string() };
    set_progress(Some(Progress { label: "database".into(), bytes: 0, total: 0, percent: Some(percent.min(100)), stage }));
}

pub fn copy_progress_clear() {
    set_progress(None);
}

fn set_progress(p: Option<Progress>) {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

// ---------- platform and URLs ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Platform {
    pub mac: bool,
    pub arm: bool,
}

impl Platform {
    pub fn current() -> Self {
        Platform {
            mac: std::env::consts::OS == "macos",
            arm: std::env::consts::ARCH == "aarch64",
        }
    }
    fn php_os(&self) -> &'static str {
        if self.mac { "macos" } else { "linux" }
    }
    fn php_arch(&self) -> &'static str {
        if self.arm { "aarch64" } else { "x86_64" }
    }
    fn go_os(&self) -> &'static str {
        if self.mac { "darwin" } else { "linux" }
    }
    fn go_arch(&self) -> &'static str {
        if self.arm { "arm64" } else { "amd64" }
    }
}

const PHP_LIST_JSON: &str = "https://dl.static-php.dev/static-php-cli/bulk/?format=json";
const PHP_LIST_HTML: &str = "https://dl.static-php.dev/static-php-cli/bulk/";
const PHP_BASE: &str = "https://dl.static-php.dev/static-php-cli/bulk/";


pub fn mailpit_url(p: Platform) -> String {
    format!(
        "https://github.com/axllent/mailpit/releases/latest/download/mailpit-{}-{}.tar.gz",
        p.go_os(),
        p.go_arch()
    )
}

pub const WPCLI_URL: &str = "https://raw.githubusercontent.com/wp-cli/builds/gh-pages/phar/wp-cli.phar";

/// Find the newest `php-<minor>.<patch>-<kind>-<os>-<arch>.tar.gz` in a directory
/// listing (JSON or HTML; the file names are found either way).
pub fn pick_php_file(listing: &str, minor: &str, kind: &str, p: Platform) -> Option<String> {
    let suffix = format!("-{kind}-{}-{}.tar.gz", p.php_os(), p.php_arch());
    let prefix = format!("php-{minor}.");
    let mut best: Option<(u32, String)> = None;
    for token in listing.split(|c: char| !(c.is_ascii_alphanumeric() || "-._".contains(c))) {
        if !token.starts_with(&prefix) || !token.ends_with(&suffix) {
            continue;
        }
        let middle = &token[prefix.len()..token.len() - suffix.len()];
        if let Ok(patch) = middle.parse::<u32>() {
            if best.as_ref().map_or(true, |(b, _)| patch > *b) {
                best = Some((patch, token.to_string()));
            }
        }
    }
    best.map(|(_, name)| name)
}

/// Download links to try for the MySQL 8.4 macOS archive, newest first.
pub fn mysql_candidates(p: Platform) -> Vec<String> {
    let arch = if p.arm { "arm64" } else { "x86_64" };
    let mut out = Vec::new();
    for patch in (0..=25).rev() {
        for macos in ["15", "14", "13"] {
            let file = format!("mysql-8.4.{patch}-macos{macos}-{arch}.tar.gz");
            out.push(format!("https://cdn.mysql.com/Downloads/MySQL-8.4/{file}"));
            out.push(format!("https://cdn.mysql.com/archives/mysql-8.4/{file}"));
        }
    }
    out
}

/// Download links to try for MySQL 8.0 (no longer updated by Oracle), newest first.
pub fn mysql80_candidates(p: Platform) -> Vec<String> {
    let arch = if p.arm { "arm64" } else { "x86_64" };
    let mut out = Vec::new();
    for patch in (30..=46).rev() {
        for macos in ["15", "14", "13"] {
            let file = format!("mysql-8.0.{patch}-macos{macos}-{arch}.tar.gz");
            out.push(format!("https://cdn.mysql.com/Downloads/MySQL-8.0/{file}"));
            out.push(format!("https://cdn.mysql.com/archives/mysql-8.0/{file}"));
        }
    }
    out
}

/// MySQL 5.7.31 is the last 5.7 built for macOS, and only for Intel. Apple Silicon Macs
/// run it through Rosetta.
pub fn mysql57_candidates() -> Vec<String> {
    let file = "mysql-5.7.31-macos10.14-x86_64.tar.gz";
    vec![
        format!("https://cdn.mysql.com/archives/mysql-5.7/{file}"),
        format!("https://cdn.mysql.com/Downloads/MySQL-5.7/{file}"),
    ]
}

/// Download links to try for OpenSearch 2.19 (the line Magento 2.4.8 supports), newest first.
/// OpenSearch has no Mac build. DevHost uses the "min" Linux download, which holds only Java code
/// and no plugins that need Linux, and runs it with a Mac Java (see `java_for_opensearch_url`).
pub fn opensearch_candidates(p: Platform, major: &str) -> Vec<String> {
    let arch = if p.arm { "arm64" } else { "x64" };
    let versions: Vec<String> = if major == "3" {
        (0..=8u32).rev().flat_map(|minor| (0..=2u32).rev().map(move |patch| format!("3.{minor}.{patch}"))).collect()
    } else {
        (0..=15u32).rev().map(|patch| format!("2.19.{patch}")).collect()
    };
    versions
        .into_iter()
        .map(|v| format!("https://artifacts.opensearch.org/releases/core/opensearch/{v}/opensearch-min-{v}-linux-{arch}.tar.gz"))
        .collect()
}

/// The newest version of a search engine that can be downloaded now, like "8.19.24" or "2.19.5". None if the
/// download site cannot be reached.
pub fn newest_search_version(c: &Component) -> Option<String> {
    let p = Platform::current();
    let (urls, prefix, cut) = match c {
        Component::Search => (search_candidates(p, "8"), "elasticsearch-", "-darwin"),
        Component::Search7 => (search_candidates(p, "7"), "elasticsearch-", "-darwin"),
        Component::OpenSearch => (opensearch_candidates(p, "2"), "opensearch-min-", "-linux"),
        Component::OpenSearch3 => (opensearch_candidates(p, "3"), "opensearch-min-", "-linux"),
        _ => return None,
    };
    let url = urls.into_iter().find(|u| curl_ok(u, true))?;
    let file = url.rsplit('/').next()?.trim_end_matches(".tar.gz");
    Some(file.trim_start_matches(prefix).split(cut).next()?.to_string())
}

/// Is version `latest` newer than `installed`? Compares the numbers part by part ("8.19.9" < "8.19.10").
pub fn is_newer(latest: &str, installed: &str) -> bool {
    let parse = |v: &str| v.split('.').map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parse(latest) > parse(installed)
}

/// A Java 21 for the Mac (Temurin), which OpenSearch 2.19 runs on.
pub fn java_for_opensearch_url(p: Platform) -> String {
    let arch = if p.arm { "aarch64" } else { "x64" };
    format!("https://api.adoptium.net/v3/binary/latest/21/ga/mac/{arch}/jdk/hotspot/normal/eclipse")
}

/// Download links to try for Elasticsearch, newest first. `major` is "8" or "7".
pub fn search_candidates(p: Platform, major: &str) -> Vec<String> {
    let arch = if p.arm { "aarch64" } else { "x86_64" };
    let (line, top) = if major == "7" { ("7.17", 30) } else { ("8.19", 30) };
    (0..=top)
        .rev()
        .map(|patch| {
            format!("https://artifacts.elastic.co/downloads/elasticsearch/elasticsearch-{line}.{patch}-darwin-{arch}.tar.gz")
        })
        .collect()
}

// ---------- downloading ----------

fn curl_ok(url: &str, head: bool) -> bool {
    let mut cmd = Command::new("curl");
    cmd.args(["-sfL", "--max-time", "15"]);
    if head {
        cmd.arg("-I");
    } else {
        cmd.args(["-o", "/dev/null"]);
    }
    cmd.arg(url).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

fn curl_text(url: &str) -> Result<String> {
    let out = Command::new("curl")
        .args(["-sfL", "--max-time", "60", url])
        .output()
        .context("could not run curl")?;
    if !out.status.success() {
        bail!("could not reach {url}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The size of a download in bytes, from its headers. 0 when the server does not say.
fn content_length(url: &str) -> u64 {
    let out = Command::new("curl")
        .args(["-sIL", "--max-time", "15", url])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(out) = out else { return 0 };
    let text = String::from_utf8_lossy(&out.stdout);
    // After redirects there is one header block per hop: the last one with a length is the file.
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<u64>().ok()).flatten()
        })
        .last()
        .unwrap_or(0)
}

/// Download `url` to `dest`, reporting progress while curl runs.
fn download(r: &Runner, label: &str, url: &str, dest: &Path) -> Result<()> {
    let part = dest.with_extension("part");
    if r.dry_run {
        println!("$ curl -fL -o {} {}", dest.display(), url);
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let _ = fs::remove_file(&part);
    let total = content_length(url);
    set_progress(Some(Progress::download(label, 0, total)));
    let child = Command::new("curl")
        .args(["-fL", "--retry", "3", "--connect-timeout", "20", "-sS", "-o"])
        .arg(&part)
        .arg(url)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not run curl (it comes with macOS)")?;
    let label_owned = label.to_string();
    let part_clone = part.clone();
    let monitor_done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = monitor_done.clone();
    let monitor = thread::spawn(move || {
        while !flag.load(std::sync::atomic::Ordering::Relaxed) {
            let bytes = fs::metadata(&part_clone).map(|m| m.len()).unwrap_or(0);
            set_progress(Some(Progress::download(&label_owned, bytes, total)));
            thread::sleep(Duration::from_millis(400));
        }
    });
    let out = child.wait_with_output();
    monitor_done.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = monitor.join();
    set_progress(None);
    let out = out?;
    if !out.status.success() {
        let _ = fs::remove_file(&part);
        bail!(
            "downloading {label} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    fs::rename(&part, dest).context("could not save the download")?;
    Ok(())
}

fn extract(r: &Runner, archive: &Path, into: &Path, strip: u32) -> Result<()> {
    fs::create_dir_all(into)?;
    let mut args = vec!["-xzf".to_string(), archive.to_string_lossy().into_owned(), "-C".into(), into.to_string_lossy().into_owned()];
    if strip > 0 {
        args.push(format!("--strip-components={strip}"));
    }
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    r.run_quiet("tar", &refs)
}

fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perm = fs::metadata(path)?.permissions();
    perm.set_mode(0o755);
    fs::set_permissions(path, perm)?;
    Ok(())
}

fn write_version(dir: &Path, version: &str) {
    let _ = fs::write(dir.join("VERSION"), version);
}

/// Install one component. Replaces any partial install.
pub fn install(paths: &Paths, r: &Runner, c: &Component) -> Result<()> {
    paths.ensure_dirs()?;
    let p = Platform::current();
    let dir = c.dir(paths);
    let label = c.label();
    println!("Downloading {label} ({})...", c.size_hint());
    let dl = paths.downloads_dir();

    // Install into a fresh folder, then swap it in, so a failed download never leaves half a program.
    let staging = paths.components_dir().join(format!("{}.new", c.id()));
    if !r.dry_run {
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
    }

    let version: String = match c {
        Component::Mailpit => {
            let archive = dl.join("mailpit.tar.gz");
            download(r, &label, &mailpit_url(p), &archive)?;
            extract(r, &archive, &staging, 0)?;
            if !r.dry_run {
                make_executable(&staging.join("mailpit"))?;
                let _ = fs::remove_file(&archive);
            }
            "latest".into()
        }
        Component::WpCli => {
            download(r, &label, WPCLI_URL, &staging.join("wp-cli.phar"))?;
            "latest".into()
        }
        Component::Php(minor) => {
            let listing = if r.dry_run {
                String::new()
            } else {
                curl_text(PHP_LIST_JSON).or_else(|_| curl_text(PHP_LIST_HTML)).context(
                    "could not read the list of PHP downloads (static-php.dev). Check your internet connection",
                )?
            };
            let mut found = String::new();
            for kind in ["fpm", "cli"] {
                let name = if r.dry_run {
                    format!("php-{minor}.0-{kind}-{}-{}.tar.gz", p.php_os(), p.php_arch())
                } else {
                    pick_php_file(&listing, minor, kind, p).with_context(|| {
                        format!("PHP {minor} ({kind}) is not available for this Mac from static-php.dev")
                    })?
                };
                let archive = dl.join(&name);
                download(r, &format!("PHP {minor}"), &format!("{PHP_BASE}{name}"), &archive)?;
                extract(r, &archive, &staging, 0)?;
                if !r.dry_run {
                    let _ = fs::remove_file(&archive);
                }
                found = name;
            }
            if !r.dry_run {
                for bin in ["php-fpm", "php"] {
                    let f = staging.join(bin);
                    if !f.exists() {
                        bail!("the PHP download did not contain '{bin}'");
                    }
                    make_executable(&f)?;
                }
            }
            found.split('-').nth(1).unwrap_or("").to_string()
        }
        Component::OpenSearch | Component::OpenSearch3 => {
            let os_major = if matches!(c, Component::OpenSearch3) { "3".to_string() } else { "2".to_string() };
            let archive = dl.join("opensearch.tar.gz");
            let mut chosen: Option<String> = None;
            if r.dry_run {
                chosen = Some(opensearch_candidates(p, &os_major).remove(0));
            } else {
                println!("Looking for the newest OpenSearch {} download...", if os_major == "3" { "3" } else { "2.19" });
                for url in opensearch_candidates(p, &os_major) {
                    if curl_ok(&url, true) {
                        chosen = Some(url);
                        break;
                    }
                }
            }
            let url = chosen.context("could not find an OpenSearch download on artifacts.opensearch.org. Check your internet connection")?;
            download(r, "OpenSearch", &url, &archive)?;
            extract(r, &archive, &staging, 1)?;
            // The Java that comes inside is for Linux: replace it with one for this Mac.
            let jdk = staging.join("jdk");
            let _ = fs::remove_dir_all(&jdk);
            let jdk_archive = dl.join("java.tar.gz");
            download(r, "Java for OpenSearch", &java_for_opensearch_url(p), &jdk_archive)?;
            extract(r, &jdk_archive, &jdk, 1)?;
            if !r.dry_run {
                let _ = fs::remove_file(&archive);
                let _ = fs::remove_file(&jdk_archive);
                if !staging.join("bin/opensearch").exists() {
                    bail!("the OpenSearch download did not contain bin/opensearch");
                }
                if !opensearch_java_home(&staging).join("bin/java").exists() {
                    bail!("the Java download did not contain bin/java");
                }
                make_executable(&staging.join("bin/opensearch"))?;
                let _ = make_executable(&staging.join("bin/opensearch-plugin"));
                let _ = make_executable(&staging.join("bin/opensearch-env"));
            }
            let name = url.rsplit('/').next().unwrap_or("2.19").trim_end_matches(".tar.gz").trim_start_matches("opensearch-min-");
            name.split("-linux").next().unwrap_or(name).to_string()
        }
        Component::Search | Component::Search7 => {
            let major = if matches!(c, Component::Search7) { "7".to_string() } else { "8".to_string() };
            {
            let archive = dl.join("elasticsearch.tar.gz");
            let mut chosen: Option<String> = None;
            if r.dry_run {
                chosen = Some(search_candidates(p, &major).remove(0));
            } else {
                println!("Looking for the newest Elasticsearch {major} download for your Mac...");
                for url in search_candidates(p, &major) {
                    if curl_ok(&url, true) {
                        chosen = Some(url);
                        break;
                    }
                }
            }
            let url = chosen.context(
                "could not find an Elasticsearch download for this Mac on artifacts.elastic.co. Check your internet connection",
            )?;
            download(r, &label, &url, &archive)?;
            extract(r, &archive, &staging, 1)?;
            if !r.dry_run {
                let _ = fs::remove_file(&archive);
                if !staging.join("bin/elasticsearch").exists() {
                    bail!("the Elasticsearch download did not contain bin/elasticsearch");
                }
            }
            let name = url.rsplit('/').next().unwrap_or("8").trim_end_matches(".tar.gz").trim_start_matches("elasticsearch-");
            // Keep just the number, like 8.19.21, without "-darwin-x86_64".
            name.split("-darwin").next().unwrap_or(name).split("-linux").next().unwrap_or(name).to_string()
            }
        }
        Component::Mysql | Component::Mysql80 | Component::Mysql57 => {
            let (short, candidates) = match c {
                Component::Mysql80 => ("8.0", mysql80_candidates(p)),
                Component::Mysql57 => ("5.7", mysql57_candidates()),
                _ => ("8.4", mysql_candidates(p)),
            };
            let archive = dl.join(format!("{}.tar.gz", c.id()));
            let mut chosen: Option<String> = None;
            if r.dry_run {
                chosen = Some(candidates[0].clone());
            } else {
                println!("Looking for the MySQL {short} download for your Mac...");
                for url in candidates {
                    if curl_ok(&url, true) {
                        chosen = Some(url);
                        break;
                    }
                }
            }
            let url = chosen.with_context(|| {
                format!("could not find a MySQL {short} download for this Mac on cdn.mysql.com. Check your internet connection, or tell the DevHost developer which macOS version you use")
            })?;
            download(r, &label, &url, &archive)?;
            extract(r, &archive, &staging, 1)?;
            if !r.dry_run {
                let _ = fs::remove_file(&archive);
                for junk in ["mysql-test", "docs", "man", "include"] {
                    let _ = fs::remove_dir_all(staging.join(junk));
                }
            }
            url.rsplit('/').next().unwrap_or(short).trim_end_matches(".tar.gz").to_string()
        }
    };

    if r.dry_run {
        return Ok(());
    }
    write_version(&staging, &version);
    // macOS adds a quarantine flag to some downloads; programs started by DevHost must not have it.
    let _ = Command::new("xattr").args(["-dr", "com.apple.quarantine"]).arg(&staging).stderr(Stdio::null()).status();
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&staging, &dir).context("could not finish installing")?;
    println!("✓ {label} installed");
    Ok(())
}

/// Install whatever from `needed` is missing.
pub fn ensure(paths: &Paths, r: &Runner, needed: &[Component]) -> Result<()> {
    for c in needed {
        if !c.installed(paths) {
            install(paths, r, c)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC_X64: Platform = Platform { mac: true, arm: false };
    const MAC_ARM: Platform = Platform { mac: true, arm: true };

    #[test]
    fn picks_newest_patch_from_html_listing() {
        let html = r#"<a href="php-8.3.9-fpm-macos-x86_64.tar.gz">x</a>
            <a href="php-8.3.12-fpm-macos-x86_64.tar.gz">x</a>
            <a href="php-8.3.12-fpm-macos-aarch64.tar.gz">x</a>
            <a href="php-8.3.31-cli-macos-x86_64.tar.gz">x</a>
            <a href="php-8.4.1-fpm-macos-x86_64.tar.gz">x</a>"#;
        assert_eq!(pick_php_file(html, "8.3", "fpm", MAC_X64).as_deref(), Some("php-8.3.12-fpm-macos-x86_64.tar.gz"));
        assert_eq!(pick_php_file(html, "8.3", "fpm", MAC_ARM).as_deref(), Some("php-8.3.12-fpm-macos-aarch64.tar.gz"));
        assert_eq!(pick_php_file(html, "8.3", "cli", MAC_X64).as_deref(), Some("php-8.3.31-cli-macos-x86_64.tar.gz"));
        assert_eq!(pick_php_file(html, "8.4", "fpm", MAC_X64).as_deref(), Some("php-8.4.1-fpm-macos-x86_64.tar.gz"));
        assert_eq!(pick_php_file(html, "8.2", "fpm", MAC_X64), None);
    }

    #[test]
    fn picks_from_json_listing_and_ignores_minor_prefix_clash() {
        let json = r#"[{"name":"php-8.30.1-fpm-macos-x86_64.tar.gz","size":1},{"name":"php-8.3.2-fpm-macos-x86_64.tar.gz","size":2}]"#;
        // "8.3" must not match "8.30"
        assert_eq!(pick_php_file(json, "8.3", "fpm", MAC_X64).as_deref(), Some("php-8.3.2-fpm-macos-x86_64.tar.gz"));
    }

    #[test]
    fn urls_follow_the_platform() {
        assert!(mailpit_url(MAC_X64).ends_with("mailpit-darwin-amd64.tar.gz"));
        let c = mysql_candidates(MAC_X64);
        assert!(c[0].contains("mysql-8.4.25-macos15-x86_64.tar.gz"));
        assert!(c.iter().any(|u| u.contains("/archives/mysql-8.4/")));
    }

    #[test]
    fn progress_percent_comes_from_the_download_size() {
        let p = Progress::download("x", 50, 200);
        assert_eq!(p.percent, Some(25));
        assert_eq!(Progress::download("x", 5, 0).percent, None);
    }

    #[test]
    fn newer_versions_compare_by_number() {
        assert!(is_newer("8.19.10", "8.19.9"));
        assert!(is_newer("2.19.2", "2.19.1"));
        assert!(!is_newer("8.19.21", "8.19.21"));
        assert!(!is_newer("8.19.20", "8.19.21"));
    }

    #[test]
    fn opensearch_links_follow_chip() {
        let a = opensearch_candidates(MAC_X64, "2");
        assert!(a[0].ends_with("opensearch-min-2.19.15-linux-x64.tar.gz"));
        assert!(opensearch_candidates(MAC_X64, "3")[0].contains("/3.8.2/"));
        assert!(opensearch_candidates(MAC_ARM, "2")[0].ends_with("linux-arm64.tar.gz"));
        assert!(java_for_opensearch_url(MAC_X64).contains("/mac/x64/jdk/"));
        assert!(java_for_opensearch_url(MAC_ARM).contains("/mac/aarch64/jdk/"));
    }

    #[test]
    fn search_links_follow_version_and_chip() {
        let a = search_candidates(MAC_ARM, "8");
        assert!(a[0].ends_with("elasticsearch-8.19.30-darwin-aarch64.tar.gz"));
        let b = search_candidates(MAC_X64, "7");
        assert!(b[0].ends_with("elasticsearch-7.17.30-darwin-x86_64.tar.gz"));
        assert_eq!(Component::from_id("search"), Some(Component::Search));
    }

    #[test]
    fn installed_needs_both_php_programs() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_path_buf());
        let c = Component::Php("8.3".into());
        assert!(!c.installed(&paths));
        fs::create_dir_all(c.dir(&paths)).unwrap();
        fs::write(c.dir(&paths).join("php-fpm"), "").unwrap();
        assert!(!c.installed(&paths));
        fs::write(c.dir(&paths).join("php"), "").unwrap();
        assert!(c.installed(&paths));
    }
}
