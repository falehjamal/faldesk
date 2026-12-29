use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Batas ukuran satu pesan kontrol; menolak panjang ngawur sebelum alokasi.
pub const MAX_MSG: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToHost {
    /// Langkah pairing: pesan SPAKE2 dari viewer.
    PairStart { spake: Vec<u8> },
    /// `name`: nama PC viewer, ditampilkan di host.
    PairConfirm { mac: Vec<u8>, name: String },
    /// `missing` kosong berarti seluruh frame hilang.
    Nack { frame: u32, missing: Vec<u16> },
    RequestKeyframe,
    /// Tiap ~200 ms; sekaligus tanda bahwa viewer masih terhubung.
    Report { received: u32, lost: u32, bps: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToViewer {
    PairReply { spake: Vec<u8>, mac: Vec<u8> },
    Accepted { width: u32, height: u32 },
    Rejected { reason: String },
    Resized { width: u32, height: u32 },
    /// Apakah host menerima input. Dikirim di awal dan tiap kali diubah.
    Access { input: bool },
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
}

/// Pesan dengan awalan panjang u32 little-endian.
pub fn encode<T: Serialize>(msg: &T) -> Result<Vec<u8>, postcard::Error> {
    let mut out = postcard::to_extend(msg, vec![0u8; 4])?;
    let len = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&len.to_le_bytes());
    Ok(out)
}

pub fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes(body)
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
    }
}
