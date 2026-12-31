//! Import sites from MAMP Pro. MAMP Pro writes every host into Apache config files;
//! we read the HTTPS one (`httpd-ssl.conf`) for the domain, folder and PHP version.

use crate::mysql::Db;
use crate::config::{slugify, SiteConfig, DEFAULT_PHP, SUPPORTED_PHP, CONFIG_FILE};
use crate::engine;
use crate::paths::Paths;
use crate::registry::Registry;
use crate::runtime::Runner;
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_CONF_DIR: &str = "/Library/Application Support/appsolute/MAMP PRO/conf";

#[derive(Debug, Clone, PartialEq)]
pub struct MampHost {
    pub domain: String,
    pub folder: PathBuf,
    /// PHP version as MAMP names it, such as "8.2.0".
    pub php_full: Option<String>,
    /// Extra addresses (MAMP Pro's Aliases list).
    pub aliases: Vec<String>,
}

impl MampHost {
    /// The closest PHP minor version DevHost offers. The bool is true when it had to change.
    pub fn php_minor(&self) -> (String, bool) {
        let Some(full) = &self.php_full else { return (DEFAULT_PHP.to_string(), false) };
        let minor: String = full.split('.').take(2).collect::<Vec<_>>().join(".");
        if SUPPORTED_PHP.contains(&minor.as_str()) {
            (minor, false)
        } else {
            (SUPPORTED_PHP[0].to_string(), true)
        }
    }
}

fn quoted(line: &str, key: &str) -> Option<String> {
    let rest = line.trim().strip_prefix(key)?.trim();
    Some(rest.trim_matches('"').trim().to_string())
}

/// Read the hosts out of MAMP Pro's Apache config text.
pub fn parse_hosts(text: &str) -> Vec<MampHost> {
    let mut out: Vec<MampHost> = Vec::new();
    let mut cur: Option<MampHost> = None;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("<VirtualHost") {
            cur = Some(MampHost { domain: String::new(), folder: PathBuf::new(), php_full: None, aliases: Vec::new() });
        } else if l.starts_with("</VirtualHost") {
            if let Some(h) = cur.take() {
                let real = !h.domain.is_empty()
                    && !h.domain.starts_with("___")
                    && h.domain != "localhost"
                    && !h.folder.as_os_str().is_empty();
                if real && !out.iter().any(|o| o.domain == h.domain) {
                    let mut h = h;
                    h.aliases.retain(|a| *a != h.domain);
                    out.push(h);
                }
            }
        } else if let Some(h) = cur.as_mut() {
            if let Some(v) = quoted(l, "ServerName") {
                h.domain = v.split(':').next().unwrap_or("").trim().to_lowercase();
            } else if let Some(v) = quoted(l, "ServerAlias") {
                for a in v.split_whitespace() {
                    let a = a.trim_matches('"').to_lowercase();
                    if crate::config::valid_domain(&a) && !h.aliases.contains(&a) {
                        h.aliases.push(a);
                    }
                }
            } else if let Some(v) = quoted(l, "DocumentRoot") {
                h.folder = PathBuf::from(v);
            } else if l.starts_with("Action php-fastcgi") {
                // Action php-fastcgi "/fcgi-bin/php8.2.0.fcgi"
                if let Some(start) = l.find("/php") {
                    let v: String = l[start + 4..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
                    let v = v.trim_end_matches('.').to_string();
                    if !v.is_empty() {
                        h.php_full = Some(v);
                    }
                }
            }
        }
    }
    out
}

