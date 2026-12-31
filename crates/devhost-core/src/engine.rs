//! The actions behind each `devhost` command, running everything natively
//! (Apache, PHP-FPM, MySQL, Mailpit) with no Docker.

use crate::apache::{self, Apache, ApacheSettings};
use crate::components::{self, Component};
use crate::config::{SiteConfig, CONFIG_FILE, DEFAULT_PHP, SUPPORTED_PHP};
use crate::hosts;
use crate::paths::{hosts_path, Paths};
use crate::proc;
use crate::registry::Registry;
use crate::mysql::Db;
use crate::render::{self, DB_USER, MAIL_PORT, SMTP_PORT};
use crate::settings::{self, Settings};
use crate::runtime::Runner;
use crate::tls;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::env;
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const APACHE: &str = "apache";
const MAILPIT: &str = "mailpit";
const SEARCH: &str = "search";
const OPENSEARCH: &str = "opensearch";

fn php_service(minor: &str) -> String {
    format!("php-{minor}")
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The mail catcher is only downloaded while it is switched on.
fn skip_mail_download() -> bool {
    Paths::discover().map(|p| !mail_enabled(&p)).unwrap_or(false)
}

/// Advanced: `DEVHOST_NO_DB=1` skips the database server (for sites that do not need one).
fn skip_db() -> bool {
    env::var("DEVHOST_NO_DB").map(|v| v == "1").unwrap_or(false)
        || Paths::discover().map(|p| !Settings::load(&p).mysql_enabled).unwrap_or(false)
}

fn db_password(paths: &Paths) -> String {
    Settings::load(paths).mysql_password
}

/// Advanced: use other ports than 80 and 443 (for example when another app owns them).
fn web_ports() -> (u16, u16) {
    let saved = Paths::discover().map(|p| Settings::load(&p)).unwrap_or_default();
    let get = |k: &str, d: u16| env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    (get("DEVHOST_HTTP_PORT", saved.http_port), get("DEVHOST_HTTPS_PORT", saved.https_port))
}

/// The MySQL version a site uses.
fn site_db(cfg: &SiteConfig) -> Db {
    Db::parse(&cfg.mysql).unwrap_or(Db::V84)
}

/// 8.4 plus every version a registered site uses: the servers that "Start services" starts.
pub fn used_dbs(reg: &Registry) -> Vec<Db> {
    Db::ALL.into_iter().filter(|v| *v == Db::V84 || reg.sites.values().any(|e| e.mysql == v.id())).collect()
}

/// Running MySQL versions, by id.
pub fn running_dbs(paths: &Paths) -> std::collections::BTreeMap<String, bool> {
    Db::ALL.into_iter().map(|v| (v.id().to_string(), proc::is_running(paths, v.proc()))).collect()
}

/// Switch a version on in the settings (a site asks for it).
fn enable_db(paths: &Paths, r: &Runner, v: Db) -> Result<()> {
    let mut st = Settings::load(paths);
    if !v.enabled(&st) {
        st.mysql_versions.push(v.id().to_string());
        save_settings(paths, r, &st)?;
    }
    Ok(())
}

fn log_tail(paths: &Paths, service: &str) -> String {
    let text = fs::read_to_string(paths.log_file(service)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    // Prefer the lines that say what went wrong over the stack trace after them.
    let errs: Vec<&str> = lines.iter().copied().filter(|l| l.contains("Exception") || l.contains("ERROR")).collect();
    let tail: Vec<&str> = if errs.is_empty() { lines[lines.len().saturating_sub(8)..].to_vec() } else { errs[errs.len().saturating_sub(2)..].to_vec() };
    let cut = |l: &str| l.chars().take(300).collect::<String>();
    if tail.is_empty() { String::new() } else { format!("\n{}", tail.iter().map(|l| cut(l)).collect::<Vec<_>>().join("\n")) }
}

/// Walk up from `start` to find the folder holding devhost.yaml.
pub fn find_project_root(start: &Path) -> Result<PathBuf> {
    let mut dir = Some(start);
    while let Some(d) = dir {
        if d.join(CONFIG_FILE).exists() {
            return Ok(d.to_path_buf());
        }
        dir = d.parent();
    }
    bail!("no {CONFIG_FILE} found here. Run `devhost init` in your project folder first")
}

pub fn load_site(root: &Path) -> Result<SiteConfig> {
    SiteConfig::load(&root.join(CONFIG_FILE))
}

// ---------- programs ----------

/// The programs a site needs.
pub fn needed_for(cfg: &SiteConfig) -> Vec<Component> {
    let mut v = vec![Component::Php(cfg.php.clone())];
    if !skip_mail_download() {
        v.push(Component::Mailpit);
    }
    if !skip_db() {
        v.push(site_db(cfg).component());
    }
    if let Ok(p) = Paths::discover() {
        let st = Settings::load(&p);
        for eng in Eng::ALL {
            if eng.enabled(&st) {
                v.push(eng.component());
            }
        }
    }
    v
}

/// What a site cannot run without. WP-CLI is left out: it is fetched when first used.
fn core_set() -> Vec<Component> {
    let mut set = components::base_set(DEFAULT_PHP);
    set.retain(|c| *c != Component::WpCli);
    set
}

fn all_installed(paths: &Paths) -> bool {
    core_set().iter().all(|c| c.installed(paths))
}

/// Download one program by its id (for the Services page).
pub fn install_component(paths: &Paths, r: &Runner, id: &str) -> Result<()> {
    let Some(c) = Component::from_id(id) else { bail!("unknown program '{id}'") };
    paths.ensure_dirs()?;
    components::ensure(paths, r, &[c])
}

/// First-time setup: download the programs DevHost needs.
pub fn setup(paths: &Paths, r: &Runner) -> Result<()> {
    paths.ensure_dirs()?;
    let mut set = components::base_set(DEFAULT_PHP);
    if skip_db() {
        set.retain(|c| *c != Component::Mysql);
    }
    components::ensure(paths, r, &set)?;
    ensure_mail(paths, r)?;
    ensure_db(paths, r, Db::V84)?;
    println!("✓ DevHost is ready. Run `devhost init` in a project folder to add your first site.");
    Ok(())
}

// ---------- database ----------

fn mysql_args(paths: &Paths, with_password: bool, sock: &str) -> Vec<String> {
    let mut a = vec!["--protocol=socket".to_string(), format!("--socket={sock}"), format!("-u{DB_USER}")];
    if with_password {
        a.push(format!("-p{}", db_password(paths)));
    }
    a
}

/// Arguments for a client program talking to one version, plus `extra`.
fn client_args(paths: &Paths, v: Db, with_password: bool, extra: &[&str]) -> Vec<String> {
    let mut a = mysql_args(paths, with_password, &s(&v.socket(paths)));
    a.extend(extra.iter().map(|x| x.to_string()));
    a
}

fn refs(args: &[String]) -> Vec<&str> {
    args.iter().map(|x| x.as_str()).collect()
}

fn mysql_exec(paths: &Paths, r: &Runner, v: Db, sql: &str, with_password: bool) -> Result<()> {
    let args = client_args(paths, v, with_password, &["-e", sql]);
    r.run_quiet(&s(&v.bin(paths, "mysql")), &refs(&args))
}

fn mysql_ready(paths: &Paths, r: &Runner, v: Db, with_password: bool) -> bool {
    let args = client_args(paths, v, with_password, &["-e", "SELECT 1"]);
    r.succeeds(&s(&v.bin(paths, "mysql")), &refs(&args))
}

/// Start a version that is switched on, for work that needs it before any site does.
pub fn start_db(paths: &Paths, r: &Runner, v: Db) -> Result<()> {
    if !v.enabled(&Settings::load(paths)) {
        bail!("switch MySQL {} on first, on the MySQL page", v.id());
    }
    components::ensure(paths, r, &[v.component()])?;
    ensure_db(paths, r, v)
}

/// Make sure one database server is initialised and running.
fn ensure_db(paths: &Paths, r: &Runner, v: Db) -> Result<()> {
    if skip_db() {
        return Ok(());
    }
    if !r.dry_run {
        crate::mysql::check_can_run(v)?;
    }
    let label = format!("The MySQL {} server", v.id());
    let mysqld = v.bin(paths, "mysqld");
    let basedir = v.component().dir(paths);
    let conf = v.conf(paths);
    if let Some(dir) = conf.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&conf, render::my_cnf(paths, &basedir, v))?;
    let defaults = format!("--defaults-file={}", conf.display());
    let log = v.error_log(paths);
    let log_name = format!("{}-error", v.proc());

    let marker = v.marker(paths);
    if !v.initialised(paths) {
        println!("Preparing MySQL {} (first time only)...", v.id());
        if !r.dry_run {
            let _ = fs::remove_dir_all(v.data(paths));
            fs::create_dir_all(v.data(paths))?;
            let _ = fs::remove_file(&marker);
        }
        r.run_quiet(&s(&mysqld), &[&defaults, "--initialize-insecure"])
            .with_context(|| format!("could not prepare the database (see {}){}", log.display(), log_tail(paths, &log_name)))?;
    }

    proc::start(r, paths, v.proc(), &mysqld, &[defaults], &[])?;
    proc::wait_until(r, &label, 90, || proc::is_running(paths, v.proc()) && v.socket(paths).exists())
        .map_err(|e| anyhow::anyhow!("{e}{}", log_tail(paths, &log_name)))?;

    if !marker.exists() {
        // A fresh server has a root user without a password. Give it the one sites expect.
        let secured = !r.dry_run && mysql_ready(paths, r, v, true);
        if !secured {
            proc::wait_until(r, &label, 30, || mysql_ready(paths, r, v, false))?;
            let pw = settings::sql_quote(&db_password(paths));
            let sql = format!(
                "ALTER USER 'root'@'localhost' IDENTIFIED WITH mysql_native_password BY '{pw}'; \
                 CREATE USER IF NOT EXISTS 'root'@'127.0.0.1' IDENTIFIED WITH mysql_native_password BY '{pw}'; \
                 GRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION; \
                 CREATE USER IF NOT EXISTS 'root'@'::1' IDENTIFIED WITH mysql_native_password BY '{pw}'; \
                 GRANT ALL PRIVILEGES ON *.* TO 'root'@'::1' WITH GRANT OPTION; \
                 FLUSH PRIVILEGES;"
            );
            mysql_exec(paths, r, v, &sql, false)?;
        }
        if !r.dry_run {
            fs::write(&marker, "ok")?;
        }
    }
    proc::wait_until(r, &label, 30, || mysql_ready(paths, r, v, true))?;
    Ok(())
}

fn create_database_sql(db: &str) -> String {
    format!("CREATE DATABASE IF NOT EXISTS `{db}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci")
}

fn create_database(paths: &Paths, r: &Runner, cfg: &SiteConfig) -> Result<()> {
    if skip_db() {
        return Ok(());
    }
    mysql_exec(paths, r, site_db(cfg), &create_database_sql(&cfg.db_name()), true)
}

pub fn mail_enabled(paths: &Paths) -> bool {
    !paths.mail_off_marker().exists()
}

/// Switch the mail catcher on or off. Off stops Mailpit and makes PHP discard outgoing mail.
pub fn set_mail(paths: &Paths, r: &Runner, on: bool) -> Result<()> {
    paths.ensure_dirs()?;
    if !r.dry_run {
        if on {
            let _ = fs::remove_file(paths.mail_off_marker());
        } else {
            fs::write(paths.mail_off_marker(), "")?;
        }
    }
    if !on {
        proc::stop(r, paths, MAILPIT)?;
    }
    // Running PHP versions read the new setting without dropping requests.
    for minor in running_php(paths) {
        write_php_files(paths, &minor)?;
        proc::reload_graceful(paths, &php_service(&minor));
    }
    if on && proc::is_running(paths, APACHE) {
        components::ensure(paths, r, &[Component::Mailpit])?;
        ensure_mail(paths, r)?;
    }
    Ok(())
}

fn ensure_mail(paths: &Paths, r: &Runner) -> Result<()> {
    if !mail_enabled(paths) {
        return Ok(());
    }
    let args = vec![
        "--smtp".to_string(),
        format!("127.0.0.1:{SMTP_PORT}"),
        "--listen".to_string(),
        format!("127.0.0.1:{MAIL_PORT}"),
        "--database".to_string(),
        s(&paths.mailpit_db()),
    ];
    proc::start(r, paths, MAILPIT, &components::mailpit_bin(paths), &args, &[])
}

// ---------- search engines (Elasticsearch and OpenSearch) ----------

/// The search engines. Every version is its own engine with its own switch, port, memory and data, and a site
/// picks the one it needs. Engines that are switched on run side by side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Eng {
    /// Elasticsearch 8
    Es,
    /// Elasticsearch 7.17
    Es7,
    /// OpenSearch 2.19
    Os,
    /// OpenSearch 3
    Os3,
}

