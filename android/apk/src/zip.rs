//! A deterministic, store-only ZIP writer that aligns entry data (replaces `zip` + `zipalign`).
//! Native libraries are aligned to 16 KB so Android can map them straight from the APK.

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = crc >> 1 ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

pub fn write(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let align = if name.ends_with(".so") { 16384 } else { 4 };
        let offset = out.len() as u32;
        let unpadded = out.len() + 30 + name.len();
        // Extra field: Android's alignment block (id 0xD935), header 6 bytes then zeros.
        let pad = (align - (unpadded + 6) % align) % align;
        let mut common = Vec::new();
        common.extend(0u16.to_le_bytes()); // flags
        common.extend(0u16.to_le_bytes()); // stored
        common.extend(0u16.to_le_bytes()); // 00:00
        common.extend(0x0221u16.to_le_bytes()); // 1981-01-01
        common.extend(crc32(data).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend((name.len() as u16).to_le_bytes());

        out.extend(b"PK\x03\x04\x0a\x00");
        out.extend(&common);
        out.extend((6 + pad as u16).to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(0xD935u16.to_le_bytes());
        out.extend((2 + pad as u16).to_le_bytes());
        out.extend((align as u16).to_le_bytes());
        out.resize(out.len() + pad, 0);
        out.extend(data);

        central.extend(b"PK\x01\x02\x0a\x00\x0a\x00");
        central.extend(&common);
        central.extend([0u8; 12]); // extra, comment, disk, internal + external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (count, start) = (entries.len() as u16, out.len() as u32);
    out.extend(&central);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_libraries_and_matches_known_crc() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let z = write(&[("a".into(), b"x".to_vec()), ("lib/l.so".into(), b"ELF!".to_vec())]);
        let at = z.windows(4).position(|w| w == b"ELF!").unwrap();
        assert_eq!(at % 16384, 0);
    }
}
