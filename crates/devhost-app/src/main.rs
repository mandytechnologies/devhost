// Hide the console window on release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use devhost_core::app::{self, Services};
use devhost_core::components::{ComponentStatus, Progress};
use devhost_core::engine::{self, Check, NewSite, SiteStatus};
use devhost_core::paths::Paths;
use devhost_core::runtime::Runner;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_updater::UpdaterExt;

/// Only one start/stop/setup runs at a time, so two clicks cannot fight over the same files.
static BUSY: Mutex<()> = Mutex::new(());
/// Set when the last start failed, so the menu bar logo turns red until the next success.
static HAD_ERROR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn set_error(on: bool) {
    HAD_ERROR.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    BUSY.lock().unwrap_or_else(|e| e.into_inner())
}

fn runner() -> Runner {
    Runner::new(false)
}

/// Run slow work off the UI thread and turn errors into text for the window.
async fn blocking<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

fn status_of(paths: &Paths, name: &str) -> anyhow::Result<SiteStatus> {
    engine::list_sites(paths, &runner())?
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| anyhow::anyhow!("site '{name}' was not found"))
}

#[tauri::command]
async fn list_sites() -> Result<Vec<SiteStatus>, String> {
    blocking(|| engine::list_sites(&Paths::discover()?, &runner())).await
}

#[tauri::command]
async fn services() -> Result<Services, String> {
    blocking(|| Ok(app::services(&Paths::discover()?))).await
}

#[tauri::command]
async fn doctor() -> Result<Vec<Check>, String> {
    blocking(|| Ok(engine::doctor(&Paths::discover()?, &runner()))).await
}

#[tauri::command]
fn php_versions() -> Vec<String> {
    devhost_core::config::SUPPORTED_PHP.iter().map(|v| v.to_string()).collect()
}

#[tauri::command]
async fn choose_folder() -> Result<Option<String>, String> {
    blocking(|| app::choose_folder("Choose your website folder")).await
}

/// Preview (apply = false) or add (apply = true) the sites found in MAMP Pro.
#[tauri::command]
async fn import_mamp(apply: bool, conf: Option<String>, skip: Vec<String>) -> Result<Vec<devhost_core::mamp::ImportLine>, String> {
    blocking(move || {
        let _g = lock();
        let conf = conf.unwrap_or_else(|| devhost_core::mamp::DEFAULT_CONF_DIR.to_string());
        devhost_core::mamp::import(&Paths::discover()?, &runner(), std::path::Path::new(&conf), apply, &skip)
    })
    .await
}

/// MAMP's databases, for the preview.
#[tauri::command]
async fn mamp_databases(password: String) -> Result<Vec<devhost_core::mamp::DbCopy>, String> {
    blocking(move || {
        let _g = lock();
        devhost_core::mamp::databases(&Paths::discover()?, &runner(), &password)
    })
    .await
}

/// The MySQL version an import goes into; 8.4 unless another is picked.
fn into_version(version: Option<String>) -> devhost_core::mysql::Db {
    use devhost_core::mysql::Db;
    version.as_deref().and_then(Db::parse).unwrap_or(Db::V84)
}

/// Copy one database from MAMP. The window calls this once per database to show progress.
#[tauri::command]
async fn copy_mamp_database(name: String, password: String, version: Option<String>) -> Result<devhost_core::mamp::DbCopy, String> {
    blocking(move || {
        let _g = lock();
        devhost_core::mamp::copy_database(&Paths::discover()?, &runner(), &password, &name, into_version(version))
    })
    .await
}

