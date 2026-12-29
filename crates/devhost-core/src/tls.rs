//! DevHost's own certificate authority and the HTTPS certificates for each site,
//! made with the `openssl` command that macOS includes.

use crate::paths::Paths;
use crate::runtime::Runner;
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Create the authority once. Returns true if it was just created.
pub fn ensure_ca(paths: &Paths, r: &Runner) -> Result<bool> {
    if paths.ca_cert().exists() && paths.ca_key().exists() {
        return Ok(false);
    }
    fs::create_dir_all(paths.ca_dir())?;
    let cnf = paths.ca_dir().join("ca.cnf");
    if !r.dry_run {
        fs::write(
            &cnf,
            "[req]\ndistinguished_name = dn\nx509_extensions = v3_ca\nprompt = no\n\
             [dn]\nCN = DevHost Local CA\nO = DevHost\n\
             [v3_ca]\nbasicConstraints = critical,CA:true\nkeyUsage = critical,keyCertSign,cRLSign\n\
             subjectKeyIdentifier = hash\n",
        )?;
    }
    r.run_quiet("openssl", &["genrsa", "-out", &s(&paths.ca_key()), "2048"])
        .context("could not create the certificate authority")?;
    r.run_quiet(
        "openssl",
        &[
            "req", "-x509", "-new", "-nodes", "-key", &s(&paths.ca_key()), "-sha256", "-days", "3650",
            "-config", &s(&cnf), "-out", &s(&paths.ca_cert()),
        ],
    )
    .context("could not create the certificate authority")?;
    Ok(true)
}

/// A certificate for one site name (and its subdomains), valid 800 days, which is under
/// the 825-day limit macOS and Safari enforce. Made again when it has under 30 days left.
/// The names a certificate covers: the site, its subdomains, and each alias with its subdomains.
pub fn san_list(domain: &str, aliases: &[String]) -> String {
    std::iter::once(domain)
        .chain(aliases.iter().map(String::as_str))
        .map(|d| format!("DNS:{d},DNS:*.{d}"))
        .collect::<Vec<_>>()
        .join(",")
}

pub fn ensure_site_cert(paths: &Paths, r: &Runner, domain: &str, aliases: &[String]) -> Result<()> {
    let crt = paths.site_cert(domain);
    let key = paths.site_key(domain);
    // A note next to the certificate says which names it was made for, so changing the aliases makes a new one.
    let sans = san_list(domain, aliases);
    let note = paths.certs_dir().join(format!("{domain}.names"));
    let same_names = fs::read_to_string(&note).map(|n| n.trim() == sans).unwrap_or(aliases.is_empty());
    if same_names && crt.exists() && key.exists() && r.succeeds("openssl", &["x509", "-checkend", "2592000", "-noout", "-in", &s(&crt)]) {
        return Ok(());
    }
    fs::create_dir_all(paths.certs_dir())?;
    let cnf = paths.certs_dir().join(format!("{domain}.cnf"));
    let csr = paths.certs_dir().join(format!("{domain}.csr"));
    if !r.dry_run {
        fs::write(
            &cnf,
            format!(
                "subjectAltName = {sans}\nbasicConstraints = CA:FALSE\n\
                 keyUsage = digitalSignature,keyEncipherment\nextendedKeyUsage = serverAuth\n"
            ),
        )?;
    }
    let err = || format!("could not create a certificate for {domain}");
    r.run_quiet("openssl", &["genrsa", "-out", &s(&key), "2048"]).with_context(err)?;
    r.run_quiet("openssl", &["req", "-new", "-key", &s(&key), "-subj", &format!("/CN={domain}"), "-out", &s(&csr)])
        .with_context(err)?;
    r.run_quiet(
        "openssl",
        &[
            "x509", "-req", "-in", &s(&csr), "-CA", &s(&paths.ca_cert()), "-CAkey", &s(&paths.ca_key()),
            "-CAcreateserial", "-out", &s(&crt), "-days", "800", "-sha256", "-extfile", &s(&cnf),
        ],
    )
    .with_context(err)?;
    if !r.dry_run {
        let _ = fs::write(&note, &sans);
        let _ = fs::remove_file(&csr);
        let _ = fs::remove_file(&cnf);
    }
    Ok(())
}