impl Eng {
    pub const ALL: [Eng; 4] = [Eng::Es, Eng::Es7, Eng::Os, Eng::Os3];

    pub fn parse(id: &str) -> Result<Eng> {
        match id {
            "elasticsearch" | "elasticsearch8" | "search" | "es" => Ok(Eng::Es),
            "elasticsearch7" | "search7" | "es7" => Ok(Eng::Es7),
            "opensearch" | "opensearch2" | "os" => Ok(Eng::Os),
            "opensearch3" | "os3" => Ok(Eng::Os3),
            _ => bail!("unknown search engine '{id}'. Use elasticsearch, elasticsearch7, opensearch or opensearch3"),
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Eng::Es => "elasticsearch",
            Eng::Es7 => "elasticsearch7",
            Eng::Os => "opensearch",
            Eng::Os3 => "opensearch3",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Eng::Es => "Elasticsearch 8",
            Eng::Es7 => "Elasticsearch 7",
            Eng::Os => "OpenSearch 2.19",
            Eng::Os3 => "OpenSearch 3",
        }
    }
    /// OpenSearch (as opposed to Elasticsearch).
    fn is_os(self) -> bool {
        matches!(self, Eng::Os | Eng::Os3)
    }
    /// The name of the background program (pid and log files).
    fn proc(self) -> &'static str {
        match self {
            Eng::Es => SEARCH,
            Eng::Es7 => "search7",
            Eng::Os => OPENSEARCH,
            Eng::Os3 => "opensearch3",
        }
    }
    fn component(self) -> Component {
        match self {
            Eng::Es => Component::Search,
            Eng::Es7 => Component::Search7,
            Eng::Os => Component::OpenSearch,
            Eng::Os3 => Component::OpenSearch3,
        }
    }
    pub fn enabled(self, st: &Settings) -> bool {
        match self {
            Eng::Es => st.search_enabled,
            Eng::Es7 => st.search7_enabled,
            Eng::Os => st.opensearch_enabled,
            Eng::Os3 => st.opensearch3_enabled,
        }
    }
    pub fn port(self, st: &Settings) -> u16 {
        match self {
            Eng::Es => st.search_port,
            Eng::Es7 => st.search7_port,
            Eng::Os => st.opensearch_port,
            Eng::Os3 => st.opensearch3_port,
        }
    }
    fn heap(self, st: &Settings) -> u32 {
        match self {
            Eng::Es => st.search_heap_mb,
            Eng::Es7 => st.search7_heap_mb,
            Eng::Os => st.opensearch_heap_mb,
            Eng::Os3 => st.opensearch3_heap_mb,
        }
    }
    /// Where this engine keeps its settings and data (the program is in components).
    fn home(self, paths: &Paths) -> PathBuf {
        match self {
            Eng::Es => paths.search_dir(),
            Eng::Es7 => paths.search7_dir(),
            Eng::Os => paths.opensearch_dir(),
            Eng::Os3 => paths.opensearch3_dir(),
        }
    }
    fn data(self, paths: &Paths) -> PathBuf {
        self.home(paths).join("data")
    }
    fn conf(self, paths: &Paths) -> PathBuf {
        self.home(paths).join("config")
    }
    fn program(self, paths: &Paths) -> PathBuf {
        let name = if self.is_os() { "opensearch" } else { "elasticsearch" };
        self.component().dir(paths).join("bin").join(name)
    }
    fn plugin_program(self, paths: &Paths) -> PathBuf {
        let name = if self.is_os() { "opensearch-plugin" } else { "elasticsearch-plugin" };
        self.component().dir(paths).join("bin").join(name)
    }
}

/// Is any Elasticsearch version switched on?
pub fn search_enabled(paths: &Paths) -> bool {
    let st = Settings::load(paths);
    st.search_enabled || st.search7_enabled
}

/// Is any OpenSearch version switched on?
pub fn opensearch_enabled(paths: &Paths) -> bool {
    let st = Settings::load(paths);
    st.opensearch_enabled || st.opensearch3_enabled
}

/// Which engines are running right now, by id.
pub fn running_engines(paths: &Paths) -> std::collections::BTreeMap<String, bool> {
    Eng::ALL.iter().map(|e| (e.id().to_string(), proc::is_running(paths, e.proc()))).collect()
}

fn search_ready(r: &Runner, port: u16) -> bool {
    r.succeeds("curl", &["-sf", "--max-time", "2", &format!("http://127.0.0.1:{port}/_cluster/health")])
}

/// The settings files for a search engine: one small config of our own, so the installed
/// program is never edited. Memory, port and data folder come from DevHost's settings.
fn write_engine_config(paths: &Paths, st: &Settings, eng: Eng) -> Result<()> {
    let home = eng.component().dir(paths);
    let conf = eng.conf(paths);
    fs::create_dir_all(conf.join("jvm.options.d"))?;
    fs::create_dir_all(eng.data(paths))?;
    for f in ["jvm.options", "log4j2.properties"] {
        let from = home.join("config").join(f);
        if from.exists() {
            fs::copy(&from, conf.join(f))?;
        }
    }
    let heap = eng.heap(st).max(256);
    fs::write(conf.join("jvm.options.d/devhost.options"), format!("-Xms{heap}m\n-Xmx{heap}m\n"))?;
    // The OpenSearch "min" download has no security plugin and needs no extra settings.
    let extra = match eng {
        Eng::Os | Eng::Os3 => "",
        // Elasticsearch 8 blocks sorting on "_id" unless this is on, and Magento needs it. 7.x allows it already.
        Eng::Es => "xpack.security.enabled: false\nxpack.ml.enabled: false\ningest.geoip.downloader.enabled: false\nindices.id_field_data.enabled: true\n",
        Eng::Es7 => "xpack.security.enabled: false\nxpack.ml.enabled: false\ningest.geoip.downloader.enabled: false\n",
    };
    let yml = format!(
        "cluster.name: devhost\nnode.name: devhost\npath.data: \"{data}\"\npath.logs: \"{logs}\"\n\
         network.host: 127.0.0.1\nhttp.port: {port}\ndiscovery.type: single-node\n\
         {extra}cluster.routing.allocation.disk.threshold_enabled: false\n",
        data = eng.data(paths).display(),
        logs = paths.logs_dir().join(eng.proc()).display(),
        port = eng.port(st),
    );
    fs::write(conf.join(if eng.is_os() { "opensearch.yml" } else { "elasticsearch.yml" }), yml)?;
    fs::create_dir_all(paths.logs_dir().join(eng.proc()))?;
    Ok(())
}

/// Magento and many plugins need these two analysis plugins. Installed once per download.
fn ensure_engine_plugins(paths: &Paths, r: &Runner, eng: Eng) {
    let home = eng.component().dir(paths);
    let marker = home.join(".devhost-plugins");
    if r.dry_run || marker.exists() {
        return;
    }
    let bin = eng.plugin_program(paths);
    let env = engine_env(paths, eng);
    println!("Adding {}'s language plugins (analysis-icu, analysis-phonetic)...", eng.name());
    match r.run_quiet_env(&s(&bin), &["install", "--batch", "analysis-icu", "analysis-phonetic"], &env) {
        Ok(()) => {
            let _ = fs::write(&marker, "");
        }
        Err(e) => println!("Could not add the language plugins ({e:#}). Magento needs them; WordPress usually does not."),
    }
}

/// Settings the engine's own start script reads. OpenSearch also needs to know where its Java is.
fn engine_env(paths: &Paths, eng: Eng) -> Vec<(String, String)> {
    let conf = s(&eng.conf(paths));
    if eng.is_os() {
        vec![
            ("OPENSEARCH_PATH_CONF".to_string(), conf),
            ("OPENSEARCH_JAVA_HOME".to_string(), s(&components::opensearch_java_home(&eng.component().dir(paths)))),
        ]
    } else {
        vec![("ES_PATH_CONF".to_string(), conf)]
    }
}

/// Install (if needed) and start one engine, when it is switched on.
fn ensure_engine(paths: &Paths, r: &Runner, eng: Eng) -> Result<()> {
    let st = Settings::load(paths);
    if !eng.enabled(&st) {
        return Ok(());
    }
    components::ensure(paths, r, &[eng.component()])?;
    if proc::is_running(paths, eng.proc()) {
        return Ok(());
    }
    write_engine_config(paths, &st, eng)?;
    ensure_engine_plugins(paths, r, eng);
    let env = engine_env(paths, eng);
    proc::start(r, paths, eng.proc(), &eng.program(paths), &[], &env)?;
    // The program is a script: keep only the pid so DevHost does not mistake it for another program.
    if !r.dry_run {
        if let Ok(text) = fs::read_to_string(paths.pid_file(eng.proc())) {
            if let Some(pid) = text.split_whitespace().next() {
                let _ = fs::write(paths.pid_file(eng.proc()), pid);
            }
        }
    }
    let port = eng.port(&st);
    // Stop waiting as soon as the program has quit: the log then says why.
    let mut quit = false;
    let waited = proc::wait_until(r, eng.name(), 180, || {
        if search_ready(r, port) {
            return true;
        }
        quit = !proc::is_running(paths, eng.proc());
        quit
    });
    if !r.dry_run && (quit || waited.is_err()) {
        let why = if quit { format!("{} stopped right after starting.", eng.name()) } else { waited.err().map(|e| e.to_string()).unwrap_or_default() };
        bail!("{why}{}", log_tail(paths, eng.proc()));
    }
    Ok(())
}

/// One installed engine and whether a newer version can be downloaded.
#[derive(Debug, Clone, Serialize)]
pub struct EngineUpdate {
    pub id: String,
    pub name: String,
    pub installed: String,
    /// The newest version found, or None if the download site could not be reached.
    pub latest: Option<String>,
    pub available: bool,
}

/// Look for newer versions of the search engines that are downloaded. Nothing is changed.
pub fn check_search_updates(paths: &Paths) -> Vec<EngineUpdate> {
    Eng::ALL
        .iter()
        .filter(|e| e.component().installed(paths))
        .map(|e| {
            let installed = e.component().version(paths).unwrap_or_default();
            let latest = components::newest_search_version(&e.component());
            let available = latest.as_deref().map_or(false, |l| components::is_newer(l, &installed));
            EngineUpdate { id: e.id().into(), name: e.name().into(), installed, latest, available }
        })
        .collect()
}

/// Download the newest version of one engine and switch to it. The old program stays until the new one is
/// ready, and the engine's data is not touched. An engine that was running is started again.
pub fn update_search_engine(paths: &Paths, r: &Runner, engine: &str) -> Result<()> {
    let eng = Eng::parse(engine)?;
    if !eng.component().installed(paths) {
        bail!("{} is not downloaded yet", eng.name());
    }
    let was_running = proc::is_running(paths, eng.proc());
    if was_running {
        proc::stop(r, paths, eng.proc())?;
    }
    let done = components::install(paths, r, &eng.component());
    if was_running {
        ensure_engine(paths, r, eng)?;
    }
    done
}