#[tauri::command]
async fn choose_mamp_conf() -> Result<Option<String>, String> {
    blocking(|| app::choose_folder("Choose MAMP Pro's conf folder")).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddSiteArgs {
    folder: String,
    name: Option<String>,
    domain: Option<String>,
    php: String,
    docroot: String,
    https: bool,
    #[serde(default)]
    database: Option<String>,
    mysql: Option<String>,
}

#[tauri::command]
async fn add_site(args: AddSiteArgs) -> Result<SiteStatus, String> {
    blocking(move || {
        let _g = lock();
        let paths = Paths::discover()?;
        let new = NewSite {
            folder: PathBuf::from(&args.folder),
            name: args.name,
            domain: args.domain,
            php: args.php,
            docroot: args.docroot,
            https: args.https,
            database: args.database,
            mysql: args.mysql,
        };
        let (cfg, _) = engine::init_site(&new, false)?;
        engine::start_site(&paths, &runner(), &PathBuf::from(&args.folder))?;
        status_of(&paths, &cfg.name)
    })
    .await
}

#[tauri::command]
async fn update_site(name: String, folder: Option<String>, domain: Option<String>) -> Result<SiteStatus, String> {
    blocking(move || {
        let _g = lock();
        let paths = Paths::discover()?;
        engine::update_site(&paths, &runner(), &name, folder.as_deref().map(std::path::Path::new), domain.as_deref())?;
        status_of(&paths, &name)
    })
    .await
}

#[tauri::command]
async fn set_site_mysql(name: String, version: String) -> Result<String, String> {
    blocking(move || {
        let _g = lock();
        engine::set_site_mysql(&Paths::discover()?, &runner(), &name, &version)
    })
    .await
}

#[tauri::command]
async fn set_mysql_version(version: String, on: bool) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_mysql_version(&Paths::discover()?, &runner(), &version, on)
    })
    .await
}

#[tauri::command]
async fn remove_site(name: String) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::remove_site(&Paths::discover()?, &runner(), &name)
    })
    .await
}

#[tauri::command]
async fn set_php(name: String, version: String) -> Result<SiteStatus, String> {
    blocking(move || {
        let _g = lock();
        let paths = Paths::discover()?;
        engine::set_php_named(&paths, &runner(), &name, &version)?;
        status_of(&paths, &name)
    })
    .await
}

#[tauri::command]
async fn start_services() -> Result<Vec<String>, String> {
    blocking(|| {
        let _g = lock();
        let result = engine::start_services(&Paths::discover()?, &runner());
        set_error(result.as_ref().map(|r| !r.failed.is_empty()).unwrap_or(true));
        Ok(result?.failed)
    })
    .await
}

#[tauri::command]
async fn settings() -> Result<engine::SettingsView, String> {
    blocking(|| Ok(engine::settings_view(&Paths::discover()?))).await
}

/// Returns the sites that could not restart on the new ports.
#[tauri::command]
async fn apply_ports(http: u16, https: u16, mysql: u16) -> Result<Vec<String>, String> {
    blocking(move || {
        let _g = lock();
        Ok(engine::apply_ports(&Paths::discover()?, &runner(), http, https, mysql)?.failed)
    })
    .await
}

#[tauri::command]
async fn detect_ports() -> Result<(u16, u16, u16), String> {
    blocking(|| Ok(engine::detect_free_ports(&Paths::discover()?))).await
}

#[tauri::command]
async fn change_mysql_password(password: String) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::change_mysql_password(&Paths::discover()?, &runner(), &password)
    })
    .await
}

#[tauri::command]
async fn set_mysql_network(on: bool) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_mysql_network(&Paths::discover()?, &runner(), on)
    })
    .await
}

#[tauri::command]
async fn set_mysql_log(path: Option<String>) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_mysql_log(&Paths::discover()?, &runner(), path.as_deref())
    })
    .await
}

#[tauri::command]
async fn set_mysql_enabled(on: bool) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_mysql_enabled(&Paths::discover()?, &runner(), on)
    })
    .await
}

#[tauri::command]
async fn db_tools() -> Result<Vec<app::DbTool>, String> {
    blocking(|| Ok(app::db_tools())).await
}

#[tauri::command]
async fn open_db_tool(name: String) -> Result<(), String> {
    blocking(move || app::open_db_tool(&name)).await
}

#[tauri::command]
async fn choose_mysql_log_file() -> Result<Option<String>, String> {
    blocking(|| app::choose_save_file("Choose the MySQL log file", "mysql_error.log")).await
}

#[tauri::command]
async fn apache_modules() -> Result<Vec<devhost_core::apache::ModuleInfo>, String> {
    blocking(|| engine::apache_modules(&Paths::discover()?)).await
}

