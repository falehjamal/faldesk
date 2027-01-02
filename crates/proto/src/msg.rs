use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Batas ukuran satu pesan kontrol; menolak panjang ngawur sebelum alokasi.
pub const MAX_MSG: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToHost {
    /// Langkah pairing: pesan SPAKE2 dari viewer. `password`: yang dimasukkan
    /// password permanen host itu, bukan PIN-nya.
    PairStart { spake: Vec<u8>, password: bool },
    /// `name`: nama PC viewer, ditampilkan di host. `save`: minta login ini
    /// disimpan, supaya berikutnya masuk tanpa PIN. `from`: sistem viewer.
    PairConfirm { mac: Vec<u8>, name: String, save: bool, from: System },
    /// `missing` kosong berarti seluruh frame hilang.
    Nack { frame: u32, missing: Vec<u16> },
    RequestKeyframe,
    /// Tiap ~200 ms; sekaligus tanda bahwa viewer masih terhubung.
    Report { received: u32, lost: u32, bps: u32 },
    /// Pengganti `PairStart`: masuk tanpa PIN, dengan login yang tersimpan di
    /// host. Bila belum ada dan `ask`, orang di sana yang ditanya.
    Enter { name: String, ask: bool, from: System },
    /// Pengganti `Enter`: minta host ini membangunkan PC lain di jaringannya.
    /// Hanya untuk yang loginnya tersimpan. Jawabannya selalu `Rejected`.
    Wake { macs: Vec<Mac> },
    /// File didahulukan daripada layar selama ada yang dikirim host. Hanya untuk host
    /// yang mengumumkan `rush`.
    Rush(bool),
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
    /// untuk membangunkan host ini nanti; `rush`: host mengenal `ToHost::Rush`.
    /// Versi lama tidak mengirimnya.
    Access { input: bool, text: bool, files: bool, clip: bool, gifts: bool, dark: Option<bool>, macs: Vec<Mac>, rush: bool },
    /// Frame terakhir yang dikirim. Tanpa ini, frame terakhir yang hilang
    /// total sebelum layar diam tidak akan pernah ketahuan.
    Head { frame: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToServer {
    /// `version`: versi aplikasi; kosong dari versi yang belum mengirimnya.
    Register { token: String, system: System, version: String },
    Lookup { token: String, id: u32 },
    /// Sesi di PC yang sudah mendaftar lewat koneksi ini; `None` bila selesai.
    /// Hanya untuk server yang mengumumkan `reports`.
    Session(Option<Session>),
}

/// Yang diketahui server tentang sebuah sesi. Nama, alamat, dan identitas yang
/// mengendalikan sengaja tidak ada di sini.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session { /** Sudah berjalan selama ini. */ pub secs: u32, pub from: System, pub route: Route }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Route { Lan, Direct, Relay }

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(match self { Self::Lan => "LAN", Self::Direct => "P2P", Self::Relay => "Relay" }) }
}

/// Sistem operasi. Berupa angka, bukan enum, supaya sistem baru nanti tidak
/// membuat versi lama gagal membaca pesan masuknya.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct System(pub u8);

impl System {
    pub const THIS: Self = Self(if cfg!(windows) { 1 } else if cfg!(target_os = "macos") { 2 } else if cfg!(target_os = "android") { 3 } else if cfg!(target_os = "linux") { 4 } else { 0 });
    /// Kosong bila tidak dikenal.
    pub fn name(self) -> &'static str { match self.0 { 1 => "Windows", 2 => "Mac", 3 => "Android", 4 => "Linux", _ => "" } }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FromServer {
    /// `reports`: server mengenal `ToServer::Session`.
    Registered { id: u32, reports: bool },
    Found { endpoint: [u8; 32], online: bool },
    NotFound,
    /// Terlalu banyak permintaan dari alamat ini.
    Busy,
    BadToken,
    /// Jawaban untuk `ToServer::Session`.
    Noted,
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
        let new = encode(&ToViewer::Access { input: true, text: true, files: true, clip: true, gifts: true, dark: Some(true), macs: vec![[1, 2, 3, 4, 5, 6]], rush: true }).unwrap();
        assert_eq!(decode::<Old>(&new[4..]).unwrap(), Old::Access { input: true });
        let old = encode(&Old::Access { input: true }).unwrap();
        assert_eq!(decode::<ToViewer>(&old[4..]).unwrap(), ToViewer::Access { input: true, text: false, files: false, clip: false, gifts: false, dark: None, macs: vec![], rush: false });
        // Seperti di versi 0.3.0: `files` belum ada, dan byte sesudahnya tidak ada.
        assert_eq!(decode::<ToViewer>(&[4, 1, 1]).unwrap(), ToViewer::Access { input: true, text: true, files: false, clip: false, gifts: false, dark: None, macs: vec![], rush: false });
        // Seperti di versi 0.5.0: `clip` belum ada.
        assert_eq!(decode::<ToViewer>(&[4, 1, 1, 1]).unwrap(), ToViewer::Access { input: true, text: true, files: true, clip: false, gifts: false, dark: None, macs: vec![], rush: false });
        let old = encode(&Old::Accepted { width: 1920, height: 1080 }).unwrap();
        assert_eq!(decode::<ToViewer>(&old[4..]).unwrap(), ToViewer::Accepted { width: 1920, height: 1080, saved: false });
        // Versi 0.7.0 hanya mengenal PIN.
        assert_eq!(decode::<ToHost>(&[0, 2, 9, 9]).unwrap(), ToHost::PairStart { spake: vec![9, 9], password: false });
        // Pesan pairing dari viewer lama tidak boleh dibaca sebagai minta disimpan.
        #[derive(Serialize)]
        enum OldHost { #[allow(dead_code)] PairStart { spake: Vec<u8> }, PairConfirm { mac: Vec<u8>, name: String } }
        let old = encode(&OldHost::PairConfirm { mac: vec![7; 32], name: "PC".into() }).unwrap();
        assert_eq!(decode::<ToHost>(&old[4..]).unwrap(), ToHost::PairConfirm { mac: vec![7; 32], name: "PC".into(), save: false, from: System(0) });
        // Seperti di versi 0.6.0: sistemnya belum ada, begitu juga laporan sesi.
        assert_eq!(decode::<ToHost>(&[5, 1, b'A', 1]).unwrap(), ToHost::Enter { name: "A".into(), ask: true, from: System(0) });
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        enum OldAsk { Register { token: String } }
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        enum OldReply { Registered { id: u32 } }
        let old = encode(&OldAsk::Register { token: "t".into() }).unwrap();
        assert_eq!(decode::<ToServer>(&old[4..]).unwrap(), ToServer::Register { token: "t".into(), system: System(0), version: String::new() });
        let new = encode(&ToServer::Register { token: "t".into(), system: System(1), version: "1.2.3".into() }).unwrap();
        assert_eq!(decode::<OldAsk>(&new[4..]).unwrap(), OldAsk::Register { token: "t".into() });
        let new = encode(&FromServer::Registered { id: 7, reports: true }).unwrap();
        assert_eq!(decode::<OldReply>(&new[4..]).unwrap(), OldReply::Registered { id: 7 });
        let old = encode(&OldReply::Registered { id: 7 }).unwrap();
        assert_eq!(decode::<FromServer>(&old[4..]).unwrap(), FromServer::Registered { id: 7, reports: false });
    }
}
