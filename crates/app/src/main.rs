//! Aplikasi jendela. Tanpa konsol; galat dicatat di `log.txt`.
#![windows_subsystem = "windows"]
#![allow(non_snake_case)] // Nama crate mengikuti nama exe.
use std::sync::Mutex;

fn main() {
    let log = rf_app::store::data_dir().ok().and_then(|d| std::fs::File::create(d.join("log.txt")).ok());
    if let Some(f) = log {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,rf_app=info,rf_media=info".into());
        tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(Mutex::new(f)).init();
    }
    if let Err(e) = rf_app::ui::run() {
        tracing::error!("{e:#}");
        rf_media::window::alert("FalDesk tidak bisa dibuka", &format!("{e:#}"));
    }
}
