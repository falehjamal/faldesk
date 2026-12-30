//! Mengubah H.264 antara bentuk yang dikirim (Annex B) dan bentuk milik Apple.

/// Satu frame: parameter bila ada, dan isinya dengan awalan panjang 4 byte per
/// potongan. SPS hanya di keyframe, tapi encoder Intel mengirim PPS tiap frame.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Frame { pub sps: Option<Vec<u8>>, pub pps: Option<Vec<u8>>, pub body: Vec<u8> }

pub fn split(annexb: &[u8]) -> Frame {
    let mut f = Frame::default();
    for n in units(annexb) {
        match n[0] & 0x1f {
            7 => f.sps = Some(n.to_vec()),
            8 => f.pps = Some(n.to_vec()),
            // Penanda batas frame tidak diterima VideoToolbox.
            9 => {}
            _ => {
                f.body.extend((n.len() as u32).to_be_bytes());
                f.body.extend(n);
            }
        }
    }
    f
}

/// Kebalikan `split`: parameter lalu isinya, masing-masing dengan kode awal.
/// `None` bila panjang di dalamnya tidak cocok.
pub fn join(sets: &[&[u8]], mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len() + 64);
    let mut add = |n: &[u8]| { out.extend([0, 0, 0, 1]); out.extend(n); };
    for s in sets { add(s); }
    while !body.is_empty() {
        let (len, rest) = body.split_first_chunk::<4>()?;
        let (unit, rest) = rest.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        add(unit);
        body = rest;
    }
    Some(out)
}

/// Parameter yang sedang berlaku di decoder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parameters { pub sps: Vec<u8>, pub pps: Vec<u8> }

impl Parameters {
    /// `true` bila frame ini mengubahnya, jadi decoder harus diberi tahu dulu.
    /// Yang diulang dengan isi sama tidak dihitung.
    pub fn update(&mut self, f: &Frame) -> bool {
        let mut changed = false;
        for (now, new) in [(&mut self.sps, &f.sps), (&mut self.pps, &f.pps)] {
            if let Some(n) = new.as_ref().filter(|n| *n != now) { now.clone_from(n); changed = true; }
        }
        changed
    }

    pub fn complete(&self) -> bool { !self.sps.is_empty() && !self.pps.is_empty() }
}

/// Potongan di antara kode awal `00 00 01` atau `00 00 00 01`.
fn units(b: &[u8]) -> impl Iterator<Item = &[u8]> {
    let starts: Vec<usize> = b.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i).collect();
    (0..starts.len()).filter_map(move |k| {
        let mut end = starts.get(k + 1).copied().unwrap_or(b.len());
        // Nol di ujung milik kode awal berikutnya; isi H.264 tidak berakhir nol.
        while end > starts[k] + 3 && b[end - 1] == 0 { end -= 1; }
        Some(&b[starts[k] + 3..end]).filter(|u| !u.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_parameters_from_picture_data() {
        let stream = [&[0, 0, 0, 1, 0x09, 0xf0][..], &[0, 0, 0, 1, 0x67, 1, 2], &[0, 0, 1, 0x68, 3], &[0, 0, 0, 1, 0x65, 0, 0, 3, 9], &[0, 0, 1, 0x65, 7]].concat();
        let f = split(&stream);
        assert_eq!((f.sps.as_deref(), f.pps.as_deref()), (Some(&[0x67, 1, 2][..]), Some(&[0x68, 3][..])));
        assert_eq!(f.body, [0, 0, 0, 5, 0x65, 0, 0, 3, 9, 0, 0, 0, 2, 0x65, 7]);
        assert_eq!(split(b"bukan video"), Frame::default());
    }

    #[test]
    fn what_a_mac_encodes_can_be_split_again() {
        let body = [&[0, 0, 0, 5, 0x65, 0, 0, 3, 9][..], &[0, 0, 0, 2, 0x65, 7]].concat();
        let sent = join(&[&[0x67, 1, 2], &[0x68, 3]], &body).unwrap();
        assert_eq!(split(&sent), Frame { sps: Some(vec![0x67, 1, 2]), pps: Some(vec![0x68, 3]), body: body.clone() });
        assert_eq!(join(&[], &body[..7]), None, "panjang yang salah");
        assert_eq!(join(&[], &[0, 0]), None);
    }

    #[test]
    fn repeated_parameters_are_ignored_but_new_ones_are_not() {
        let frame = |sps: Option<u8>, pps: Option<u8>| Frame { sps: sps.map(|v| vec![0x67, v]), pps: pps.map(|v| vec![0x68, v]), body: vec![] };
        let mut p = Parameters::default();
        assert!(!p.update(&frame(None, None)) && !p.complete());
        assert!(p.update(&frame(Some(1), Some(1))) && p.complete());
        assert!(!p.update(&frame(None, Some(1))), "PPS yang diulang di frame biasa");
        assert!(p.update(&frame(None, Some(2))), "PPS baru tanpa SPS tetap berlaku");
        assert_eq!(p.sps, [0x67, 1]);
    }
}
