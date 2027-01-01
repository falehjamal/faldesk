use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};

/// Timer 1 ms selama nilai ini hidup. Timer bawaan Windows (~15 ms) terlalu
/// kasar untuk mengatur laju kirim, tapi yang halus boros baterai, jadi hanya
/// dipakai selama ada sesi.
pub struct FineTimer(());

impl FineTimer { pub fn start() -> Self { unsafe { timeBeginPeriod(1) }; Self(()) } }
impl Drop for FineTimer { fn drop(&mut self) { unsafe { timeEndPeriod(1) }; } }
