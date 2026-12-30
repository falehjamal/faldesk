//! Memasang pembaruan di Mac: aplikasi di dalam dmg menggantikan yang sedang berjalan.
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(tool: &str, args: &[&dyn AsRef<std::ffi::OsStr>]) -> Result<()> {
    let mut c = Command::new(tool);
    for a in args { c.arg(a); }
    let o = c.output().with_context(|| format!("menjalankan {tool}"))?;
    ensure!(o.status.success(), "{tool}: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

/// Dilepas lagi apa pun yang terjadi.
struct Mounted(PathBuf);
impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = run("/usr/bin/hdiutil", &[&"detach", &"-force", &"-quiet", &self.0]);
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Menukar `app` dengan isi `dmg`. Yang lama baru disingkirkan setelah yang baru
/// lengkap dan tanda tangannya utuh.
fn swap(app: &Path, dmg: &Path) -> Result<()> {
    let at = std::env::temp_dir().join(format!("faldesk-{}", std::process::id()));
    std::fs::create_dir_all(&at)?;
    let at = Mounted(at);
    run("/usr/bin/hdiutil", &[&"attach", &"-nobrowse", &"-readonly", &"-quiet", &"-mountpoint", &at.0, &dmg])?;
    let (new, old) = (app.with_extension("baru"), app.with_extension("lama"));
    for d in [&new, &old] { if d.exists() { std::fs::remove_dir_all(d)?; } }
    let r = run("/usr/bin/ditto", &[&at.0.join("FalDesk.app"), &new]).and_then(|_| run("/usr/bin/codesign", &[&"--verify", &"--strict", &new]));
    if let Err(e) = r { let _ = std::fs::remove_dir_all(&new); return Err(e); }
    std::fs::rename(app, &old)?;
    if let Err(e) = std::fs::rename(&new, app) { let _ = std::fs::rename(&old, app); return Err(e.into()); }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Memasang lalu membuka versi baru begitu proses ini selesai.
pub fn update(dmg: &Path) -> Result<bool> {
    let me = std::env::current_exe()?;
    // Dari dmg, atau dari salinan sementara yang dibuat macOS, tidak ada yang bisa diganti.
    let app = me.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).filter(|p| !p.starts_with("/Volumes") && !p.to_string_lossy().contains("/AppTranslocation/"));
    let r = app.context("FalDesk belum ada di folder Applications").and_then(|a| swap(a, dmg).map(|_| a));
    match r {
        Ok(a) => {
            Command::new("/bin/sh").args(["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; open \"$2\"", "sh"]).arg(std::process::id().to_string()).arg(a).spawn()?;
            Ok(true)
        }
        Err(e) => {
            tracing::warn!("mengganti aplikasi: {e:#}");
            run("/usr/bin/open", &[&dmg])?;
            bail!("Seret FalDesk ke Applications di jendela yang baru terbuka, lalu buka lagi")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paket dan dmg sungguhan, dengan alat macOS yang sama.
    #[test]
    fn an_app_is_replaced_from_a_dmg_and_kept_when_the_dmg_is_broken() {
        let base = std::env::temp_dir().join(format!("faldesk-uji-{}", std::process::id()));
        let make = |dir: &Path, version: &str| {
            let app = dir.join("FalDesk.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/FalDesk")).unwrap();
            std::fs::write(app.join("Contents/Info.plist"), format!("<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>FalDesk</string><key>CFBundleIdentifier</key><string>uji.faldesk</string><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>")).unwrap();
            run("/usr/bin/codesign", &[&"--force", &"--sign", &"-", &app]).unwrap();
            app
        };
        let version = |app: &Path| std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        let app = make(&base.join("Applications"), "1.0");
        make(&base.join("baru"), "2.0");
        let dmg = base.join("FalDesk.dmg");
        run("/usr/bin/hdiutil", &[&"create", &"-quiet", &"-srcfolder", &base.join("baru"), &"-format", &"UDZO", &dmg]).unwrap();

        std::fs::write(base.join("rusak.dmg"), b"bukan dmg").unwrap();
        assert!(swap(&app, &base.join("rusak.dmg")).is_err());
        assert!(version(&app).contains("1.0"), "versi lama hilang");
        swap(&app, &dmg).unwrap();
        assert!(version(&app).contains("2.0"));
        assert_eq!(std::fs::read_dir(base.join("Applications")).unwrap().count(), 1, "ada sisa");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
