//! Aplikasi jendela. Tanpa konsol; galat dicatat di `log.txt`.
#![windows_subsystem = "windows"]
#![allow(non_snake_case)] // Nama crate mengikuti nama exe.
use anyhow::Result;
use rf_media::window::alert;
use std::process::ExitCode;
use std::sync::Mutex;

fn main() -> ExitCode {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let Err(e) = run(&arg) else { return ExitCode::SUCCESS };
    tracing::error!("{e:#}");
    let title = if arg.is_empty() { "FalDesk tidak bisa dibuka" } else { "FalDesk" };
    alert(title, &format!("{e:#}"));
    ExitCode::FAILURE
}

#[cfg(windows)]
fn run(arg: &str) -> Result<()> {
    use rf_app::install::{self, Start};
    use rf_app::{store::Prefs, ui};
    use rf_media::window::{close_other, confirm, end_other, inform};
    match arg {
        // Dua ini dijalankan sebagai administrator oleh dua di bawahnya.
        "--install" => install::put(),
        "--remove" => {
            anyhow::ensure!(end_other("FalDesk"), "FalDesk masih terbuka dan tidak bisa ditutup. Nyalakan ulang PC, lalu ulangi.");
            install::remove()
        }
        "--setup" => ui::setup::run(None),
        // Dibuka oleh versi lama yang baru saja memperbarui dirinya.
        "--updated" => { close_other(ui::instance()); app() }
        "--uninstall" => {
            if !confirm("Hapus FalDesk", "Hapus FalDesk dari PC ini? Bila masih terbuka, FalDesk ditutup dan sesinya berakhir.\n\nPengaturan dan ID PC ini tetap disimpan, jadi kembali seperti semula bila dipasang lagi.") { return Ok(()); }
            let done = install::elevate("--remove")?;
            inform("Hapus FalDesk", if done { "FalDesk sudah dihapus dari PC ini." } else { "FalDesk belum dihapus, karena izinnya tidak diberikan." });
            Ok(())
        }
        _ => match install::start(Prefs::load().portable)? {
            Start::Run => app(),
            Start::HandOver => install::open_installed(),
            Start::Offer(old) => ui::setup::run(old),
        },
    }
}

#[cfg(not(windows))]
fn run(_: &str) -> Result<()> { app() }

fn app() -> Result<()> {
    let log = rf_app::store::data_dir().ok().and_then(|d| std::fs::File::create(d.join("log.txt")).ok());
    if let Some(f) = log {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,rf_app=info,rf_media=info".into());
        tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(Mutex::new(f)).init();
    }
    rf_app::ui::run()
}