/// Start every search engine that is switched on.
fn ensure_search(paths: &Paths, r: &Runner) -> Result<()> {
    for eng in Eng::ALL {
        ensure_engine(paths, r, eng)?;
    }
    Ok(())
}

/// One engine on the Search page.
#[derive(Debug, Clone, Serialize)]
pub struct EngineView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub running: bool,
    pub installed: bool,
    pub version: Option<String>,
    /// Elasticsearch: "8" or "7". OpenSearch: "2" (2.19) or "3".
    pub port: u16,
    pub heap_mb: u32,
    pub url: String,
}

/// What the Search page shows.
#[derive(Debug, Clone, Serialize)]
pub struct SearchView {
    pub engines: Vec<EngineView>,
    pub sites: Vec<SearchSite>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchSite {
    pub name: String,
    pub domain: String,
    pub on: bool,
    pub prefix: String,
    /// "elasticsearch" or "opensearch".
    pub engine: String,
}

pub fn engine_view(paths: &Paths, st: &Settings, eng: Eng) -> EngineView {
    let comp = eng.component();
    EngineView {
        id: eng.id().into(),
        name: eng.name().into(),
        enabled: eng.enabled(st),
        running: proc::is_running(paths, eng.proc()),
        installed: comp.installed(paths),
        version: comp.version(paths),
        port: eng.port(st),
        heap_mb: eng.heap(st),
        url: format!("http://127.0.0.1:{}", eng.port(st)),
    }
}

pub fn search_view(paths: &Paths) -> SearchView {
    let st = Settings::load(paths);
    let reg = Registry::load(paths).unwrap_or_default();
    SearchView {
        engines: Eng::ALL.iter().map(|e| engine_view(paths, &st, *e)).collect(),
        sites: reg
            .sites
            .values()
            .map(|e| SearchSite {
                name: e.name.clone(),
                domain: e.domain.clone(),
                on: e.search,
                prefix: format!("{}_", e.name.replace('-', "_")),
                engine: e.search_engine.clone(),
            })
            .collect(),
    }
}

/// Switch one search engine on or off. Off stops it; sites that use it stop receiving its address.
pub fn set_search_enabled(paths: &Paths, r: &Runner, engine: &str, on: bool) -> Result<()> {
    let eng = Eng::parse(engine)?;
    let mut st = Settings::load(paths);
    match eng {
        Eng::Es => st.search_enabled = on,
        Eng::Es7 => st.search7_enabled = on,
        Eng::Os => st.opensearch_enabled = on,
        Eng::Os3 => st.opensearch3_enabled = on,
    }
    save_settings(paths, r, &st)?;
    if on {
        ensure_engine(paths, r, eng)?;
    } else {
        proc::stop(r, paths, eng.proc())?;
    }
    refresh_search_sites(paths, r, Some(eng))
}

/// Change an engine's port or memory. Restarts it if it is running.
pub fn set_search_options(paths: &Paths, r: &Runner, engine: &str, port: u16, heap_mb: u32) -> Result<()> {
    let eng = Eng::parse(engine)?;
    if port < 1024 {
        bail!("pick a port of 1024 or higher");
    }
    if !(256..=8192).contains(&heap_mb) {
        bail!("memory must be between 256 and 8192 MB");
    }
    let old = Settings::load(paths);
    if let Some(other) = Eng::ALL.iter().find(|o| **o != eng && o.port(&old) == port) {
        bail!("port {port} is used by {}. Pick another port", other.name());
    }
    if port != eng.port(&old) {
        if let Some(name) = port_busy(paths, port) {
            bail!("port {port} is used by '{name}'");
        }
    }
    let was_running = proc::is_running(paths, eng.proc());
    if was_running {
        proc::stop(r, paths, eng.proc())?;
    }
    let mut st = old.clone();
    match eng {
        Eng::Es => (st.search_port, st.search_heap_mb) = (port, heap_mb),
        Eng::Es7 => (st.search7_port, st.search7_heap_mb) = (port, heap_mb),
        Eng::Os => (st.opensearch_port, st.opensearch_heap_mb) = (port, heap_mb),
        Eng::Os3 => (st.opensearch3_port, st.opensearch3_heap_mb) = (port, heap_mb),
    }
    save_settings(paths, r, &st)?;
    if eng.enabled(&st) && was_running {
        ensure_engine(paths, r, eng)?;
    }
    refresh_search_sites(paths, r, Some(eng))
}

/// Rewrite the Apache files of running sites so the search address matches the settings.
fn refresh_search_sites(paths: &Paths, r: &Runner, only: Option<Eng>) -> Result<()> {
    let reg = Registry::load(paths)?;
    // Only the sites that use this engine need a restart.
    let uses = |e: &crate::registry::SiteEntry| match only {
        Some(eng) => Eng::parse(&e.search_engine).unwrap_or(Eng::Es) == eng,
        None => true,
    };
    for e in reg.sites.values().filter(|e| e.search && uses(e) && paths.enabled_file(&e.name).exists()) {
        let _ = start_site(paths, r, &e.root);
    }
    Ok(())
}

/// Save a site's search choice in its devhost.yaml and the registry, then restart it if it is running.
fn apply_site_search(paths: &Paths, r: &Runner, name: &str, on: Option<bool>, engine: Option<Eng>) -> Result<()> {
    let reg = Registry::load(paths)?;
    let Some(entry) = reg.sites.get(name) else { bail!("no site named '{name}'") };
    let root = entry.root.clone();
    let file = root.join(CONFIG_FILE);
    let mut cfg = SiteConfig::load(&file)?;
    if let Some(on) = on {
        cfg.search = on;
    }
    if let Some(e) = engine {
        cfg.search_engine = e.id().to_string();
    }
    cfg.save(&file)?;
    let eng = Eng::parse(&cfg.search_engine)?;
    // Using an engine that is switched off turns it on.
    if cfg.search && !eng.enabled(&Settings::load(paths)) {
        set_search_enabled(paths, r, eng.id(), true)?;
    }
    if paths.enabled_file(name).exists() {
        start_site(paths, r, &root)?;
    } else {
        let mut reg = Registry::load(paths)?;
        if let Some(e) = reg.sites.get_mut(name) {
            e.search = cfg.search;
            e.search_engine = cfg.search_engine.clone();
        }
        reg.save(paths)?;
    }
    Ok(())
}

/// Turn search on or off for one site. Turning it on also switches its engine on.
/// The choice is saved in the project's devhost.yaml, so it survives moving the project.
pub fn set_site_search(paths: &Paths, r: &Runner, name: &str, on: bool) -> Result<()> {
    apply_site_search(paths, r, name, Some(on), None)
}

/// Choose which engine one site uses ("elasticsearch" or "opensearch").
pub fn set_site_engine(paths: &Paths, r: &Runner, name: &str, engine: &str) -> Result<()> {
    let eng = Eng::parse(engine)?;
    apply_site_search(paths, r, name, None, Some(eng))
}

/// Delete every index that starts with the site's prefix (and nothing else).
pub fn clear_site_indexes(paths: &Paths, r: &Runner, name: &str) -> Result<String> {
    let st = Settings::load(paths);
    let reg = Registry::load(paths)?;
    let eng = reg.sites.get(name).map(|e| Eng::parse(&e.search_engine).unwrap_or(Eng::Es)).unwrap_or(Eng::Es);
    if !proc::is_running(paths, eng.proc()) {
        bail!("{} is not running", eng.name());
    }
    let prefix = format!("{}_", name.replace('-', "_"));
    let base = format!("http://127.0.0.1:{}", eng.port(&st));
    let list = r.output("curl", &["-sf", "--max-time", "10", &format!("{base}/_cat/indices/{prefix}*?h=index")])?;
    let names: Vec<&str> = list.split_whitespace().filter(|n| n.starts_with(&prefix)).collect();
    for n in &names {
        r.run_quiet("curl", &["-sf", "--max-time", "30", "-X", "DELETE", &format!("{base}/{n}")])?;
    }
    Ok(format!("Deleted {} index(es) starting with {prefix}", names.len()))
}

// ---------- PHP ----------

fn ca_bundle_if_any(paths: &Paths) -> Option<PathBuf> {
    paths.ca_bundle().exists().then(|| paths.ca_bundle())
}

fn write_php_files(paths: &Paths, minor: &str) -> Result<()> {
    fs::create_dir_all(paths.php_dir(minor))?;
    fs::write(paths.php_fpm_conf(minor), render::php_fpm_conf(paths, minor))?;
    fs::write(
        paths.php_ini(minor),
        render::php_ini(
            paths,
            minor,
            mail_enabled(paths).then(|| components::mailpit_bin(paths)).as_deref(),
            ca_bundle_if_any(paths).as_deref(),
        ),
    )?;
    Ok(())
}

fn ensure_php(paths: &Paths, r: &Runner, minor: &str) -> Result<()> {
    write_php_files(paths, minor)?;
    let name = php_service(minor);
    let args = vec![
        "-y".to_string(),
        s(&paths.php_fpm_conf(minor)),
        "-c".to_string(),
        s(&paths.php_ini(minor)),
    ];
    proc::start(r, paths, &name, &components::php_fpm_bin(paths, minor), &args, &[])?;
    proc::wait_until(r, &format!("PHP {minor}"), 20, || {
        proc::is_running(paths, &name) && paths.php_socket(minor).exists()
    })
    .map_err(|e| anyhow::anyhow!("{e}{}", log_tail(paths, &name)))
}

fn running_php(paths: &Paths) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(paths.run_dir()) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".pid") {
                if let Some(minor) = stem.strip_prefix("php-") {
                    if proc::is_running(paths, stem) {
                        out.push(minor.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out
}

fn enabled_sites(paths: &Paths) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(paths.enabled_dir()) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(site) = name.strip_suffix(".conf") {
                if true {
                    out.push(site.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

/// Stop PHP versions that no running site uses any more.
fn prune_php(paths: &Paths, r: &Runner) -> Result<()> {
    let reg = Registry::load(paths).unwrap_or_default();
    let in_use: Vec<String> = enabled_sites(paths)
        .iter()
        .filter_map(|n| reg.sites.get(n).map(|e| e.php.clone()))
        .collect();
    for minor in running_php(paths) {
        if !in_use.contains(&minor) {
            proc::stop(r, paths, &php_service(&minor))?;
            let _ = fs::remove_file(paths.php_socket(&minor));
        }
    }
    Ok(())
}

// ---------- web server and certificates ----------

fn tcp_open(port: u16) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_ok()
}

/// The Apache DevHost runs. In a dry run a missing Apache is not an error.
fn find_apache(r: &Runner) -> Result<Apache> {
    match apache::find() {
        Some(a) => Ok(a),
        None if r.dry_run => Ok(Apache {
            bin: PathBuf::from("/usr/sbin/httpd"),
            modules: PathBuf::from("/usr/libexec/apache2"),
            source: "macOS".into(),
        }),
        None => bail!("{}", apache::MISSING_HELP),
    }
}

pub fn apache_settings(paths: &Paths) -> ApacheSettings {
    ApacheSettings::load(&paths.apache_settings_file())
}

/// Write Apache's config and check that Apache accepts it. Apache stops serving if it reloads
/// a broken file, so nothing is reloaded before this passes.
fn write_apache_conf(paths: &Paths, r: &Runner, ap: &Apache) -> Result<()> {
    let (http, https) = web_ports();
    let settings = apache_settings(paths);
    fs::create_dir_all(paths.apache_dir().join("empty"))?;
    if !paths.apache_dir().join("mime.types").exists() {
        fs::write(paths.apache_dir().join("mime.types"), render::MIME_TYPES)?;
    }
    if let Some(dir) = paths.apache_error_log(&settings).parent() {
        fs::create_dir_all(dir).with_context(|| format!("could not create the log folder {}", dir.display()))?;
    }
    fs::write(paths.httpd_conf(), render::httpd_conf(paths, ap, &settings, http, https))?;
    r.run_quiet(&s(&ap.bin), &["-t", "-f", &s(&paths.httpd_conf())])
        .with_context(|| "Apache rejected the configuration")
}

/// Start Apache, or make the running one load the new site list and settings.
fn apache_up(paths: &Paths, r: &Runner) -> Result<()> {
    let (http, https) = web_ports();
    let ap = find_apache(r)?;
    write_apache_conf(paths, r, &ap)?;
    let conf = s(&paths.httpd_conf());
    if proc::is_running(paths, APACHE) {
        proc::reload_graceful_apache(paths, APACHE);
        return Ok(());
    }
    let args: Vec<String> = ["-f", &conf, "-D", "FOREGROUND"].iter().map(|x| x.to_string()).collect();
    proc::start(r, paths, APACHE, &ap.bin, &args, &[])?;
    proc::wait_until(r, "The web server", 20, || {
        if !proc::is_running(paths, APACHE) {
            return false;
        }
        tcp_open(http)
    })
    .map_err(|e| {
        let hint = if proc::is_running(paths, APACHE) {
            String::new()
        } else {
            format!(
                ". Ports {http} and {https} may be in use by MAMP, Valet, Herd or another Apache. Quit them and try again"
            )
        };
        anyhow::anyhow!("{e}{hint}{}", log_tail(paths, APACHE))
    })
}

fn file_signature(path: &Path) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let bytes = fs::read(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    Some(format!("{:016x}", h.finish()))
}

/// Make the browser trust the certificates DevHost makes. macOS asks for your password once.
fn trust_ca(paths: &Paths, r: &Runner) -> Result<()> {
    if r.dry_run {
        println!("$ security add-trusted-cert -r trustRoot -k login.keychain-db {}", paths.ca_cert().display());
        return Ok(());
    }
    let crt = paths.ca_cert();
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    let sig = file_signature(&crt).unwrap_or_default();
    if fs::read_to_string(paths.trust_marker()).map(|m| m.trim() == sig).unwrap_or(false) {
        return Ok(());
    }
    println!("Trusting DevHost's certificate authority (macOS may ask for your password)...");
    let keychain = format!("{}/Library/Keychains/login.keychain-db", env::var("HOME").unwrap_or_default());
    r.run_quiet("security", &["add-trusted-cert", "-r", "trustRoot", "-k", &keychain, &s(&crt)])
        .context("the certificate was not trusted. Sites will work, but the browser will show a warning until you allow it")?;
    fs::write(paths.trust_marker(), sig)?;
    Ok(())
}

/// System certificates plus DevHost's own, so PHP can call https://mysite.local itself
/// (WordPress does this for its scheduled tasks and site health checks).
/// Returns true if the bundle changed.
fn refresh_ca_bundle(paths: &Paths) -> bool {
    let root = paths.ca_cert();
    let Ok(mine) = fs::read_to_string(&root) else { return false };
    let system = ["/etc/ssl/cert.pem", "/etc/ssl/certs/ca-certificates.crt"]
        .iter()
        .find_map(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let bundle = format!("{system}\n{mine}");
    if fs::read_to_string(paths.ca_bundle()).map(|b| b == bundle).unwrap_or(false) {
        return false;
    }
    fs::write(paths.ca_bundle(), bundle).is_ok()
}

// ---------- sites ----------

/// Add a site (or bring it up to date) and start it.
pub fn start_site(paths: &Paths, r: &Runner, root: &Path) -> Result<SiteConfig> {
    let cfg = load_site(root)?;
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    paths.ensure_dirs()?;

    components::ensure(paths, r, &needed_for(&cfg))?;

    let mut reg = Registry::load(paths)?;
    reg.register(&cfg, &root)?;
    reg.save(paths)?;
    sync_hosts(r, &reg)?;

    ensure_mail(paths, r)?;
    if !skip_db() {
        enable_db(paths, r, site_db(&cfg))?;
    }
    ensure_db(paths, r, site_db(&cfg))?;
    ensure_search(paths, r)?;
    create_database(paths, r, &cfg)?;

    let (http, https) = web_ports();
    if cfg.https {
        tls::ensure_ca(paths, r)?;
        tls::ensure_site_cert(paths, r, &cfg.domain, &cfg.aliases)?;
    }
    fs::create_dir_all(paths.php_socket(&cfg.php).parent().unwrap_or(Path::new("/tmp")))?;
    fs::write(paths.enabled_file(&cfg.name), render::site_block(paths, &cfg, &root, http, https))?;
    apache_up(paths, r)?;

    if cfg.https {
        trust_ca(paths, r)?;
        if refresh_ca_bundle(paths) {
            for minor in running_php(paths) {
                write_php_files(paths, &minor)?;
                proc::reload_graceful(paths, &php_service(&minor));
            }
        }
    }
    ensure_php(paths, r, &cfg.php)?;
    prune_php(paths, r)?;
    Ok(cfg)
}

/// Make sure every registered domain points at this Mac.
pub fn sync_hosts(r: &Runner, reg: &Registry) -> Result<()> {
    let path = hosts_path();
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let updated = hosts::apply(&existing, &reg.domains());
    if updated == existing {
        return Ok(());
    }
    if env::var_os("DEVHOST_HOSTS_FILE").is_some() {
        fs::write(&path, updated)?;
        return Ok(());
    }
    if !r.dry_run {
        println!("Updating {} (your password may be needed)...", path.display());
    }
    r.write_privileged(&path, &updated)
}

fn disable_site(paths: &Paths, r: &Runner, name: &str) -> Result<()> {
    let _ = fs::remove_file(paths.enabled_file(name));
    if enabled_sites(paths).is_empty() {
        proc::stop(r, paths, APACHE)?;
    } else if proc::is_running(paths, APACHE) {
        apache_up(paths, r)?;
    }
    prune_php(paths, r)
}

pub fn stop_site(paths: &Paths, r: &Runner, name: &str) -> Result<()> {
    disable_site(paths, r, name)
}

/// Stop every site and every background program DevHost started.
pub fn shutdown_all(paths: &Paths, r: &Runner) -> Result<()> {
    for name in enabled_sites(paths) {
        let _ = fs::remove_file(paths.enabled_file(&name));
    }
    proc::stop(r, paths, APACHE)?;
    for minor in running_php(paths) {
        proc::stop(r, paths, &php_service(&minor))?;
        let _ = fs::remove_file(paths.php_socket(&minor));
    }
    proc::stop(r, paths, MAILPIT)?;
    for eng in Eng::ALL {
        proc::stop(r, paths, eng.proc())?;
    }
    for v in Db::ALL {
        proc::stop(r, paths, v.proc())?;
    }
    Ok(())
}

pub fn stop_all(paths: &Paths, r: &Runner) -> Result<Vec<String>> {
    let reg = Registry::load(paths)?;
    let names: Vec<String> = reg.sites.keys().cloned().collect();
    shutdown_all(paths, r)?;
    Ok(names)
}

/// Stop a site and forget it (its files and database are kept).
pub fn remove_site(paths: &Paths, r: &Runner, name: &str) -> Result<()> {
    let mut reg = Registry::load(paths)?;
    if !reg.sites.contains_key(name) {
        bail!("no site named '{name}'");
    }
    disable_site(paths, r, name)?;
    reg.remove(name);
    reg.save(paths)?;
    sync_hosts(r, &reg)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct SiteStatus {
    pub name: String,
    pub domain: String,
    pub url: String,
    pub php: String,
    pub https: bool,
    pub folder: String,
    pub database: String,
    pub mysql: String,
    pub aliases: Vec<String>,
    pub running: bool,
    pub search: bool,
    pub search_engine: String,
}

pub fn list_sites(paths: &Paths, _r: &Runner) -> Result<Vec<SiteStatus>> {
    let reg = Registry::load(paths)?;
    let web = proc::is_running(paths, APACHE);
    Ok(reg
        .sites
        .values()
        .map(|e| {
            let port_note = |https: bool| {
                let (h, hs) = web_ports();
                match (https, h, hs) {
                    (true, _, 443) | (false, 80, _) => String::new(),
                    (true, _, p) => format!(":{p}"),
                    (false, p, _) => format!(":{p}"),
                }
            };
            SiteStatus {
                name: e.name.clone(),
                domain: e.domain.clone(),
                url: format!("{}://{}{}", if e.https { "https" } else { "http" }, e.domain, port_note(e.https)),
                php: e.php.clone(),
                https: e.https,
                folder: e.root.to_string_lossy().into_owned(),
                mysql: e.mysql.clone(),
                database: load_site(&e.root)
                    .map(|c| c.db_name())
                    .unwrap_or_else(|_| format!("{}_db", e.name.replace('-', "_"))),
                aliases: e.aliases.clone(),
                running: web && paths.enabled_file(&e.name).exists(),
                search: e.search,
                search_engine: e.search_engine.clone(),
            }
        })
        .collect())
}

/// Switch a site to another PHP version and restart it.
pub fn set_php(paths: &Paths, r: &Runner, root: &Path, version: &str) -> Result<SiteConfig> {
    if !SUPPORTED_PHP.contains(&version) {
        bail!("PHP {version} is not available. Choose one of: {}", SUPPORTED_PHP.join(", "));
    }
    let mut cfg = load_site(root)?;
    cfg.php = version.to_string();
    cfg.save(&root.join(CONFIG_FILE))?;
    start_site(paths, r, root)
}

// ---------- aliases (extra addresses for one site) ----------

/// Apply a changed address list without going through a full start: no MySQL, PHP or
/// search checks, only what the addresses touch (config, /etc/hosts, certificate, Apache).
fn apply_addresses(paths: &Paths, r: &Runner, root: &Path, cfg: &SiteConfig) -> Result<()> {
    let mut reg = Registry::load(paths)?;
    reg.register(cfg, root)?; // refuses an address another site uses
    reg.save(paths)?;
    sync_hosts(r, &reg)?;
    if cfg.https {
        tls::ensure_ca(paths, r)?;
        tls::ensure_site_cert(paths, r, &cfg.domain, &cfg.aliases)?;
    }
    // A stopped site stays stopped: it picks the new addresses up when it starts.
    if paths.enabled_file(&cfg.name).exists() {
        let (http, https) = web_ports();
        fs::write(paths.enabled_file(&cfg.name), render::site_block(paths, cfg, root, http, https))?;
        apache_up(paths, r)?;
    }
    Ok(())
}

/// Change a registered site's folder and/or main address. The name, database, aliases and
/// other settings stay. No files are moved or deleted.
pub fn update_site(paths: &Paths, r: &Runner, name: &str, folder: Option<&Path>, domain: Option<&str>) -> Result<SiteConfig> {
    let old = Registry::load(paths)?;
    let Some(entry) = old.sites.get(name).cloned() else { bail!("no site named '{name}'") };
    let root = match folder {
        Some(f) => {
            if !f.is_dir() {
                bail!("{} is not a folder", f.display());
            }
            fs::canonicalize(f)?
        }
        None => entry.root.clone(),
    };
    if !root.is_dir() {
        bail!("the folder {} no longer exists. Choose where the site is now", entry.root.display());
    }
    if let Some(other) = old.sites.values().find(|e| e.name != name && e.root == root) {
        bail!("that folder is already used by the site '{}'", other.name);
    }

    // The settings come from the old folder. If it was moved or renamed, they moved with it.
    let from_file = |dir: &Path| SiteConfig::load(&dir.join(CONFIG_FILE)).ok().filter(|c| c.name == name);
    let mut cfg = from_file(&entry.root).or_else(|| from_file(&root)).unwrap_or_else(|| {
        let mut c = SiteConfig::new(name, &entry.domain, &entry.php);
        c.https = entry.https;
        c.mysql = entry.mysql.clone();
        c.aliases = entry.aliases.clone();
        c.search = entry.search;
        c.search_engine = entry.search_engine.clone();
        c
    });
    if let Some(d) = domain {
        if let Some(d) = split_addresses(d).first() {
            cfg.domain = d.clone();
        }
    }
    if !cfg.docroot_clean().is_empty() && !root.join(cfg.docroot_clean()).is_dir() {
        cfg.docroot = ".".into();
    }
    cfg.validate()?;

    let mut new = old.clone();
    new.remove(name);
    new.register(&cfg, &root)?; // refuses an address another site uses
    let enabled = paths.enabled_file(name);
    let previous = fs::read_to_string(&enabled).ok();
    new.save(paths)?;
    if let Err(e) = apply_addresses(paths, r, &root, &cfg) {
        // For example the password prompt was cancelled: put everything back.
        old.save(paths)?;
        if let Some(text) = previous {
            fs::write(&enabled, text)?;
        }
        return Err(e);
    }
    cfg.save(&root.join(CONFIG_FILE))?;
    Ok(cfg)
}

fn split_addresses(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let a = a.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_lowercase();
        if !a.is_empty() && !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// Add one or more extra addresses to a site (separated by spaces, commas or new lines).
/// Everything is done in one pass, so /etc/hosts asks for the password once.
pub fn add_alias(paths: &Paths, r: &Runner, name: &str, addresses: &str) -> Result<SiteConfig> {
    let new = split_addresses(addresses);
    if new.is_empty() {
        bail!("type an address such as kbwfinancial.local");
    }
    let root = site_root(paths, name)?;
    let file = root.join(CONFIG_FILE);
    let mut cfg = SiteConfig::load(&file)?;
    for a in &new {
        if cfg.aliases.contains(a) {
            bail!("{a} is already an alias of {name}");
        }
    }
    cfg.aliases.extend(new);
    cfg.validate()?;
    apply_addresses(paths, r, &root, &cfg)?;
    cfg.save(&file)?;
    Ok(cfg)
}

/// Remove an extra address from a site.
pub fn remove_alias(paths: &Paths, r: &Runner, name: &str, alias: &str) -> Result<SiteConfig> {
    let root = site_root(paths, name)?;
    let file = root.join(CONFIG_FILE);
    let mut cfg = SiteConfig::load(&file)?;
    let before = cfg.aliases.len();
    cfg.aliases.retain(|a| a != alias);
    if cfg.aliases.len() == before {
        bail!("{alias} is not an alias of {name}");
    }
    apply_addresses(paths, r, &root, &cfg)?;
    cfg.save(&file)?;
    Ok(cfg)
}

// ---------- database tools ----------

pub fn db_info(cfg: &SiteConfig) -> String {
    let st = Paths::discover().map(|p| Settings::load(&p)).unwrap_or_default();
    let v = site_db(cfg);
    let port = v.port(&st);
    // "localhost" reaches the right version by itself; an IP address needs the port.
    let host = if v == Db::V84 && port == 3306 { "'localhost' or '127.0.0.1'".to_string() } else { format!("'localhost' or '127.0.0.1:{port}'") };
    format!(
        "Database:  {db}\nUser:      {DB_USER}\nPassword:  {pw}\nMySQL:     {ver}\nPort:      {port}\nIn wp-config.php: DB_HOST {host}",
        db = cfg.db_name(),
        pw = st.mysql_password,
        ver = v.id(),
    )
}

pub fn db_import(paths: &Paths, r: &Runner, cfg: &SiteConfig, file: &Path) -> Result<()> {
    db_import_to(paths, r, site_db(cfg), &cfg.db_name(), file)
}

pub fn db_export(paths: &Paths, r: &Runner, cfg: &SiteConfig, file: &Path) -> Result<()> {
    db_export_from(paths, r, site_db(cfg), &cfg.db_name(), file)
}

const SYSTEM_DBS: [&str; 4] = ["information_schema", "performance_schema", "mysql", "sys"];

/// A database name that is safe to put inside backticks in SQL.
fn check_db_name(db: &str) -> Result<()> {
    if db.is_empty() || db.len() > 64 || db.chars().any(|c| c == '`' || c == '\\' || c == '/' || c.is_control()) {
        bail!("'{db}' is not a valid database name");
    }
    if SYSTEM_DBS.contains(&db.to_lowercase().as_str()) {
        bail!("'{db}' is a MySQL system database");
    }
    Ok(())
}

/// Import a .sql file into the named database (created if it does not exist).
pub fn db_import_to(paths: &Paths, r: &Runner, v: Db, db: &str, file: &Path) -> Result<()> {
    check_db_name(db)?;
    if !r.dry_run && !file.exists() {
        bail!("{} does not exist", file.display());
    }
    components::ensure(paths, r, &[v.component()])?;
    ensure_db(paths, r, v)?;
    mysql_exec(paths, r, v, &create_database_sql(db), true)?;
    let _progress = CopyProgress;
    let stage = format!("Importing {db} into MySQL {}", v.id());
    let on = |sent: f64| components::copy_progress(&stage, sent);
    load_dump(paths, r, v, db, &client_args(paths, v, true, &[db]), file, &on)
}

/// Feed a dump to a server, converted first when the server is 5.7. The file is not changed.
fn load_dump(paths: &Paths, r: &Runner, v: Db, db: &str, args: &[String], file: &Path, on: &dyn Fn(f64)) -> Result<()> {
    let program = s(&v.bin(paths, "mysql"));
    if v != Db::V57 || r.dry_run {
        return r.run_sql_file_progress(&program, &refs(args), file, on);
    }
    let folder = paths.home.join("backups");
    fs::create_dir_all(&folder)?;
    let copy = folder.join(format!("{db}-for-mysql-5.7.sql"));
    crate::mysql::dump_for_57(file, &copy).with_context(|| format!("could not prepare {} for MySQL 5.7", file.display()))?;
    let result = r.run_sql_file_progress(&program, &refs(args), &copy, on);
    let _ = fs::remove_file(&copy);
    result
}

pub fn db_export_from(paths: &Paths, r: &Runner, v: Db, db: &str, file: &Path) -> Result<()> {
    check_db_name(db)?;
    components::ensure(paths, r, &[v.component()])?;
    ensure_db(paths, r, v)?;
    let args = client_args(paths, v, true, &[db]);
    // Only for the progress figure, so a failure here must not stop the export.
    let mb = if r.dry_run { 0.0 } else { databases_on(paths, r, v).ok().and_then(|rows| rows.into_iter().find(|d| d.name == db)).map(|d| d.mb).unwrap_or(0.0) };
    let _progress = CopyProgress;
    let stage = format!("Exporting {db} from MySQL {}", v.id());
    export_watched(r, &s(&v.bin(paths, "mysqldump")), &refs(&args), file, mb, &stage, 1.0)
}

/// One database on a MySQL server.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DbEntry {
    pub name: String,
    pub tables: u32,
    pub mb: f64,
    /// The site that uses this database, if any.
    pub site: Option<String>,
    /// The MySQL version the database is on.
    pub mysql: String,
}

/// Parse `name<TAB>tables<TAB>mb` lines from the mysql client.
pub fn parse_db_rows(text: &str) -> Vec<DbEntry> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let name = p.next()?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let tables = p.next()?.trim().parse().ok()?;
            let mb = p.next()?.trim().parse().unwrap_or(0.0);
            Some(DbEntry { name, tables, mb, site: None, mysql: Db::V84.id().to_string() })
        })
        .collect()
}

/// The databases on one running server (not MySQL's own).
fn databases_on(paths: &Paths, r: &Runner, v: Db) -> Result<Vec<DbEntry>> {
    let sql = "SELECT s.schema_name, COUNT(t.table_name), COALESCE(ROUND(SUM(t.data_length + t.index_length) / 1048576, 1), 0) \
        FROM information_schema.schemata s LEFT JOIN information_schema.tables t ON t.table_schema = s.schema_name \
        WHERE s.schema_name NOT IN ('information_schema','performance_schema','mysql','sys') GROUP BY s.schema_name ORDER BY s.schema_name";
    let args = client_args(paths, v, true, &["-N", "-B", "-e", sql]);
    let mut rows = parse_db_rows(&r.output(&s(&v.bin(paths, "mysql")), &refs(&args))?);
    for row in &mut rows {
        row.mysql = v.id().to_string();
    }
    Ok(rows)
}

/// Every database on every running server, with the site that uses each one.
pub fn list_databases(paths: &Paths, r: &Runner) -> Result<Vec<DbEntry>> {
    let running: Vec<Db> = Db::ALL.into_iter().filter(|v| proc::is_running(paths, v.proc())).collect();
    if running.is_empty() {
        bail!("MySQL is not running. Press Start services first");
    }
    let mut rows = Vec::new();
    for v in running {
        rows.extend(databases_on(paths, r, v)?);
    }
    let reg = Registry::load(paths).unwrap_or_default();
    for e in reg.sites.values() {
        let db = load_site(&e.root).map(|c| c.db_name()).unwrap_or_else(|_| format!("{}_db", e.name.replace('-', "_")));
        for row in rows.iter_mut().filter(|d| d.name == db && d.mysql == e.mysql) {
            row.site = Some(e.name.clone());
        }
    }
    Ok(rows)
}

/// Delete a database and everything in it. Cannot be undone.
pub fn drop_database(paths: &Paths, r: &Runner, v: Db, db: &str) -> Result<()> {
    check_db_name(db)?;
    if !proc::is_running(paths, v.proc()) {
        bail!("MySQL {} is not running. Press Start services first", v.id());
    }
    mysql_exec(paths, r, v, &format!("DROP DATABASE `{db}`"), true)
}

/// Make a site use another database (`None`: back to `<name>_db`). The database is created if it is missing.
pub fn set_site_database(paths: &Paths, r: &Runner, name: &str, db: Option<&str>) -> Result<SiteConfig> {
    let root = site_root(paths, name)?;
    let file = root.join(CONFIG_FILE);
    let mut cfg = SiteConfig::load(&file)?;
    cfg.database = match db.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => {
            check_db_name(d)?;
            if !d.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                // SiteConfig::validate only allows letters, digits and underscores
                bail!("a site can only use a database named with letters, digits and underscores. Rename '{d}' first");
            }
            Some(d.to_string())
        }
        None => None,
    };
    cfg.validate()?;
    cfg.save(&file)?;
    if !skip_db() && proc::is_running(paths, site_db(&cfg).proc()) {
        create_database(paths, r, &cfg)?;
    }
    Ok(cfg)
}

/// Move a site to another MySQL version. Its database is copied when the new server does not
/// have it yet; a copy that is already there is never overwritten, and nothing is deleted
/// from the old server. Returns a sentence saying what happened.
pub fn set_site_mysql(paths: &Paths, r: &Runner, name: &str, version: &str) -> Result<String> {
    let Some(to) = Db::parse(version) else { bail!("MySQL {version} is not offered. Choose 8.4, 8.0 or 5.7") };
    let root = site_root(paths, name)?;
    let mut cfg = SiteConfig::load(&root.join(CONFIG_FILE))?;
    let from = site_db(&cfg);
    if from == to {
        return Ok(format!("{name} already uses MySQL {}", to.id()));
    }
    if !to.enabled(&Settings::load(paths)) {
        bail!("switch MySQL {} on first, on the MySQL page", to.id());
    }
    let mut note = format!("{name} now uses MySQL {}", to.id());
    if !skip_db() {
        if !r.dry_run {
            crate::mysql::check_can_run(to)?;
        }
        components::ensure(paths, r, &[to.component()])?;
        ensure_db(paths, r, to)?;
        note = format!("{note}. {}", copy_between(paths, r, from, to, &cfg.db_name())?);
    }
    cfg.mysql = to.id().to_string();
    apply_addresses(paths, r, &root, &cfg)?;
    cfg.save(&root.join(CONFIG_FILE))?;
    // Stop the old server when nothing needs it any more.
    let reg = Registry::load(paths)?;
    if !used_dbs(&reg).contains(&from) {
        proc::stop(r, paths, from.proc())?;
    }
    Ok(note)
}

/// Run mysqldump into `file`. It says nothing while it works, so the progress is the file's size
/// against the database's size (`mb`), filling `span` of the bar.
fn export_watched(r: &Runner, program: &str, args: &[&str], file: &Path, mb: f64, stage: &str, span: f64) -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let expected = (mb * 1_048_576.0).max(1.0);
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !finished.load(Ordering::Relaxed) {
                let size = fs::metadata(file).map(|m| m.len()).unwrap_or(0) as f64;
                components::copy_progress(stage, (size / expected).min(0.99) * span);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
        let result = r.run_to_file(program, args, file);
        finished.store(true, Ordering::Relaxed);
        result
    })
}

