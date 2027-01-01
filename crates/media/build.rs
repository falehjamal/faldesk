fn main() {
    println!("cargo::rustc-check-cfg=cfg(soft)");
    // `soft`: video dikerjakan CPU, di Linux dan di FalDesk untuk Windows 7.
    let linux = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|o| o == "linux");
    if linux || std::env::var_os("CARGO_FEATURE_WIN7").is_some() { println!("cargo::rustc-cfg=soft"); }
}
