//! Import sites from MAMP Pro. MAMP Pro writes every host into Apache config files;
//! we read the HTTPS one (`httpd-ssl.conf`) for the domain, folder and PHP version.

use crate::config::{slugify, SiteConfig, DEFAULT_PHP, SUPPORTED_PHP, CONFIG_FILE};
use crate::engine;
use crate::paths::Paths;
use crate::registry::Registry;
use crate::runtime::Runner;
use anyhow::{bail, Context, Result};
use std::fs;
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

#[derive(Debug, Clone)]
pub struct ImportLine {
    pub domain: String,
    pub folder: PathBuf,
    pub php: String,
    pub database: Option<String>,
    pub status: String,
    pub ok: bool,
}

/// Look at MAMP Pro's hosts and (when `apply`) add each one to DevHost.
/// Nothing is started, MAMP is not changed, and sites that already exist are left alone.
pub fn import(paths: &Paths, r: &Runner, conf_dir: &Path, apply: bool) -> Result<Vec<ImportLine>> {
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
        };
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
                    line.status = format!("already in DevHost, {} alias(es) {}", fresh.len(), if apply { "added" } else { "to add" });
                    if apply {
                        let file = e.root.join(CONFIG_FILE);
                        if let Ok(mut c) = SiteConfig::load(&file) {
                            c.aliases.extend(fresh);
                            if c.validate().is_ok() && reg.register(&c, &e.root).is_ok() {
                                c.save(&file)?;
                            } else {
                                line.status = "already in DevHost (aliases not added)".into();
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
        if apply {
            if !cfg_path.exists() {
                cfg.save(&cfg_path)?;
            }
            if let Err(e) = reg.register(&cfg, &h.folder) {
                line.status = format!("skipped: {e}");
                line.ok = false;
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
        engine::sync_hosts(r, &reg)?;
    }
    Ok(lines)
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
    fn finds_wordpress_database() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("wp-config.php"), "<?php\ndefine( 'DB_NAME', 'achs' );\n").unwrap();
        assert_eq!(wp_database(tmp.path()).as_deref(), Some("achs"));
    }
}
