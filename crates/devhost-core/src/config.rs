//! `devhost.yaml`: the per-project configuration file.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path};

pub const CONFIG_FILE: &str = "devhost.yaml";

/// PHP versions DevHost offers. Each one is downloaded the first time a site uses it.
pub const SUPPORTED_PHP: &[&str] = &["8.1", "8.2", "8.3", "8.4", "8.5"];
pub const DEFAULT_PHP: &str = "8.3";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SiteConfig {
    /// Short name, used for container names (`devhost-<name>-web`).
    pub name: String,
    /// Local domain, for example `avc.local`.
    pub domain: String,
    #[serde(default = "default_php")]
    pub php: String,
    /// Folder served by the web server, relative to the project folder.
    #[serde(default = "default_docroot")]
    pub docroot: String,
    /// Serve the site over trusted HTTPS (certificate made by DevHost's own local authority).
    #[serde(default = "default_https")]
    pub https: bool,
    /// Database name. Defaults to `<name>_db`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// MySQL version the site uses: "8.4" (default), "8.0" or "5.7".
    #[serde(default = "default_mysql", skip_serializing_if = "is_default_mysql")]
    pub mysql: String,
    /// Extra addresses served by the same folder, such as the other sites of a multisite
    /// network (`kbwfinancial.local`). Like MAMP PRO's aliases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Pass the search engine's address to this site (see `devhost search`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub search: bool,
    /// Which search engine the site uses: "elasticsearch" (default) or "opensearch".
    #[serde(default = "default_engine", skip_serializing_if = "is_default_engine")]
    pub search_engine: String,
}

fn default_mysql() -> String {
    crate::mysql::DEFAULT_VERSION.to_string()
}
fn is_default_mysql(v: &String) -> bool {
    v == crate::mysql::DEFAULT_VERSION
}

fn default_engine() -> String {
    "elasticsearch".to_string()
}
fn is_default_engine(s: &String) -> bool {
    s == "elasticsearch"
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_php() -> String {
    DEFAULT_PHP.to_string()
}
fn default_docroot() -> String {
    ".".to_string()
}
fn default_https() -> bool {
    true
}

impl SiteConfig {
    pub fn new(name: &str, domain: &str, php: &str) -> Self {
        SiteConfig {
            name: name.to_string(),
            domain: domain.to_string(),
            php: php.to_string(),
            docroot: default_docroot(),
            https: true,
            database: None,
            mysql: default_mysql(),
            aliases: Vec::new(),
            search: false,
            search_engine: default_engine(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !valid_name(&self.name) {
            bail!(
                "invalid site name '{}': use lowercase letters, digits and dashes (for example 'my-site')",
                self.name
            );
        }
        if !valid_domain(&self.domain) {
            bail!(
                "invalid domain '{}': use something like 'avc.local' or 'avc.test'",
                self.domain
            );
        }
        if !SUPPORTED_PHP.contains(&self.php.as_str()) {
            bail!(
                "PHP {} is not supported. Choose one of: {}",
                self.php,
                SUPPORTED_PHP.join(", ")
            );
        }
        if crate::mysql::Db::parse(&self.mysql).is_none() {
            bail!("MySQL {} is not offered. Choose 8.4, 8.0 or 5.7", self.mysql);
        }
        let docroot = Path::new(&self.docroot);
        if docroot.is_absolute() || docroot.components().any(|c| matches!(c, Component::ParentDir)) {
            bail!("docroot must be a folder inside the project, got '{}'", self.docroot);
        }
        let mut seen = std::collections::HashSet::new();
        for a in &self.aliases {
            if !valid_domain(a) {
                bail!("invalid alias '{a}': use something like 'other-site.local'");
            }
            if *a == self.domain {
                bail!("'{a}' is already this site's main address");
            }
            if !seen.insert(a) {
                bail!("the alias '{a}' is listed twice");
            }
        }
        if let Some(db) = &self.database {
            if db.is_empty() || !db.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                bail!("invalid database name '{db}': use letters, digits and underscores only");
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let cfg: SiteConfig = serde_yaml::from_str(&text)
            .with_context(|| format!("{} is not valid", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let body = serde_yaml::to_string(self)?;
        let text = format!("# DevHost site configuration\n{body}");
        fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
    }

    pub fn db_name(&self) -> String {
        match &self.database {
            Some(db) => db.clone(),
            None => format!("{}_db", self.name.replace('-', "_")),
        }
    }

    pub fn url(&self) -> String {
        let scheme = if self.https { "https" } else { "http" };
        format!("{scheme}://{}", self.domain)
    }

    /// Docroot without leading or trailing slashes. Empty means the project root.
    pub fn docroot_clean(&self) -> String {
        let d = self.docroot.trim_matches('/').trim_start_matches("./");
        if d == "." {
            String::new()
        } else {
            d.to_string()
        }
    }
}

pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for c in input.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn valid_domain(s: &str) -> bool {
    let labels: Vec<&str> = s.split('.').collect();
    labels.len() >= 2
        && s.len() <= 253
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_are_checked() {
        let mut c = SiteConfig::new("bankw", "bankw.local", "8.3");
        c.aliases = vec!["kbwfinancial.local".into(), "alexandertg.local".into()];
        assert!(c.validate().is_ok());
        c.aliases.push("bankw.local".into());
        assert!(c.validate().is_err());
        c.aliases = vec!["a.local".into(), "a.local".into()];
        assert!(c.validate().is_err());
        c.aliases = vec!["Not A Domain".into()];
        assert!(c.validate().is_err());
    }

    #[test]
    fn slugify_folder_names() {
        assert_eq!(slugify("My Site_2"), "my-site-2");
        assert_eq!(slugify("  --avc--  "), "avc");
    }

    #[test]
    fn validates_names_and_domains() {
        assert!(valid_name("avc"));
        assert!(!valid_name("Avc"));
        assert!(!valid_name("-avc"));
        assert!(valid_domain("avc.local"));
        assert!(valid_domain("my-shop.test"));
        assert!(!valid_domain("avc"));
        assert!(!valid_domain("avc..local"));
        assert!(!valid_domain("AVC.local"));
    }

    #[test]
    fn rejects_unsupported_php() {
        let cfg = SiteConfig::new("avc", "avc.local", "7.4");
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn rejects_docroot_escape() {
        let mut cfg = SiteConfig::new("avc", "avc.local", "8.3");
        cfg.docroot = "../secrets".into();
        assert!(cfg.validate().is_err());
        cfg.docroot = "/etc".into();
        assert!(cfg.validate().is_err());
        cfg.docroot = "public".into();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn defaults_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(CONFIG_FILE);
        std::fs::write(&file, "name: my-site\ndomain: my-site.local\n").unwrap();
        let cfg = SiteConfig::load(&file).unwrap();
        assert_eq!(cfg.php, "8.3");
        assert!(cfg.https);
        assert_eq!(cfg.db_name(), "my_site_db");
        assert_eq!(cfg.url(), "https://my-site.local");
        cfg.save(&file).unwrap();
        assert_eq!(SiteConfig::load(&file).unwrap(), cfg);
    }

    #[test]
    fn docroot_cleaning() {
        let mut cfg = SiteConfig::new("avc", "avc.local", "8.3");
        assert_eq!(cfg.docroot_clean(), "");
        cfg.docroot = "/public/".into();
        // absolute paths are rejected by validate, but cleaning is still safe
        assert_eq!(cfg.docroot_clean(), "public");
        cfg.docroot = "./web".into();
        assert_eq!(cfg.docroot_clean(), "web");
    }
}