#[tauri::command]
async fn set_apache_module(name: String, on: bool) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_apache_module(&Paths::discover()?, &runner(), &name, on)
    })
    .await
}

#[tauri::command]
async fn apache_log() -> Result<String, String> {
    blocking(|| Ok(app::apache_log_path(&Paths::discover()?))).await
}

/// `path` of None puts the log back in ~/devhost/logs.
#[tauri::command]
async fn set_apache_log(path: Option<String>) -> Result<String, String> {
    blocking(move || {
        let _g = lock();
        let paths = Paths::discover()?;
        engine::set_apache_log(&paths, &runner(), path.as_deref())?;
        Ok(app::apache_log_path(&paths))
    })
    .await
}

#[tauri::command]
async fn reveal_path(path: String) -> Result<(), String> {
    blocking(move || {
        // Show the file, or its folder when the file does not exist yet.
        let p = PathBuf::from(&path);
        if p.exists() {
            app::reveal(&p)
        } else {
            app::open_path(p.parent().unwrap_or(&p))
        }
    })
    .await
}

#[tauri::command]
async fn choose_log_file() -> Result<Option<String>, String> {
    blocking(|| app::choose_save_file("Choose the Apache log file", "apache_error.log")).await
}

#[tauri::command]
async fn set_mail(on: bool) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_mail(&Paths::discover()?, &runner(), on)
    })
    .await
}

#[tauri::command]
async fn search_view() -> Result<engine::SearchView, String> {
    blocking(|| Ok(engine::search_view(&Paths::discover()?))).await
}

#[tauri::command]
async fn set_search_enabled(engine: String, on: bool) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_search_enabled(&Paths::discover()?, &runner(), &engine, on)
    })
    .await
}

#[tauri::command]
async fn check_search_updates() -> Result<Vec<engine::EngineUpdate>, String> {
    blocking(move || Ok(engine::check_search_updates(&Paths::discover()?))).await
}

#[tauri::command]
async fn update_search_engine(engine: String) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::update_search_engine(&Paths::discover()?, &runner(), &engine)
    })
    .await
}

#[tauri::command]
async fn set_search_options(engine: String, port: u16, heap_mb: u32) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_search_options(&Paths::discover()?, &runner(), &engine, port, heap_mb)
    })
    .await
}

#[tauri::command]
async fn set_site_engine(name: String, engine: String) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_site_engine(&Paths::discover()?, &runner(), &name, &engine)
    })
    .await
}

#[tauri::command]
async fn set_site_search(name: String, on: bool) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::set_site_search(&Paths::discover()?, &runner(), &name, on)
    })
    .await
}

#[tauri::command]
async fn clear_site_indexes(name: String) -> Result<String, String> {
    blocking(move || {
        let _g = lock();
        engine::clear_site_indexes(&Paths::discover()?, &runner(), &name)
    })
    .await
}

#[tauri::command]
async fn stop_services() -> Result<(), String> {
    blocking(|| {
        let _g = lock();
        let result = engine::stop_services(&Paths::discover()?, &runner());
        set_error(result.is_err());
        result
    })
    .await
}

#[tauri::command]
async fn run_setup() -> Result<(), String> {
    blocking(|| {
        let _g = lock();
        engine::setup(&Paths::discover()?, &runner())
    })
    .await
}

#[tauri::command]
async fn components() -> Result<Vec<ComponentStatus>, String> {
    blocking(|| Ok(app::component_list(&Paths::discover()?))).await
}

#[tauri::command]
async fn install_component(id: String) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        engine::install_component(&Paths::discover()?, &runner(), &id)
    })
    .await
}

#[tauri::command]
async fn progress() -> Result<Option<Progress>, String> {
    Ok(app::download_progress())
}

#[tauri::command]
async fn sync_hosts() -> Result<(), String> {
    blocking(|| {
        let _g = lock();
        engine::hosts_sync(&Paths::discover()?, &runner())
    })
    .await
}

#[tauri::command]
async fn open_site(name: String) -> Result<(), String> {
    blocking(move || {
        let s = status_of(&Paths::discover()?, &name)?;
        app::open_web(&s.url)
    })
    .await
}