/// Takes the progress line away when a copy ends, however it ends.
struct CopyProgress;

impl Drop for CopyProgress {
    fn drop(&mut self) {
        components::copy_progress_clear();
    }
}

/// Copy one database from a version to another, unless the target already has it.
fn copy_between(paths: &Paths, r: &Runner, from: Db, to: Db, db: &str) -> Result<String> {
    let create = create_database_sql(db);
    if !r.dry_run {
        if databases_on(paths, r, to)?.iter().any(|d| d.name == db && d.tables > 0) {
            return Ok(format!("MySQL {} already had its own copy of {db}, which was left as it is", to.id()));
        }
        if !from.initialised(paths) {
            mysql_exec(paths, r, to, &create, true)?;
            return Ok(format!("{db} is a new, empty database"));
        }
    }
    components::ensure(paths, r, &[from.component()])?;
    ensure_db(paths, r, from)?;
    let mut mb = 0.0;
    if !r.dry_run {
        match databases_on(paths, r, from)?.iter().find(|d| d.name == db && d.tables > 0) {
            Some(d) => mb = d.mb,
            None => {
                mysql_exec(paths, r, to, &create, true)?;
                return Ok(format!("{db} had no tables, so it starts empty"));
            }
        }
    }
    let folder = paths.home.join("backups");
    if !r.dry_run {
        fs::create_dir_all(&folder)?;
    }
    let file = folder.join(format!("{db}-from-mysql-{}.sql", from.id()));
    let dump = client_args(paths, from, true, &["--single-transaction", "--routines", "--events", "--loose-set-gtid-purged=OFF", "--no-tablespaces", db]);
    let _progress = CopyProgress;
    let exporting = format!("Exporting {db} from MySQL {}", from.id());
    components::copy_progress(&exporting, 0.0);
    let exported = export_watched(r, &s(&from.bin(paths, "mysqldump")), &refs(&dump), &file, mb, &exporting, 0.4);
    exported.with_context(|| format!("could not export {db} from MySQL {}", from.id()))?;
    mysql_exec(paths, r, to, &create, true)?;
    let importing = format!("Importing {db} into MySQL {}", to.id());
    components::copy_progress(&importing, 0.4);
    let load = client_args(paths, to, true, &["--default-character-set=utf8mb4", db]);
    let on = |sent: f64| components::copy_progress(&importing, 0.4 + sent * 0.6);
    if let Err(e) = load_dump(paths, r, to, db, &load, &file, &on) {
        // Only the half-made copy is removed: the target had no tables before.
        let _ = mysql_exec(paths, r, to, &format!("DROP DATABASE `{db}`"), true);
        bail!("{db} could not be copied to MySQL {}, so it stays on {}. {e:#}", to.id(), from.id());
    }
    Ok(format!("{db} was copied from MySQL {} to {}", from.id(), to.id()))
}

