//! Penahan tidur di Linux. Yang pertama milik systemd; yang kedua milik desktopnya,
//! yang juga menahan layarnya.
use anyhow::{Context, Result};
use x11rb::connection::Connection as _;
use x11rb::protocol::dpms::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, ScreenSaver};
use zbus::blocking::{Connection, Proxy, connection::Builder};
use zbus::zvariant::OwnedFd;

const SAVER: &str = "org.freedesktop.ScreenSaver";
const WHY: &str = "Sedang dipakai dari jauh";

/// Selama nilai ini hidup, komputer tidak tidur sendiri.
pub struct Awake(#[allow(dead_code)] Option<OwnedFd>, Option<(Connection, u32)>);

fn system() -> Result<OwnedFd> {
    let c = Connection::system()?;
    let p = Proxy::new(&c, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")?;
    Ok(p.call("Inhibit", &("idle", "FalDesk", WHY, "block"))?)
}

fn saver(c: &Connection) -> zbus::Result<Proxy<'_>> { Proxy::new(c, SAVER, "/org/freedesktop/ScreenSaver", SAVER) }

/// Permintaannya berlaku selama koneksi ini, jadi tiap penahan punya koneksinya sendiri.
fn display() -> Result<(Connection, u32)> {
    let c = Builder::session()?.build()?;
    let cookie = saver(&c)?.call("Inhibit", &("FalDesk", WHY))?;
    Ok((c, cookie))
}

impl Awake {
    /// `screen`: layarnya juga tidak padam. Yang sudah padam tidak ikut menyala; itu tugas `light_up`.
    pub fn new(screen: bool) -> Self {
        let warn = |e: &anyhow::Error| tracing::warn!("mencegah tidur: {e:#}");
        Self(system().inspect_err(warn).ok(), if screen { display().inspect_err(warn).ok() } else { None })
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        let Some((c, cookie)) = self.1.take() else { return };
        if let Err(e) = saver(&c).and_then(|p| p.call::<_, _, ()>("UnInhibit", &(cookie,))) { tracing::debug!("melepas penahan layar: {e}"); }
    }
}

/// Menyalakan layar yang padam, seperti saat mouse digerakkan.
pub fn light_up() {
    let on = || -> Result<()> {
        let (c, _) = crate::x11::connect()?;
        c.force_screen_saver(ScreenSaver::RESET)?.check()?;
        if c.dpms_capable()?.reply()?.capable && c.dpms_info()?.reply()?.state { c.dpms_force_level(dpms::DPMSMode::ON)?.check()?; }
        Ok(c.flush()?)
    };
    if let Err(e) = on() { tracing::debug!("menyalakan layar: {e:#}"); }
}

/// Dipanggil sekarang, lalu setiap kali listriknya dicolok atau dicabut, sampai
/// aplikasinya ditutup.
pub fn on_power(f: fn(bool)) {
    std::thread::spawn(move || {
        let listen = || -> Result<()> {
            let c = Connection::system()?;
            let p = Proxy::new(&c, "org.freedesktop.UPower", "/org/freedesktop/UPower", "org.freedesktop.UPower")?;
            f(!p.get_property::<bool>("OnBattery").context("UPower")?);
            for now in p.receive_property_changed::<bool>("OnBattery") { f(!now.get()?); }
            Ok(())
        };
        // Tanpa UPower berarti PC meja atau mesin virtual, yang selalu tercolok.
        if let Err(e) = listen() { tracing::debug!("kabar listrik: {e:#}"); f(true); }
    });
}