#[tauri::command]
async fn open_mail() -> Result<(), String> {
    blocking(|| app::open_web(app::MAIL_URL)).await
}

#[tauri::command]
async fn open_folder(name: String) -> Result<(), String> {
    blocking(move || app::open_path(&engine::site_root(&Paths::discover()?, &name)?)).await
}

#[tauri::command]
async fn open_terminal(name: String) -> Result<(), String> {
    blocking(move || app::open_terminal(&engine::site_root(&Paths::discover()?, &name)?)).await
}

#[tauri::command]
async fn site_logs(name: String) -> Result<String, String> {
    blocking(move || app::site_logs(&Paths::discover()?, &name)).await
}

#[tauri::command]
async fn db_info(name: String) -> Result<String, String> {
    blocking(move || {
        let root = engine::site_root(&Paths::discover()?, &name)?;
        Ok(engine::db_info(&engine::load_site(&root)?))
    })
    .await
}

#[tauri::command]
async fn db_export(name: String) -> Result<String, String> {
    blocking(move || {
        let _g = lock();
        let _g = lock();
        let file = app::export_db(&Paths::discover()?, &runner(), &name)?;
        let _ = app::reveal(&file);
        Ok(file.to_string_lossy().into_owned())
    })
    .await
}

/// Returns false if the person cancelled the file dialog.
#[tauri::command]
async fn db_import(name: String) -> Result<bool, String> {
    blocking(move || {
        let Some(file) = app::choose_file("Choose a .sql file to import")? else {
            return Ok(false);
        };
        let _g = lock();
        let root = engine::site_root(&Paths::discover()?, &name)?;
        let _g = lock();
        engine::db_import(&Paths::discover()?, &runner(), &engine::load_site(&root)?, &PathBuf::from(file))?;
        Ok(true)
    })
    .await
}

#[tauri::command]
async fn list_databases() -> Result<Vec<engine::DbEntry>, String> {
    blocking(|| engine::list_databases(&Paths::discover()?, &runner())).await
}

/// Export the chosen databases into a new folder in Downloads and show it.
#[tauri::command]
async fn export_databases(names: Vec<String>) -> Result<String, String> {
    blocking(move || {
        let _g = lock();
        let dir = app::export_dbs(&Paths::discover()?, &runner(), &names)?;
        let _ = app::reveal(&dir);
        Ok(dir.to_string_lossy().into_owned())
    })
    .await
}

/// Import a .sql file into the named database. Returns false if the person cancelled.
#[tauri::command]
async fn import_database(name: String) -> Result<bool, String> {
    blocking(move || {
        let Some(file) = app::choose_file("Choose a .sql file to import")? else {
            return Ok(false);
        };
        let _g = lock();
        let (v, db) = app::db_key(&name);
        engine::db_import_to(&Paths::discover()?, &runner(), v, db, &PathBuf::from(file))?;
        Ok(true)
    })
    .await
}

#[tauri::command]
async fn drop_database(name: String) -> Result<(), String> {
    blocking(move || {
        let _g = lock();
        let (v, db) = app::db_key(&name);
        engine::drop_database(&Paths::discover()?, &runner(), v, db)
    })
    .await
}

/// `names` are the keys of the ticked databases, like `shop_db` or `5.7:shop_db`.
#[tauri::command]
async fn copy_databases(names: Vec<String>, version: String) -> Result<String, String> {
    blocking(move || {
        let _g = lock();
        let items: Vec<_> = names.iter().map(|n| app::db_key(n)).map(|(v, db)| (v, db.to_string())).collect();
        engine::copy_databases(&Paths::discover()?, &runner(), &items, &version)
    })
    .await
}

#[tauri::command]
async fn set_site_database(name: String, database: Option<String>) -> Result<SiteStatus, String> {
    blocking(move || {
        let _g = lock();
        let paths = Paths::discover()?;
        engine::set_site_database(&paths, &runner(), &name, database.as_deref())?;
        status_of(&paths, &name)
    })
    .await
}

