//! Pairing dengan PIN lewat SPAKE2. PIN tidak pernah dikirim, dan penyadap
//! maupun perantara tidak bisa menebaknya offline: satu koneksi, satu tebakan.
use anyhow::{Result, anyhow};
use argon2::Argon2;
use data_encoding::HEXLOWER;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::time::{Duration, Instant};

pub struct Session { spake: Spake2<Ed25519Group>, viewer: [u8; 32], host: [u8; 32] }

/// Kunci hasil pairing; cocok di kedua sisi hanya bila PIN dan identitas sama.
pub struct Proof { key: [u8; 32] }

/// Identitas dari TLS ikut diikat, supaya perantara dengan kunci lain gagal.
pub fn start(pin: &str, viewer: [u8; 32], host: [u8; 32], is_host: bool) -> (Session, Vec<u8>) {
    let digits: String = pin.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    let (pw, a, b) = (Password::new(digits.as_bytes()), Identity::new(&viewer), Identity::new(&host));
    let (spake, msg) = if is_host { Spake2::<Ed25519Group>::start_b(&pw, &a, &b) } else { Spake2::<Ed25519Group>::start_a(&pw, &a, &b) };
    (Session { spake, viewer, host }, msg)
}

impl Session {
    pub fn finish(self, peer_msg: &[u8]) -> Result<Proof> {
        let secret = self.spake.finish(peer_msg).map_err(|e| anyhow!("pesan pairing rusak: {e:?}"))?;
        let mut h = blake3::Hasher::new_derive_key("faldesk 2026 pairing v0");
        h.update(&secret).update(&self.viewer).update(&self.host);
        Ok(Proof { key: *h.finalize().as_bytes() })
    }
}

impl Proof {
    pub fn mac(&self, from_host: bool) -> Vec<u8> { self.tag(from_host).as_bytes().to_vec() }

    /// Perbandingan `blake3::Hash` berjalan dalam waktu konstan.
    pub fn verify(&self, mac: &[u8], from_host: bool) -> bool {
        <[u8; 32]>::try_from(mac).is_ok_and(|m| self.tag(from_host) == blake3::Hash::from(m))
    }

    fn tag(&self, from_host: bool) -> blake3::Hash {
        blake3::keyed_hash(&self.key, if from_host { b"host" } else { b"view" })
    }
}

/// Yang disimpan host dan dipakai pairing sebagai pengganti password permanen, supaya
/// password yang diketik orang tidak pernah tertulis di mana pun. `host` membuat
/// password yang sama menghasilkan nilai berbeda di tiap PC.
pub fn stretch(password: &str, host: &[u8; 32]) -> Result<String> {
    let mut out = [0; 32];
    Argon2::default().hash_password_into(password.trim().as_bytes(), host, &mut out).map_err(|e| anyhow!("mengolah password: {e}"))?;
    Ok(HEXLOWER.encode(&out))
}

pub fn random_pin() -> Result<String> {
    // Tolak nilai di ujung agar tiap PIN sama peluangnya.
    loop {
        let mut b = [0u8; 4];
        getrandom::fill(&mut b).map_err(|e| anyhow!("sumber acak: {e}"))?;
        let n = u32::from_le_bytes(b);
        if n < u32::MAX - u32::MAX % 1_000_000 { return Ok(format!("{:06}", n % 1_000_000)); }
    }
}

/// Membatasi tebakan PIN: setelah 5 percobaan gagal, terkunci makin lama.
#[derive(Default)]
pub struct Guard { fails: u32, until: Option<Instant> }

impl Guard {
    /// Dihitung sejak percobaan dimulai, karena penyerang bisa kabur sebelum konfirmasi.
    pub fn begin(&mut self, now: Instant) -> Result<(), Duration> {
        if let Some(left) = self.until.and_then(|t| t.checked_duration_since(now)).filter(|d| !d.is_zero()) { return Err(left); }
        self.fails += 1;
        if self.fails >= 5 { self.until = Some(now + Duration::from_secs(60) * 2u32.pow((self.fails - 5).min(6))); }
        Ok(())
    }

    pub fn success(&mut self) { *self = Self::default(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(viewer_pin: &str, host_pin: &str, host_seen_by_viewer: [u8; 32]) -> bool {
        let (v, h) = ([1; 32], [2; 32]);
        let (vs, vm) = start(viewer_pin, v, host_seen_by_viewer, false);
        let (hs, hm) = start(host_pin, v, h, true);
        let (vp, hp) = (vs.finish(&hm).unwrap(), hs.finish(&vm).unwrap());
        let ok = vp.verify(&hp.mac(true), true);
        assert_eq!(ok, hp.verify(&vp.mac(false), false));
        assert!(!vp.verify(&vp.mac(false), true), "MAC sendiri tidak boleh bisa dipantulkan");
        ok
    }

    #[test]
    fn only_matching_pin_and_identity_pair() {
        assert!(run("123 456", "123456", [2; 32]));
        assert!(!run("123457", "123456", [2; 32]));
        assert!(!run("123456", "123456", [9; 32]), "perantara dengan identitas lain harus gagal");
    }

    #[test]
    fn a_password_only_works_at_its_own_pc() {
        let (a, b) = (stretch("rahasia kantor", &[2; 32]).unwrap(), stretch("rahasia kantor", &[3; 32]).unwrap());
        assert!(a != b && !a.contains("rahasia"));
        assert!(run(&a, &stretch(" rahasia kantor ", &[2; 32]).unwrap(), [2; 32]));
        assert!(!run(&stretch("Rahasia kantor", &[2; 32]).unwrap(), &a, [2; 32]));
    }

    #[test]
    fn guessing_gets_locked_out() {
        let (t, mut g) = (Instant::now(), Guard::default());
        for _ in 0..5 { g.begin(t).unwrap(); }
        assert!(g.begin(t + Duration::from_secs(59)).is_err());
        g.begin(t + Duration::from_secs(60)).unwrap();
        assert!(g.begin(t + Duration::from_secs(121)).is_err(), "penguncian kedua lebih lama");
        g.success();
        g.begin(t).unwrap();
        assert_eq!(random_pin().unwrap().len(), 6);
    }
}
