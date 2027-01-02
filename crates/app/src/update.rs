//! Pembaruan dari dalam aplikasi: mencari versi baru di halaman rilis, lalu
//! mengunduh dan memeriksanya. Pemasangannya berbeda di tiap sistem.
use crate::store::data_dir;
use anyhow::{Context, Result, ensure};
use rf_net::https;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::{sleep, timeout};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://github.com/falehjamal/faldesk/releases";
/// Berkas untuk sistem ini, dengan nama yang sama seperti di halaman rilis.
const NAME: &str = if cfg!(all(windows, soft)) { "FalDesk-Win7.exe" } else if cfg!(windows) { "FalDesk.exe" } else if cfg!(target_os = "linux") { "FalDesk.deb" } else if cfg!(target_os = "macos") { "FalDesk.dmg" } else { "FalDesk.apk" };
/// Jauh di atas ukuran yang wajar, supaya jawaban ngawur tidak memenuhi disk.
const MAX_SIZE: u64 = 200 * 1024 * 1024;
const SILENCE: Duration = Duration::from_secs(30);

/// Isi `versi.json`, dibuat `packaging/versi.sh` saat merilis.
#[derive(Deserialize)]
struct Manifest { version: String, files: std::collections::BTreeMap<String, File> }

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct File { size: u64, sha256: String }

/// Versi baru yang siap diunduh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer { pub version: String, url: String, file: File }

pub fn number(v: &str) -> Vec<u32> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() }

/// Alamat `versi.json`, dan alamat folder berkasnya untuk satu versi.
/// Build pengembangan hanya memeriksa bila `update.txt` di folder data berisi alamat uji.
fn source() -> Option<(String, Box<dyn Fn(&str) -> String + Send>)> {
    if cfg!(debug_assertions) {
        let base = std::fs::read_to_string(data_dir().ok()?.join("update.txt")).ok()?.trim().to_string();
        return Some((format!("{base}/versi.json"), Box::new(move |_| base.clone())));
    }
    Some((format!("{RELEASES}/latest/download/versi.json"), Box::new(|v| format!("{RELEASES}/download/v{v}"))))
}

/// Mencari versi baru saat aplikasi dibuka, lalu tiap jam, supaya yang tidak pernah
/// ditutup pun tahu. `on` bisa dipanggil lagi untuk versi yang sama.
pub async fn watch(on: impl Fn(Offer)) {
    // Sisa unduhan sebelumnya, termasuk yang baru saja dipasang.
    if let Ok(d) = folder() { let _ = std::fs::remove_dir_all(d); }
    loop {
        let again = match check().await {
            Ok(o) => { if let Some(o) = o { on(o); } Duration::from_secs(3600) }
            Err(e) => { tracing::debug!("memeriksa versi baru: {e:#}"); Duration::from_secs(1800) }
        };
        sleep(again).await;
    }
}

pub async fn check() -> Result<Option<Offer>> {
    let Some((manifest, files)) = source() else { return Ok(None) };
    let body = timeout(SILENCE, async {
        let mut r = https()?.get(manifest).send().await?.error_for_status()?;
        let mut body = vec![];
        while let Some(c) = r.chunk().await? { body.extend(c); ensure!(body.len() < 64 * 1024, "versi.json terlalu besar"); }
        anyhow::Ok(body)
    }).await.context("tidak menjawab")??;
    pick(&body, files)
}

/// Tawarannya bisa sudah berhari-hari, jadi yang dipasang selalu yang terbaru saat itu,
/// bukan versi di tengahnya. Bila tidak bisa memeriksa, tawaran lama tetap dipakai.
pub async fn newest(held: Offer) -> Offer { newer(held, check().await) }

fn newer(held: Offer, found: Result<Option<Offer>>) -> Offer {
    match found { Ok(Some(o)) if number(&o.version) >= number(&held.version) => o, Ok(_) => held, Err(e) => { tracing::warn!("memeriksa versi terbaru: {e:#}"); held } }
}

fn pick(body: &[u8], files: impl Fn(&str) -> String) -> Result<Option<Offer>> {
    let mut m: Manifest = serde_json::from_slice(body).context("versi.json rusak")?;
    // Dipakai di alamat dan ditampilkan, jadi hanya boleh angka dan titik.
    ensure!(m.version.len() < 20 && m.version.bytes().all(|b| b.is_ascii_digit() || b == b'.'), "nomor versi tidak wajar");
    if number(&m.version) <= number(VERSION) { return Ok(None); }
    // Rilis itu tidak punya berkas untuk sistem ini.
    let Some(file) = m.files.remove(NAME) else { return Ok(None) };
    ensure!(file.size > 0 && file.size <= MAX_SIZE, "ukuran {} tidak wajar", file.size);
    Ok(Some(Offer { url: format!("{}/{NAME}", files(&m.version)), version: m.version, file }))
}