#[tauri::command]
async fn add_alias(name: String, address: String) -> Result<SiteStatus, String> {
    blocking(move || {
        let _g = lock();
        let paths = Paths::discover()?;
        engine::add_alias(&paths, &runner(), &name, &address)?;
        status_of(&paths, &name)
    })
    .await
}

#[tauri::command]
async fn remove_alias(name: String, address: String) -> Result<SiteStatus, String> {
    blocking(move || {
        let _g = lock();
        let paths = Paths::discover()?;
        engine::remove_alias(&paths, &runner(), &name, &address)?;
        status_of(&paths, &name)
    })
    .await
}

// ---------- app settings ----------

#[derive(Serialize, Deserialize, Default, Clone)]
struct AppSettings {
    /// Open DevHost when the person logs in to the Mac.
    #[serde(default)]
    launch_at_login: bool,
    /// Install a new version as soon as it is found, then restart.
    #[serde(default)]
    auto_update: bool,
}

fn settings_file() -> Result<std::path::PathBuf, String> {
    Ok(Paths::discover().map_err(|e| e.to_string())?.home.join("app-settings.json"))
}

fn read_settings() -> AppSettings {
    settings_file()
        .ok()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn login_item_file() -> Result<std::path::PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
    Ok(std::path::PathBuf::from(home).join("Library/LaunchAgents/com.devhost.app.plist"))
}

/// The DevHost.app folder this program runs from, or an error when it runs outside an app bundle.
fn app_bundle_path() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    exe.ancestors()
        .find(|p| p.extension().map(|e| e == "app").unwrap_or(false))
        .map(|p| p.to_path_buf())
        .ok_or_else(|| "Open DevHost from the Applications folder first, then switch this on.".to_string())
}

fn set_login_item(on: bool) -> Result<(), String> {
    let file = login_item_file()?;
    if !on {
        match std::fs::remove_file(&file) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("Could not remove the login item: {e}")),
        }
    }
    let app = app_bundle_path()?;
    let path = app.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key><string>com.devhost.app</string>\n  <key>ProgramArguments</key>\n  <array><string>/usr/bin/open</string><string>-a</string><string>{path}</string></array>\n  <key>RunAtLoad</key><true/>\n</dict>\n</plist>\n"
    );
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, plist).map_err(|e| format!("Could not set up the login item: {e}"))
}

#[tauri::command]
async fn get_app_settings() -> Result<AppSettings, String> {
    let mut s = read_settings();
    // The login item file is the truth: the person may have removed it by hand.
    s.launch_at_login = login_item_file().map(|f| f.exists()).unwrap_or(false);
    Ok(s)
}

#[tauri::command]
async fn set_app_settings(launch_at_login: bool, auto_update: bool) -> Result<AppSettings, String> {
    set_login_item(launch_at_login)?;
    let s = AppSettings { launch_at_login, auto_update };
    let file = settings_file()?;
    let text = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    std::fs::write(file, text).map_err(|e| format!("Could not save the settings: {e}"))?;
    Ok(s)
}

// ---------- app updates ----------

#[derive(Serialize)]
struct UpdateInfo {
    /// The update address and signing key are filled in (see scripts/setup-updates.sh).
    configured: bool,
    current: String,
    available: bool,
    version: Option<String>,
    notes: Option<String>,
}

#[tauri::command]
fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

/// True once `scripts/setup-updates.sh` has put a real key and address in tauri.conf.json.
fn updates_configured(app: &AppHandle) -> bool {
    let Some(cfg) = app.config().plugins.0.get("updater") else { return false };
    let key = cfg.get("pubkey").and_then(|k| k.as_str()).unwrap_or("");
    let has_url = cfg
        .get("endpoints")
        .and_then(|e| e.as_array())
        .map(|a| a.iter().filter_map(|u| u.as_str()).any(|u| !u.contains("YOUR-HOST")))
        .unwrap_or(false);
    !key.is_empty() && !key.starts_with("REPLACE") && has_url
}

/// The newer version found by the last check, so installing does not have to look again.
static PENDING_UPDATE: Mutex<Option<tauri_plugin_updater::Update>> = Mutex::new(None);