/// Change the MySQL version of several databases at once. Each one is copied, and the old copy
/// stays. A site that uses one of them moves with it. One failure does not stop the others.
pub fn copy_databases(paths: &Paths, r: &Runner, items: &[(Db, String)], version: &str) -> Result<String> {
    let Some(to) = Db::parse(version) else { bail!("MySQL {version} is not offered. Choose 8.4, 8.0 or 5.7") };
    if !to.enabled(&Settings::load(paths)) {
        bail!("switch MySQL {} on first, on the MySQL page", to.id());
    }
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    let todo = items.iter().filter(|(from, _)| *from != to).count();
    let mut at = 0;
    for (from, db) in items {
        if *from == to {
            done.push(format!("{db} is already on MySQL {}", to.id()));
            continue;
        }
        components::copy_batch(at, todo);
        at += 1;
        match copy_one(paths, r, *from, to, db) {
            Ok(note) => done.push(note),
            Err(e) => failed.push(format!("{db}: {e:#}")),
        }
    }
    components::copy_batch(0, 1);
    if !failed.is_empty() {
        let rest = if done.is_empty() { String::new() } else { format!(". The others: {}", done.join(". ")) };
        bail!("Not changed: {}{rest}", failed.join(". "));
    }
    Ok(done.join(". "))
}