/// The database a WordPress site is configured for (so wp-config.php needs no edit).
pub fn wp_database(folder: &Path) -> Option<String> {
    for dir in [folder.to_path_buf(), folder.parent()?.to_path_buf()] {
        if let Ok(text) = fs::read_to_string(dir.join("wp-config.php")) {
            for line in text.lines() {
                if line.contains("DB_NAME") && !line.trim_start().starts_with("//") {
                    let parts: Vec<&str> = line.split('\'').collect();
                    if parts.len() >= 4 {
                        return Some(parts[3].to_string());
                    }
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ImportLine {
    pub domain: String,
    pub folder: PathBuf,
    pub php: String,
    pub database: Option<String>,
    pub status: String,
    pub ok: bool,
    /// True when importing adds something for this site (the site itself or new aliases).
    pub changes: bool,
}

/// Look at MAMP Pro's hosts and (when `apply`) add each one to DevHost.
/// Nothing is started, MAMP is not changed, and sites that already exist are left alone.
/// Domains listed in `skip` are not touched.
pub fn import(paths: &Paths, r: &Runner, conf_dir: &Path, apply: bool, skip: &[String]) -> Result<Vec<ImportLine>> {
    let file = conf_dir.join("httpd-ssl.conf");
    let text = fs::read_to_string(&file)
        .with_context(|| format!("could not read {}. Is MAMP Pro installed?", file.display()))?;
    let hosts = parse_hosts(&text);
    if hosts.is_empty() {
        bail!("no sites found in {}", file.display());
    }
    let mut reg = Registry::load(paths)?;
    let mut lines = Vec::new();
    for h in hosts {
        let (php, changed) = h.php_minor();
        let database = wp_database(&h.folder);
        let mut line = ImportLine {
            domain: h.domain.clone(),
            folder: h.folder.clone(),
            php: php.clone(),
            database: database.clone(),
            status: String::new(),
            ok: true,
            changes: false,
        };
        if skip.contains(&h.domain) {
            line.status = "skipped by you".into();
            lines.push(line);
            continue;
        }
        if !h.folder.is_dir() {
            line.status = "skipped: folder not found".into();
            line.ok = false;
            lines.push(line);
            continue;
        }
        if reg.domains().contains(&h.domain) {
            line.status = "already in DevHost".into();
            // Bring over aliases the site does not have yet.
            let entry = reg.sites.values().find(|e| e.domain == h.domain).cloned();
            if let Some(e) = entry {
                let used = reg.domains();
                let fresh: Vec<String> = h.aliases.iter().filter(|a| !used.contains(a)).cloned().collect();
                if !fresh.is_empty() {
                    line.changes = true;
                    line.status = format!("already in DevHost, {} alias(es) {}", fresh.len(), if apply { "added" } else { "to add" });
                    if apply {
                        let file = e.root.join(CONFIG_FILE);
                        if let Ok(mut c) = SiteConfig::load(&file) {
                            c.aliases.extend(fresh);
                            if c.validate().is_ok() && reg.register(&c, &e.root).is_ok() {
                                c.save(&file)?;
                            } else {
                                line.status = "already in DevHost (aliases not added)".into();
                                line.changes = false;
                            }
                        }
                    }
                }
            }
            lines.push(line);
            continue;
        }
        let cfg_path = h.folder.join(CONFIG_FILE);
        let cfg = if cfg_path.exists() {
            SiteConfig::load(&cfg_path)?
        } else {
            let stem = h.domain.rsplit_once('.').map(|(a, _)| a).unwrap_or(&h.domain);
            let mut name = slugify(stem);
            let mut n = 2;
            while reg.sites.contains_key(&name) {
                name = format!("{}-{n}", slugify(stem));
                n += 1;
            }
            let mut c = SiteConfig::new(&name, &h.domain, &php);
            c.https = true;
            c.database = database.clone();
            c.aliases = h.aliases.iter().filter(|a| !reg.domains().contains(a)).cloned().collect();
            c
        };
        if let Err(e) = cfg.validate() {
            line.status = format!("skipped: {e}");
            line.ok = false;
            lines.push(line);
            continue;
        }
        line.status = if changed {
            format!("PHP {} is not offered, using {php}", h.php_full.clone().unwrap_or_default())
        } else {
            "ready".into()
        };
        line.changes = true;
        if apply {
            if !cfg_path.exists() {
                cfg.save(&cfg_path)?;
            }
            if let Err(e) = reg.register(&cfg, &h.folder) {
                line.status = format!("skipped: {e}");
                line.ok = false;
                line.changes = false;
            } else if !changed {
                line.status = "added".into();
            } else {
                line.status = format!("added, {}", line.status);
            }
        }
        lines.push(line);
    }
    if apply {
        reg.save(paths)?;
        engine::sync_hosts(r, &reg).context("the sites were added, but /etc/hosts was not updated. Press Start services to try again")?;
    }
    Ok(lines)
}

// ---------- databases ----------

/// MAMP's MySQL sockets, and the ports to try when neither socket answers.
const MAMP_SOCKETS: [&str; 2] = ["/Applications/MAMP/tmp/mysql/mysql.sock", "/Library/Application Support/appsolute/MAMP PRO/tmp/mysql/mysql.sock"];
const MAMP_PORTS: [u16; 3] = [8889, 3306, 3307];
const MAMP_LIBS: [&str; 2] = ["/Applications/MAMP/Library/bin", "/Applications/MAMP PRO.app/Contents/Resources/Library/bin"];
/// Databases that belong to MySQL or MAMP itself.
const NOT_COPIED: [&str; 5] = ["information_schema", "performance_schema", "mysql", "sys", "phpmyadmin"];

/// A running MAMP MySQL server and the client programs that talk to it.
#[derive(Debug, Clone)]
pub struct MampServer {
    pub bin: PathBuf,
    /// How to reach it: `--socket=...`, or TCP host and port.
    pub conn: Vec<String>,
    pub password: String,
}

impl MampServer {
    fn args(&self) -> Vec<String> {
        let mut a = vec!["--no-defaults".to_string(), "-uroot".to_string()];
        a.extend(self.conn.iter().cloned());
        a
    }

    // The password travels in the environment so it never shows up in error messages.
    fn env(&self) -> Vec<(String, String)> {
        vec![("MYSQL_PWD".to_string(), self.password.clone())]
    }

    fn query(&self, r: &Runner, sql: &str) -> Result<String> {
        let mut a = self.args();
        a.extend(["-N".into(), "-B".into(), "-e".into(), sql.to_string()]);
        let refs: Vec<&str> = a.iter().map(|x| x.as_str()).collect();
        r.output_env(&self.bin.join("mysql").to_string_lossy(), &refs, &self.env())
    }
}

fn client_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for lib in MAMP_LIBS {
        for sub in ["mysql80/bin", "mysql57/bin", ""] {
            let dir = Path::new(lib).join(sub);
            if dir.join("mysql").is_file() && dir.join("mysqldump").is_file() {
                out.push(dir);
            }
        }
    }
    out
}

/// Find MAMP's running MySQL. `own_port` is DevHost's MySQL port, which is never tried.
fn find_server(r: &Runner, password: &str, own_port: u16) -> Result<MampServer> {
    let dirs = client_dirs();
    let Some(first) = dirs.first() else { bail!("could not find MAMP's MySQL programs. Is MAMP or MAMP Pro installed?") };
    let mut tries: Vec<Vec<String>> = MAMP_SOCKETS.iter().filter(|s| Path::new(s).exists()).map(|s| vec![format!("--socket={s}")]).collect();
    tries.extend(MAMP_PORTS.iter().filter(|p| **p != own_port).map(|p| vec!["--protocol=tcp".to_string(), "-h127.0.0.1".to_string(), format!("-P{p}")]));
    let mut denied = false;
    for conn in tries {
        let mut server = MampServer { bin: first.clone(), conn, password: password.to_string() };
        match server.query(r, "SELECT VERSION()") {
            Ok(version) => {
                // Use the client programs that match the server, when MAMP has both.
                let want = if version.starts_with("5.7") { "mysql57" } else { "mysql80" };
                if let Some(d) = dirs.iter().find(|d| d.to_string_lossy().contains(want)) {
                    server.bin = d.clone();
                }
                return Ok(server);
            }
            Err(e) => denied |= e.to_string().contains("Access denied"),
        }
    }
    if denied {
        bail!("MAMP's MySQL did not accept that password");
    }
    bail!("MAMP's MySQL is not running. Start it in MAMP and try again")
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DbCopy {
    pub name: String,
    pub tables: u32,
    pub mb: f64,
    pub status: String,
    pub ok: bool,
    /// True when this database will be copied.
    pub changes: bool,
    /// Tables DevHost already has under this name, by MySQL version.
    pub have: std::collections::BTreeMap<String, u32>,
    /// The site that uses a database of this name.
    pub site: Option<String>,
    /// The MySQL version this copy goes into.
    pub version: String,
}

/// Sites and the database and MySQL version each one uses.
fn site_databases(paths: &Paths) -> Vec<(String, String, String)> {
    Registry::load(paths)
        .unwrap_or_default()
        .sites
        .values()
        .map(|e| {
            let db = SiteConfig::load(&e.root.join(CONFIG_FILE)).map(|c| c.db_name()).unwrap_or_else(|_| format!("{}_db", e.name.replace('-', "_")));
            (e.name.clone(), db, e.mysql.clone())
        })
        .collect()
}

/// MAMP's databases, and which of them DevHost does not have yet.
pub fn list_with(paths: &Paths, r: &Runner, server: &MampServer, want: Option<Db>) -> Result<Vec<DbCopy>> {
    // Fails with a clear message when DevHost's MySQL is not running.
    let mine = engine::list_databases(paths, r)?;
    let sites = site_databases(paths);
    let skip = NOT_COPIED.map(|d| format!("'{d}'")).join(",");
    let text = server.query(r, &format!(
        "SELECT s.schema_name, COUNT(t.table_name), COALESCE(ROUND(SUM(t.data_length + t.index_length) / 1048576, 1), 0) \
         FROM information_schema.schemata s LEFT JOIN information_schema.tables t ON t.table_schema = s.schema_name \
         WHERE s.schema_name NOT IN ({skip}) GROUP BY s.schema_name ORDER BY s.schema_name"
    ))?;
    Ok(engine::parse_db_rows(&text)
        .into_iter()
        .map(|d| {
            let copies: std::collections::BTreeMap<String, u32> =
                mine.iter().filter(|m| m.name.eq_ignore_ascii_case(&d.name)).map(|m| (m.mysql.clone(), m.tables)).collect();
            let user = sites.iter().find(|(_, db, _)| db.eq_ignore_ascii_case(&d.name));
            // Unless one is picked: the version its site uses, or the default.
            let version = want.map(|v| v.id().to_string()).or_else(|| user.map(|u| u.2.clone())).unwrap_or_else(|| Db::V84.id().to_string());
            let have = copies.get(&version).copied().unwrap_or(0);
            let (status, ok, changes) = if d.name.starts_with('-') || d.name.contains(['/', '\\', '`']) {
                ("skipped: this name is not supported".to_string(), false, false)
            } else if have > 0 {
                (format!("already in DevHost ({have} tables), left as it is"), true, false)
            } else if d.tables == 0 {
                ("empty in MAMP, nothing to copy".to_string(), true, false)
            } else {
                ("ready to copy".to_string(), true, true)
            };
            DbCopy { name: d.name, tables: d.tables, mb: d.mb, status, ok, changes, have: copies, site: user.map(|u| u.0.clone()), version }
        })
        .collect())
}

/// Old MySQL 5.7 dumps name an SQL mode that MySQL 8.4 refuses.
fn drop_old_sql_mode(line: &[u8]) -> Vec<u8> {
    const MODE: &str = "NO_AUTO_CREATE_USER";
    match std::str::from_utf8(line) {
        Ok(t) if t.contains("sql_mode") && t.contains(MODE) => {
            t.replace(&format!("{MODE},"), "").replace(&format!(",{MODE}"), "").replace(MODE, "").into_bytes()
        }
        _ => line.to_vec(),
    }
}

/// Copy the dump line by line, fixing old SQL modes. Fails when the dump is not complete.
fn clean_dump(from: &Path, to: &Path) -> Result<()> {
    let mut reader = BufReader::new(fs::File::open(from)?);
    let mut writer = BufWriter::new(fs::File::create(to)?);
    let (mut line, mut complete) = (Vec::new(), false);
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.starts_with(b"-- Dump completed") {
            complete = true;
        }
        writer.write_all(&drop_old_sql_mode(&line))?;
    }
    writer.flush()?;
    if !complete {
        bail!("the export from MAMP did not finish");
    }
    Ok(())
}

/// Export one database from MAMP into `out_dir` and import it into DevHost.
/// A database that already has tables in DevHost is never touched.
pub fn copy_with(paths: &Paths, r: &Runner, server: &MampServer, name: &str, out_dir: &Path, v: Db) -> Result<DbCopy> {
    let Some(mut db) = list_with(paths, r, server, Some(v))?.into_iter().find(|d| d.name == name) else {
        bail!("MAMP has no database called '{name}'");
    };
    if !db.changes {
        return Ok(db);
    }
    fs::create_dir_all(out_dir)?;
    let raw = out_dir.join(format!("{name}.raw.sql"));
    let file = out_dir.join(format!("{name}.sql"));
    let dump = server.bin.join("mysqldump").to_string_lossy().into_owned();
    let mut args = server.args();
    args.extend(["--single-transaction", "--routines", "--triggers", "--events", "--default-character-set=utf8mb4", "--set-gtid-purged=OFF"].map(String::from));
    // MySQL 8 clients ask a 5.7 server for statistics it does not have.
    if r.output(&dump, &["--no-defaults", "--help"]).map(|h| h.contains("column-statistics")).unwrap_or(false) {
        args.push("--column-statistics=0".into());
    }
    args.push(name.to_string());
    let refs: Vec<&str> = args.iter().map(|x| x.as_str()).collect();
    r.run_to_file_env(&dump, &refs, &server.env(), &raw).context("could not export it from MAMP")?;
    clean_dump(&raw, &file)?;
    fs::remove_file(&raw)?;
    if let Err(e) = engine::db_import_to(paths, r, v, name, &file) {
        // It was empty before, so remove the half-copied tables to allow another try.
        let _ = engine::drop_database(paths, r, v, name);
        return Err(e);
    }
    db.status = "copied".into();
    Ok(db)
}

/// DevHost's default MySQL has to be up already. Other versions are started here, so that
/// what they hold is seen and nothing is copied over it.
fn start_versions(paths: &Paths, r: &Runner) -> Result<()> {
    if !crate::proc::is_running(paths, Db::V84.proc()) {
        bail!("MySQL is not running. Press Start services first");
    }
    let st = crate::settings::Settings::load(paths);
    for v in Db::ALL.into_iter().filter(|v| *v != Db::V84 && v.enabled(&st)) {
        engine::start_db(paths, r, v)?;
    }
    Ok(())
}

pub fn databases(paths: &Paths, r: &Runner, password: &str) -> Result<Vec<DbCopy>> {
    start_versions(paths, r)?;
    let server = find_server(r, password, crate::settings::Settings::load(paths).mysql_port)?;
    list_with(paths, r, &server, None)
}

/// Dumps are kept in `~/devhost-migration`, so nothing is lost if a copy needs repeating.
/// A site that uses the database moves to the same MySQL version, so that it reads the copy.
pub fn copy_database(paths: &Paths, r: &Runner, password: &str, name: &str, v: Db) -> Result<DbCopy> {
    start_versions(paths, r)?;
    let server = find_server(r, password, crate::settings::Settings::load(paths).mysql_port)?;
    let home = std::env::var_os("HOME").context("could not find your home folder")?;
    let mut done = copy_with(paths, r, &server, name, &Path::new(&home).join("devhost-migration"), v)?;
    if done.status != "copied" {
        return Ok(done);
    }
    for (site, db, at) in site_databases(paths) {
        if db.eq_ignore_ascii_case(name) && at != v.id() {
            match engine::set_site_mysql(paths, r, &site, v.id()) {
                Ok(_) => done.status.push_str(&format!(", {site} now uses MySQL {}", v.id())),
                Err(e) => done.status.push_str(&format!(", but {site} stays on MySQL {at}: {e:#}")),
            }
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
<VirtualHost *:444>
    ServerName ___default___ 
    Redirect 404 /
</VirtualHost>
<VirtualHost *:444>
	ServerName achsedu.local
	DocumentRoot "/Users/abdul/Sites/achsedu"
	AddHandler php-fastcgi .php
	Action php-fastcgi "/fcgi-bin/php8.2.0.fcgi"
</VirtualHost>
<VirtualHost *:444>
	ServerName old.local:444
	DocumentRoot "/Users/abdul/Sites/old site"
	Action php-fastcgi "/fcgi-bin/php7.4.33.fcgi"
</VirtualHost>
"#;

    #[test]
    fn reads_hosts_and_skips_default() {
        let h = parse_hosts(SAMPLE);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].domain, "achsedu.local");
        assert_eq!(h[0].folder, PathBuf::from("/Users/abdul/Sites/achsedu"));
        assert_eq!(h[0].php_full.as_deref(), Some("8.2.0"));
        assert_eq!(h[1].domain, "old.local");
        assert_eq!(h[1].folder, PathBuf::from("/Users/abdul/Sites/old site"));
    }

    #[test]
    fn reads_aliases() {
        let text = "<VirtualHost *:8890>\n    ServerName bankw.local\n    ServerAlias naglergroup.local\n    ServerAlias kbwfinancial.local alexandertg.local\n    ServerAlias bankw.local *.wild.local\n    DocumentRoot \"/Users/abdul/Sites/bankw\"\n</VirtualHost>\n";
        let h = parse_hosts(text);
        assert_eq!(h[0].aliases, vec!["naglergroup.local", "kbwfinancial.local", "alexandertg.local"]);
    }

    #[test]
    fn maps_php_versions() {
        let h = parse_hosts(SAMPLE);
        assert_eq!(h[0].php_minor(), ("8.2".to_string(), false));
        assert_eq!(h[1].php_minor(), ("8.1".to_string(), true));
    }

    #[test]
    fn removes_the_old_sql_mode() {
        let line = b"/*!50003 SET sql_mode = 'STRICT_TRANS_TABLES,NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION' */ ;\n";
        assert_eq!(drop_old_sql_mode(line), b"/*!50003 SET sql_mode = 'STRICT_TRANS_TABLES,NO_ENGINE_SUBSTITUTION' */ ;\n");
        let data = b"INSERT INTO t VALUES ('NO_AUTO_CREATE_USER,');\n";
        assert_eq!(drop_old_sql_mode(data), data);
    }

    #[test]
    fn refuses_an_unfinished_dump() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a.sql"), tmp.path().join("b.sql"));
        fs::write(&from, "CREATE TABLE t (id int);\n").unwrap();
        assert!(clean_dump(&from, &to).is_err());
        fs::write(&from, "CREATE TABLE t (id int);\n-- Dump completed on 2026-12-30\n").unwrap();
        assert!(clean_dump(&from, &to).is_ok());
    }

    #[test]
    fn finds_wordpress_database() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("wp-config.php"), "<?php\ndefine( 'DB_NAME', 'achs' );\n").unwrap();
        assert_eq!(wp_database(tmp.path()).as_deref(), Some("achs"));
    }
}
