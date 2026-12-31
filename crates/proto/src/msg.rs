use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Batas ukuran satu pesan kontrol; menolak panjang ngawur sebelum alokasi.
pub const MAX_MSG: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToHost {
    /// Langkah pairing: pesan SPAKE2 dari viewer.
    PairStart { spake: Vec<u8> },
    /// `name`: nama PC viewer, ditampilkan di host. `save`: minta login ini
    /// disimpan, supaya berikutnya masuk tanpa PIN.
    PairConfirm { mac: Vec<u8>, name: String, save: bool },
    /// `missing` kosong berarti seluruh frame hilang.
    Nack { frame: u32, missing: Vec<u16> },
    RequestKeyframe,
    /// Tiap ~200 ms; sekaligus tanda bahwa viewer masih terhubung.
    Report { received: u32, lost: u32, bps: u32 },
    /// Pengganti `PairStart`: masuk tanpa PIN, dengan login yang tersimpan di
    /// host. Bila belum ada dan `ask`, orang di sana yang ditanya.
    Enter { name: String, ask: bool },
    /// Pengganti `Enter`: minta host ini membangunkan PC lain di jaringannya.
    /// Hanya untuk yang loginnya tersimpan. Jawabannya selalu `Rejected`.
    Wake { macs: Vec<Mac> },
}

/// Alamat kartu jaringan.
pub type Mac = [u8; 6];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToViewer {
    PairReply { spake: Vec<u8>, mac: Vec<u8> },
    /// `saved`: login viewer ini tersimpan di host.
    Accepted { width: u32, height: u32, saved: bool },
    Rejected { reason: String },
    Resized { width: u32, height: u32 },
    /// Apakah host menerima input. Dikirim di awal dan tiap kali diubah.
    /// `text`: host mengenal `Input::Text`; `files`: host mengenal transfer file
    /// (`files::Errand`); `clip`: host sedang berbagi clipboard; `gifts`:
    /// orang di host bisa menawarkan file; `dark`: monitor host sedang hitam atau
    /// tidak, `None` bila tidak bisa atau tidak boleh dihitamkan. `macs`: alamat
    /// untuk membangunkan host ini nanti. Versi lama tidak mengirimnya.
    Access { input: bool, text: bool, files: bool, clip: bool, gifts: bool, dark: Option<bool>, macs: Vec<Mac> },
    /// Frame terakhir yang dikirim. Tanpa ini, frame terakhir yang hilang
    /// total sebelum layar diam tidak akan pernah ketahuan.
    Head { frame: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToServer { Register { token: String }, Lookup { token: String, id: u32 } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FromServer {
    Registered { id: u32 },
    Found { endpoint: [u8; 32], online: bool },
    NotFound,
    /// Terlalu banyak permintaan dari alamat ini.
    Busy,
    BadToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Button { Left, Right, Middle, X1, X2 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Input {
    /// Posisi 0..=65535 relatif terhadap layar host, bebas dari resolusi viewer.
    MouseMove { x: u16, y: u16 },
    MouseButton { button: Button, down: bool },
    Wheel { dx: i16, dy: i16 },
    /// Scancode fisik, supaya layout keyboard mengikuti host.
    Key { scancode: u16, extended: bool, down: bool },
    /// Dikirim saat viewer kehilangan fokus, supaya tidak ada tombol tersangkut.
    ReleaseAll,
    /// Satu huruf dari keyboard layar, apa pun tata letak keyboard host. Hanya
    /// untuk host yang mengumumkan `text`.
    Text(char),
    /// Menghitamkan monitor host, atau menampilkannya lagi. Hanya untuk host yang
    /// mengumumkan `dark`.
    Dark(bool),
}

/// Pesan dengan awalan panjang u32 little-endian.
pub fn encode<T: Serialize>(msg: &T) -> Result<Vec<u8>, postcard::Error> {
    let mut out = postcard::to_extend(msg, vec![0u8; 4])?;
    let len = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&len.to_le_bytes());
    Ok(out)
}

/// Isian baru hanya boleh ditambahkan di akhir pesan. Versi lama mengabaikan
/// kelebihannya, dan pesan dari versi lama dibaca seolah isian itu nol.
pub fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes(body).or_else(|_| postcard::from_bytes(&[body, &[0; 8]].concat()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_length_prefix() {
        let m = ToHost::Nack { frame: 7, missing: vec![1, 300] };
        let b = encode(&m).unwrap();
        assert_eq!(u32::from_le_bytes(b[..4].try_into().unwrap()) as usize, b.len() - 4);
        assert_eq!(decode::<ToHost>(&b[4..]).unwrap(), m);
        assert!(decode::<ToHost>(&[0xff, 0xff]).is_err());
        let t = encode(&Input::Text('😀')).unwrap();
        assert_eq!(decode::<Input>(&t[4..]).unwrap(), Input::Text('😀'));
    }

    #[test]
    fn old_and_new_versions_understand_each_other() {
        // `ToViewer` seperti di versi 0.1.0.
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        enum Old { PairReply { spake: Vec<u8>, mac: Vec<u8> }, Accepted { width: u32, height: u32 }, Rejected { reason: String }, Resized { width: u32, height: u32 }, Access { input: bool }, Head { frame: u32 } }
        let new = encode(&ToViewer::Access { input: true, text: true, files: true, clip: true, gifts: true, dark: Some(true), macs: vec![[1, 2, 3, 4, 5, 6]] }).unwrap();
        assert_eq!(decode::<Old>(&new[4..]).unwrap(), Old::Access { input: true });
        let old = encode(&Old::Access { input: true }).unwrap();
        assert_eq!(decode::<ToViewer>(&old[4..]).unwrap(), ToViewer::Access { input: true, text: false, files: false, clip: false, gifts: false, dark: None, macs: vec![] });
        // Seperti di versi 0.3.0: `files` belum ada, dan byte sesudahnya tidak ada.
        assert_eq!(decode::<ToViewer>(&[4, 1, 1]).unwrap(), ToViewer::Access { input: true, text: true, files: false, clip: false, gifts: false, dark: None, macs: vec![] });
        // Seperti di versi 0.5.0: `clip` belum ada.
        assert_eq!(decode::<ToViewer>(&[4, 1, 1, 1]).unwrap(), ToViewer::Access { input: true, text: true, files: true, clip: false, gifts: false, dark: None, macs: vec![] });
        let old = encode(&Old::Accepted { width: 1920, height: 1080 }).unwrap();
        assert_eq!(decode::<ToViewer>(&old[4..]).unwrap(), ToViewer::Accepted { width: 1920, height: 1080, saved: false });
        // Pesan pairing dari viewer lama tidak boleh dibaca sebagai minta disimpan.
        #[derive(Serialize)]
        enum OldHost { #[allow(dead_code)] PairStart { spake: Vec<u8> }, PairConfirm { mac: Vec<u8>, name: String } }
        let old = encode(&OldHost::PairConfirm { mac: vec![7; 32], name: "PC".into() }).unwrap();
        assert_eq!(decode::<ToHost>(&old[4..]).unwrap(), ToHost::PairConfirm { mac: vec![7; 32], name: "PC".into(), save: false });
    }
}
