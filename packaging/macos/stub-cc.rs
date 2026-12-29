//! Pengganti kompilator C untuk `check-from-windows.sh`. Hanya membuat berkas
//! kosong; cukup karena `cargo check` tidak menautkan apa pun.
use std::{env, fs, path::Path};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Some(out) = args.iter().position(|a| a == "-o").and_then(|i| args.get(i + 1)) {
        let _ = fs::write(out, b"");
    } else if let Some(lib) = args.iter().find(|a| a.ends_with(".a")).filter(|a| !Path::new(a).exists()) {
        let _ = fs::write(lib, b"!<arch>\n");
    }
}
