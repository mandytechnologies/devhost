use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use devhost_core::app;
use devhost_core::config::{CONFIG_FILE, DEFAULT_PHP};
use devhost_core::engine;
use devhost_core::paths::Paths;
use devhost_core::runtime::Runner;
use std::env;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "devhost",
    version,
    about = "Run local sites at real addresses like https://avc.local instead of localhost:8888"
)]
struct Cli {
    /// Show the commands DevHost would run, without running them
    #[arg(long, global = true)]
    dry_run: bool,

    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// One-time setup: download the web server, PHP, database and mail catcher
    Setup,
    /// Change a site's folder or address: `devhost edit vipauto --folder ~/Sites/vipauto`
    Edit {
        site: String,
        /// The folder the site is in now (no files are moved)
        #[arg(long)]
        folder: Option<std::path::PathBuf>,
        /// New local address, for example my-site.local
        #[arg(long)]
        domain: Option<String>,
    },
    /// MySQL versions: `devhost mysql-version on 5.7`, `devhost mysql-version use shop 5.7`
    MysqlVersion {
        /// "on", "off" or "use"
        action: String,
        /// The version (for on and off), or the site (for use)
        target: String,
        /// The version, for "use"
        version: Option<String>,
    },
    /// Create devhost.yaml in the current folder
    Init {
        /// Site name (default: the folder name)
        #[arg(long)]
        name: Option<String>,
        /// Local domain (default: <name>.local)
        #[arg(long)]
        domain: Option<String>,
        /// PHP version
        #[arg(long, default_value = DEFAULT_PHP)]
        php: String,
        /// Folder served by the web server, such as "public"
        #[arg(long, default_value = ".")]
        docroot: String,
        /// Serve over plain HTTP instead of HTTPS
        #[arg(long)]
        no_https: bool,
        /// Overwrite an existing devhost.yaml
        #[arg(long)]
        force: bool,
    },
    /// Start this site (adds it on first run)
    Start,
    /// Stop this site, or every site with --all
    Stop {
        #[arg(long)]
        all: bool,
    },
    /// Restart this site
    Restart,
    /// Bring your MAMP Pro sites into DevHost (shows a preview; add --apply to do it)
    ImportMamp {
        /// MAMP Pro's conf folder
        #[arg(long, default_value = devhost_core::mamp::DEFAULT_CONF_DIR)]
        conf: String,
        /// Actually add the sites
        #[arg(long)]
        apply: bool,
    },
    /// Start the web server, PHP, database and mail catcher with all your sites
    Up,
    /// Stop all of those
    Down,
    /// Stop this site and remove it from DevHost (files and database are kept)
    Remove,
    /// List all sites
    List,
    /// Switch this site to another PHP version
    Php { version: String },
    /// Database tools
    Db {
        #[command(subcommand)]
        action: DbCmd,
    },
    /// Run WP-CLI for this site, for example: devhost wp plugin list
    Wp {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Open this site in your browser
    Open,
    /// Check that everything DevHost needs is working
    Doctor,
    /// Show or change the web server and MySQL ports
    Ports {
        /// Port for http (default 80)
        #[arg(long)]
        http: Option<u16>,
        /// Port for https (default 443)
        #[arg(long)]
        https: Option<u16>,
        /// Port for MySQL (default 3306)
        #[arg(long)]
        mysql: Option<u16>,
        /// Use the standard ports 80, 443 and 3306
        #[arg(long)]
        defaults: bool,
        /// Pick ports that are free right now
        #[arg(long)]
        detect: bool,
    },
    /// MySQL options: password, network access, log file, start with services
    Mysql {
        #[command(subcommand)]
        action: MysqlCmd,
    },
    /// Apache modules and the Apache log file
    Apache {
        #[command(subcommand)]
        action: ApacheCmd,
    },
    /// Switch the mail catcher on or off (off: PHP quietly discards outgoing mail)
    Mail {
        #[arg(value_parser = ["on", "off", "status"])]
        state: String,
    },
    /// Search engines (Elasticsearch 8 and 7, OpenSearch 2.19 and 3) for WooCommerce, ElasticPress and Magento
    Search {
        #[command(subcommand)]
        action: SearchCmd,
    },
    /// Extra addresses for a site (for example the other sites of a multisite network)
    Domain {
        #[command(subcommand)]
        action: DomainCmd,
    },
    /// Manage /etc/hosts entries
    Hosts {
        #[command(subcommand)]
        action: HostsCmd,
    },
}

#[derive(Subcommand)]
enum DomainCmd {
    /// List the extra addresses of a site
    List { site: String },
    /// Add extra addresses: `devhost domain add bankw kbwfinancial.local alexandertg.local`
    Add { site: String, #[arg(required = true)] addresses: Vec<String> },
    /// Remove an extra address
    Remove { site: String, address: String },
}

#[derive(Subcommand)]
enum SearchCmd {
    /// Show both engines and which site uses which
    Status,
    /// Switch an engine on (installs it the first time). Default: elasticsearch
    On {
        #[arg(default_value = "elasticsearch", value_parser = ["elasticsearch", "elasticsearch7", "opensearch", "opensearch3"])]
        engine: String,
    },
    /// Switch an engine off and stop it
    Off {
        #[arg(default_value = "elasticsearch", value_parser = ["elasticsearch", "elasticsearch7", "opensearch", "opensearch3"])]
        engine: String,
    },
    /// Change an engine's port or memory
    Set {
        #[arg(long, default_value = "elasticsearch", value_parser = ["elasticsearch", "elasticsearch7", "opensearch", "opensearch3"])]
        engine: String,
        #[arg(long)]
        port: Option<u16>,
        /// Memory in megabytes
        #[arg(long)]
        memory: Option<u32>,
    },
    /// Turn search on or off for one site
    Site {
        name: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Choose which engine one site uses
    Engine {
        name: String,
        #[arg(value_parser = ["elasticsearch", "elasticsearch7", "opensearch", "opensearch3"])]
        engine: String,
    },
    /// Look for newer engine versions. With an engine name, download its newest version
    Update {
        #[arg(value_parser = ["elasticsearch", "elasticsearch7", "opensearch", "opensearch3"])]
        engine: Option<String>,
    },
    /// Delete all of one site's indexes (only those starting with the site's prefix)
    Clear { name: String },
}

#[derive(Subcommand)]
enum MysqlCmd {
    /// Show the current MySQL options
    Status,
    /// Change the password of the database user root (reads it from the terminal if not given)
    Password { new: Option<String> },
    /// Let other computers connect (on) or only this Mac (off)
    Network {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Show or change the MySQL error log file. `--reset` puts it back in ~/devhost/logs
    Log {
        path: Option<String>,
        #[arg(long)]
        reset: bool,
    },
    /// Start MySQL with the other services (on) or leave it out (off)
    Enable {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
}

#[derive(Subcommand)]
enum ApacheCmd {
    /// List every module and whether it is on
    Modules,
    /// Turn a module on or off, for example `devhost apache module expires off`
    Module {
        name: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Show or change the Apache error log file. `--reset` puts it back in ~/devhost/logs
    Log {
        path: Option<String>,
        #[arg(long)]
        reset: bool,
    },
}

#[derive(Subcommand)]
enum DbCmd {
    /// Import a .sql file into this site's database
    Import { file: PathBuf },
    /// Export this site's database to a .sql file
    Export { file: PathBuf },
    /// Show connection details
    Info,
}

#[derive(Subcommand)]
enum HostsCmd {
    /// Write all site domains to /etc/hosts
    Sync,
}

fn main() {
    if let Err(err) = run() {
        eprintln!("✗ {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let runner = Runner::new(cli.dry_run);
    let paths = Paths::discover()?;
    let cwd = env::current_dir()?;

    match cli.command {
        Cmd::Setup => engine::setup(&paths, &runner),

        Cmd::Init { name, domain, php, docroot, no_https, force } => {
            let file = cwd.join(CONFIG_FILE);
            if file.exists() && !force {
                bail!("{CONFIG_FILE} already exists here. Use --force to overwrite it");
            }
            let new = engine::NewSite {
                folder: cwd.clone(),
                name,
                domain,
                php: php.clone(),
                docroot,
                https: !no_https,
                database: None,
                mysql: None,
            };
            let (cfg, _) = engine::init_site(&new, force)?;
            let (name, domain) = (cfg.name, cfg.domain);
            println!("✓ Created {CONFIG_FILE}  ({domain}, PHP {php})");
            if domain.ends_with(".local") {
                println!("  Tip: macOS can be slow resolving .local names. DevHost adds IPv6 entries to avoid that;");
                println!("  if you still see delays, use --domain {name}.test");
            }
            println!("  Next: devhost start");
            Ok(())
        }

        Cmd::Start | Cmd::Restart => {
            let root = engine::find_project_root(&cwd)?;
            let cfg = engine::start_site(&paths, &runner, &root)?;
            println!("✓ {} is running", cfg.name);
            println!("  {}  (PHP {}, database {})", cfg.url(), cfg.php, cfg.db_name());
            Ok(())
        }

        Cmd::ImportMamp { conf, apply } => {
            let lines = devhost_core::mamp::import(&paths, &runner, std::path::Path::new(&conf), apply, &[])?;
            for l in &lines {
                let db = l.database.as_deref().map(|d| format!("  db {d}")).unwrap_or_default();
                println!("{} {:<32} PHP {}  {}{}", if l.ok { "✓" } else { "✗" }, l.domain, l.php, l.status, db);
                println!("    {}", l.folder.display());
            }
            if apply {
                println!("\n{} site(s) processed. Start them with: devhost up (sites that already existed and got aliases need `devhost restart <name>` or Stop/Start in the app)", lines.len());
            } else {
                println!("\nThis was a preview. Run again with --apply to add these sites.");
            }
            Ok(())
        }

        Cmd::Up => {
            let report = engine::start_services(&paths, &runner)?;
            println!("✓ Services are running ({} site(s))", report.started.len());
            for f in &report.failed {
                println!("  ! {f}");
            }
            Ok(())
        }

        Cmd::Down => {
            engine::stop_services(&paths, &runner)?;
            println!("✓ All services stopped");
            Ok(())
        }

        Cmd::Stop { all } => {
            if all {
                let names = engine::stop_all(&paths, &runner)?;
                println!("✓ Stopped {} site(s)", names.len());
            } else {
                let root = engine::find_project_root(&cwd)?;
                let cfg = engine::load_site(&root)?;
                engine::stop_site(&paths, &runner, &cfg.name)?;
                println!("✓ Stopped {}", cfg.name);
            }
            Ok(())
        }

        Cmd::Edit { site, folder, domain } => {
            if folder.is_none() && domain.is_none() {
                anyhow::bail!("say what to change with --folder or --domain");
            }
            let cfg = engine::update_site(&paths, &runner, &site, folder.as_deref(), domain.as_deref())?;
            println!("✓ {site} is now {}", cfg.url());
            Ok(())
        }

        Cmd::MysqlVersion { action, target, version } => {
            match (action.as_str(), version) {
                ("on", None) | ("off", None) => {
                    engine::set_mysql_version(&paths, &runner, &target, action == "on")?;
                    println!("✓ MySQL {target} is {action}");
                }
                ("use", Some(v)) => println!("✓ {}", engine::set_site_mysql(&paths, &runner, &target, &v)?),
                _ => anyhow::bail!("use: mysql-version on|off <version>, or mysql-version use <site> <version>"),
            }
            Ok(())
        }

        Cmd::Remove => {
            let root = engine::find_project_root(&cwd)?;
            let cfg = engine::load_site(&root)?;
            engine::remove_site(&paths, &runner, &cfg.name)?;
            println!("✓ Removed {} from DevHost. Your files and database were not touched", cfg.name);
            Ok(())
        }

        Cmd::List => {
            let sites = engine::list_sites(&paths, &runner)?;
            if sites.is_empty() {
                println!("No sites yet. Run `devhost init` in a project folder.");
                return Ok(());
            }
            let w_name = sites.iter().map(|s| s.name.len()).max().unwrap_or(4).max(4);
            let w_url = sites.iter().map(|s| s.url.len()).max().unwrap_or(3).max(3);
            println!("{:<w_name$}  {:<w_url$}  {:<4}  STATUS", "SITE", "URL", "PHP");
            for s in sites {
                let status = if s.running { "running" } else { "stopped" };
                println!("{:<w_name$}  {:<w_url$}  {:<4}  {}", s.name, s.url, s.php, status);
            }
            Ok(())
        }

        Cmd::Php { version } => {
            let root = engine::find_project_root(&cwd)?;
            let cfg = engine::set_php(&paths, &runner, &root, &version)?;
            println!("✓ Switched {} to PHP {}", cfg.name, cfg.php);
            Ok(())
        }

        Cmd::Db { action } => {
            let root = engine::find_project_root(&cwd)?;
            let cfg = engine::load_site(&root)?;
            match action {
                DbCmd::Import { file } => {
                    engine::db_import(&paths, &runner, &cfg, &file)?;
                    println!("✓ Imported {} into {}", file.display(), cfg.db_name());
                }
                DbCmd::Export { file } => {
                    engine::db_export(&paths, &runner, &cfg, &file)?;
                    println!("✓ Exported {} to {}", cfg.db_name(), file.display());
                }
                DbCmd::Info => println!("{}", engine::db_info(&cfg)),
            }
            Ok(())
        }

        Cmd::Wp { args } => {
            let root = engine::find_project_root(&cwd)?;
            let cfg = engine::load_site(&root)?;
            engine::wp(&paths, &runner, &root, &cfg, &args)
        }

        Cmd::Open => {
            let root = engine::find_project_root(&cwd)?;
            let cfg = engine::load_site(&root)?;
            engine::open_url(&runner, &cfg)
        }

        Cmd::Ports { http, https, mysql, defaults, detect } => {
            let cur = engine::settings_view(&paths);
            let (h, hs, m) = if defaults {
                (80, 443, 3306)
            } else if detect {
                engine::detect_free_ports(&paths)
            } else {
                (http.unwrap_or(cur.http_port), https.unwrap_or(cur.https_port), mysql.unwrap_or(cur.mysql_port))
            };
            if (h, hs, m) != (cur.http_port, cur.https_port, cur.mysql_port) {
                let report = engine::apply_ports(&paths, &runner, h, hs, m)?;
                for f in &report.failed {
                    eprintln!("! {f}");
                }
            }
            let now = engine::settings_view(&paths);
            println!("Apache:  http {}  https {}\nMySQL:   {}", now.http_port, now.https_port, now.mysql_port);
            Ok(())
        }

        Cmd::Mysql { action } => {
            match action {
                MysqlCmd::Status => {}
                MysqlCmd::Password { new } => {
                    let pw = match new {
                        Some(p) => p,
                        None => {
                            eprint!("New password for the database user root: ");
                            let mut line = String::new();
                            std::io::stdin().read_line(&mut line)?;
                            line.trim_end_matches(['\r', '\n']).to_string()
                        }
                    };
                    engine::change_mysql_password(&paths, &runner, &pw)?;
                    println!("✓ Password changed. Update DB_PASSWORD in each site's wp-config.php to match.");
                }
                MysqlCmd::Network { state } => {
                    engine::set_mysql_network(&paths, &runner, state == "on")?;
                }
                MysqlCmd::Log { path, reset } => {
                    if reset {
                        engine::set_mysql_log(&paths, &runner, None)?;
                    } else if let Some(p) = path {
                        engine::set_mysql_log(&paths, &runner, Some(&p))?;
                    }
                }
                MysqlCmd::Enable { state } => {
                    engine::set_mysql_enabled(&paths, &runner, state == "on")?;
                }
            }
            let v = engine::settings_view(&paths);
            println!(
                "Port:            {}\nNetwork access:  {}\nStarts with services: {}\nPassword:        {}\nError log:       {}",
                v.mysql_port,
                if v.mysql_network { "from other computers" } else { "only this Mac" },
                if v.mysql_enabled { "yes" } else { "no" },
                if v.password_is_default { "default (root)" } else { "changed" },
                v.mysql_log
            );
            Ok(())
        }

        Cmd::Apache { action } => {
            match action {
                ApacheCmd::Modules => {
                    for m in engine::apache_modules(&paths)? {
                        let mark = if m.enabled { "on " } else { "off" };
                        let lock = if m.locked { "  (needed)" } else { "" };
                        println!("{mark}  {}{lock}", m.name);
                    }
                }
                ApacheCmd::Module { name, state } => {
                    engine::set_apache_module(&paths, &runner, &name, state == "on")?;
                    println!("✓ {name} is {state}");
                }
                ApacheCmd::Log { path, reset } => {
                    if reset {
                        engine::set_apache_log(&paths, &runner, None)?;
                    } else if let Some(p) = path {
                        engine::set_apache_log(&paths, &runner, Some(&p))?;
                    }
                    println!("Apache error log: {}", app::apache_log_path(&paths));
                }
            }
            Ok(())
        }

        Cmd::Mail { state } => {
            match state.as_str() {
                "on" => {
                    engine::set_mail(&paths, &runner, true)?;
                    println!("✓ Mail catcher is on. Emails are caught at http://127.0.0.1:8025");
                }
                "off" => {
                    engine::set_mail(&paths, &runner, false)?;
                    println!("✓ Mail catcher is off. Outgoing mail is discarded.");
                }
                _ => println!("Mail catcher is {}", if engine::mail_enabled(&paths) { "on" } else { "off" }),
            }
            Ok(())
        }

        Cmd::Search { action } => {
            match action {
                SearchCmd::Status => {
                    let v = engine::search_view(&paths);
                    for e in &v.engines {
                        println!(
                            "{}: {} ({})   {}   Memory: {} MB",
                            e.name,
                            if e.enabled { "on" } else { "off" },
                            if e.running { "running" } else { "not running" },
                            e.url,
                            e.heap_mb
                        );
                    }
                    for s in &v.sites {
                        println!("  {:<24} {:<4} {:<14} index prefix {}", s.name, if s.on { "on" } else { "off" }, s.engine, s.prefix);
                    }
                }
                SearchCmd::On { engine: eng } => {
                    engine::set_search_enabled(&paths, &runner, &eng, true)?;
                    let v = engine::search_view(&paths);
                    let url = v.engines.iter().find(|e| e.id == eng).map(|e| e.url.clone()).unwrap_or_default();
                    println!("✓ {eng} is on at {url}");
                }
                SearchCmd::Off { engine: eng } => {
                    engine::set_search_enabled(&paths, &runner, &eng, false)?;
                    println!("✓ {eng} is off");
                }
                SearchCmd::Set { engine: eng, port, memory } => {
                    let v = engine::search_view(&paths);
                    let cur = v.engines.iter().find(|e| e.id == eng).cloned();
                    let Some(cur) = cur else { anyhow::bail!("unknown engine") };
                    engine::set_search_options(
                        &paths,
                        &runner,
                        &eng,
                        port.unwrap_or(cur.port),
                        memory.unwrap_or(cur.heap_mb),
                    )?;
                    println!("✓ {eng} settings saved");
                }
                SearchCmd::Update { engine: None } => {
                    let list = engine::check_search_updates(&paths);
                    if list.is_empty() {
                        println!("No search engine is downloaded yet");
                    }
                    for u in list {
                        match (&u.latest, u.available) {
                            (Some(l), true) => println!("{}: {} -> {} available. Run: devhost search update {}", u.name, u.installed, l, u.id),
                            (Some(_), false) => println!("{}: {} is up to date", u.name, u.installed),
                            (None, _) => println!("{}: {} (could not check, are you online?)", u.name, u.installed),
                        }
                    }
                }
                SearchCmd::Update { engine: Some(eng) } => {
                    engine::update_search_engine(&paths, &runner, &eng)?;
                    println!("✓ {eng} updated");
                }
                SearchCmd::Site { name, state } => {
                    engine::set_site_search(&paths, &runner, &name, state == "on")?;
                    let p = name.replace('-', "_");
                    if state == "on" {
                        println!("✓ {name} can now use search. Address and prefix reach PHP as DEVHOST_SEARCH_HOST and DEVHOST_SEARCH_PREFIX ({p}_)");
                    } else {
                        println!("✓ {name} no longer receives the search address");
                    }
                }
                SearchCmd::Engine { name, engine: eng } => {
                    engine::set_site_engine(&paths, &runner, &name, &eng)?;
                    println!("✓ {name} uses {eng}");
                }
                SearchCmd::Clear { name } => println!("{}", engine::clear_site_indexes(&paths, &runner, &name)?),
            }
            Ok(())
        }

        Cmd::Doctor => {
            let checks = engine::doctor(&paths, &runner);
            let mut failed = 0;
            for c in &checks {
                if c.ok {
                    println!("✓ {}", c.label);
                } else {
                    failed += 1;
                    println!("✗ {}\n    {}", c.label, c.hint);
                }
            }
            if failed > 0 {
                bail!("{failed} check(s) need attention");
            }
            println!("Everything looks good.");
            Ok(())
        }

        Cmd::Domain { action } => {
            match action {
                DomainCmd::List { site } => {
                    let s = engine::list_sites(&paths, &runner)?
                        .into_iter()
                        .find(|s| s.name == site)
                        .ok_or_else(|| anyhow::anyhow!("no site named '{site}'"))?;
                    println!("{}", s.domain);
                    for a in &s.aliases {
                        println!("{a}");
                    }
                }
                DomainCmd::Add { site, addresses } => {
                    let list = addresses.join(" ");
                    engine::add_alias(&paths, &runner, &site, &list)?;
                    println!("✓ {} now open {site}", addresses.join(", "));
                }
                DomainCmd::Remove { site, address } => {
                    engine::remove_alias(&paths, &runner, &site, &address)?;
                    println!("✓ {address} removed from {site}");
                }
            }
            Ok(())
        }

        Cmd::Hosts { action } => match action {
            HostsCmd::Sync => {
                engine::hosts_sync(&paths, &runner)?;
                println!("✓ /etc/hosts is up to date");
                Ok(())
            }
        },
    }
}
