//! Pengganti `agent.rs` di FalDesk untuk Windows 7. Pembantu untuk layar kunci berbagi
//! gambar lewat tekstur GPU, yang belum ada di sana, jadi di sini ia tidak pernah ada.
use anyhow::{Result, bail};
use rf_media::capture::Grab;
use rf_media::gpu::Gpu;
use rf_media::{RECT, Texture};
use rf_proto::msg::Input;
use std::convert::Infallible;
use std::time::Duration;

pub fn run() -> Result<()> { bail!("tidak tersedia di FalDesk untuk Windows 7") }
pub fn here() -> bool { false }
pub fn click(_: Input, _: RECT) {}
pub async fn claim() {}

pub struct Far(Infallible);
impl Far {
    pub fn open(_: usize) -> Option<Self> { None }
    pub fn gone(&self) -> bool { match self.0 {} }
    pub fn picture(&self) -> Option<(&Texture, (u32, u32))> { match self.0 {} }
    pub fn grab(&mut self, _: &Gpu, _: Duration) -> Result<Grab> { match self.0 {} }
}

pub struct FarCover(());
impl FarCover { pub fn new(_: &str, _: impl Fn() + Send + 'static) -> Option<Self> { None } }