#[derive(Serialize, Clone)]
struct UpdateProgress {
    done: u64,
    total: Option<u64>,
}

#[tauri::command]
async fn check_update(app: AppHandle) -> Result<UpdateInfo, String> {
    let current = app.package_info().version.to_string();
    let none = |configured: bool| UpdateInfo { configured, current: current.clone(), available: false, version: None, notes: None };
    if !updates_configured(&app) {
        return Ok(none(false));
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    match updater.check().await {
        Ok(Some(u)) => {
            let info = UpdateInfo { configured: true, current, available: true, version: Some(u.version.clone()), notes: u.body.clone() };
            if let Ok(mut slot) = PENDING_UPDATE.lock() {
                *slot = Some(u);
            }
            Ok(info)
        }
        Ok(None) => {
            if let Ok(mut slot) = PENDING_UPDATE.lock() {
                *slot = None;
            }
            Ok(none(true))
        }
        Err(e) => Err(format!("Could not check for updates: {e}")),
    }
}

/// Download the newer version, replace the app and restart it. Sites and databases stay in ~/devhost.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    if !updates_configured(&app) {
        return Err("Updates are not set up yet.".into());
    }
    let cached = PENDING_UPDATE.lock().ok().and_then(|mut slot| slot.take());
    let update = match cached {
        Some(u) => u,
        None => {
            let updater = app.updater().map_err(|e| e.to_string())?;
            match updater.check().await.map_err(|e| format!("Could not check for updates: {e}"))? {
                Some(u) => u,
                None => return Err("DevHost is already up to date.".into()),
            }
        }
    };
    let mut done: u64 = 0;
    let progress_app = app.clone();
    update
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                let _ = progress_app.emit("update-progress", UpdateProgress { done, total });
            },
            || {},
        )
        .await
        .map_err(|e| {
            let text = e.to_string();
            if text.contains("AppTranslocation") || text.contains("Read-only file system") {
                "DevHost is running from a temporary read-only copy. Quit it, drag DevHost into the Applications folder, open it from there and try again.".to_string()
            } else {
                format!("The update could not be installed: {text}")
            }
        })?;
    // Stop the services cleanly; the new version starts them again when you press Start services.
    let _ = blocking(|| {
        let p = Paths::discover()?;
        engine::shutdown_all(&p, &runner())
    })
    .await;
    app.restart();
}