fn folder() -> Result<PathBuf> { Ok(data_dir()?.join("pembaruan")) }

/// Mengunduh dan memastikan isinya persis seperti yang dirilis. `on`: persen.
pub async fn download(o: &Offer, on: impl Fn(u8)) -> Result<PathBuf> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir)?;
    let (part, done) = (dir.join("belum-selesai"), dir.join(NAME));
    let mut r = timeout(SILENCE, https()?.get(&o.url).send()).await.context("tidak menjawab")??.error_for_status()?;
    let (mut out, mut hash, mut got, mut told) = (std::fs::File::create(&part)?, Sha256::new(), 0u64, 0);
    while let Some(c) = timeout(SILENCE, r.chunk()).await.context("unduhan berhenti di tengah")?? {
        got += c.len() as u64;
        ensure!(got <= o.file.size, "unduhan lebih besar dari yang dirilis");
        hash.update(&c);
        out.write_all(&c)?;
        let percent = (got * 100 / o.file.size) as u8;
        if percent != told { told = percent; on(percent); }
    }
    out.sync_all()?;
    drop(out);
    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(got == o.file.size && hash.eq_ignore_ascii_case(&o.file.sha256), "unduhan tidak sama dengan yang dirilis");
    std::fs::rename(&part, &done)?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn manifest(version: &str, name: &str, size: u64, sha: &str) -> Vec<u8> { format!(r#"{{"version":"{version}","files":{{"{name}":{{"size":{size},"sha256":"{sha}"}}}}}}"#).into_bytes() }

    #[test]
    fn only_a_newer_release_for_this_system_is_offered() {
        let at = |v: &str| format!("https://contoh/v{v}");
        let o = pick(&manifest("99.1.0", NAME, 5, "ab"), at).unwrap().unwrap();
        assert_eq!((o.version.as_str(), o.url), ("99.1.0", format!("https://contoh/v99.1.0/{NAME}")));
        assert_eq!(pick(&manifest(VERSION, NAME, 5, "ab"), at).unwrap(), None);
        assert_eq!(pick(&manifest("0.0.9", NAME, 5, "ab"), at).unwrap(), None);
        assert_eq!(pick(&manifest("99.1.0", "FalDesk.lain", 5, "ab"), at).unwrap(), None);
        for bad in ["99/../../x", "99.0-beta", "99 "] { assert!(pick(&manifest(bad, NAME, 5, "ab"), at).is_err(), "{bad}"); }
        assert!(pick(&manifest("99.0", NAME, MAX_SIZE + 1, "ab"), at).is_err());
        assert!(pick(b"<html>", at).is_err());
        assert!(number("0.10.0") > number("0.9.12"));
    }

    /// Yang menunda 0.6.0 lalu memasangnya setelah 0.7.0 terbit langsung mendapat 0.7.0.
    #[test]
    fn a_postponed_offer_never_installs_a_version_in_between() {
        let at = |v: &str| format!("https://contoh/v{v}");
        let o = |v: &str| pick(&manifest(v, NAME, 5, "ab"), at).unwrap();
        let held = || o("99.6.0").unwrap();
        assert_eq!(newer(held(), Ok(o("99.7.0"))), o("99.7.0").unwrap());
        for found in [Ok(None), Ok(o("99.5.0")), Err(anyhow::anyhow!("putus"))] { assert_eq!(newer(held(), found), held()); }
    }

    /// Unduhan yang berubah satu huruf pun tidak boleh sampai dipasang.
    #[tokio::test]
    async fn a_changed_or_cut_download_is_refused() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/x", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let _ = s.read(&mut [0; 2048]).await;
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhalo!").await;
            }
        });
        let sha = |t: &str| Sha256::digest(t).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let offer = |size, sha256| Offer { version: "99.0".into(), url: url.clone(), file: File { size, sha256 } };
        assert!(download(&offer(5, sha("halo?")), |_| {}).await.is_err());
        assert!(download(&offer(4, sha("halo!")), |_| {}).await.is_err());
        assert!(download(&offer(9, sha("halo!")), |_| {}).await.is_err());
        assert!(!folder().unwrap().join(NAME).exists());
        let f = download(&offer(5, sha("halo!")), |p| assert_eq!(p, 100)).await.unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"halo!");
        std::fs::remove_dir_all(folder().unwrap()).unwrap();
    }
}
