//! v9.0 Track 1 — Zero-Dependency Pure-Rust PKZIP (Stored Method 0) & Base64 Archiver
//! for Turnkey JLCPCB / PCBWay Gerber + Excellon + BOM + CPL Bundles (`#![forbid(unsafe_code)]`).

/// Standard IEEE 802.3 CRC-32 checksum (polynomial 0xEDB88320).
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Build a valid uncompressed PKZIP archive from `(filename, bytes)` pairs.
pub fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();
    let mut offsets: Vec<(u32, u32, usize)> = Vec::with_capacity(entries.len());

    // DOS timestamp: 2026-01-01 00:00:00
    let dos_time: u16 = 0x0000;
    let dos_date: u16 = ((2026 - 1980) << 9) | (1 << 5) | 1;

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let local_offset = out.len() as u32;
        offsets.push((local_offset, crc, data.len()));

        // Local File Header (30 bytes + filename + data)
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes()); // signature
        out.extend_from_slice(&20u16.to_le_bytes());          // version needed (2.0)
        out.extend_from_slice(&0u16.to_le_bytes());           // general purpose bit flag
        out.extend_from_slice(&0u16.to_le_bytes());           // compression method 0 (Stored)
        out.extend_from_slice(&dos_time.to_le_bytes());
        out.extend_from_slice(&dos_date.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());          // compressed size
        out.extend_from_slice(&size.to_le_bytes());          // uncompressed size
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());           // extra field length
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);
    }

    let cd_offset = out.len() as u32;

    for (idx, &(name, _)) in entries.iter().enumerate() {
        let name_bytes = name.as_bytes();
        let (local_offset, crc, len) = offsets[idx];
        let size = len as u32;

        // Central Directory File Header (46 bytes + filename)
        central_dir.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central_dir.extend_from_slice(&20u16.to_le_bytes());          // version made by
        central_dir.extend_from_slice(&20u16.to_le_bytes());          // version needed
        central_dir.extend_from_slice(&0u16.to_le_bytes());           // flags
        central_dir.extend_from_slice(&0u16.to_le_bytes());           // method 0
        central_dir.extend_from_slice(&dos_time.to_le_bytes());
        central_dir.extend_from_slice(&dos_date.to_le_bytes());
        central_dir.extend_from_slice(&crc.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());           // extra len
        central_dir.extend_from_slice(&0u16.to_le_bytes());           // comment len
        central_dir.extend_from_slice(&0u16.to_le_bytes());           // disk number start
        central_dir.extend_from_slice(&0u16.to_le_bytes());           // internal attrs
        central_dir.extend_from_slice(&0u32.to_le_bytes());           // external attrs
        central_dir.extend_from_slice(&local_offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);
    }

    let cd_size = central_dir.len() as u32;
    out.extend_from_slice(&central_dir);

    // End of Central Directory Record (22 bytes)
    let count = entries.len() as u16;
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    out
}

/// Standard RFC 4648 Base64 encoder for WASM JSON transport of binary `.zip` archives.
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((triple >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(triple & 0x3F) as usize] as char } else { '=' });
    }
    out
}