//! End-to-end check of the command line in dry-run mode: every command that
//! would download, start a program or need a password prints it instead, and the generated
//! files are written to a temporary DevHost home.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn devhost(dir: &Path, home: &Path, hosts: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_devhost"))
        .args(args)
        .current_dir(dir)
        .env("DEVHOST_HOME", home)
        .env("DEVHOST_HOSTS_FILE", hosts)
        .output()
        .expect("run devhost")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn init_start_php_stop_flow() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("My Project");
    fs::create_dir(&project).unwrap();
    let home = tmp.path().join("devhost-home");
    let hosts = tmp.path().join("hosts");
    fs::write(&hosts, "127.0.0.1 localhost\n").unwrap();

    let out = devhost(&project, &home, &hosts, &["init", "--domain", "avc.local"]);
    assert!(out.status.success(), "{}", text(&out));
    let yaml = fs::read_to_string(project.join("devhost.yaml")).unwrap();
    assert!(yaml.contains("name: my-project"));
    assert!(yaml.contains("domain: avc.local"));

    // init again without --force refuses
    let out = devhost(&project, &home, &hosts, &["init"]);
    assert!(!out.status.success());

    // start (dry run): downloads, database, web server, trust, PHP
    let out = devhost(&project, &home, &hosts, &["--dry-run", "start"]);
    let log = text(&out);
    assert!(out.status.success(), "{log}");
    assert!(!log.contains("Downloading Web server"), "{log}");
    assert!(log.contains("Downloading PHP 8.3"), "{log}");
    assert!(log.contains("Downloading Database"), "{log}");
    assert!(log.contains("--initialize-insecure"), "{log}");
    assert!(log.contains("CREATE DATABASE IF NOT EXISTS `my_project_db`"), "{log}");
    assert!(log.contains("-D FOREGROUND"), "{log}");
    assert!(log.contains("openssl"), "{log}");
    assert!(log.contains("add-trusted-cert"), "{log}");
    assert!(log.contains("php-fpm -y"), "{log}");
    assert!(!log.to_lowercase().contains("docker"), "{log}");
    assert!(log.contains("https://avc.local"), "{log}");

    // generated files
    let site = fs::read_to_string(home.join("sites-enabled/my-project.conf")).unwrap();
    assert!(site.contains("ServerName avc.local"));
    assert!(site.contains("SSLEngine on"));
    assert!(site.contains("AllowOverride All"));
    assert!(site.contains("fcgi://localhost"));
    let conf = fs::read_to_string(home.join("apache/httpd.conf")).unwrap();
    assert!(conf.contains("IncludeOptional"));
    let hosts_text = fs::read_to_string(&hosts).unwrap();
    assert!(hosts_text.contains("127.0.0.1 avc.local"));
    assert!(hosts_text.contains("127.0.0.1 localhost"));

    // php switch rewrites the config
    let out = devhost(&project, &home, &hosts, &["--dry-run", "php", "8.4"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(fs::read_to_string(project.join("devhost.yaml")).unwrap().contains("8.4"));
    assert!(fs::read_to_string(home.join("php/8.4/php-fpm.conf")).is_ok());

    // unsupported version is rejected
    let out = devhost(&project, &home, &hosts, &["--dry-run", "php", "5.6"]);
    assert!(!out.status.success());

    // list, db and wp
    let out = devhost(&project, &home, &hosts, &["--dry-run", "list"]);
    assert!(text(&out).contains("my-project"));
    let out = devhost(&project, &home, &hosts, &["--dry-run", "db", "import", "dump.sql"]);
    assert!(text(&out).contains("my_project_db"), "{}", text(&out));
    let out = devhost(&project, &home, &hosts, &["--dry-run", "wp", "plugin", "list", "--status=active"]);
    let log = text(&out);
    assert!(log.contains("wp-cli.phar") && log.contains("plugin list --status=active"), "{log}");

    // stop and remove clean up
    let out = devhost(&project, &home, &hosts, &["--dry-run", "stop"]);
    assert!(out.status.success(), "{}", text(&out));
    let out = devhost(&project, &home, &hosts, &["--dry-run", "remove"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!fs::read_to_string(&hosts).unwrap().contains("avc.local"));
    assert!(!home.join("sites-enabled/my-project.conf").exists());
}

#[test]
fn start_without_config_explains_what_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let out = devhost(tmp.path(), &tmp.path().join("h"), &tmp.path().join("hosts"), &["--dry-run", "start"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("devhost init"));
}

#[test]
fn edit_folder_and_address() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("shop");
    let wrong = project.join("wp-admin");
    fs::create_dir_all(&wrong).unwrap();
    let home = tmp.path().join("devhost-home");
    let hosts = tmp.path().join("hosts");
    fs::write(&hosts, "127.0.0.1 localhost\n").unwrap();

    let out = devhost(&wrong, &home, &hosts, &["init", "--name", "shop", "--domain", "shop.local"]);
    assert!(out.status.success(), "{}", text(&out));
    let out = devhost(&wrong, &home, &hosts, &["--dry-run", "start"]);
    assert!(out.status.success(), "{}", text(&out));

    let out = devhost(tmp.path(), &home, &hosts, &["--dry-run", "edit", "shop", "--folder", project.to_str().unwrap(), "--domain", "https://Store.local/"]);
    assert!(out.status.success(), "{}", text(&out));
    let yaml = fs::read_to_string(project.join("devhost.yaml")).unwrap();
    assert!(yaml.contains("domain: store.local"), "{yaml}");
    assert!(yaml.contains("name: shop"), "{yaml}");
    let list = fs::read_to_string(&hosts).unwrap();
    assert!(list.contains("store.local") && !list.contains("shop.local"), "{list}");
    let sites = fs::read_to_string(home.join("sites.json")).unwrap();
    assert!(sites.contains("store.local") && !sites.contains("wp-admin"), "{sites}");

    // a folder that does not exist changes nothing
    let out = devhost(tmp.path(), &home, &hosts, &["--dry-run", "edit", "shop", "--folder", "/no/such/folder"]);
    assert!(!out.status.success());
    assert_eq!(sites, fs::read_to_string(home.join("sites.json")).unwrap());
}

#[test]
fn a_site_can_use_another_mysql_version() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("shop");
    fs::create_dir(&project).unwrap();
    let home = tmp.path().join("devhost-home");
    let hosts = tmp.path().join("hosts");
    fs::write(&hosts, "127.0.0.1 localhost\n").unwrap();
    let out = devhost(&project, &home, &hosts, &["init", "--name", "shop"]);
    assert!(out.status.success(), "{}", text(&out));
    let out = devhost(&project, &home, &hosts, &["--dry-run", "start"]);
    assert!(out.status.success(), "{}", text(&out));

    // a version that is not switched on is refused
    let out = devhost(&project, &home, &hosts, &["--dry-run", "mysql-version", "use", "shop", "5.7"]);
    assert!(!out.status.success(), "{}", text(&out));

    // settings are not written in a dry run, so switch it on by hand
    fs::write(home.join("settings.json"), r#"{"mysql_versions":["5.7"]}"#).unwrap();
    let out = devhost(&project, &home, &hosts, &["--dry-run", "mysql-version", "use", "shop", "5.7"]);
    let log = text(&out);
    assert!(out.status.success(), "{log}");
    assert!(log.contains("Downloading Database (MySQL 5.7)"), "{log}");
    assert!(log.contains("my57.cnf"), "{log}");
    assert!(log.contains("shop-from-mysql-8.4.sql") || log.contains("shop_db-from-mysql-8.4.sql"), "{log}");
    let yaml = fs::read_to_string(project.join("devhost.yaml")).unwrap();
    assert!(yaml.contains("mysql: '5.7'") || yaml.contains("mysql: \"5.7\""), "{yaml}");
    let cnf = fs::read_to_string(home.join("mysql/my57.cnf")).unwrap();
    assert!(cnf.contains("port = 3309") && cnf.contains("data/mysql57"), "{cnf}");

    // in use, so it cannot be switched off; 8.4 never
    let out = devhost(&project, &home, &hosts, &["--dry-run", "mysql-version", "off", "5.7"]);
    assert!(!out.status.success(), "{}", text(&out));
    let out = devhost(&project, &home, &hosts, &["--dry-run", "mysql-version", "off", "8.4"]);
    assert!(!out.status.success(), "{}", text(&out));
}
