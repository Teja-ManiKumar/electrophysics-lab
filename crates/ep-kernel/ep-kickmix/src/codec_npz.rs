use std::collections::BTreeMap;

/// Pure-Rust NumPy `.npy` v1.0 array payload (little-endian f64 or i64).
#[derive(Debug, Clone, PartialEq)]
pub enum NpyArray {
    F64 { shape: Vec<usize>, data: Vec<f64> },
    I64 { shape: Vec<usize>, data: Vec<i64> },
}

fn shape_len(shape: &[usize]) -> Result<usize, String> {
    let mut prod = 1usize;
    for &d in shape {
        prod = prod
            .checked_mul(d)
            .ok_or_else(|| "NPY shape overflow".to_string())?;
    }
    Ok(prod)
}

fn format_shape(shape: &[usize]) -> String {
    match shape.len() {
        0 => "()".to_string(),
        1 => format!("({},)", shape[0]),
        _ => {
            let inner = shape
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            format!("({inner})")
        }
    }
}

/// Encodes an `NpyArray` into standard NumPy `.npy` v1.0 bytes (readable by numpy.load).
pub fn encode_npy(arr: &NpyArray) -> Result<Vec<u8>, String> {
    let (descr, shape, byte_len) = match arr {
        NpyArray::F64 { shape, data } => {
            if shape_len(shape)? != data.len() {
                return Err("NPY f64 shape does not match data length".to_string());
            }
            ("<f8", shape.as_slice(), data.len() * 8)
        }
        NpyArray::I64 { shape, data } => {
            if shape_len(shape)? != data.len() {
                return Err("NPY i64 shape does not match data length".to_string());
            }
            ("<i8", shape.as_slice(), data.len() * 8)
        }
    };

    let mut header = format!(
        "{{'descr': '{descr}', 'fortran_order': False, 'shape': {}, }}",
        format_shape(shape)
    );
    // Align total prefix (10 bytes + header + '\n') to 64-byte boundary.
    while (10 + header.len() + 1) % 64 != 0 {
        header.push(' ');
    }
    header.push('\n');
    let hlen =
        u16::try_from(header.len()).map_err(|_| "NPY header exceeds v1.0 u16 limit".to_string())?;

    let mut out = Vec::with_capacity(10 + header.len() + byte_len);
    out.extend_from_slice(b"\x93NUMPY");
    out.push(1); // major
    out.push(0); // minor
    out.extend_from_slice(&hlen.to_le_bytes());
    out.extend_from_slice(header.as_bytes());

    match arr {
        NpyArray::F64 { data, .. } => {
            for &v in data {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        NpyArray::I64 { data, .. } => {
            for &v in data {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    Ok(out)
}

/// Decodes standard NumPy `.npy` v1.0 bytes into `NpyArray` (fail-closed on unsupported dtypes/orders).
pub fn decode_npy(bytes: &[u8]) -> Result<NpyArray, String> {
    if bytes.len() < 10 || &bytes[..6] != b"\x93NUMPY" {
        return Err("Invalid NPY magic header".to_string());
    }
    let major = bytes[6];
    let (hlen, data_start) = if major == 1 {
        let len = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
        (len, 10 + len)
    } else if major == 2 && bytes.len() >= 12 {
        let len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        (len, 12 + len)
    } else {
        return Err(format!("Unsupported NPY major version {major}"));
    };
    if data_start > bytes.len() {
        return Err("Truncated NPY header".to_string());
    }
    let header_str = std::str::from_utf8(&bytes[data_start - hlen..data_start])
        .map_err(|_| "Non-UTF8 NPY header".to_string())?;
    if !header_str.contains("'fortran_order': False")
        && !header_str.contains("\"fortran_order\": False")
    {
        return Err(
            "Only C-contiguous (fortran_order: False) NPY arrays are supported".to_string(),
        );
    }

    let is_f64 = header_str.contains("<f8");
    let is_i64 = header_str.contains("<i8");
    if !is_f64 && !is_i64 {
        return Err(format!("Unsupported NPY dtype in header: {header_str}"));
    }

    let shape_key = header_str
        .find("shape")
        .ok_or_else(|| "Missing shape key in NPY header".to_string())?;
    let open_p = header_str[shape_key..]
        .find('(')
        .ok_or_else(|| "Malformed NPY shape tuple".to_string())?
        + shape_key;
    let close_p = header_str[open_p..]
        .find(')')
        .ok_or_else(|| "Unclosed NPY shape tuple".to_string())?
        + open_p;
    let tuple_inner = header_str[open_p + 1..close_p].trim();
    let mut shape = Vec::new();
    if !tuple_inner.is_empty() {
        for part in tuple_inner.split(',') {
            let p = part.trim();
            if !p.is_empty() {
                shape.push(
                    p.parse::<usize>()
                        .map_err(|_| format!("Invalid NPY dimension '{p}'"))?,
                );
            }
        }
    }

    let count = shape_len(&shape)?;
    let raw = &bytes[data_start..];
    if raw.len() != count * 8 {
        return Err(format!(
            "NPY data byte count {} does not match shape elements {} * 8",
            raw.len(),
            count
        ));
    }

    if is_f64 {
        let mut data = Vec::with_capacity(count);
        for chunk in raw.chunks_exact(8) {
            data.push(f64::from_le_bytes([
                chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
            ]));
        }
        Ok(NpyArray::F64 { shape, data })
    } else {
        let mut data = Vec::with_capacity(count);
        for chunk in raw.chunks_exact(8) {
            data.push(i64::from_le_bytes([
                chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
            ]));
        }
        Ok(NpyArray::I64 { shape, data })
    }
}

/// Standard IEEE 802.3 CRC-32 for ZIP archive integrity.
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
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

/// Builds a standard uncompressed ZIP archive (usable for both `.npz` and Kaggle `submission.zip`).
pub fn write_zip_store(entries: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut count = 0u16;

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| format!("ZIP entry name too long: {name}"))?;
        let data_len =
            u32::try_from(data.len()).map_err(|_| format!("ZIP entry exceeds 4 GiB: {name}"))?;
        let local_offset =
            u32::try_from(out.len()).map_err(|_| "ZIP archive exceeds 4 GiB".to_string())?;
        let crc = crc32_ieee(data);

        // Local file header (PK\x03\x04)
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // compression: STORE (0)
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header (PK\x01\x02)
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&data_len.to_le_bytes());
        central.extend_from_slice(&data_len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        count = count
            .checked_add(1)
            .ok_or_else(|| "Too many ZIP entries".to_string())?;
    }

    let cd_offset = u32::try_from(out.len()).map_err(|_| "ZIP offset overflow".to_string())?;
    let cd_size =
        u32::try_from(central.len()).map_err(|_| "ZIP central dir overflow".to_string())?;
    out.extend_from_slice(&central);

    // End of Central Directory (PK\x05\x06)
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

/// Reads an uncompressed (STORE) ZIP archive and verifies every entry's CRC-32 fail-closed.
pub fn read_zip_store(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut pos = 0usize;
    let mut entries = BTreeMap::new();
    while pos + 4 <= bytes.len() {
        let sig = u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
        if sig == 0x0201_4B50 || sig == 0x0605_4B50 {
            break;
        }
        if sig != 0x0403_4B50 {
            return Err(format!(
                "Unexpected ZIP header signature 0x{sig:08x} at offset {pos}"
            ));
        }
        if pos + 30 > bytes.len() {
            return Err("Truncated ZIP local file header".to_string());
        }
        let method = u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]);
        if method != 0 {
            return Err(format!(
                "Unsupported ZIP compression method {method} (expected STORE=0)"
            ));
        }
        let expected_crc = u32::from_le_bytes([
            bytes[pos + 14],
            bytes[pos + 15],
            bytes[pos + 16],
            bytes[pos + 17],
        ]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 18],
            bytes[pos + 19],
            bytes[pos + 20],
            bytes[pos + 21],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 26], bytes[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;

        let name_start = pos + 30;
        let data_start = name_start + name_len + extra_len;
        let data_end = data_start + comp_size;
        if data_end > bytes.len() {
            return Err("Truncated ZIP entry payload".to_string());
        }
        let name = std::str::from_utf8(&bytes[name_start..name_start + name_len])
            .map_err(|_| "Non-UTF8 ZIP entry name".to_string())?
            .to_string();
        let data = bytes[data_start..data_end].to_vec();
        let actual_crc = crc32_ieee(&data);
        if actual_crc != expected_crc {
            return Err(format!(
                "ZIP CRC-32 mismatch for '{name}': expected 0x{expected_crc:08x}, got 0x{actual_crc:08x}"
            ));
        }
        entries.insert(name, data);
        pos = data_end;
    }
    Ok(entries)
}

/// Writes a NumPy `.npz` archive (ZIP of `<key>.npy` arrays) with zero Python dependency.
pub fn write_npz(arrays: &BTreeMap<String, NpyArray>) -> Result<Vec<u8>, String> {
    let mut entries = BTreeMap::new();
    for (key, arr) in arrays {
        let filename = if key.ends_with(".npy") {
            key.clone()
        } else {
            format!("{key}.npy")
        };
        entries.insert(filename, encode_npy(arr)?);
    }
    write_zip_store(&entries)
}

/// Reads a NumPy `.npz` archive into named `NpyArray` tensors.
pub fn read_npz(bytes: &[u8]) -> Result<BTreeMap<String, NpyArray>, String> {
    let raw_entries = read_zip_store(bytes)?;
    let mut arrays = BTreeMap::new();
    for (filename, data) in raw_entries {
        let key = filename
            .strip_suffix(".npy")
            .unwrap_or(&filename)
            .to_string();
        arrays.insert(key, decode_npy(&data)?);
    }
    Ok(arrays)
}
