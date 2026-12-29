//! ID 9 angka yang diketik orang, dipetakan server ke identitas PC.
pub const MIN: u32 = 100_000_000;
pub const MAX: u32 = 999_999_999;

pub fn show(id: u32) -> String { format!("{:03} {:03} {:03}", id / 1_000_000, id / 1000 % 1000, id % 1000) }

/// Menerima spasi, titik, dan strip. `None` bila teksnya bukan ID, misalnya nama PC.
pub fn parse(s: &str) -> Option<u32> {
    let digits: String = s.chars().filter(|c| !matches!(c, ' ' | '.' | '-')).collect();
    if digits.len() != 9 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
    digits.parse().ok().filter(|id| (MIN..=MAX).contains(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_how_people_type_ids_but_not_names() {
        assert_eq!(show(123_045_006), "123 045 006");
        for s in ["123045006", "123 045 006", "123-045-006", " 123.045.006 "] { assert_eq!(parse(s), Some(123_045_006), "{s}"); }
        for s in ["PC-KASIR-1", "12345678", "1234567890", "012345678", ""] { assert_eq!(parse(s), None, "{s}"); }
    }
}
