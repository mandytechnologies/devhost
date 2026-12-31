//! The MySQL versions DevHost offers. Each one is a separate server with its own programs,
//! data folder, port and socket. 8.4 is the default and keeps the files it always had.

use crate::components::Component;
use crate::paths::Paths;
use crate::settings::Settings;
use std::path::PathBuf;

pub const DEFAULT_VERSION: &str = "8.4";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Db {
    V84,
    V80,
    V57,
}

impl Db {
    pub const ALL: [Db; 3] = [Db::V84, Db::V80, Db::V57];

    pub fn parse(id: &str) -> Option<Db> {
        Db::ALL.into_iter().find(|v| v.id() == id)
    }

    pub fn id(self) -> &'static str {
        match self {
            Db::V84 => "8.4",
            Db::V80 => "8.0",
            Db::V57 => "5.7",
        }
    }

    /// Name of the running program (pid file, stop and start).
    pub fn proc(self) -> &'static str {
        match self {
            Db::V84 => "mysql",
            Db::V80 => "mysql80",
            Db::V57 => "mysql57",
        }
    }

    /// Added to file names so the versions never share a file. Empty for 8.4.
    fn suffix(self) -> &'static str {
        match self {
            Db::V84 => "",
            Db::V80 => "80",
            Db::V57 => "57",
        }
    }

    pub fn component(self) -> Component {
        match self {
            Db::V84 => Component::Mysql,
            Db::V80 => Component::Mysql80,
            Db::V57 => Component::Mysql57,
        }
    }

    /// 8.4 uses the port from the Ports page. The others have fixed ports.
    pub fn port(self, st: &Settings) -> u16 {
        match self {
            Db::V84 => st.mysql_port,
            Db::V80 => 3310,
            Db::V57 => 3309,
        }
    }

    /// 8.4 is always on; the others when switched on.
    pub fn enabled(self, st: &Settings) -> bool {
        self == Db::V84 || st.mysql_versions.iter().any(|v| v == self.id())
    }

    pub fn socket(self, paths: &Paths) -> PathBuf {
        paths.run_dir().join(format!("mysql{}.sock", self.suffix()))
    }

    pub fn data(self, paths: &Paths) -> PathBuf {
        paths.home.join(format!("data/mysql{}", self.suffix()))
    }

    pub fn conf(self, paths: &Paths) -> PathBuf {
        paths.home.join(format!("mysql/my{}.cnf", self.suffix()))
    }

    /// Written once the root password has been set.
    pub fn marker(self, paths: &Paths) -> PathBuf {
        paths.home.join(format!("mysql/.configured{}", self.suffix()))
    }

    pub fn pid_file(self, paths: &Paths) -> PathBuf {
        paths.run_dir().join(format!("mysqld.pid.{}", self.proc()))
    }

    pub fn error_log(self, paths: &Paths) -> PathBuf {
        paths.log_file(&format!("{}-error", self.proc()))
    }

    pub fn bin(self, paths: &Paths, name: &str) -> PathBuf {
        self.component().dir(paths).join("bin").join(name)
    }

    /// The server has been set up at least once, so it may hold databases.
    pub fn initialised(self, paths: &Paths) -> bool {
        self.data(paths).join("auto.cnf").exists()
    }
}

/// MySQL 5.7 exists only as an Intel program. An Apple Silicon Mac runs it through Rosetta.
pub const ROSETTA_COMMAND: &str = "softwareupdate --install-rosetta --agree-to-license";

/// True on an Apple Silicon Mac, also when DevHost itself runs as an Intel program.
pub fn apple_silicon() -> bool {
    static ANSWER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ANSWER.get_or_init(|| {
        cfg!(target_os = "macos")
            && std::process::Command::new("/usr/sbin/sysctl")
                .args(["-n", "hw.optional.arm64"])
                .output()
                .map(|o| o.stdout.starts_with(b"1"))
                .unwrap_or(false)
    })
}

/// Asked each time, so that installing Rosetta is noticed without restarting DevHost.
pub fn rosetta_installed() -> bool {
    std::process::Command::new("/usr/bin/arch")
        .args(["-x86_64", "/usr/bin/true"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// For the notice on the MySQL page: `None` when there is nothing to say (not 5.7, an Intel
/// Mac, or 5.7 already set up), otherwise whether Rosetta is there.
pub fn rosetta_notice(v: Db, paths: &Paths) -> Option<bool> {
    (v == Db::V57 && apple_silicon() && !v.marker(paths).exists()).then(rosetta_installed)
}

/// Stop early, with the fix, instead of failing later with "Bad CPU type".
pub fn check_can_run(v: Db) -> anyhow::Result<()> {
    if v == Db::V57 && apple_silicon() && !rosetta_installed() {
        anyhow::bail!("MySQL 5.7 needs Rosetta on this Mac. Open Terminal, run `{ROSETTA_COMMAND}`, then try again. The steps are also on the MySQL page");
    }
    Ok(())
}

/// MySQL 5.7 does not know the collations that 8.x uses by default. Write a copy of a dump
/// with names 5.7 understands. Rows (`INSERT` lines) are copied byte for byte: changing text
/// inside them would damage content such as PHP serialised data.
pub fn dump_for_57(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::io::{BufRead, Write};
    let mut input = std::io::BufReader::new(std::fs::File::open(from)?);
    let mut output = std::io::BufWriter::new(std::fs::File::create(to)?);
    let mut line = Vec::new();
    while input.read_until(b'\n', &mut line)? > 0 {
        match std::str::from_utf8(&line) {
            Ok(text) if !text.starts_with("INSERT ") && !text.starts_with("REPLACE ") => output.write_all(names_for_57(text).as_bytes())?,
            _ => output.write_all(&line)?,
        }
        line.clear();
    }
    output.flush()
}

fn names_for_57(line: &str) -> String {
    if !line.contains("_0900_") && !line.contains("utf8mb3_") {
        return line.to_string();
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find(word) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
        let name = &rest[..end];
        if name.starts_with("utf8mb4_") && name.contains("_0900_") {
            // Case-sensitive and binary ones stay exact; the others stay case-insensitive.
            out.push_str(if name.ends_with("_cs") || name.ends_with("_bin") { "utf8mb4_bin" } else { "utf8mb4_unicode_520_ci" });
        } else if let Some(tail) = name.strip_prefix("utf8mb3_") {
            out.push_str("utf8_");
            out.push_str(tail);
        } else {
            out.push_str(name);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod dump_tests {
    #[test]
    fn a_dump_from_8_is_readable_by_5_7() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a.sql"), tmp.path().join("b.sql"));
        let row = b"INSERT INTO `t` VALUES ('s:18:\"utf8mb4_0900_ai_ci\";', '\xff\x00');\n".to_vec();
        let mut dump = b"  `a` varchar(9) COLLATE utf8mb4_0900_ai_ci,\n  `b` text CHARACTER SET utf8mb3 COLLATE utf8mb3_general_ci,\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_sv_0900_as_cs;\n".to_vec();
        dump.extend_from_slice(&row);
        std::fs::write(&from, &dump).unwrap();
        super::dump_for_57(&from, &to).unwrap();
        let got = std::fs::read(&to).unwrap();
        assert!(got.ends_with(&row), "rows must not change");
        let head = String::from_utf8_lossy(&got[..got.len() - row.len()]).into_owned();
        assert!(head.contains("COLLATE utf8mb4_unicode_520_ci,"), "{head}");
        assert!(head.contains("CHARACTER SET utf8mb3 COLLATE utf8_general_ci,"), "{head}");
        assert!(head.contains("COLLATE=utf8mb4_bin;"), "{head}");
    }
}