fn copy_one(paths: &Paths, r: &Runner, from: Db, to: Db, db: &str) -> Result<String> {
    check_db_name(db)?;
    let sites: Vec<String> = Registry::load(paths)?
        .sites
        .values()
        .filter(|e| e.mysql == from.id() && load_site(&e.root).map(|c| c.db_name() == db).unwrap_or(false))
        .map(|e| e.name.clone())
        .collect();
    if !sites.is_empty() {
        // Moving a site copies its database.
        let notes = sites.iter().map(|name| set_site_mysql(paths, r, name, to.id())).collect::<Result<Vec<_>>>()?;
        return Ok(notes.join(". "));
    }
    if skip_db() {
        return Ok(format!("{db} was not copied: database steps are switched off"));
    }
    if !r.dry_run {
        crate::mysql::check_can_run(to)?;
    }
    components::ensure(paths, r, &[to.component()])?;
    ensure_db(paths, r, to)?;
    copy_between(paths, r, from, to, db)
}

/// Offer a MySQL version to sites, or stop offering it. Its databases are always kept.
pub fn set_mysql_version(paths: &Paths, r: &Runner, version: &str, on: bool) -> Result<()> {
    let Some(v) = Db::parse(version) else { bail!("MySQL {version} is not offered. Choose 8.4, 8.0 or 5.7") };
    if v == Db::V84 {
        if on {
            return Ok(());
        }
        bail!("MySQL 8.4 is the default and stays on");
    }
    if on {
        if !r.dry_run {
            crate::mysql::check_can_run(v)?;
        }
        components::ensure(paths, r, &[v.component()])?;
        enable_db(paths, r, v)?;
        // Start it now if the other services are running.
        if proc::is_running(paths, APACHE) || proc::is_running(paths, Db::V84.proc()) {
            ensure_db(paths, r, v)?;
        }
        return Ok(());
    }
    let users: Vec<String> = Registry::load(paths)?.sites.values().filter(|e| e.mysql == v.id()).map(|e| e.name.clone()).collect();
    if !users.is_empty() {
        bail!("{} uses MySQL {}. Move it to another version first", users.join(", "), v.id());
    }
    proc::stop(r, paths, v.proc())?;
    let mut st = Settings::load(paths);
    st.mysql_versions.retain(|x| x != v.id());
    save_settings(paths, r, &st)
}

/// One version, for the MySQL page and the menus.
#[derive(Debug, Clone, Serialize)]
pub struct DbVersion {
    pub id: String,
    pub port: u16,
    pub enabled: bool,
    pub installed: bool,
    pub running: bool,
    /// Sites that use this version.
    pub sites: Vec<String>,
    /// Set while Apple Silicon needs a notice about Rosetta: is Rosetta installed.
    pub rosetta: Option<bool>,
}

pub fn mysql_versions(paths: &Paths) -> Vec<DbVersion> {
    let st = Settings::load(paths);
    let reg = Registry::load(paths).unwrap_or_default();
    Db::ALL
        .into_iter()
        .map(|v| DbVersion {
            id: v.id().to_string(),
            port: v.port(&st),
            enabled: v.enabled(&st),
            installed: v.component().installed(paths),
            running: proc::is_running(paths, v.proc()),
            sites: reg.sites.values().filter(|e| e.mysql == v.id()).map(|e| e.name.clone()).collect(),
            rosetta: crate::mysql::rosetta_notice(v, paths),
        })
        .collect()
}

/// Run WP-CLI for the site with the site's PHP version.
pub fn wp(paths: &Paths, r: &Runner, root: &Path, cfg: &SiteConfig, args: &[String]) -> Result<()> {
    components::ensure(paths, r, &[Component::WpCli, Component::Php(cfg.php.clone()), site_db(cfg).component()])?;
    ensure_db(paths, r, site_db(cfg))?;
    write_php_files(paths, &cfg.php)?;
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let wp_root = match cfg.docroot_clean().as_str() {
        "" => root.clone(),
        d => root.join(d),
    };
    let php = s(&components::php_cli_bin(paths, &cfg.php));
    let ini = s(&paths.php_ini(&cfg.php));
    let phar = s(&components::wpcli_phar(paths));
    let path_arg = format!("--path={}", wp_root.display());
    // Point PHP and the mysql client programs at this site's MySQL version.
    let socket = site_db(cfg).socket(paths);
    env::set_var("MYSQL_UNIX_PORT", &socket);
    let mysqli = format!("mysqli.default_socket={}", socket.display());
    let pdo = format!("pdo_mysql.default_socket={}", socket.display());
    let mut cmd: Vec<&str> = vec!["-c", &ini, "-d", &mysqli, "-d", &pdo, &phar, &path_arg];
    cmd.extend(args.iter().map(|a| a.as_str()));
    r.run(&php, &cmd)
}

pub fn open_url(r: &Runner, cfg: &SiteConfig) -> Result<()> {
    r.run("open", &[&cfg.url()])
}

// ---------- doctor ----------

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub label: String,
    pub ok: bool,
    pub hint: String,
}

/// Name of the program listening on `port`, if any (needs `lsof`, which macOS has).
fn port_owner(port: u16) -> Option<(i32, String)> {
    let out = Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpc"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut pid = None;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse::<i32>().ok();
        } else if let (Some(c), Some(p)) = (line.strip_prefix('c'), pid) {
            return Some((p, c.to_string()));
        }
    }
    None
}

fn port_check(paths: &Paths, port: u16, label: &str) -> Check {
    let ours = |pid: i32| {
        ["apache", "mysql", "mysql80", "mysql57", "mailpit", "search", "search7", "opensearch", "opensearch3"].iter().any(|n| {
            fs::read_to_string(paths.pid_file(n)).ok().and_then(|t| t.split_whitespace().next().and_then(|p| p.parse::<i32>().ok())) == Some(pid)
        })
    };
    match port_owner(port) {
        Some((pid, name)) if !ours(pid) => Check {
            label: label.to_string(),
            ok: false,
            hint: format!("Port {port} is used by '{name}'. Quit it (MAMP, Valet, Herd, Apache or another MySQL) and try again"),
        },
        _ => Check { label: label.to_string(), ok: true, hint: String::new() },
    }
}

