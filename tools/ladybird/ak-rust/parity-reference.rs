// Host parity test against the checksum-pinned ICU 78.3 reference.
// Both calls exercise the exact same source that the r9 ELF links.
#[path = "unicode-identifier-r9.rs"]
mod unicode;
use unicode::{
    unicode_code_point_has_identifier_continue_property as id_continue,
    unicode_code_point_has_identifier_start_property as id_start,
};
fn main() {
    let path = std::env::args_os().nth(1).expect("verified Unicode reference");
    let input = std::fs::read_to_string(path).expect("ICU 78.3 Unicode property data");
    assert!(input.starts_with("# DerivedCoreProperties-17.0.0.txt"));
    let mut start = vec![false; 0x110000];
    let mut part = vec![false; 0x110000];
    for line in input.lines() {
        let Some((range, property)) = line.split('#').next().unwrap().split_once(';') else {
            continue;
        };
        let dst = match property.trim() {
            "ID_Start" => &mut start,
            "ID_Continue" => &mut part,
            _ => continue,
        };
        let range = range.trim();
        let (a, b) = range.split_once("..").unwrap_or((range, range));
        let a = u32::from_str_radix(a, 16).unwrap();
        let b = u32::from_str_radix(b, 16).unwrap();
        for cp in a..=b {
            dst[cp as usize] = true;
        }
    }
    assert_eq!(start.iter().filter(|&&v| v).count(), 145_916);
    assert_eq!(part.iter().filter(|&&v| v).count(), 149_240);
    for cp in 0..0x110000u32 {
        assert_eq!(id_start(cp), start[cp as usize], "ID_Start U+{cp:X}");
        assert_eq!(id_continue(cp), part[cp as usize], "ID_Continue U+{cp:X}");
    }
    for cp in [0x110000, i32::MAX as u32, u32::MAX] {
        assert!(!id_start(cp) && !id_continue(cp));
    }
    println!(
        "Unicode identifier parity: 1,114,112 code points, ICU 78.3 = ICU4X 2.2.0, zero differences"
    );
}
