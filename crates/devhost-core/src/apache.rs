//! Finding the Apache that DevHost runs. macOS ships one (`/usr/sbin/httpd`); Homebrew
//! and MAMP have their own. DevHost only reads from it and never changes it.

use serde::{Deserialize, Serialize};
use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Apache {
    pub bin: PathBuf,
    pub modules: PathBuf,
    /// Where it was found, for messages ("macOS", "Homebrew", "MAMP").
    pub source: String,
}

/// Modules a site cannot work without.
const REQUIRED: [&str; 5] = ["proxy", "proxy_fcgi", "ssl", "rewrite", "socache_shmcb"];

fn has_module(dir: &Path, name: &str) -> bool {
    dir.join(format!("mod_{name}.so")).exists()
}

fn usable(bin: &Path, modules: &Path) -> bool {
    bin.is_file() && REQUIRED.iter().all(|m| has_module(modules, m))
}

fn candidates() -> Vec<(PathBuf, PathBuf, &'static str)> {
    let p = |s: &str| PathBuf::from(s);
    vec![
        (p("/usr/sbin/httpd"), p("/usr/libexec/apache2"), "macOS"),
        (p("/opt/homebrew/opt/httpd/bin/httpd"), p("/opt/homebrew/opt/httpd/lib/httpd/modules"), "Homebrew"),
        (p("/usr/local/opt/httpd/bin/httpd"), p("/usr/local/opt/httpd/lib/httpd/modules"), "Homebrew"),
        (p("/Applications/MAMP/Bin/apache2/bin/httpd"), p("/Applications/MAMP/Bin/apache2/modules"), "MAMP"),
        (p("/usr/sbin/apache2"), p("/usr/lib/apache2/modules"), "Linux"),
    ]
}

/// The Apache to use. `DEVHOST_APACHE` (program) and `DEVHOST_APACHE_MODULES` override the search.
pub fn find() -> Option<Apache> {
    if let Some(bin) = env::var_os("DEVHOST_APACHE") {
        let bin = PathBuf::from(bin);
        let modules = env::var_os("DEVHOST_APACHE_MODULES").map(PathBuf::from)?;
        return usable(&bin, &modules).then(|| Apache { bin, modules, source: "your setting".into() });
    }
    candidates()
        .into_iter()
        .find(|(bin, modules, _)| usable(bin, modules))
        .map(|(bin, modules, source)| Apache { bin, modules, source: source.into() })
}

pub const MISSING_HELP: &str = "DevHost could not find Apache on this Mac. macOS normally includes it. \
If it is missing, install it with `brew install httpd` (Homebrew) or install MAMP, then try again";

impl Apache {
    pub fn has(&self, module: &str) -> bool {
        has_module(&self.modules, module)
    }

    /// Modules that are on unless the user turns them off, in the order they must load.
    /// (The first group cannot be turned off: sites stop working without it.)
    const DEFAULT_ON: [&'static str; 24] = [
        "unixd", "authz_core", "authz_host", "authn_core", "access_compat", "auth_basic",
        "authn_file", "authz_user", "log_config", "mime", "dir", "alias", "env", "setenvif",
        "headers", "filter", "deflate", "expires", "autoindex", "negotiation", "rewrite",
        "proxy", "proxy_fcgi", "ssl",
    ];

    /// Modules the web server cannot do without.
    pub fn is_locked(name: &str) -> bool {
        matches!(
            name,
            "unixd" | "authz_core" | "log_config" | "mime" | "dir" | "alias" | "rewrite" | "proxy"
                | "proxy_fcgi" | "ssl" | "socache_shmcb"
        )
    }