/// Quick health check of everything DevHost depends on.
pub fn doctor(paths: &Paths, _r: &Runner) -> Vec<Check> {
    let mut out = Vec::new();
    let missing: Vec<String> = core_set()
        .iter()
        .filter(|c| !c.installed(paths))
        .map(|c| c.label())
        .collect();
    out.push(Check {
        label: "Programs are downloaded (web server, PHP, database, mail)".into(),
        ok: missing.is_empty(),
        hint: format!("Still to download: {}. Run `devhost setup`", missing.join(", ")),
    });
    let found = apache::find();
    out.push(Check {
        label: match &found {
            Some(a) => format!("Apache found ({})", a.source),
            None => "Apache found".into(),
        },
        ok: found.is_some(),
        hint: apache::MISSING_HELP.into(),
    });
    let (http, https) = web_ports();
    if !proc::is_running(paths, APACHE) {
        out.push(port_check(paths, http, &format!("Port {http} is free for the web server")));
        out.push(port_check(paths, https, &format!("Port {https} is free for the web server")));
    }
    if !skip_db() {
        let st = Settings::load(paths);
        for v in used_dbs(&Registry::load(paths).unwrap_or_default()) {
            if !proc::is_running(paths, v.proc()) {
                let mp = v.port(&st);
                out.push(port_check(paths, mp, &format!("Port {mp} is free for the database")));
            }
        }
    }
    let st = Settings::load(paths);
    for eng in Eng::ALL.iter().filter(|e| e.enabled(&st)) {
        out.push(Check {
            label: format!("{} is installed", eng.name()),
            ok: eng.component().installed(paths),
            hint: "It installs the next time you press Start services".into(),
        });
        if !proc::is_running(paths, eng.proc()) {
            let port = eng.port(&st);
            out.push(port_check(paths, port, &format!("Port {port} is free for {}", eng.name())));
        }
    }
    let reg = Registry::load(paths).unwrap_or_default();
    let hosts_text = fs::read_to_string(hosts_path()).unwrap_or_default();
    let missing: Vec<String> = reg
        .domains()
        .into_iter()
        .filter(|d| !hosts_text.contains(&format!("127.0.0.1 {d}")))
        .collect();
    out.push(Check {
        label: "Site domains are in /etc/hosts".into(),
        ok: missing.is_empty(),
        hint: format!("Missing: {}. Run `devhost hosts sync`", missing.join(", ")),
    });
    if reg.sites.values().any(|e| e.https) && cfg!(target_os = "macos") {
        let trusted = paths.trust_marker().exists();
        out.push(Check {
            label: "Browser trusts DevHost's certificates (HTTPS)".into(),
            ok: trusted,
            hint: "Start an HTTPS site and allow the macOS password prompt. In Firefox, turn on security.enterprise_roots.enabled".into(),
        });
    }
    out
}

pub fn hosts_sync(paths: &Paths, r: &Runner) -> Result<()> {
    let reg = Registry::load(paths)?;
    sync_hosts(r, &reg)
}

/// Options for creating a new site (the app's "Add site" form).
#[derive(Debug, Clone)]
pub struct NewSite {
    pub folder: PathBuf,
    pub name: Option<String>,
    pub domain: Option<String>,
    pub php: String,
    pub docroot: String,
    pub https: bool,
    /// Use this existing database instead of `<name>_db`.
    pub database: Option<String>,
    /// MySQL version, when it is not the default.
    pub mysql: Option<String>,
}

/// Create `devhost.yaml` in a project folder. If the folder already has one, it is kept.
/// Returns the config and whether a new file was written.
pub fn init_site(new: &NewSite, force: bool) -> Result<(SiteConfig, bool)> {
    use crate::config::slugify;
    if !new.folder.is_dir() {
        bail!("{} is not a folder", new.folder.display());
    }
    let file = new.folder.join(CONFIG_FILE);
    if let Some(db) = new.database.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        check_db_name(db)?;
    }
    if file.exists() && !force {
        let mut cfg = SiteConfig::load(&file)?;
        if let Some(v) = new.mysql.as_deref().filter(|v| *v != crate::mysql::DEFAULT_VERSION) {
            if cfg.mysql != v {
                cfg.mysql = v.to_string();
                cfg.validate()?;
                cfg.save(&file)?;
            }
        }
        // A database typed or picked now wins over the one saved in the folder earlier.
        if let Some(db) = new.database.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            if cfg.db_name() != db {
                cfg.database = Some(db.to_string());
                cfg.validate()?;
                cfg.save(&file)?;
            }
        }
        return Ok((cfg, false));
    }
    let folder_name = new
        .folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match new.name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => slugify(&folder_name),
    };
    let domain = match new.domain.as_deref().map(str::trim) {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => format!("{name}.local"),
    };
    let mut cfg = SiteConfig::new(&name, &domain, &new.php);
    cfg.docroot = if new.docroot.trim().is_empty() { ".".into() } else { new.docroot.trim().to_string() };
    cfg.https = new.https;
    cfg.database = new.database.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string);
    if let Some(v) = &new.mysql {
        cfg.mysql = v.clone();
    }
    cfg.validate()?;
    cfg.save(&file)?;
    Ok((cfg, true))
}

/// Folder of a registered site.
pub fn site_root(paths: &Paths, name: &str) -> Result<PathBuf> {
    let reg = Registry::load(paths)?;
    match reg.sites.get(name) {
        Some(e) => Ok(e.root.clone()),
        None => bail!("no site named '{name}'"),
    }
}

/// Start a site that is already registered.
pub fn start_site_named(paths: &Paths, r: &Runner, name: &str) -> Result<SiteConfig> {
    let root = site_root(paths, name)?;
    start_site(paths, r, &root)
}

/// Switch a registered site to another PHP version and restart it.
pub fn set_php_named(paths: &Paths, r: &Runner, name: &str, version: &str) -> Result<SiteConfig> {
    let root = site_root(paths, name)?;
    set_php(paths, r, &root, version)
}

/// What happened when the services were started.
#[derive(Debug, Clone, Serialize, Default)]
pub struct StartReport {
    pub started: Vec<String>,
    /// Sites that could not start, as "name: reason".
    pub failed: Vec<String>,
}

/// Start everything: web server, PHP, database, mail catcher, and every registered site.
/// One site failing (for example a folder that was moved) does not stop the others.
pub fn start_services(paths: &Paths, r: &Runner) -> Result<StartReport> {
    paths.ensure_dirs()?;
    components::ensure(paths, r, &core_set())?;
    ensure_mail(paths, r)?;
    ensure_db(paths, r, Db::V84)?;
    ensure_search(paths, r)?;
    let reg = Registry::load(paths)?;
    let roots: Vec<(String, PathBuf)> = reg.sites.values().map(|e| (e.name.clone(), e.root.clone())).collect();
    Ok(start_sites(paths, r, &roots))
}

/// Start many sites in one pass. The shared work (programs, /etc/hosts, databases, the
/// web server reload, the trust step) happens once instead of once per site, which is
/// what makes "Start services" fast with dozens of sites. One site failing does not stop the others.
fn start_sites(paths: &Paths, r: &Runner, sites: &[(String, PathBuf)]) -> StartReport {
    let mut report = StartReport::default();
    let mut ready: Vec<(SiteConfig, PathBuf)> = Vec::new();
    for (name, root) in sites {
        match load_site(root) {
            Ok(cfg) => ready.push((cfg, fs::canonicalize(root).unwrap_or_else(|_| root.clone()))),
            Err(e) => report.failed.push(format!("{name}: {e:#}")),
        }
    }
    if ready.is_empty() {
        return report;
    }
    let step = |label: &str, res: Result<()>, report: &mut StartReport| -> bool {
        if let Err(e) = res {
            report.failed.push(format!("{label}: {e:#}"));
            false
        } else {
            true
        }
    };

    // Programs every site needs, fetched once.
    let mut needed: Vec<Component> = Vec::new();
    for (cfg, _) in &ready {
        for c in needed_for(cfg) {
            if !needed.contains(&c) {
                needed.push(c);
            }
        }
    }
    if !step("downloads", components::ensure(paths, r, &needed), &mut report) {
        return report;
    }

    // Register every site and write /etc/hosts once (one password prompt).
    let mut reg = Registry::load(paths).unwrap_or_default();
    let mut ok: Vec<(SiteConfig, PathBuf)> = Vec::new();
    for (cfg, root) in ready {
        match reg.register(&cfg, &root) {
            Ok(()) => ok.push((cfg, root)),
            Err(e) => report.failed.push(format!("{}: {e:#}", cfg.name)),
        }
    }
    if !step("registry", reg.save(paths), &mut report) || !step("/etc/hosts", sync_hosts(r, &reg), &mut report) {
        return report;
    }

    // Databases: one server and one statement per MySQL version in use.
    if !skip_db() {
        for v in Db::ALL {
            let sql: Vec<String> = ok.iter().filter(|(c, _)| site_db(c) == v).map(|(c, _)| create_database_sql(&c.db_name())).collect();
            if sql.is_empty() {
                continue;
            }
            let res = enable_db(paths, r, v)
                .and_then(|_| ensure_db(paths, r, v))
                .and_then(|_| mysql_exec(paths, r, v, &sql.join("; "), true));
            step(&format!("MySQL {}", v.id()), res, &mut report);
        }
    }

    // Certificates and the Apache files for every site, then ONE Apache reload.
    let (http, https) = web_ports();
    if ok.iter().any(|(c, _)| c.https) {
        step("certificate authority", tls::ensure_ca(paths, r).map(|_| ()), &mut report);
    }
    let mut written: Vec<(SiteConfig, PathBuf)> = Vec::new();
    for (cfg, root) in ok {
        let res: Result<()> = (|| {
            if cfg.https {
                tls::ensure_site_cert(paths, r, &cfg.domain, &cfg.aliases)?;
            }
            fs::create_dir_all(paths.php_socket(&cfg.php).parent().unwrap_or(Path::new("/tmp")))?;
            fs::write(paths.enabled_file(&cfg.name), render::site_block(paths, &cfg, &root, http, https))?;
            Ok(())
        })();
        match res {
            Ok(()) => written.push((cfg, root)),
            Err(e) => report.failed.push(format!("{}: {e:#}", cfg.name)),
        }
    }
    if written.is_empty() {
        return report;
    }
    if !step("web server", apache_up(paths, r), &mut report) {
        return report;
    }

    if written.iter().any(|(c, _)| c.https) {
        step("certificate trust", trust_ca(paths, r), &mut report);
        if refresh_ca_bundle(paths) {
            for minor in running_php(paths) {
                let _ = write_php_files(paths, &minor);
                proc::reload_graceful(paths, &php_service(&minor));
            }
        }
    }

    // One PHP process per version in use.
    let mut versions: Vec<String> = Vec::new();
    for (cfg, _) in &written {
        if !versions.contains(&cfg.php) {
            versions.push(cfg.php.clone());
        }
    }
    let mut bad_php: Vec<String> = Vec::new();
    for v in &versions {
        if let Err(e) = ensure_php(paths, r, v) {
            report.failed.push(format!("PHP {v}: {e:#}"));
            bad_php.push(v.clone());
        }
    }
    let _ = prune_php(paths, r);
    for (cfg, _) in written {
        if !bad_php.contains(&cfg.php) {
            report.started.push(cfg.name);
        }
    }
    report
}

/// Stop everything DevHost runs. Safe to call when nothing is running.
pub fn stop_services(paths: &Paths, r: &Runner) -> Result<()> {
    shutdown_all(paths, r)
}

/// True when every base program is downloaded.
pub fn is_ready(paths: &Paths) -> bool {
    all_installed(paths)
}

// ---------- Apache settings (modules and log file) ----------

/// Every module this Apache has, with its on/off state.
pub fn apache_modules(paths: &Paths) -> Result<Vec<apache::ModuleInfo>> {
    let ap = apache::find().ok_or_else(|| anyhow::anyhow!("{}", apache::MISSING_HELP))?;
    Ok(ap.module_list(&apache_settings(paths)))
}

