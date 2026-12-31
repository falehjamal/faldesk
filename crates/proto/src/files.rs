//! Percakapan transfer file dan clipboard. Tiap kiriman memakai satu aliran QUIC sendiri yang
//! dibuka viewer, jadi tidak pernah menghalangi video, input, atau pesan sesi.
use serde::{Deserialize, Serialize};

/// Pesan pertama di tiap aliran, dari viewer. `id` tetap sama saat kiriman yang
/// terputus dilanjutkan di sambungan berikutnya.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Errand {
    /// Viewer mengirim, host menyimpan.
    Send { id: u64 },
    /// Host membuka pemilih file di layarnya, lalu mengirim yang dipilih.
    Fetch { id: u64, folder: bool },
    /// Tunjukkan kiriman terakhir di layar host.
    Reveal,
    /// Viewer menyalin sesuatu. Isinya menyusul, lalu host menjawab `Receipt::Done`
    /// setelah bisa ditempel di sana. Hanya untuk host yang mengumumkan `clip`.
    Copied(Clip),
    /// Host menjawab dengan `Clip` dan isinya begitu ada yang disalin di sana.
    /// `fresh`: yang sudah disalin sebelum ini tidak ikut.
    Watch { fresh: bool },
    /// Host menjawab dengan `Parcel::Offer` begitu orang di sana ingin mengirim
    /// sesuatu, lalu kirimannya seperti biasa. Yang menerima menjawab `Receipt::From`,
    /// dan yang menolak `Receipt::Failed` tanpa alasan. Hanya untuk host yang
    /// mengumumkan `gifts`.
    Wait,
    /// Melanjutkan tawaran yang sudah diterima, di sambungan berikutnya.
    Take { id: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind { /** UTF-8, dengan baris baru `\n`. */ Text, /** PNG. */ Image }

/// Isi clipboard: diikuti `bytes` byte tanpa awalan panjang.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clip { pub kind: Kind, pub bytes: u32 }

/// Dari pihak yang mengirim isi.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Parcel {
    Start { bytes: u64 },
    Folder { path: Vec<String> },
    /// Diikuti `size - at` byte isinya, tanpa awalan panjang.
    File { path: Vec<String>, size: u64, /** Detik sejak 1970. */ modified: u64, at: u64 },
    /// Satu file yang tidak bisa dibaca di sisi pengirim.
    Skipped,
    End,
    /// Tidak ada yang akan dikirim. `reason` kosong bila pemilihnya ditutup.
    Nothing { reason: String },
    /// Mendahului `Start` untuk kiriman yang tidak diminta. `what`: namanya, untuk dibaca orang.
    Offer { id: u64, what: String, bytes: u64 },
}

/// Dari pihak yang menerima isi.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Receipt {
    /// Jawaban `Start`: yang sudah dimiliki dari sambungan sebelumnya. Lanjutkan
    /// dari barang ke-`item`, byte ke-`at`; `bytes` jumlah isi yang sudah ada.
    From { item: u32, at: u64, bytes: u64 },
    /// Isi yang sudah tersimpan dari aliran ini.
    Got { bytes: u64 },
    Done,
    Failed { reason: String },
}

/// Karakter yang tidak terlihat atau membalik arah tulisan, sehingga `exe.jpg`
/// bisa tampak seperti nama lain.
pub fn hidden(c: char) -> bool { c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}') }

/// Satu nama file atau folder dari PC lain, dibuat aman untuk disimpan: tidak
/// bisa menunjuk ke folder lain, dan sah di Windows.
pub fn safe_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !hidden(*c)).map(|c| if r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    // NTFS menerima 255 satuan UTF-16; sisanya untuk ` (2)` dan akhiran sementara.
    let mut left = 230;
    let ext = clean.rfind('.').filter(|i| *i > 0 && clean.len() - i <= 16).map_or("", |i| &clean[i..]);
    left -= ext.encode_utf16().count();
    let stem: String = clean[..clean.len() - ext.len()].chars().take_while(|c| { let n = c.len_utf16(); let ok = n <= left; left -= n.min(left); ok }).collect();
    let whole = format!("{stem}{ext}");
    // Windows membuang titik dan spasi di ujung nama tanpa memberi tahu.
    let whole = whole.trim_end_matches(['.', ' ']).trim_start();
    if whole.is_empty() { return "_".into(); }
    let base = whole.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|p| base.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))));
    if numbered || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&base.as_str()) { format!("_{whole}") } else { whole.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_another_pc_cannot_leave_the_folder() {
        for (from, to) in [
            ("laporan.pdf", "laporan.pdf"), ("foto liburan (2).jpg", "foto liburan (2).jpg"), (".gitignore", ".gitignore"), ("データ.txt", "データ.txt"),
            ("..", "_"), (".", "_"), ("", "_"), ("   ", "_"), ("../../x", ".._.._x"), (r"C:\Windows\x.dll", "C__Windows_x.dll"), ("a.txt:rahasia", "a.txt_rahasia"),
            ("con", "_con"), ("NUL.txt", "_NUL.txt"), ("com1.log", "_com1.log"), ("COM¹", "_COM¹"), ("COM10.log", "COM10.log"), ("command.txt", "command.txt"),
            ("akhir. . ", "akhir"), ("gambar\u{202E}gpj.exe", "gambargpj.exe"), ("a\nb\0c", "abc"),
        ] { assert_eq!(safe_name(from), to, "{from:?}"); }
    }

    #[test]
    fn long_names_keep_their_extension() {
        for c in ["x", "ж", "😀"] {
            let n = safe_name(&format!("{}.docx", c.repeat(400)));
            assert!(n.ends_with(".docx") && n.encode_utf16().count() <= 230, "{}", n.encode_utf16().count());
        }
        assert!(safe_name(&"a.".repeat(400)).encode_utf16().count() <= 230);
    }
}
