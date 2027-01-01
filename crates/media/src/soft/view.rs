//! Isi jendela video: gambar terakhir yang sudah dipaskan ke ukuran jendelanya, dengan
//! tepi hitam bila rasionya berbeda.
use crate::color::{Scaler, to_bgra};
use crate::decoder::Picture;

#[derive(Default)]
pub struct View { pub size: (u32, u32), pub px: Vec<u8>, whole: Vec<u8>, scale: Option<Scaler> }

impl View {
    pub fn draw(&mut self, pic: &Picture, size: (u32, u32)) {
        let video = pic.0.size;
        if video == size { to_bgra(&pic.0, &mut self.px); self.size = size; return; }
        let [l, t, r, b] = crate::bar::fit(video, size);
        let to = (((r - l) as u32).max(1), ((b - t) as u32).max(1));
        if self.size != size || self.scale.as_ref().is_none_or(|s| (s.from, s.to) != (video, to)) {
            self.px.clear();
            self.px.resize(size.0 as usize * size.1 as usize * 4, 0);
            self.size = size;
            self.scale = Some(Scaler::new(video, to));
        }
        to_bgra(&pic.0, &mut self.whole);
        if let Some(s) = &self.scale { s.run(&self.whole, &mut self.px, size.0 as usize * 4, (l as usize, t as usize)); }
    }
}
