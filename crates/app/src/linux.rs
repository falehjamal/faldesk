//! Yang khusus Linux: memasang pembaruan, dan letak folder pengguna.
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Letak FalDesk yang dipasang dari `FalDesk.deb`.
const INSTALLED: &str = "/usr/bin/faldesk";

/// Memasang lalu membuka versi baru begitu proses ini selesai. `false` bila izinnya tidak diberikan.
pub fn update(deb: &Path) -> Result<bool> {
    if std::env::current_exe()? != Path::new(INSTALLED) { bail!("FalDesk ini tidak dipasang dari FalDesk.deb. Unduh versi barunya dari situs"); }
    // Jendela kata sandinya milik sistem. 126 dan 127: ditutup atau tidak diizinkan.
    let r = Command::new("pkexec").args(["/usr/bin/apt-get", "install", "-y", "--allow-downgrades"]).arg(deb).output().context("menjalankan pkexec")?;
    match r.status.code() {
        Some(0) => {}
        Some(126 | 127) => return Ok(false),
        _ => bail!("apt-get: {}", String::from_utf8_lossy(&r.stderr).trim().lines().last().unwrap_or("gagal")),
    }
    Command::new("/bin/sh").args(["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$2\"", "sh"]).arg(std::process::id().to_string()).arg(INSTALLED).spawn()?;
    Ok(true)
}

fn home() -> Result<PathBuf> { Ok(std::env::var_os("HOME").context("HOME tidak ada")?.into()) }

/// Hanya pemiliknya yang boleh membuka, karena kunci identitas ada di dalamnya.
pub fn data_dir() -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let base = match std::env::var_os("XDG_DATA_HOME") { Some(d) if Path::new(&d).is_absolute() => d.into(), _ => home()?.join(".local/share") };
    let dir = base.join("FalDesk");
    if !dir.exists() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?; }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// Izin layar Wayland diingat di folder data, jadi cukup diminta sekali.
pub fn remember_consent() -> Result<()> { let _ = rf_media::permit::KEEP.set(crate::store::data_dir()?.join("wayland.txt")); Ok(()) }

/// Folder Unduhan, yang namanya mengikuti bahasa desktopnya.
pub fn downloads() -> Result<PathBuf> {
    let home = home()?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|t| named(&t, &home));
    Ok(named.unwrap_or_else(|| home.join("Downloads")))
}

fn named(dirs: &str, home: &Path) -> Option<PathBuf> {
    let v = dirs.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?.trim().trim_matches('"');
    let at = match v.strip_prefix("$HOME") { Some(rest) => home.join(rest.trim_start_matches('/')), None => v.into() };
    // `$HOME` saja berarti foldernya dimatikan.
    (at.is_absolute() && at != home).then_some(at)
}

pub fn pc_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Linux".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_download_folder_follows_the_desktop() {
        let at = |t| named(t, Path::new("/home/siti"));
        assert_eq!(at("# komentar\nXDG_DOWNLOAD_DIR=\"$HOME/Unduhan\"\n"), Some("/home/siti/Unduhan".into()));
        assert_eq!(at("XDG_DOWNLOAD_DIR=\"/data/unduhan\""), Some("/data/unduhan".into()));
        assert_eq!((at("XDG_DOWNLOAD_DIR=\"$HOME/\""), at("XDG_MUSIC_DIR=\"$HOME/Musik\"")), (None, None));
    }
}
