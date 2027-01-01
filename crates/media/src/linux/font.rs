//! Huruf sistem, yang letaknya ditanyakan ke fontconfig.
use std::path::{Path, PathBuf};
use std::process::Command;

/// `weight`: ketebalan yang harus dipilih bila berkasnya berisi semua ketebalan; selain itu nol.
#[derive(Debug, Clone, PartialEq)]
pub struct Face { pub file: PathBuf, pub index: u32, pub weight: f32 }

/// Huruf antarmuka. `None` bila di komputer ini tidak ada huruf sama sekali.
pub fn find(bold: bool) -> Option<Face> {
    let (style, weight) = if bold { ("sans-serif:weight=180", 600.0) } else { ("sans-serif:weight=80", 400.0) };
    let asked = Command::new("fc-match").args(["-f", "%{file}\n%{index}", style]).output().ok().and_then(|o| read(&String::from_utf8_lossy(&o.stdout), weight));
    let usual = || {
        let name = if bold { ["DejaVuSans-Bold.ttf", "LiberationSans-Bold.ttf", "NotoSans-Bold.ttf"] } else { ["DejaVuSans.ttf", "LiberationSans-Regular.ttf", "NotoSans-Regular.ttf"] };
        let dirs = ["/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/truetype/liberation", "/usr/share/fonts/truetype/noto"];
        dirs.iter().zip(name).map(|(d, n)| Path::new(d).join(n)).find(|p| p.exists()).map(|file| Face { file, index: 0, weight: 0.0 })
    };
    asked.or_else(usual)
}

fn read(answer: &str, weight: f32) -> Option<Face> {
    let (file, index) = answer.split_once('\n')?;
    let index: u32 = index.trim().parse().unwrap_or(0);
    // Huruf bitmap tidak bisa dipakai.
    if !["ttf", "otf", "ttc", "otc"].iter().any(|e| file.to_lowercase().ends_with(e)) { return None; }
    // Enam belas bit atasnya nomor ketebalan di dalam berkas yang variabel.
    Some(Face { file: file.into(), index: index & 0xffff, weight: if index >> 16 != 0 || file.contains('[') { weight } else { 0.0 } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_from_fontconfig_are_understood() {
        let f = |a| read(a, 600.0).map(|f| (f.index, f.weight));
        assert_eq!(f("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf\n0"), Some((0, 0.0)));
        assert_eq!(f("/usr/share/fonts/truetype/ubuntu/Ubuntu[wdth,wght].ttf\n0"), Some((0, 600.0)));
        assert_eq!(f("/usr/share/fonts/NotoSansCJK.ttc\n131074"), Some((2, 600.0)));
        assert_eq!((f("/usr/share/fonts/misc/fixed.pcf.gz\n0"), f("")), (None, None));
    }
}