    fn mpm(&self) -> &'static str {
        if self.has("mpm_event") { "mpm_event" } else { "mpm_prefork" }
    }

    /// Modules that exist in this Apache and could be switched, by short name (`rewrite`).
    pub fn available_modules(&self) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(&self.modules)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let f = e.file_name().to_string_lossy().into_owned();
                        let n = f.strip_prefix("mod_")?.strip_suffix(".so")?.to_string();
                        (!n.starts_with("mpm_") && !n.starts_with("php") && !n.starts_with("perl")
                            && !n.starts_with("python")).then_some(n)
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }

    /// Whether a module is loaded, given the user's choices.
    pub fn is_on(&self, name: &str, s: &ApacheSettings) -> bool {
        if Self::is_locked(name) {
            return true;
        }
        if s.disabled.iter().any(|m| m == name) {
            return false;
        }
        Self::DEFAULT_ON.contains(&name) || s.enabled.iter().any(|m| m == name)
    }

    /// `LoadModule` lines: the MPM first, then the standard order, then anything extra the
    /// user switched on. Modules this Apache does not have are skipped.
    pub fn load_modules(&self, s: &ApacheSettings) -> String {
        let mut out = String::new();
        out.push_str(&self.load_line(self.mpm()));
        let mut order: Vec<String> = Self::DEFAULT_ON.iter().map(|m| m.to_string()).collect();
        order.push("socache_shmcb".into());
        for m in self.available_modules() {
            if !order.contains(&m) {
                order.push(m);
            }
        }
        for m in order {
            if self.has(&m) && self.is_on(&m, s) {
                out.push_str(&self.load_line(&m));
            }
        }
        out
    }

    /// Every module with its state, for the settings page.
    pub fn module_list(&self, s: &ApacheSettings) -> Vec<ModuleInfo> {
        self.available_modules()
            .into_iter()
            .map(|n| ModuleInfo {
                description: describe(&n).to_string(),
                enabled: self.is_on(&n, s),
                locked: Self::is_locked(&n),
                name: format!("{n}_module"),
                short: n,
            })
            .collect()
    }

    fn load_line(&self, m: &str) -> String {
        format!("LoadModule {m}_module \"{}/mod_{m}.so\"\n", self.modules.display())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_track_changes_from_the_default() {
        let mut s = ApacheSettings::default();
        s.set_module("expires", false); // on by default, switched off
        s.set_module("status", true); // off by default, switched on
        s.set_module("deflate", true); // already on: nothing to record
        assert_eq!(s.disabled, vec!["expires"]);
        assert_eq!(s.enabled, vec!["status"]);
        s.set_module("expires", true);
        assert!(s.disabled.is_empty());
        let tmp = tempfile::tempdir().unwrap();
        for m in ["mpm_event", "authz_core", "proxy", "proxy_fcgi", "ssl", "rewrite", "expires", "status"] {
            std::fs::write(tmp.path().join(format!("mod_{m}.so")), "").unwrap();
        }
        let a = Apache { bin: "/x/httpd".into(), modules: tmp.path().into(), source: "t".into() };
        let out = a.load_modules(&s);
        assert!(out.contains("status_module") && out.contains("expires_module"));
        s.set_module("expires", false);
        assert!(!a.load_modules(&s).contains("expires_module"));
        assert!(Apache::is_locked("ssl") && a.is_on("ssl", &s));
    }

    use super::*;

    #[test]
    fn usable_needs_all_required_modules() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("httpd");
        std::fs::write(&bin, "").unwrap();
        assert!(!usable(&bin, tmp.path()));
        for m in REQUIRED {
            std::fs::write(tmp.path().join(format!("mod_{m}.so")), "").unwrap();
        }
        assert!(usable(&bin, tmp.path()));
    }

    #[test]
    fn module_lines_skip_missing_and_pick_mpm() {
        let tmp = tempfile::tempdir().unwrap();
        for m in ["mpm_prefork", "authz_core", "proxy", "proxy_fcgi", "ssl", "rewrite"] {
            std::fs::write(tmp.path().join(format!("mod_{m}.so")), "").unwrap();
        }
        let a = Apache { bin: "/x/httpd".into(), modules: tmp.path().into(), source: "t".into() };
        let out = a.load_modules(&ApacheSettings::default());
        assert!(out.contains("mpm_prefork_module"));
        assert!(out.contains("proxy_fcgi_module"));
        assert!(!out.contains("deflate_module"));
        assert!(!out.contains("mpm_event"));
    }
}

/// What the user chose on the Apache page. Stored in `apache-settings.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApacheSettings {
    /// Extra modules switched on (beyond the standard set).
    #[serde(default)]
    pub enabled: Vec<String>,
    /// Standard modules switched off.
    #[serde(default)]
    pub disabled: Vec<String>,
    /// Where Apache writes its error log. None means `~/devhost/logs/apache.log`.
    #[serde(default)]
    pub error_log: Option<String>,
}

