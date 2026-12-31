//! DevHost's own settings: ports, database password, network access and so on.
//! Stored in `~/devhost/settings.json`. A missing file or field means the default.

use crate::paths::Paths;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DEFAULT_HTTP_PORT: u16 = 80;
pub const DEFAULT_HTTPS_PORT: u16 = 443;
pub const DEFAULT_MYSQL_PORT: u16 = 3306;
pub const DEFAULT_DB_PASSWORD: &str = "root";
pub const DEFAULT_SEARCH_PORT: u16 = 9200;
pub const DEFAULT_OPENSEARCH_PORT: u16 = 9201;
pub const DEFAULT_SEARCH7_PORT: u16 = 9202;
pub const DEFAULT_OPENSEARCH3_PORT: u16 = 9203;

fn http() -> u16 { DEFAULT_HTTP_PORT }
fn https() -> u16 { DEFAULT_HTTPS_PORT }
fn mysql() -> u16 { DEFAULT_MYSQL_PORT }
fn password() -> String { DEFAULT_DB_PASSWORD.to_string() }
fn yes() -> bool { true }
fn search_port() -> u16 { DEFAULT_SEARCH_PORT }
fn search_version() -> String { "8".to_string() }
fn search7_port() -> u16 { DEFAULT_SEARCH7_PORT }
fn opensearch3_port() -> u16 { DEFAULT_OPENSEARCH3_PORT }
fn search_heap() -> u32 { 512 }
fn opensearch_port() -> u16 { DEFAULT_OPENSEARCH_PORT }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    #[serde(default = "http")]
    pub http_port: u16,
    #[serde(default = "https")]
    pub https_port: u16,
    #[serde(default = "mysql")]
    pub mysql_port: u16,
    /// MySQL versions switched on besides 8.4, such as "5.7".
    #[serde(default)]
    pub mysql_versions: Vec<String>,
    /// MySQL accepts connections from other computers, not just this Mac.
    #[serde(default)]
    pub mysql_network: bool,
    #[serde(default = "password")]
    pub mysql_password: String,
    /// Where MySQL writes its error log. None means `~/devhost/logs/mysql-error.log`.
    #[serde(default)]
    pub mysql_log: Option<String>,
    /// Start MySQL together with the other services.
    #[serde(default = "yes")]
    pub mysql_enabled: bool,
    /// The search engine (Elasticsearch) is switched on. Off by default: it is a big program.
    #[serde(default)]
    pub search_enabled: bool,
    /// Elasticsearch major version: "8" or "7" (7.17, for older Magento and plugins). OpenSearch has its own settings.
    #[serde(default = "search_version")]
    pub search_version: String,
    #[serde(default = "search_port")]
    pub search_port: u16,
    /// Memory for the search engine, in megabytes.
    #[serde(default = "search_heap")]
    pub search_heap_mb: u32,
    /// OpenSearch is switched on. It runs on its own port, next to Elasticsearch.
    #[serde(default)]
    pub opensearch_enabled: bool,
    #[serde(default = "opensearch_port")]
    pub opensearch_port: u16,
    #[serde(default = "search_heap")]
    pub opensearch_heap_mb: u32,
    /// Elasticsearch 7.17 (for older Magento and plugins). Each version is its own engine with its own port and data.
    #[serde(default)]
    pub search7_enabled: bool,
    #[serde(default = "search7_port")]
    pub search7_port: u16,
    #[serde(default = "search_heap")]
    pub search7_heap_mb: u32,
    /// OpenSearch 3 (newest). "opensearch_*" above is OpenSearch 2.19, the one Magento 2.4.8 is tested with.
    #[serde(default)]
    pub opensearch3_enabled: bool,
    #[serde(default = "opensearch3_port")]
    pub opensearch3_port: u16,
    #[serde(default = "search_heap")]
    pub opensearch3_heap_mb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            http_port: http(),
            https_port: https(),
            mysql_port: mysql(),
            mysql_versions: Vec::new(),
            mysql_network: false,
            mysql_password: password(),
            mysql_log: None,
            mysql_enabled: true,
            search_enabled: false,
            search_version: search_version(),
            search_port: search_port(),
            search_heap_mb: search_heap(),
            opensearch_enabled: false,
            opensearch_port: opensearch_port(),
            opensearch_heap_mb: search_heap(),
            search7_enabled: false,
            search7_port: search7_port(),
            search7_heap_mb: search_heap(),
            opensearch3_enabled: false,
            opensearch3_port: opensearch3_port(),
            opensearch3_heap_mb: search_heap(),
        }
    }
}

impl Settings {
    pub fn load(paths: &Paths) -> Self {
        let mut st: Settings = std::fs::read_to_string(paths.settings_file())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // An earlier build kept OpenSearch in the Elasticsearch slot ("search_version": "opensearch").
        // Move it to its own settings so both engines can be set up separately.
        if st.search_version == "opensearch" {
            st.opensearch_enabled = st.search_enabled;
            st.opensearch_port = st.search_port;
            st.opensearch_heap_mb = st.search_heap_mb;
            st.search_enabled = false;
            st.search_port = DEFAULT_SEARCH_PORT;
            st.search_version = search_version();
        }
        // An earlier build chose the Elasticsearch version for everyone ("7"). It is now its own engine.
        if st.search_version == "7" {
            st.search7_enabled = st.search_enabled;
            st.search7_port = if st.search_port == DEFAULT_SEARCH_PORT { DEFAULT_SEARCH7_PORT } else { st.search_port };
            st.search7_heap_mb = st.search_heap_mb;
            st.search_enabled = false;
            st.search_version = search_version();
        }
        st
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        write_private(&paths.settings_file(), &serde_json::to_string_pretty(self)?)
    }
}

/// The file holds the database password, so only this user may read it.
fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Passwords go inside SQL quotes, so quotes and backslashes are escaped.
pub fn sql_quote(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = serde_json::from_str(r#"{"http_port": 8080}"#).unwrap();
        assert_eq!(s.http_port, 8080);
        assert_eq!(s.https_port, 443);
        assert_eq!(s.mysql_port, 3306);
        assert!(s.mysql_enabled && !s.mysql_network);
        assert_eq!(s.mysql_password, "root");
        assert!(!s.search_enabled);
        assert_eq!((s.search_port, s.search_heap_mb, s.search_version.as_str()), (9200, 512, "8"));
    }

    #[test]
    fn quotes_are_escaped() {
        assert_eq!(sql_quote("a'b\\c"), "a\\'b\\\\c");
    }
}
