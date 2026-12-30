//! Where DevHost keeps its own files (`~/devhost` by default).

use anyhow::{Context, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
}

impl Paths {
    pub fn new(home: PathBuf) -> Self {
        Paths { home }
    }

    /// `$DEVHOST_HOME` if set, otherwise the `devhost` folder in the user's home folder.
    /// The folder is created on first use. An older hidden `~/.devhost` is moved there.
    pub fn discover() -> Result<Self> {
        if let Some(custom) = env::var_os("DEVHOST_HOME") {
            return Ok(Paths::new(PathBuf::from(custom)));
        }
        let user_home = env::var_os("HOME").context("HOME is not set")?;
        let p = Paths::resolve(&PathBuf::from(user_home));
        // Best effort: the folder also gets created when anything is first written.
        let _ = p.ensure_dirs();
        Ok(p)
    }

    /// `<home>/devhost`, moving a hidden `<home>/.devhost` there when it holds nothing running.
    pub fn resolve(user_home: &Path) -> Self {
        let new = user_home.join("devhost");
        let old = user_home.join(".devhost");
        if !new.exists() && old.is_dir() {
            let busy = fs::read_dir(old.join("run"))
                .map(|rd| {
                    rd.flatten().any(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        let pid: Option<i32> = fs::read_to_string(e.path())
                            .ok()
                            .and_then(|s| s.split_whitespace().next().and_then(|p| p.parse().ok()));
                        // A pid file only counts while its process is alive (not after a reboot).
                        name.ends_with(".pid")
                            && pid.map(|p| unsafe { libc::kill(p, 0) } == 0).unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if busy {
                // Programs may still be running from the old folder; keep using it for now.
                return Paths::new(old);
            }
            if fs::rename(&old, &new).is_err() {
                return Paths::new(old);
            }
        }
        Paths::new(new)
    }

    pub fn registry_file(&self) -> PathBuf {
        self.home.join("sites.json")
    }

    // downloaded programs
    pub fn components_dir(&self) -> PathBuf {
        self.home.join("components")
    }
    pub fn downloads_dir(&self) -> PathBuf {
        self.home.join("downloads")
    }

    // running state
    pub fn run_dir(&self) -> PathBuf {
        self.home.join("run")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.home.join("logs")
    }
    pub fn pid_file(&self, service: &str) -> PathBuf {
        self.run_dir().join(format!("{service}.pid"))
    }
    pub fn log_file(&self, service: &str) -> PathBuf {
        self.logs_dir().join(format!("{service}.log"))
    }

    pub fn settings_file(&self) -> PathBuf {
        self.home.join("settings.json")
    }

    // web server (Apache)
    pub fn apache_dir(&self) -> PathBuf {
        self.home.join("apache")
    }
    pub fn apache_settings_file(&self) -> PathBuf {
        self.home.join("apache-settings.json")
    }
    /// Apache's error log: the user's choice, or `logs/apache.log`.
    pub fn apache_error_log(&self, s: &crate::apache::ApacheSettings) -> PathBuf {
        match s.error_log.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => self.log_file("apache"),
        }
    }
    pub fn httpd_conf(&self) -> PathBuf {
        self.apache_dir().join("httpd.conf")
    }
    /// One small Apache file per running site.
    pub fn enabled_dir(&self) -> PathBuf {
        self.home.join("sites-enabled")
    }
    pub fn enabled_file(&self, site: &str) -> PathBuf {
        self.enabled_dir().join(format!("{site}.conf"))
    }

    // HTTPS: DevHost's own certificate authority and one certificate per site
    pub fn ca_dir(&self) -> PathBuf {
        self.home.join("ca")
    }
    /// Trusting this makes https://*.local green in the browser.
    pub fn ca_cert(&self) -> PathBuf {
        self.ca_dir().join("devhost-ca.crt")
    }
    pub fn ca_key(&self) -> PathBuf {
        self.ca_dir().join("devhost-ca.key")
    }
    pub fn certs_dir(&self) -> PathBuf {
        self.home.join("certs")
    }
    pub fn site_cert(&self, domain: &str) -> PathBuf {
        self.certs_dir().join(format!("{domain}.crt"))
    }
    pub fn site_key(&self, domain: &str) -> PathBuf {
        self.certs_dir().join(format!("{domain}.key"))
    }
    pub fn trust_marker(&self) -> PathBuf {
        self.home.join("ca-trusted")
    }
    /// System certificates plus DevHost's, so PHP can call https://site.local itself.
    pub fn ca_bundle(&self) -> PathBuf {
        self.home.join("ca-bundle.pem")
    }

    // PHP, one set of files per minor version
    pub fn php_dir(&self, minor: &str) -> PathBuf {
        self.home.join("php").join(minor)
    }
    pub fn php_fpm_conf(&self, minor: &str) -> PathBuf {
        self.php_dir(minor).join("php-fpm.conf")
    }
    pub fn php_ini(&self, minor: &str) -> PathBuf {
        self.php_dir(minor).join("php.ini")
    }
    /// Unix sockets cannot have long paths, and Apache cannot read spaces in them, so a long
    /// or spaced home folder gets a short fixed folder in /tmp instead. The same for the
    /// command line and the app, because the name only depends on the home folder.
    pub fn php_socket(&self, minor: &str) -> PathBuf {
        let preferred = self.run_dir();
        let text = preferred.to_string_lossy();
        if text.len() <= 70 && !text.contains(' ') {
            return preferred.join(format!("php-{minor}.sock"));
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.home.hash(&mut h);
        // SAFETY: getuid never fails.
        let uid = unsafe { libc::getuid() };
        PathBuf::from(format!("/tmp/devhost-{uid}-{:08x}", h.finish() as u32)).join(format!("php-{minor}.sock"))
    }

    /// Present when the mail catcher is switched off.
    pub fn mail_off_marker(&self) -> PathBuf {
        self.home.join("mail-off")
    }

    // database
    pub fn mysql_conf(&self) -> PathBuf {
        self.home.join("mysql/my.cnf")
    }
    pub fn mysql_data(&self) -> PathBuf {
        self.home.join("data/mysql")
    }
    pub fn mysql_socket(&self) -> PathBuf {
        self.run_dir().join("mysql.sock")
    }

    // mail
    /// Search engine files (settings, data) live here; the program is in components.
    pub fn search_dir(&self) -> PathBuf {
        self.home.join("search")
    }
    pub fn search_data(&self) -> PathBuf {
        self.search_dir().join("data")
    }
    pub fn opensearch_dir(&self) -> PathBuf {
        self.home.join("opensearch")
    }
    pub fn opensearch_data(&self) -> PathBuf {
        self.opensearch_dir().join("data")
    }
    pub fn opensearch_conf(&self) -> PathBuf {
        self.opensearch_dir().join("config")
    }
    pub fn search_conf(&self) -> PathBuf {
        self.search_dir().join("config")
    }
    pub fn search7_dir(&self) -> PathBuf {
        self.home.join("search7")
    }
    pub fn opensearch3_dir(&self) -> PathBuf {
        self.home.join("opensearch3")
    }

    pub fn mailpit_db(&self) -> PathBuf {
        self.home.join("data/mailpit.db")
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        if let Some(dir) = self.php_socket("0").parent() {
            let _ = fs::create_dir_all(dir);
        }
        for dir in [
            self.components_dir(),
            self.downloads_dir(),
            self.run_dir(),
            self.logs_dir(),
            self.enabled_dir(),
            self.apache_dir(),
            self.ca_dir(),
            self.certs_dir(),
            self.home.join("php"),
            self.home.join("mysql"),
            self.home.join("data"),
        ] {
            fs::create_dir_all(&dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        Ok(())
    }
}

/// The hosts file DevHost edits. Tests point it somewhere harmless.
pub fn hosts_path() -> PathBuf {
    env::var_os("DEVHOST_HOSTS_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/hosts"))
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    #[test]
    fn creates_visible_folder_name() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(Paths::resolve(tmp.path()).home, tmp.path().join("devhost"));
    }

    #[test]
    fn moves_old_hidden_folder_when_idle() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".devhost/run")).unwrap();
        fs::write(tmp.path().join(".devhost/sites.json"), "{}").unwrap();
        let p = Paths::resolve(tmp.path());
        assert_eq!(p.home, tmp.path().join("devhost"));
        assert!(p.home.join("sites.json").exists());
        assert!(!tmp.path().join(".devhost").exists());
    }

    #[test]
    fn keeps_old_folder_while_programs_run() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".devhost/run")).unwrap();
        fs::write(tmp.path().join(".devhost/run/apache.pid"), format!("{} sleep", std::process::id())).unwrap();
        assert_eq!(Paths::resolve(tmp.path()).home, tmp.path().join(".devhost"));
    }
}