impl ApacheSettings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Record a module switch, keeping the lists free of duplicates and of no-ops.
    pub fn set_module(&mut self, name: &str, on: bool) {
        self.enabled.retain(|m| m != name);
        self.disabled.retain(|m| m != name);
        let default_on = Apache::DEFAULT_ON.contains(&name);
        match (on, default_on) {
            (true, false) => self.enabled.push(name.to_string()),
            (false, true) => self.disabled.push(name.to_string()),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleInfo {
    /// As Apache names it, like `rewrite_module`.
    pub name: String,
    pub short: String,
    pub description: String,
    pub enabled: bool,
    /// DevHost needs it, so it cannot be turned off.
    pub locked: bool,
}

fn describe(name: &str) -> &'static str {
    match name {
        "access_compat" => "Group authorizations based on host (name or IP address)",
        "actions" => "Run CGI scripts based on media type or request method",
        "alias" => "Map parts of the filesystem into the document tree and redirect URLs",
        "allowmethods" => "Restrict which HTTP methods can be used",
        "auth_basic" => "Basic authentication",
        "auth_digest" => "User authentication using MD5 Digest Authentication",
        "auth_form" => "Form authentication",
        "authn_anon" => "Allow anonymous user access to authenticated areas",
        "authn_core" => "Core authentication",
        "authn_dbd" => "User authentication using an SQL database",
        "authn_dbm" => "User authentication using DBM files",
        "authn_file" => "User authentication using text files",
        "authn_socache" => "Cache of authentication credentials",
        "authz_core" => "Core authorization",
        "authz_dbd" => "Group authorization and login using SQL",
        "authz_dbm" => "Group authorization using DBM files",
        "authz_groupfile" => "Group authorization using plain text files",
        "authz_host" => "Group authorizations based on host (name or IP address)",
        "authz_owner" => "Authorization based on file ownership",
        "authz_user" => "User authorization",
        "autoindex" => "Directory listings (index of files)",
        "cache" => "HTTP caching",
        "cache_disk" => "Disk-based storage for the HTTP cache",
        "cgi" => "Run CGI scripts",
        "cgid" => "Run CGI scripts (threaded servers)",
        "data" => "Data URLs",
        "dav" => "WebDAV file management",
        "dav_fs" => "Filesystem provider for WebDAV",
        "dbd" => "SQL database connection pooling",
        "deflate" => "Compress content (gzip) before sending it",
        "dir" => "Directory index files such as index.php and trailing slash redirects",
        "env" => "Set environment variables for CGI and scripts",
        "expires" => "Set Expires and Cache-Control headers",
        "ext_filter" => "Pass the response through an external program",
        "file_cache" => "Cache a static list of files in memory",
        "filter" => "Smart filtering of content",
        "headers" => "Customize HTTP request and response headers (Header set ...)",
        "http2" => "HTTP/2 support",
        "include" => "Server-side includes",
        "info" => "Server configuration information page",
        "lbmethod_byrequests" => "Load balancing by request count",
        "log_config" => "Logging of requests",
        "log_forensic" => "Forensic logging of requests",
        "logio" => "Logging of input and output bytes",
        "macro" => "Macros in configuration files",
        "mime" => "Associate file extensions with content types",
        "mime_magic" => "Determine the MIME type from file contents",
        "negotiation" => "Content negotiation",
        "proxy" => "Proxy and gateway server",
        "proxy_balancer" => "Load balancer for proxied servers",
        "proxy_connect" => "Proxy support for HTTPS tunnelling (CONNECT)",
        "proxy_fcgi" => "FastCGI support for the proxy (how PHP is reached)",
        "proxy_http" => "HTTP support for the proxy",
        "proxy_wstunnel" => "WebSocket support for the proxy",
        "remoteip" => "Replace the client IP with the one in a proxy header",
        "request" => "Request body filter",
        "reqtimeout" => "Time limits for receiving requests",
        "rewrite" => "Rewrite rules for URLs (.htaccess permalinks)",
        "sed" => "Filter content with sed commands",
        "session" => "Session support",
        "setenvif" => "Set environment variables from request details",
        "slotmem_shm" => "Shared memory slot provider",
        "socache_shmcb" => "Shared memory cache, used by HTTPS",
        "speling" => "Fix small typos in URLs",
        "ssl" => "HTTPS (TLS) support",
        "status" => "Server status page",
        "substitute" => "Search and replace in response bodies",
        "unique_id" => "Unique ID for every request",
        "unixd" => "Required on Unix for the server to start",
        "userdir" => "User-specific directories (~user)",
        "usertrack" => "Cookie tracking of visitors",
        "version" => "Version-dependent configuration",
        "vhost_alias" => "Dynamically configured virtual hosts",
        "xml2enc" => "Character set handling for markup filters",
        _ => "",
    }
}