/// Stop the web server, PHP, database, search engines and mail catcher before leaving.
fn stop_on_quit() {
    // Let a job that is already running finish, but never leave the app unable to quit.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let _guard = loop {
        match BUSY.try_lock() {
            Ok(guard) => break Some(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => break Some(e.into_inner()),
            Err(_) if std::time::Instant::now() >= deadline => break None,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    };
    if let Ok(p) = Paths::discover() {
        let _ = engine::shutdown_all(&p, &runner());
    }
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Keep the menu bar logo in step with the services: white when stopped, green when
/// everything runs, orange when only some do, red after a failed start.
fn spawn_tray_colour(handle: tauri::AppHandle) {
    use app::TrayState;
    use tauri::image::Image;
    std::thread::spawn(move || {
        let white = Image::from_bytes(include_bytes!("../icons/tray.png")).ok();
        let green = Image::from_bytes(include_bytes!("../icons/tray-green.png")).ok();
        let orange = Image::from_bytes(include_bytes!("../icons/tray-orange.png")).ok();
        let red = Image::from_bytes(include_bytes!("../icons/tray-red.png")).ok();
        let mut shown: Option<TrayState> = None;
        loop {
            if let Ok(paths) = Paths::discover() {
                let had_error = HAD_ERROR.load(std::sync::atomic::Ordering::Relaxed);
                let state = app::current_tray_state(&paths, had_error);
                if shown != Some(state) {
                    if let Some(tray) = handle.tray_by_id("main") {
                        let (icon, template, tip) = match state {
                            TrayState::Off => (&white, true, "DevHost: stopped"),
                            TrayState::Ok => (&green, false, "DevHost: all services running"),
                            TrayState::Warning => (&orange, false, "DevHost: some services are not running"),
                            TrayState::Error => (&red, false, "DevHost: a service failed to start"),
                        };
                        if let Some(img) = icon.clone() {
                            // Coloured icons must not be templates, or macOS would tint them.
                            let _ = tray.set_icon_as_template(template);
                            let _ = tray.set_icon(Some(img));
                            let _ = tray.set_tooltip(Some(tip));
                            shown = Some(state);
                        }
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    });
}

fn run_in_background(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f);
}

fn main() {
    // Apps started from Finder have a short PATH; make tar, curl and security findable,
    // and ask for the administrator password with the macOS dialog (there is no terminal).
    app::fix_path();
    // Creates ~/devhost on first launch (and moves an older ~/.devhost into it).
    let _ = Paths::discover();
    std::env::set_var("DEVHOST_ELEVATE", "gui");

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let open = MenuItem::with_id(app, "open", "Open DevHost", true, None::<&str>)?;
            let start = MenuItem::with_id(app, "start_all", "Start services", true, None::<&str>)?;
            let stop = MenuItem::with_id(app, "stop_all", "Stop services", true, None::<&str>)?;
            let mail = MenuItem::with_id(app, "mail", "Open mail catcher", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit DevHost", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &start, &stop, &mail, &sep, &quit])?;

            TrayIconBuilder::with_id("main")
                // The menu bar shows just the white Mandy logo. As a template image macOS keeps
                // it white on a dark bar and black on a light one.
                .icon(tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?)
                .icon_as_template(true)
                .tooltip("DevHost")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main(app),
                    "start_all" => run_in_background(|| {
                        let _g = lock();
                        if let Ok(p) = Paths::discover() {
                            let result = engine::start_services(&p, &runner());
                            set_error(result.as_ref().map(|r| !r.failed.is_empty()).unwrap_or(true));
                        }
                    }),
                    "stop_all" => run_in_background(|| {
                        let _g = lock();
                        if let Ok(p) = Paths::discover() {
                            set_error(engine::stop_services(&p, &runner()).is_err());
                        }
                    }),
                    "mail" => {
                        let _ = app::open_web(app::MAIL_URL);
                    }
                    // The services are stopped on the way out, see RunEvent::Exit.
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            spawn_tray_colour(app.handle().clone());
            Ok(())
        })
        // Closing the window keeps DevHost in the menu bar; sites keep running either way.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_version,
            get_app_settings,
            set_app_settings,
            check_update,
            install_update,
            list_sites,
            services,
            doctor,
            php_versions,
            choose_folder,
            import_mamp,
            choose_mamp_conf,
            mamp_databases,
            copy_mamp_database,
            add_site,
            update_site,
            set_site_mysql,
            set_mysql_version,
            remove_site,
            set_php,
            start_services,
            stop_services,
            run_setup,
            components,
            install_component,
            progress,
            sync_hosts,
            open_site,
            open_mail,
            set_mail,
            search_view,
            set_search_enabled,
            set_search_options,
            check_search_updates,
            update_search_engine,
            set_site_search,
            set_site_engine,
            clear_site_indexes,
            settings,
            apply_ports,
            detect_ports,
            change_mysql_password,
            set_mysql_network,
            set_mysql_log,
            set_mysql_enabled,
            db_tools,
            open_db_tool,
            choose_mysql_log_file,
            apache_modules,
            set_apache_module,
            apache_log,
            set_apache_log,
            choose_log_file,
            reveal_path,
            open_folder,
            open_terminal,
            site_logs,
            db_info,
            db_export,
            db_import,
            list_databases,
            export_databases,
            import_database,
            drop_database,
            copy_databases,
            set_site_database,
            add_alias,
            remove_alias,
        ])
        .build(tauri::generate_context!())
        .expect("error while building DevHost");

    app.run(|handle, event| match event {
        // Clicking the Dock icon brings the window back.
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => show_main(handle),
        // Every way of quitting ends here: the menu bar item, Cmd+Q, the Dock and the app menu.
        tauri::RunEvent::Exit => stop_on_quit(),
        _ => {
            let _ = handle;
        }
    });
}
