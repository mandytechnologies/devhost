//! Running external commands (curl, tar, security, sudo). Supports a dry-run mode
//! that only prints what would run.

use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, Default)]
pub struct Runner {
    pub dry_run: bool,
}

impl Runner {
    pub fn new(dry_run: bool) -> Self {
        Runner { dry_run }
    }

    fn echo(&self, program: &str, args: &[&str], suffix: &str) {
        if self.dry_run {
            println!("$ {} {}{}", program, args.join(" "), suffix);
        }
    }

    /// Run a command with the terminal attached. Fails on a non-zero exit.
    pub fn run(&self, program: &str, args: &[&str]) -> Result<()> {
        self.echo(program, args, "");
        if self.dry_run {
            return Ok(());
        }
        let status = Command::new(program)
            .args(args)
            .status()
            .with_context(|| format!("could not run '{program}'. Is it installed?"))?;
        if !status.success() {
            bail!("'{} {}' failed ({})", program, args.join(" "), status);
        }
        Ok(())
    }

    /// Run a command and hide its output, unless it fails.
    pub fn run_quiet(&self, program: &str, args: &[&str]) -> Result<()> {
        self.output(program, args).map(|_| ())
    }

    /// Like `run_quiet`, with extra environment variables.
    pub fn run_quiet_env(&self, program: &str, args: &[&str], env: &[(String, String)]) -> Result<()> {
        self.output_env(program, args, env).map(|_| ())
    }

    /// Run a command and return its standard output. Empty in dry-run mode.
    pub fn output(&self, program: &str, args: &[&str]) -> Result<String> {
        self.output_env(program, args, &[])
    }

