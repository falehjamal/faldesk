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
    // Tidak ada orang yang bisa menjawab kotak pesan dari sistem.
    if arg == "--service" || arg == "--agent" { return ExitCode::FAILURE; }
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
        // Dijalankan Windows sebagai sistem; dinyalakan dan dimatikan sebagai administrator dari Pengaturan.
        "--service" => { log_to(install::log_of(arg).ok()); rf_app::service::run() }
        "--agent" => { log_to(install::log_of(arg).ok()); rf_app::agent::run() }
        "--help-on" => install::help_on(&std::env::args().nth(2).unwrap_or_default()),
        "--help-off" => rf_app::service::turn_off(),
        "--setup" => ui::setup::run(None),
        // Dibuka Windows sendiri begitu penggunanya masuk.
        "--quiet" => app(true),
        // Dibuka oleh versi lama yang baru saja memperbarui dirinya.
        "--updated" => { close_other(ui::instance()); app(false) }
        "--uninstall" => {
            if !confirm("Hapus FalDesk", "Hapus FalDesk dari PC ini? Bila masih terbuka, FalDesk ditutup dan sesinya berakhir.\n\nPengaturan dan ID PC ini tetap disimpan, jadi kembali seperti semula bila dipasang lagi.") { return Ok(()); }
            let done = install::elevate("--remove")?;
            if done { let _ = install::start_by_itself(false); }
            inform("Hapus FalDesk", if done { "FalDesk sudah dihapus dari PC ini." } else { "FalDesk belum dihapus, karena izinnya tidak diberikan." });
            Ok(())
        }
        _ => match install::start(Prefs::load().portable)? {
            Start::Run => app(false),
            Start::HandOver => install::open_installed(),
            Start::Offer(old) => ui::setup::run(old),
        },
    }
}

#[cfg(not(windows))]
fn run(_: &str) -> Result<()> { app(false) }

/// `quiet`: tanpa jendela, hanya ikon di dekat jam.
fn app(quiet: bool) -> Result<()> {
    log_to(rf_app::store::data_dir().ok().map(|d| d.join("log.txt")));
    rf_app::ui::run(quiet)
}

fn log_to(file: Option<std::path::PathBuf>) {
    if let Some(f) = file.and_then(|f| std::fs::File::create(f).ok()) {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,rf_app=info,rf_media=info,zbus=error".into());
        tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(Mutex::new(f)).init();
        log_panics();
    }
}

/// Tanpa konsol, pesan panic hilang begitu saja bila tidak ikut dicatat.
fn log_panics() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("panic di thread {}: {info}", std::thread::current().name().unwrap_or("tanpa nama"));
        usual(info);
    }));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_panic_is_written_to_the_log() {
        let file = std::env::temp_dir().join(format!("faldesk-log-{}.txt", std::process::id()));
        super::log_to(Some(file.clone()));
        let _ = std::thread::Builder::new().name("contoh".into()).spawn(|| panic!("sengaja")).unwrap().join();
        let log = std::fs::read_to_string(&file).unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(log.contains("contoh") && log.contains("main.rs") && log.contains("sengaja"), "{log}");
    }
}
