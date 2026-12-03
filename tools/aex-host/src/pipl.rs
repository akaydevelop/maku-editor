//! The PiPL ("plug-in property list") resource of a Windows `.aex`: the effect's name, category,
//! match name, kind and the name of its x64 entry point.
//!
//! Layout as stored by the Windows resource compiler: `i16` version, `i32` reserved, `i32`
//! property count, then per property a vendor and a key (four-character codes stored
//! little-endian, so `'8664'` reads as `"4668"`), an `i32` id, an `i32` length and the data padded
//! to four bytes.

#[derive(Clone, Debug, Default)]
pub struct Pipl {
    pub name: Option<String>,
    pub category: Option<String>,
    pub match_name: Option<String>,
    pub kind: Option<String>,
    /// The x64 entry point (`'8664'` property), a C string.
    pub entry_point: Option<String>,
    /// AE effect version (`eVER`).
    pub version: Option<u32>,
}

fn four_cc(b: &[u8]) -> String {
    b.iter().rev().map(|&c| char::from(c)).collect()
}

fn pascal(data: &[u8]) -> Option<String> {
    let n = usize::from(*data.first()?);
    Some(String::from_utf8_lossy(data.get(1..1 + n)?).into_owned())
}

fn c_string(data: &[u8]) -> String {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

fn i32_at(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

pub fn parse(blob: &[u8]) -> Option<Pipl> {
    let count = i32_at(blob, 6)?;
    if !(0..=4096).contains(&count) {
        return None;
    }
    let mut at = 10usize;
    let mut p = Pipl::default();
    for _ in 0..count {
        let key = four_cc(blob.get(at + 4..at + 8)?);
        let len = usize::try_from(i32_at(blob, at + 12)?).ok()?;
        let data = blob.get(at + 16..at + 16 + len)?;
        match key.as_str() {
            "name" => p.name = pascal(data),
            "catg" => p.category = pascal(data),
            "eMNA" => p.match_name = pascal(data),
            "kind" => p.kind = Some(four_cc(data.get(..4)?)),
            "8664" => p.entry_point = Some(c_string(data)),
            "eVER" => p.version = i32_at(data, 0).map(|v| v as u32),
            _ => {}
        }
        at += 16 + ((len + 3) & !3);
    }
    Some(p)
}
