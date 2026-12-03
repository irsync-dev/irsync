//! The target of a Windows symlink, from its reparse buffer.
//!
//! A symlink's buffer holds two names: the substitute name, which Windows
//! follows, and the print name, which is the target as it was given. irsync
//! writes the target as given into the print name (and `/x` becomes `\x` in
//! the substitute name), so the print name is what a copy is compared on.
//! `std::fs::read_link` returns the substitute name.
//!
//! Safe, platform-neutral code, compiled and tested everywhere; only the call
//! that reads the buffer is in `windows.rs`.

#![cfg_attr(not(windows), allow(dead_code))]

use std::io;

/// `IO_REPARSE_TAG_SYMLINK`.
pub(crate) const TAG_SYMLINK: u32 = 0xA000_000C;
/// `IO_REPARSE_TAG_MOUNT_POINT`, a junction.
pub(crate) const TAG_MOUNT_POINT: u32 = 0xA000_0003;

/// The target of the symlink or junction whose reparse buffer is `b`: the
/// print name, or without one the substitute name with `\??\` taken off
/// (and `\??\UNC\` turned into `\\`). Another tag is `InvalidInput`; a
/// buffer whose lengths do not fit is `InvalidData`.
pub(crate) fn link_target(b: &[u8]) -> io::Result<Vec<u16>> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "malformed reparse buffer");
    let u16_at = |s: &[u8], at: usize| -> Option<usize> {
        Some(u16::from_le_bytes(s.get(at..at + 2)?.try_into().ok()?) as usize)
    };
    let tag = u32::from_le_bytes(b.get(..4).ok_or_else(bad)?.try_into().map_err(|_| bad())?);
    let data_len = u16_at(b, 4).ok_or_else(bad)?;
    let data = b.get(8..8 + data_len).ok_or_else(bad)?;
    // The four name fields, then a flags field for a symlink only.
    let names_at = match tag {
        TAG_SYMLINK => 12,
        TAG_MOUNT_POINT => 8,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a symlink or a junction",
            ))
        }
    };
    let names = data.get(names_at..).ok_or_else(bad)?;
    let name = |field: usize| -> io::Result<Vec<u16>> {
        let (off, len) = (
            u16_at(data, field).ok_or_else(bad)?,
            u16_at(data, field + 2).ok_or_else(bad)?,
        );
        if len % 2 != 0 {
            return Err(bad());
        }
        let bytes = names.get(off..off + len).ok_or_else(bad)?;
        Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect())
    };
    let (substitute, print) = (name(0)?, name(4)?);
    if !print.is_empty() {
        return Ok(print);
    }
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let (nt, unc) = (units("\\??\\"), units("\\??\\UNC\\"));
    Ok(
        if let Some(rest) = substitute.strip_prefix(unc.as_slice()) {
            [units("\\\\").as_slice(), rest].concat()
        } else if let Some(rest) = substitute.strip_prefix(nt.as_slice()) {
            rest.to_vec()
        } else {
            substitute
        },
    )
}

/// The reparse buffer of `tag` naming `substitute` then `print`; `flags` goes
/// into a symlink's buffer only. The tests make links with it, as irsync
/// lays them out.
pub(crate) fn reparse_buffer(tag: u32, substitute: &[u16], print: &[u16], flags: u32) -> Vec<u8> {
    let mut names = Vec::new();
    for u in substitute.iter().chain(&[0]).chain(print).chain(&[0]) {
        names.extend_from_slice(&u.to_le_bytes());
    }
    let sub_len = (substitute.len() * 2) as u16;
    let mut data = Vec::new();
    for v in [0, sub_len, sub_len + 2, (print.len() * 2) as u16] {
        data.extend_from_slice(&v.to_le_bytes());
    }
    if tag == TAG_SYMLINK {
        data.extend_from_slice(&flags.to_le_bytes());
    }
    data.extend_from_slice(&names);
    let mut b = tag.to_le_bytes().to_vec();
    b.extend_from_slice(&(data.len() as u16).to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&data);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn buffer(tag: u32, substitute: &str, print: &str) -> Vec<u8> {
        reparse_buffer(tag, &units(substitute), &units(print), 1)
    }

    #[test]
    fn the_print_name_is_the_target() {
        let b = buffer(TAG_SYMLINK, "\\etc\\x", "/etc/x");
        assert_eq!(link_target(&b).unwrap(), units("/etc/x"));
        let b = buffer(TAG_SYMLINK, "\\??\\C:\\x", "C:\\x");
        assert_eq!(link_target(&b).unwrap(), units("C:\\x"));
    }

    #[test]
    fn without_a_print_name_the_substitute_name_loses_its_prefix() {
        let b = buffer(TAG_SYMLINK, "\\??\\C:\\x", "");
        assert_eq!(link_target(&b).unwrap(), units("C:\\x"));
        let b = buffer(TAG_SYMLINK, "\\??\\UNC\\srv\\s", "");
        assert_eq!(link_target(&b).unwrap(), units("\\\\srv\\s"));
        let b = buffer(TAG_SYMLINK, "a\\b", "");
        assert_eq!(link_target(&b).unwrap(), units("a\\b"));
    }

    #[test]
    fn a_junction_has_no_flags_field() {
        let b = buffer(TAG_MOUNT_POINT, "\\??\\C:\\t", "C:\\t");
        assert_eq!(link_target(&b).unwrap(), units("C:\\t"));
    }

    #[test]
    fn another_tag_is_not_a_link() {
        let mut b = buffer(TAG_SYMLINK, "x", "x");
        b[..4].copy_from_slice(&0x8000_0017u32.to_le_bytes());
        assert_eq!(
            link_target(&b).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn a_buffer_whose_lengths_do_not_fit_is_invalid() {
        let b = buffer(TAG_SYMLINK, "\\etc\\x", "/etc/x");
        for cut in [0, 3, 7, 12, b.len() - 1] {
            assert_eq!(
                link_target(&b[..cut]).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "cut at {cut}"
            );
        }
        let mut odd = b.clone();
        odd[8 + 6] = 3; // print name length: an odd number of bytes
        assert_eq!(
            link_target(&odd).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