    /// Like `output`, with extra environment variables.
    pub fn output_env(&self, program: &str, args: &[&str], env: &[(String, String)]) -> Result<String> {
        self.echo(program, args, "");
        if self.dry_run {
            return Ok(String::new());
        }
        let out = Command::new(program)
            .args(args)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .with_context(|| format!("could not run '{program}'. Is it installed?"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("'{} {}' failed: {}", program, args.join(" "), err.trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// True if the command exits successfully. Always true in dry-run mode.
    pub fn succeeds(&self, program: &str, args: &[&str]) -> bool {
        if self.dry_run {
            return true;
        }
        Command::new(program)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// True if `program` is installed. Always true in dry-run mode.
    pub fn has(&self, program: &str, probe_arg: &str) -> bool {
        self.succeeds(program, &[probe_arg])
    }

    /// Feed a file to the command's standard input.
    pub fn run_stdin_file(&self, program: &str, args: &[&str], file: &Path) -> Result<()> {
        self.echo(program, args, &format!(" < {}", file.display()));
        if self.dry_run {
            return Ok(());
        }
        let input = File::open(file).with_context(|| format!("could not open {}", file.display()))?;
        let status = Command::new(program)
            .args(args)
            .stdin(Stdio::from(input))
            .status()
            .with_context(|| format!("could not run '{program}'"))?;
        if !status.success() {
            bail!("'{program}' failed ({status})");
        }
        Ok(())
    }

    /// Feed an SQL dump to a command, leaving out `CREATE DATABASE` and `USE` lines so the
    /// tables always land in the database the command names (dumps often name their own).
    pub fn run_sql_file(&self, program: &str, args: &[&str], file: &Path) -> Result<()> {
        self.run_sql_file_progress(program, args, file, &|_| {})
    }

    /// Like `run_sql_file`, telling `on` how much of the file has been sent (0.0 to 1.0).
    pub fn run_sql_file_progress(&self, program: &str, args: &[&str], file: &Path, on: &dyn Fn(f64)) -> Result<()> {
        use std::io::{BufRead, BufReader, Read, Write};
        self.echo(program, args, &format!(" < {} (without CREATE DATABASE / USE)", file.display()));
        if self.dry_run {
            return Ok(());
        }
        let input = File::open(file).with_context(|| format!("could not open {}", file.display()))?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("could not run '{program}'"))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let mut stderr = child.stderr.take().expect("piped stderr");
        let err_reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let size = input.metadata().map(|m| m.len()).unwrap_or(0).max(1);
        let (mut sent, mut shown) = (0u64, 0u64);
        let mut reader = BufReader::new(input);
        let mut line = Vec::new();
        let mut write_err = None;
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            sent += line.len() as u64;
            if sent * 100 / size != shown {
                shown = sent * 100 / size;
                on(sent as f64 / size as f64);
            }
            if is_database_line(&line) {
                continue;
            }
            if let Err(e) = stdin.write_all(&line) {
                write_err = Some(e); // mysql stopped reading; its own error explains why
                break;
            }
        }
        drop(stdin);
        let status = child.wait()?;
        let err = err_reader.join().unwrap_or_default();
        let err: Vec<&str> = err.lines().filter(|l| !l.contains("Using a password on the command line")).collect();
        if !status.success() || write_err.is_some() {
            bail!("the import failed: {}", err.join(" ").trim());
        }
        Ok(())
    }

    /// Write the command's standard output to a file.
    pub fn run_to_file(&self, program: &str, args: &[&str], file: &Path) -> Result<()> {
        self.echo(program, args, &format!(" > {}", file.display()));
        if self.dry_run {
            return Ok(());
        }
        let out = File::create(file).with_context(|| format!("could not create {}", file.display()))?;
        let status = Command::new(program)
            .args(args)
            .stdout(Stdio::from(out))
            .status()
            .with_context(|| format!("could not run '{program}'"))?;
        if !status.success() {
            bail!("'{program}' failed ({status})");
        }
        Ok(())
    }

    /// Like `run_to_file`, with extra environment variables, and the command's own
    /// error message when it fails (the desktop app has no terminal to show it).
    pub fn run_to_file_env(&self, program: &str, args: &[&str], env: &[(String, String)], file: &Path) -> Result<()> {
        self.echo(program, args, &format!(" > {}", file.display()));
        if self.dry_run {
            return Ok(());
        }
        let out = File::create(file).with_context(|| format!("could not create {}", file.display()))?;
        let result = Command::new(program)
            .args(args)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdout(Stdio::from(out))
            .stderr(Stdio::piped())
            .output()
            .with_context(|| format!("could not run '{program}'"))?;
        if !result.status.success() {
            bail!("{}", String::from_utf8_lossy(&result.stderr).trim());
        }
        Ok(())
    }

    /// Feed text to the command's standard input (output hidden).
    pub fn run_stdin_text(&self, program: &str, args: &[&str], text: &str) -> Result<()> {
        self.echo(program, args, " < (generated text)");
        if self.dry_run {
            return Ok(());
        }
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .with_context(|| format!("could not run '{program}'"))?;
        child
            .stdin
            .take()
            .context("could not open the command's input")?
            .write_all(text.as_bytes())?;
        let status = child.wait()?;
        if !status.success() {
            bail!("'{program}' failed ({status})");
        }
        Ok(())
    }

    /// Write `text` to a file that needs administrator rights (such as /etc/hosts).
    ///
    /// In a terminal this uses `sudo tee`. From the desktop app, which has no
    /// terminal, set `DEVHOST_ELEVATE=gui` and macOS shows its own password dialog.
    pub fn write_privileged(&self, path: &Path, text: &str) -> Result<()> {
        let gui = std::env::var("DEVHOST_ELEVATE").map(|v| v == "gui").unwrap_or(false);
        if !gui {
            return self.run_stdin_text("sudo", &["tee", &path.to_string_lossy()], text);
        }
        self.echo("osascript", &["(administrator prompt)", &path.to_string_lossy()], "");
        if self.dry_run {
            return Ok(());
        }
        let tmp = std::env::temp_dir().join(format!("devhost-hosts-{}.tmp", std::process::id()));
        std::fs::write(&tmp, text).context("could not prepare the hosts file update")?;
        let script = format!(
            "do shell script \"cat \" & quoted form of \"{}\" & \" > \" & quoted form of \"{}\" with administrator privileges",
            tmp.display(),
            path.display()
        );
        let out = Command::new("osascript").args(["-e", &script]).output();
        let _ = std::fs::remove_file(&tmp);
        let out = out.context("could not show the administrator password dialog")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("-128") {
                bail!("the password dialog was cancelled, so the hosts file was not updated");
            }
            bail!("could not update the hosts file: {}", err.trim());
        }
        Ok(())
    }
}

/// True for lines that create or switch database in a dump.
fn is_database_line(line: &[u8]) -> bool {
    let head: Vec<u8> = line.iter().take(24).map(|b| b.to_ascii_uppercase()).collect();
    head.starts_with(b"USE ") || head.starts_with(b"CREATE DATABASE") || head.starts_with(b"CREATE SCHEMA")
}

#[cfg(test)]
mod sql_tests {
    use super::*;

    #[test]
    fn detects_database_lines_only() {
        assert!(is_database_line(b"USE `old_db`;\n"));
        assert!(is_database_line(b"use old;\n"));
        assert!(is_database_line(b"CREATE DATABASE /*!32312 IF NOT EXISTS*/ `x`;\n"));
        assert!(!is_database_line(b"CREATE TABLE `users` (\n"));
        assert!(!is_database_line(b"INSERT INTO t VALUES ('USE x');\n"));
        assert!(!is_database_line(b"USERS are fine\n"));
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn sql_file_reports_how_much_was_sent() {
        let file = std::env::temp_dir().join(format!("devhost-progress-{}.sql", std::process::id()));
        std::fs::write(&file, "SELECT 1;\n".repeat(500)).unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        Runner::new(false)
            .run_sql_file_progress("sh", &["-c", "cat > /dev/null"], &file, &|f| seen.borrow_mut().push(f))
            .unwrap();
        let seen = seen.into_inner();
        assert!(seen.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(seen.last(), Some(&1.0));
        let _ = std::fs::remove_file(file);
    }
}
