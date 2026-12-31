//! PC yang boleh masuk ke PC ini tanpa PIN. Yang diingat hanya kunci publiknya:
//! pemiliknya sudah dibuktikan TLS setiap kali tersambung, jadi tidak ada
//! rahasia yang disimpan atau dikirim.
use crate::store::data_dir;
use anyhow::Result;
use rf_net::EndpointId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Yang disetujui sekali boleh menyambung ulang selama ini setelah jaringannya putus.
const COME_BACK: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known { pub name: String, pub key: EndpointId }

#[derive(Default)]
pub struct Trust {
    /// `None` di pengujian: tidak pernah disimpan.
    file: Option<PathBuf>,
    known: Vec<Known>,
    /// Izin sekali pakai, dan sampai kapan.
    once: HashMap<EndpointId, Instant>,
}

impl Trust {
    /// Berkas yang hilang atau rusak berarti tidak ada yang diizinkan.
    pub fn open() -> Result<Self> {
        let file = data_dir()?.join("guests.json");
        let known = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Self { file: Some(file), known, ..Default::default() })
    }

    pub fn list(&self) -> &[Known] { &self.known }
    pub fn saved(&self, key: EndpointId) -> bool { self.known.iter().any(|k| k.key == key) }

    pub fn save(&mut self, name: &str, key: EndpointId) {
        self.known.retain(|k| k.key != key);
        self.known.insert(0, Known { name: name.into(), key });
        self.keep();
    }

    /// Juga mencabut izin sekali pakainya.
    pub fn forget(&mut self, key: EndpointId) {
        self.known.retain(|k| k.key != key);
        self.once.remove(&key);
        self.keep();
    }

    fn keep(&self) {
        let Some(f) = self.file.as_ref().filter(|_| !crate::store::READ_ONLY.load(std::sync::atomic::Ordering::Relaxed)) else { return };
        let r = serde_json::to_vec_pretty(&self.known).map_err(anyhow::Error::from).and_then(|b| Ok(std::fs::write(f, b)?));
        if let Err(e) = r { tracing::warn!("menyimpan daftar login: {e:#}"); }
    }

    pub fn allow_once(&mut self, key: EndpointId, now: Instant) { self.once.insert(key, now + COME_BACK); }
    pub fn end_once(&mut self, key: EndpointId) { self.once.remove(&key); }
    pub fn end_all_once(&mut self) { self.once.clear(); }

    /// Waktunya baru berjalan sejak jaringannya putus, bukan sejak disetujui.
    pub fn dropped(&mut self, key: EndpointId, now: Instant) { if let Some(t) = self.once.get_mut(&key) { *t = now + COME_BACK; } }

    /// `here`: viewer itu masih tercatat tersambung.
    pub fn lets_in(&self, key: EndpointId, here: bool, now: Instant) -> bool {
        self.saved(key) || self.once.get(&key).is_some_and(|t| here || now < *t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rf_net::SecretKey;

    #[test]
    fn a_single_approval_survives_a_dropped_network_but_not_forever() {
        let (key, t, mut l) = (SecretKey::generate().public(), Instant::now(), Trust::default());
        assert!(!l.lets_in(key, true, t), "tersambung saja bukan izin");
        l.allow_once(key, t);
        let late = t + Duration::from_secs(3600);
        assert!(l.lets_in(key, true, late), "sesi panjang yang putus sebentar harus bisa kembali");
        l.dropped(key, late);
        assert!(l.lets_in(key, false, late + Duration::from_secs(299)));
        assert!(!l.lets_in(key, false, late + COME_BACK));
        l.end_once(key);
        assert!(!l.lets_in(key, true, t));
        assert!(!l.saved(key));
    }

    #[test]
    fn a_saved_login_is_kept_on_disk_until_forgotten() {
        let file = std::env::temp_dir().join(format!("rf-login-{}.json", SecretKey::generate().public().fmt_short()));
        let (a, b) = (SecretKey::generate().public(), SecretKey::generate().public());
        let read = || Trust { file: Some(file.clone()), known: serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap(), ..Default::default() };
        let mut l = Trust { file: Some(file.clone()), ..Default::default() };
        l.save("LAMA", a);
        l.save("B", b);
        l.save("A", a);
        assert_eq!(read().list().iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        l.allow_once(a, Instant::now());
        l.forget(a);
        assert!(!l.lets_in(a, true, Instant::now()), "yang dihapus tidak boleh masuk lewat izin sekali pakai");
        assert!(!read().saved(a) && read().saved(b));
        std::fs::remove_file(file).unwrap();
    }
}
