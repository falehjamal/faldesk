//! Pemilih file dan pertanyaan, lewat `zenity` atau `kdialog` milik desktopnya.
use std::future::Future;
use std::io::Read;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

#[derive(Default)]
struct State { child: Option<Child>, done: Option<Vec<PathBuf>>, waker: Option<Waker>, dropped: bool }

/// Hasil pilihan; kosong bila ditutup. Melepasnya menutup dialognya.
pub struct Choice(Arc<Mutex<State>>);

impl Future for Choice {
    type Output = Vec<PathBuf>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output> {
        let mut s = self.0.lock().unwrap();
        s.waker = Some(cx.waker().clone());
        s.done.take().map_or(Poll::Pending, Poll::Ready)
    }
}

impl Drop for Choice { fn drop(&mut self) { let mut s = self.0.lock().unwrap(); s.dropped = true; if let Some(c) = &mut s.child { let _ = c.kill(); } } }

/// Menjalankan yang pertama ada di komputer ini.
fn start(ways: [(&str, Vec<String>); 2]) -> Option<Child> {
    let found = ways.iter().find_map(|(tool, args)| Command::new(tool).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok());
    if found.is_none() { tracing::warn!("zenity dan kdialog tidak ada, jadi dialognya tidak bisa dibuka"); }
    found
}

fn all<const N: usize>(a: [&str; N]) -> Vec<String> { a.map(String::from).into() }

fn picker(folder: bool, title: &str) -> Option<Child> {
    let mut z = all(["--file-selection", "--multiple", "--separator=\n"]);
    z.push(format!("--title={title}"));
    if folder { z.push("--directory".into()); }
    let k = if folder { all(["--title", title, "--getexistingdirectory", "."]) } else { all(["--title", title, "--multiple", "--separate-output", "--getopenfilename", "."]) };
    start([("zenity", z), ("kdialog", k)])
}

fn show(folder: bool, title: &str, state: &Mutex<State>) -> Vec<PathBuf> {
    let Some(mut child) = picker(folder, title) else { return vec![] };
    let Some(mut out) = child.stdout.take() else { return vec![] };
    {
        let mut s = state.lock().unwrap();
        if s.dropped { let _ = child.kill(); }
        s.child = Some(child);
    }
    let mut text = vec![];
    let _ = out.read_to_end(&mut text);
    let child = state.lock().unwrap().child.take();
    if let Some(mut c) = child { let _ = c.wait(); }
    paths(&text)
}

fn paths(out: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    out.split(|b| *b == b'\n').filter(|l| l.starts_with(b"/")).map(|l| std::ffi::OsStr::from_bytes(l).into()).collect()
}

pub fn choose(folder: bool, title: &str) -> Choice {
    let (state, title) = (Arc::new(Mutex::new(State::default())), title.to_string());
    let s = state.clone();
    std::thread::spawn(move || {
        let r = show(folder, &title, &s);
        let mut s = s.lock().unwrap();
        s.done = Some(r);
        if let Some(w) = s.waker.take() { w.wake(); }
    });
    Choice(state)
}

/// Seperti [`choose`], untuk pemanggil yang tidak bisa menunggu.
pub fn choose_then(folder: bool, title: &'static str, then: impl FnOnce(Vec<PathBuf>) + Send + 'static) {
    std::thread::spawn(move || { let p = show(folder, title, &Mutex::default()); if !p.is_empty() { then(p); } });
}

/// `true` bila disetujui, atau bila tidak ada yang bisa dipakai untuk bertanya.
pub fn confirm(title: &str, text: &str, yes: &str) -> bool {
    let z = vec!["--question".into(), "--no-markup".into(), format!("--title={title}"), format!("--text={text}"), format!("--ok-label={yes}"), "--cancel-label=Batal".into()];
    let k = all(["--title", title, "--yes-label", yes, "--no-label", "Batal", "--yesno", text]);
    start([("zenity", z), ("kdialog", k)]).is_none_or(|mut c| c.wait().is_ok_and(|s| s.success()))
}

pub fn tell(title: &str, text: &str) {
    let z = vec!["--error".into(), "--no-markup".into(), format!("--title={title}"), format!("--text={text}")];
    if let Some(mut c) = start([("zenity", z), ("kdialog", all(["--title", title, "--error", text]))]) { let _ = c.wait(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_paths_are_read() {
        assert_eq!(paths("/tmp/satu dua.txt\n/tmp/é\n\nGtk-WARNING\n".as_bytes()), [PathBuf::from("/tmp/satu dua.txt"), "/tmp/é".into()]);
        assert!(paths(b"").is_empty());
    }
}
