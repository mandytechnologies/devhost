//! DevHost core: config, site registry, config generation and the engine that
//! runs Apache, PHP-FPM, MySQL and Mailpit natively. Both the `devhost` command line and the desktop app use it.

pub mod apache;
pub mod app;
pub mod components;
pub mod config;
pub mod engine;
pub mod hosts;
pub mod mamp;
pub mod mysql;
pub mod paths;
pub mod proc;
pub mod registry;
pub mod render;
pub mod runtime;
pub mod settings;
pub mod tls;
