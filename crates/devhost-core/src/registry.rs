//! The list of sites DevHost knows about (`~/devhost/sites.json`).

use crate::config::SiteConfig;
use crate::paths::Paths;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SiteEntry {
    pub name: String,
    pub domain: String,
    pub root: PathBuf,
    pub php: String,
    pub https: bool,
    /// Extra addresses (aliases) of the site.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// MySQL version the site uses.
    #[serde(default = "default_mysql")]
    pub mysql: String,
    /// The site uses the search engine.
    #[serde(default)]
    pub search: bool,
    /// "elasticsearch" or "opensearch".
    #[serde(default = "default_engine")]
    pub search_engine: String,
}

fn default_mysql() -> String {
    crate::mysql::DEFAULT_VERSION.to_string()
}

fn default_engine() -> String {
    "elasticsearch".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Registry {
    pub sites: BTreeMap<String, SiteEntry>,
}

impl Registry {
    pub fn load(paths: &Paths) -> Result<Self> {
        let file = paths.registry_file();
        if !file.exists() {
            return Ok(Registry::default());
        }
        let text = fs::read_to_string(&file)
            .with_context(|| format!("could not read {}", file.display()))?;
        serde_json::from_str(&text).with_context(|| format!("{} is corrupt", file.display()))
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        paths.ensure_dirs()?;
        let text = serde_json::to_string_pretty(self)?;
        fs::write(paths.registry_file(), text).context("could not save the site list")
    }

    /// Add or update a site. Refuses clashing names and domains.
    pub fn register(&mut self, cfg: &SiteConfig, root: &Path) -> Result<()> {
        for entry in self.sites.values().filter(|e| e.name != cfg.name) {
            for a in cfg.aliases.iter().chain(std::iter::once(&cfg.domain)) {
                if entry.domain == *a || entry.aliases.contains(a) {
                    bail!("the address {a} is already used by the site '{}'", entry.name);
                }
            }
        }
        for entry in self.sites.values() {
            if entry.name != cfg.name && entry.domain == cfg.domain {
                bail!(
                    "the domain {} is already used by the site '{}'",
                    cfg.domain,
                    entry.name
                );
            }
        }
        if let Some(existing) = self.sites.get(&cfg.name) {
            if existing.root != root {
                bail!(
                    "a site named '{}' already points to {}. Pick another name in devhost.yaml",
                    cfg.name,
                    existing.root.display()
                );
            }
        }
        self.sites.insert(
            cfg.name.clone(),
            SiteEntry {
                name: cfg.name.clone(),
                domain: cfg.domain.clone(),
                root: root.to_path_buf(),
                php: cfg.php.clone(),
                https: cfg.https,
                aliases: cfg.aliases.clone(),
                mysql: cfg.mysql.clone(),
                search: cfg.search,
                search_engine: cfg.search_engine.clone(),
            },
        );
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Option<SiteEntry> {
        self.sites.remove(name)
    }

    /// Every address that must point at this Mac: main domains and aliases.
    pub fn domains(&self) -> Vec<String> {
        self.sites
            .values()
            .flat_map(|s| std::iter::once(s.domain.clone()).chain(s.aliases.iter().cloned()))
            .collect()
    }

    pub fn https_domains(&self) -> Vec<String> {
        self.sites
            .values()
            .filter(|s| s.https)
            .flat_map(|s| std::iter::once(s.domain.clone()).chain(s.aliases.iter().cloned()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_path_buf());
        let mut reg = Registry::load(&paths).unwrap();
        let cfg = SiteConfig::new("avc", "avc.local", "8.3");
        reg.register(&cfg, Path::new("/Users/me/Sites/avc")).unwrap();
        reg.save(&paths).unwrap();
        let again = Registry::load(&paths).unwrap();
        assert_eq!(again.domains(), vec!["avc.local".to_string()]);
    }

    #[test]
    fn aliases_count_as_domains_and_cannot_clash() {
        let mut reg = Registry::default();
        let mut a = SiteConfig::new("bankw", "bankw.local", "8.3");
        a.aliases = vec!["kbwfinancial.local".into()];
        reg.register(&a, Path::new("/a")).unwrap();
        assert_eq!(reg.domains(), vec!["bankw.local".to_string(), "kbwfinancial.local".to_string()]);
        let mut b = SiteConfig::new("kbw", "kbw.local", "8.3");
        b.aliases = vec!["kbwfinancial.local".into()];
        assert!(reg.register(&b, Path::new("/b")).is_err());
        let c = SiteConfig::new("x", "kbwfinancial.local", "8.3");
        assert!(reg.register(&c, Path::new("/c")).is_err());
    }

    #[test]
    fn rejects_domain_clash_and_name_clash() {
        let mut reg = Registry::default();
        reg.register(&SiteConfig::new("avc", "avc.local", "8.3"), Path::new("/a")).unwrap();
        let clash = SiteConfig::new("other", "avc.local", "8.3");
        assert!(reg.register(&clash, Path::new("/b")).is_err());
        let same_name = SiteConfig::new("avc", "avc2.local", "8.3");
        assert!(reg.register(&same_name, Path::new("/b")).is_err());
        // Same site from the same folder is fine (restart, php switch).
        assert!(reg.register(&same_name, Path::new("/a")).is_ok());
    }
}
