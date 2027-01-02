//! Kalimat yang dibaca pengguna, sama di semua sistem.
use crate::viewer::Refused;
use rf_net::Missing;
use rf_proto::id;

/// Alasan penolakan yang dikirim host dan dikenali lagi oleh viewer, jadi
/// kalimatnya tidak boleh berubah.
pub const WRONG_PIN: &str = "PIN salah";
/// Dari viewer sendiri; host tidak menyebutkan yang mana.
pub const WRONG_PASSWORD: &str = "password salah";
#[cfg_attr(target_os = "android", allow(dead_code))]
pub const NO_PASSWORD: &str = "PC tujuan belum punya password permanen. Buat dulu di Pengaturan FalDesk di sana, atau pakai PIN";
/// Login yang disimpan viewer ini sudah tidak dikenal di PC tujuan.
pub const FORGOTTEN: &str = "login tersimpan tidak berlaku lagi";
/// Host masih di layar login Windows.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub const NOT_IN_YET: &str = "PC tujuan masih di layar login, dan hanya bisa dimasuki dengan login yang tersimpan atau password permanen";
/// Dari viewer sendiri, sebelum meminta apa pun.
pub const TOO_OLD: &str = "PC tujuan memakai FalDesk versi lama, jadi perlu PIN";

/// Jawaban host yang sudah mengirim paket bangun.
pub const WOKEN: &str = "paket bangun terkirim";
pub const WONT_WAKE: &str = "PC tujuan tidak bisa dibangunkan. Pastikan listrik dan jaringannya tersambung, dan ada perangkat dengan FalDesk yang menyala di jaringan yang sama.";

/// Teks untuk dikirim ke orang yang akan mengendalikan PC ini.
pub fn to_share(id: Option<u32>, name: &str, pin: &str) -> String {
    match id { Some(n) => format!("ID: {}\nPIN: {pin}", id::show(n)), None => format!("Nama PC: {name}\nPIN: {pin}") }
}

/// Kebalikan [`to_share`]: kirimannya boleh ditempel utuh, tidak perlu dipilah.
/// Menghasilkan tujuan, dan PIN bila ikut tertempel.
pub fn pasted(text: &str) -> (String, Option<String>) {
    let text = text.trim();
    let Some(rest) = ["ID:", "Nama PC:"].iter().find_map(|p| text.strip_prefix(p)) else { return (text.into(), None) };
    let (to, pin) = rest.split_once("PIN:").unwrap_or((rest, ""));
    let pin: String = pin.chars().filter(|c| !c.is_whitespace()).collect();
    (to.trim().into(), Some(pin).filter(|p| p.len() == 6 && p.bytes().all(|b| b.is_ascii_digit())))
}

/// Kegagalan menyambung, dalam kalimat yang bisa ditindaklanjuti.
pub fn explain(e: &anyhow::Error) -> String {
    if let Some(r) = e.downcast_ref::<Refused>() {
        return match r.0.as_str() {
            WRONG_PIN => "PIN salah. Lihat lagi PIN di PC tujuan.".into(),
            WRONG_PASSWORD => "Password salah. Huruf besar dan kecil dibedakan. FalDesk di PC tujuan juga harus versi 0.7.1 ke atas.".into(),
            FORGOTTEN => "Login tersimpan tidak berlaku lagi. Masukkan PIN, atau minta izin.".into(),
            r => capital(r),
        };
    }
    match e.downcast_ref::<Missing>() {
        Some(Missing::Unknown) => "ID ini tidak terdaftar. Periksa lagi angkanya.".into(),
        Some(Missing::Offline) => "PC tujuan sedang offline.".into(),
        Some(Missing::Busy) => "Terlalu banyak pencarian. Coba lagi sebentar.".into(),
        Some(Missing::NoServer) => "Tidak ada di jaringan ini. Untuk internet, isi kode server di Pengaturan.".into(),
        Some(Missing::NoNet) => "Server internet tidak terjangkau. Periksa koneksi internet, lalu coba lagi.".into(),
        Some(Missing::NotHere) => "Tidak ada PC dengan nama itu di jaringan ini.".into(),
        Some(Missing::Silent) => "Tidak ada FalDesk yang menjawab di alamat IP itu. Pastikan FalDesk di sana versi 0.7.1 ke atas dan terbuka, dan VPN atau firewall-nya mengizinkan UDP.".into(),
        None => "PC tujuan tidak bisa dihubungi. Pastikan FalDesk terbuka di sana.".into(),
    }
}

pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    let mut t = c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default();
    if !t.ends_with('.') { t.push('.'); }
    t
}