/// Save new settings and make Apache use them. If Apache rejects them (a module that needs
/// another, a log folder that cannot be created), the old settings are put back.
pub fn apply_apache_settings(paths: &Paths, r: &Runner, new: ApacheSettings) -> Result<()> {
    paths.ensure_dirs()?;
    let old = apache_settings(paths);
    if old == new {
        return Ok(());
    }
    new.save(&paths.apache_settings_file())?;
    let ap = find_apache(r)?;
    let result = if proc::is_running(paths, APACHE) {
        apache_up(paths, r)
    } else {
        write_apache_conf(paths, r, &ap)
    };
    if let Err(e) = result {
        old.save(&paths.apache_settings_file())?;
        let _ = write_apache_conf(paths, r, &ap);
        bail!("Apache did not accept that change, so nothing was changed. {e:#}");
    }
    Ok(())
}

/// Turn one Apache module on or off.
pub fn set_apache_module(paths: &Paths, r: &Runner, name: &str, on: bool) -> Result<()> {
    let short = name.strip_suffix("_module").unwrap_or(name);
    let ap = find_apache(r)?;
    if !ap.available_modules().iter().any(|m| m == short) {
        bail!("this Apache has no module named '{short}'");
    }
    if !on && Apache::is_locked(short) {
        bail!("{short}_module is needed by DevHost and cannot be turned off");
    }
    let mut s = apache_settings(paths);
    s.set_module(short, on);
    apply_apache_settings(paths, r, s)
}

/// Where Apache writes its error log. `None` puts it back in `~/devhost/logs`.
pub fn set_apache_log(paths: &Paths, r: &Runner, path: Option<&str>) -> Result<()> {
    let mut s = apache_settings(paths);
    s.error_log = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let p = if let Some(rest) = p.strip_prefix("~/") {
                format!("{}/{}", env::var("HOME").unwrap_or_default(), rest)
            } else {
                p.to_string()
            };
            if !p.starts_with('/') {
                bail!("give the full path of the log file, starting with /");
            }
            if Path::new(&p).is_dir() {
                bail!("{p} is a folder. Give the log file itself, like {p}/apache_error.log");
            }
            Some(p)
        }
        None => None,
    };
    apply_apache_settings(paths, r, s)
}

// ---------- ports and MySQL settings ----------

/// What the Ports and MySQL pages show. The password itself is never sent to the screen.
#[derive(Debug, Clone, Serialize)]
pub struct SettingsView {
    pub http_port: u16,
    pub https_port: u16,
    pub mysql_port: u16,
    pub mysql_network: bool,
    pub mysql_enabled: bool,
    pub mysql_log: String,
    pub password_is_default: bool,
    pub mysql_running: bool,
    pub mysql_versions: Vec<DbVersion>,
}

pub fn settings_view(paths: &Paths) -> SettingsView {
    let st = Settings::load(paths);
    let (http_port, https_port) = web_ports();
    SettingsView {
        http_port,
        https_port,
        mysql_port: st.mysql_port,
        mysql_network: st.mysql_network,
        mysql_enabled: st.mysql_enabled,
        mysql_log: mysql_log_path(paths, &st).display().to_string(),
        password_is_default: st.mysql_password == settings::DEFAULT_DB_PASSWORD,
        mysql_running: proc::is_running(paths, Db::V84.proc()),
        mysql_versions: mysql_versions(paths),
    }
}

fn mysql_log_path(paths: &Paths, st: &Settings) -> PathBuf {
    match st.mysql_log.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => paths.log_file("mysql-error"),
    }
}

/// Restart MySQL so it reads its new settings. Does nothing when it is not running.
/// Restart every running server so that it reads its new settings.
fn restart_mysql(paths: &Paths, r: &Runner) -> Result<()> {
    for v in Db::ALL {
        if proc::is_running(paths, v.proc()) {
            proc::stop(r, paths, v.proc())?;
            ensure_db(paths, r, v)?;
        }
    }
    Ok(())
}

pub fn change_mysql_password(paths: &Paths, r: &Runner, new: &str) -> Result<()> {
    if new.trim().is_empty() || new.len() > 64 || new.chars().any(|c| c.is_control()) {
        bail!("choose a password of 1 to 64 characters, with no line breaks");
    }
    if !proc::is_running(paths, Db::V84.proc()) {
        bail!("start the services first, then change the password");
    }
    let pw = settings::sql_quote(new);
    let sql = format!(
        "ALTER USER IF EXISTS 'root'@'localhost' IDENTIFIED WITH mysql_native_password BY '{pw}'; \
         ALTER USER IF EXISTS 'root'@'127.0.0.1' IDENTIFIED WITH mysql_native_password BY '{pw}'; \
         ALTER USER IF EXISTS 'root'@'::1' IDENTIFIED WITH mysql_native_password BY '{pw}'; \
         FLUSH PRIVILEGES;"
    );
    // Every version that has data gets the new password. All of them must be running first,
    // so a server that cannot start leaves the password unchanged everywhere.
    let versions: Vec<Db> = Db::ALL.into_iter().filter(|v| *v == Db::V84 || v.initialised(paths)).collect();
    let was_stopped: Vec<Db> = versions.iter().copied().filter(|v| !proc::is_running(paths, v.proc())).collect();
    for v in &versions {
        components::ensure(paths, r, &[v.component()])?;
        ensure_db(paths, r, *v)?;
    }
    for v in &versions {
        mysql_exec(paths, r, *v, &sql, true)?;
    }
    for v in was_stopped {
        proc::stop(r, paths, v.proc())?;
    }
    let mut st = Settings::load(paths);
    st.mysql_password = new.to_string();
    if !r.dry_run {
        st.save(paths)?;
    }
    Ok(())
}

fn save_settings(paths: &Paths, r: &Runner, st: &Settings) -> Result<()> {
    if r.dry_run {
        return Ok(());
    }
    paths.ensure_dirs()?;
    st.save(paths)
}

/// Let other computers connect to MySQL (or only this Mac).
pub fn set_mysql_network(paths: &Paths, r: &Runner, on: bool) -> Result<()> {
    let mut st = Settings::load(paths);
    if on && st.mysql_password == settings::DEFAULT_DB_PASSWORD {
        bail!("change the database password first. Anyone on your network could log in as root with the default one");
    }
    if st.mysql_network == on {
        return Ok(());
    }
    st.mysql_network = on;
    save_settings(paths, r, &st)?;
    restart_mysql(paths, r)
}

/// Where MySQL writes its error log. `None` puts it back in `~/devhost/logs`.
pub fn set_mysql_log(paths: &Paths, r: &Runner, path: Option<&str>) -> Result<()> {
    let mut st = Settings::load(paths);
    let old = st.clone();
    st.mysql_log = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let p = match p.strip_prefix("~/") {
                Some(rest) => format!("{}/{}", env::var("HOME").unwrap_or_default(), rest),
                None => p.to_string(),
            };
            if !p.starts_with('/') {
                bail!("give the full path of the log file, starting with /");
            }
            if Path::new(&p).is_dir() {
                bail!("{p} is a folder. Give the log file itself, like {p}/mysql_error.log");
            }
            if let Some(dir) = Path::new(&p).parent() {
                fs::create_dir_all(dir).with_context(|| format!("could not create the log folder {}", dir.display()))?;
            }
            Some(p)
        }
        None => None,
    };
    if st == old {
        return Ok(());
    }
    save_settings(paths, r, &st)?;
    if let Err(e) = restart_mysql(paths, r) {
        save_settings(paths, r, &old)?;
        let _ = restart_mysql(paths, r);
        bail!("MySQL did not start with that log file, so nothing was changed. {e:#}");
    }
    Ok(())
}

/// Include MySQL when starting services (off: sites that need no database start without it).
pub fn set_mysql_enabled(paths: &Paths, r: &Runner, on: bool) -> Result<()> {
    let mut st = Settings::load(paths);
    st.mysql_enabled = on;
    save_settings(paths, r, &st)?;
    if !on {
        for v in Db::ALL {
            proc::stop(r, paths, v.proc())?;
        }
    }
    Ok(())
}

fn port_busy(paths: &Paths, port: u16) -> Option<String> {
    let _ = paths;
    port_owner(port).map(|(_, name)| name)
}

/// Use other ports for the web server (http and https) and MySQL. Running services are
/// restarted on the new ports; if a port is taken by another program nothing changes.
pub fn apply_ports(paths: &Paths, r: &Runner, http: u16, https: u16, mysql: u16) -> Result<StartReport> {
    if http < 2 || https < 2 {
        bail!("web ports must be between 2 and 65535");
    }
    if mysql < 1024 {
        bail!("the MySQL port must be between 1024 and 65535");
    }
    if [http, https, mysql].iter().any(|p| *p == 3309 || *p == 3310) {
        bail!("ports 3309 and 3310 are kept for MySQL 5.7 and 8.0");
    }
    if http == https || http == mysql || https == mysql {
        bail!("each service needs its own port");
    }
    let old = Settings::load(paths);
    let mut new = old.clone();
    new.http_port = http;
    new.https_port = https;
    new.mysql_port = mysql;
    if new == old {
        return Ok(StartReport::default());
    }
    let was_running = proc::is_running(paths, APACHE) || Db::ALL.into_iter().any(|v| proc::is_running(paths, v.proc()));
    if was_running {
        shutdown_all(paths, r)?;
    }
    let taken: Vec<String> = [(http, old.http_port), (https, old.https_port), (mysql, old.mysql_port)]
        .iter()
        .filter(|(new_p, old_p)| new_p != old_p)
        .filter_map(|(p, _)| port_busy(paths, *p).map(|n| format!("port {p} is used by '{n}'")))
        .collect();
    if !taken.is_empty() {
        let report = if was_running { start_services(paths, r).ok() } else { None };
        let _ = report;
        bail!("nothing was changed: {}. Quit that program or pick another port", taken.join(", "));
    }
    save_settings(paths, r, &new)?;
    if was_running {
        return start_services(paths, r);
    }
    Ok(StartReport::default())
}

/// Pick ports that are free right now, preferring the standard ones.
pub fn detect_free_ports(paths: &Paths) -> (u16, u16, u16) {
    let st = Settings::load(paths);
    let ours_web = proc::is_running(paths, APACHE);
    let ours_db = proc::is_running(paths, Db::V84.proc());
    let pick = |wanted: &[u16], current: u16, ours: bool, avoid: &[u16]| {
        wanted
            .iter()
            .copied()
            .find(|p| !avoid.contains(p) && ((ours && *p == current) || port_owner(*p).is_none()))
            .unwrap_or(current)
    };
    let http = pick(&[80, 8080, 8081, 8000, 8888], st.http_port, ours_web, &[]);
    let https = pick(&[443, 8443, 8444, 4443, 8890], st.https_port, ours_web, &[http]);
    let mysql = pick(&[3306, 3307, 3308, 8889], st.mysql_port, ours_db, &[http, https]);
    (http, https, mysql)
}

#[cfg(test)]
mod db_tests {
    use super::*;

    #[test]
    fn parses_database_rows() {
        let rows = parse_db_rows("achsedu_db\t42\t12.5\nusd-new\t0\t0\n\nbad\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], DbEntry { name: "achsedu_db".into(), tables: 42, mb: 12.5, site: None, mysql: "8.4".into() });
        assert_eq!(rows[1].name, "usd-new");
    }

    #[test]
    fn database_names_are_checked() {
        assert!(check_db_name("usd-new").is_ok());
        assert!(check_db_name("a`b").is_err());
        assert!(check_db_name("mysql").is_err());
        assert!(check_db_name("").is_err());
    }
}
