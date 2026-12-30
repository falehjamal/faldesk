//! Protokol FalDesk: murni logika, tanpa I/O dan tanpa Windows, supaya
//! perilaku di jaringan buruk bisa diuji cepat dan deterministik.
pub mod files;
pub mod id;
pub mod msg;
pub mod pacer;
pub mod quality;
pub mod rate;
pub mod video;

/// Dinaikkan setiap format pesan berubah dan tidak kompatibel.
pub const ALPN: &[u8] = b"faldesk/0";
/// Sama dengan [`ALPN`], dan host mengenal `ToHost::Enter`. Keduanya selalu
/// ditawarkan, jadi yang terpilih menunjukkan apakah host sudah mengenalnya.
pub const ALPN_ENTER: &[u8] = b"faldesk/1";
/// Percakapan dengan server pencarian ID.
pub const ID_ALPN: &[u8] = b"faldesk-id/0";
