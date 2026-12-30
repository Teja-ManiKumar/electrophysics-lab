//! v8.0 Phase 3 — Zero-Dependency Pure-Rust Calma GDSII v6.0 Binary Stream Writer,
//! Round-Trip Parser, and SHA-256 Sealed Fabrication Tape-Out Bundle Generator.

use crate::layout::{run_drc, ArrayRef, DrcReport, LayoutCell, LayoutLibrary, RectNm, Sky130Layer};
use crate::lvs::{extract_layout_netlist, run_lvs, LvsOptions, LvsReport, LvsSchematic};
use crate::rcx::{export_extracted_spice, extract_rcx, RcxReport};
use serde::Serialize;

const REC_HEADER: [u8; 2] = [0x00, 0x02];
const REC_BGNLIB: [u8; 2] = [0x01, 0x02];
const REC_LIBNAME: [u8; 2] = [0x02, 0x06];
const REC_UNITS: [u8; 2] = [0x03, 0x05];
const REC_ENDLIB: [u8; 2] = [0x04, 0x00];
const REC_BGNSTR: [u8; 2] = [0x05, 0x02];
const REC_STRNAME: [u8; 2] = [0x06, 0x06];
const REC_ENDSTR: [u8; 2] = [0x07, 0x00];
const REC_BOUNDARY: [u8; 2] = [0x08, 0x00];
const REC_SREF: [u8; 2] = [0x0A, 0x00];
const REC_AREF: [u8; 2] = [0x0B, 0x00];
const REC_TEXT: [u8; 2] = [0x0C, 0x00];
const REC_LAYER: [u8; 2] = [0x0D, 0x02];
const REC_DATATYPE: [u8; 2] = [0x0E, 0x02];
const REC_XY: [u8; 2] = [0x10, 0x03];
const REC_ENDEL: [u8; 2] = [0x11, 0x00];
const REC_SNAME: [u8; 2] = [0x12, 0x06];
const REC_COLROW: [u8; 2] = [0x13, 0x02];
const REC_TEXTTYPE: [u8; 2] = [0x16, 0x02];
const REC_STRING: [u8; 2] = [0x19, 0x06];
const REC_STRANS: [u8; 2] = [0x1A, 0x01];
const REC_ANGLE: [u8; 2] = [0x1C, 0x05];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdsError {
    pub message: String,
}

impl std::fmt::Display for GdsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GDSII error: {}", self.message)
    }
}

impl std::error::Error for GdsError {}

/// Encode IEEE 754 `f64` into Calma GDSII IBM System/370 64-bit floating-point format.
pub fn f64_to_ibm_real8(val: f64) -> [u8; 8] {
    if val == 0.0 || !val.is_finite() {
        return [0u8; 8];
    }
    let sign = if val < 0.0 { 1u64 << 63 } else { 0 };
    let mut m = val.abs();
    let mut exp: i32 = 64;
    while m >= 1.0 {
        m /= 16.0;
        exp += 1;
    }
    while m < 0.0625 {
        m *= 16.0;
        exp -= 1;
    }
    let scale = (1u64 << 56) as f64;
    let mut mant = (m * scale).round() as u64;
    if mant >= (1u64 << 56) {
        mant >>= 4;
        exp += 1;
    }
    let exp_bits = ((exp.clamp(0, 127) as u64) & 0x7f) << 56;
    let word = sign | exp_bits | (mant & 0x00ff_ffff_ffff_ffff);
    word.to_be_bytes()
}

/// Decode Calma GDSII IBM System/370 64-bit floating-point bytes into `f64`.
pub fn ibm_real8_to_f64(bytes: [u8; 8]) -> f64 {
    let word = u64::from_be_bytes(bytes);
    if word == 0 {
        return 0.0;
    }
    let neg = (word >> 63) != 0;
    let exp = (((word >> 56) & 0x7f) as i32) - 64;
    let mant = (word & 0x00ff_ffff_ffff_ffff) as f64 / ((1u64 << 56) as f64);
    let v = mant * 16.0_f64.powi(exp);
    if neg {
        -v
    } else {
        v
    }
}

fn push_record(buf: &mut Vec<u8>, header: [u8; 2], payload: &[u8]) {
    let len = (4 + payload.len()) as u16;
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(&header);
    buf.extend_from_slice(payload);
}

fn push_string_record(buf: &mut Vec<u8>, header: [u8; 2], text: &str) {
    let mut bytes = text.as_bytes().to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(0x00);
    }
    push_record(buf, header, &bytes);
}

fn push_i16_record(buf: &mut Vec<u8>, header: [u8; 2], vals: &[i16]) {
    let mut payload = Vec::with_capacity(vals.len() * 2);
    for &v in vals {
        payload.extend_from_slice(&v.to_be_bytes());
    }
    push_record(buf, header, &payload);
}

fn push_xy_record(buf: &mut Vec<u8>, pts: &[(i32, i32)]) {
    let mut payload = Vec::with_capacity(pts.len() * 8);
    for &(x, y) in pts {
        payload.extend_from_slice(&x.to_be_bytes());
        payload.extend_from_slice(&y.to_be_bytes());
    }
    push_record(buf, REC_XY, &payload);
}

/// Write a `LayoutLibrary` into a spec-compliant big-endian GDSII v6.0 binary stream.
/// User unit = 1 um (1e-3 user units per DB unit), DB unit = 1 nm (`1e-9` m).
pub fn write_gdsii(lib: &LayoutLibrary) -> Vec<u8> {
    let mut out = Vec::with_capacity(4096);
    // Deterministic timestamp (2026-01-01 00:00:00) for reproducible SHA-256 tape-out hashes
    let ts: [i16; 12] = [2026, 1, 1, 0, 0, 0, 2026, 1, 1, 0, 0, 0];

    push_i16_record(&mut out, REC_HEADER, &[600]);
    push_i16_record(&mut out, REC_BGNLIB, &ts);
    push_string_record(&mut out, REC_LIBNAME, &lib.name);

    let mut units_payload = [0u8; 16];
    units_payload[..8].copy_from_slice(&f64_to_ibm_real8(1.0e-3)); // 1 nm = 0.001 um
    units_payload[8..].copy_from_slice(&f64_to_ibm_real8(1.0e-9)); // 1 DB unit = 1 nm
    push_record(&mut out, REC_UNITS, &units_payload);

    for cell in &lib.cells {
        push_i16_record(&mut out, REC_BGNSTR, &ts);
        push_string_record(&mut out, REC_STRNAME, &cell.name);

        for lr in &cell.rects {
            let (layer, dt) = lr.layer.gds_pair();
            let r = lr.rect;
            push_record(&mut out, REC_BOUNDARY, &[]);
            push_i16_record(&mut out, REC_LAYER, &[layer]);
            push_i16_record(&mut out, REC_DATATYPE, &[dt]);
            push_xy_record(
                &mut out,
                &[
                    (r.x0, r.y0),
                    (r.x1, r.y0),
                    (r.x1, r.y1),
                    (r.x0, r.y1),
                    (r.x0, r.y0),
                ],
            );
            push_record(&mut out, REC_ENDEL, &[]);
        }

        for cref in &cell.refs {
            push_record(&mut out, REC_SREF, &[]);
            push_string_record(&mut out, REC_SNAME, &cref.cell_name);
            if cref.strans != 0 || cref.angle_mdeg != 0 {
                push_record(&mut out, REC_STRANS, &cref.strans.to_be_bytes());
                if cref.angle_mdeg != 0 {
                    let ang = f64_to_ibm_real8(cref.angle_mdeg as f64 / 1_000.0);
                    push_record(&mut out, REC_ANGLE, &ang);
                }
            }
            push_xy_record(&mut out, &[(cref.origin_x_nm, cref.origin_y_nm)]);
            push_record(&mut out, REC_ENDEL, &[]);
        }

        for aref in &cell.arefs {
            push_record(&mut out, REC_AREF, &[]);
            push_string_record(&mut out, REC_SNAME, &aref.cell_name);
            if aref.strans != 0 || aref.angle_mdeg != 0 {
                push_record(&mut out, REC_STRANS, &aref.strans.to_be_bytes());
                if aref.angle_mdeg != 0 {
                    let ang = f64_to_ibm_real8(aref.angle_mdeg as f64 / 1_000.0);
                    push_record(&mut out, REC_ANGLE, &ang);
                }
            }
            push_i16_record(&mut out, REC_COLROW, &[aref.cols, aref.rows]);
            let p0 = (aref.origin_x_nm, aref.origin_y_nm);
            let p1 = (
                aref.origin_x_nm + i32::from(aref.cols) * aref.col_step_x_nm,
                aref.origin_y_nm + i32::from(aref.cols) * aref.col_step_y_nm,
            );
            let p2 = (
                aref.origin_x_nm + i32::from(aref.rows) * aref.row_step_x_nm,
                aref.origin_y_nm + i32::from(aref.rows) * aref.row_step_y_nm,
            );
            push_xy_record(&mut out, &[p0, p1, p2]);
            push_record(&mut out, REC_ENDEL, &[]);
        }

        for lbl in &cell.labels {
            let (layer, dt) = lbl.layer.gds_pair();
            push_record(&mut out, REC_TEXT, &[]);
            push_i16_record(&mut out, REC_LAYER, &[layer]);
            push_i16_record(&mut out, REC_TEXTTYPE, &[dt]);
            push_xy_record(&mut out, &[(lbl.x_nm, lbl.y_nm)]);
            push_string_record(&mut out, REC_STRING, &lbl.text);
            push_record(&mut out, REC_ENDEL, &[]);
        }

        push_record(&mut out, REC_ENDSTR, &[]);
    }

    push_record(&mut out, REC_ENDLIB, &[]);
    out
}

/// Parse a GDSII v6.0 binary stream back into a `LayoutLibrary` (round-trip verifier).
pub fn read_gdsii(bytes: &[u8]) -> Result<LayoutLibrary, GdsError> {
    let mut pos = 0usize;
    let mut lib_name = String::new();
    let mut cells: Vec<LayoutCell> = Vec::new();
    let mut cur_cell: Option<LayoutCell> = None;

    enum ElemKind {
        None,
        Boundary,
        Sref,
        Aref,
        Text,
    }
    let mut elem = ElemKind::None;
    let mut cur_layer: i16 = 0;
    let mut cur_dt: i16 = 0;
    let mut cur_sname = String::new();
    let mut cur_text = String::new();
    let mut cur_xy: Vec<(i32, i32)> = Vec::new();
    let mut cur_strans: u16 = 0;
    let mut cur_angle_mdeg: i32 = 0;
    let mut cur_cols: i16 = 0;
    let mut cur_rows: i16 = 0;
    let mut saw_endlib = false;

    while pos < bytes.len() {
        if pos + 4 > bytes.len() {
            return Err(GdsError {
                message: "truncated GDSII record header".into(),
            });
        }
        let rec_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if rec_len < 4 || pos + rec_len > bytes.len() {
            return Err(GdsError {
                message: format!("invalid GDSII record length {rec_len} at byte {pos}"),
            });
        }
        let tag = [bytes[pos + 2], bytes[pos + 3]];
        let payload = &bytes[pos + 4..pos + rec_len];
        pos += rec_len;

        let parse_str = |p: &[u8]| -> String {
            let trimmed = p.strip_suffix(&[0]).unwrap_or(p);
            String::from_utf8_lossy(trimmed).to_string()
        };

        match tag {
            REC_HEADER | REC_BGNLIB | REC_UNITS => {}
            REC_LIBNAME => lib_name = parse_str(payload),
            REC_BGNSTR => cur_cell = Some(LayoutCell::new("")),
            REC_STRNAME => {
                if let Some(c) = cur_cell.as_mut() {
                    c.name = parse_str(payload);
                }
            }
            REC_BOUNDARY => {
                elem = ElemKind::Boundary;
                cur_xy.clear();
            }
            REC_SREF => {
                elem = ElemKind::Sref;
                cur_sname.clear();
                cur_xy.clear();
                cur_strans = 0;
                cur_angle_mdeg = 0;
            }
            REC_AREF => {
                elem = ElemKind::Aref;
                cur_sname.clear();
                cur_xy.clear();
                cur_strans = 0;
                cur_angle_mdeg = 0;
                cur_cols = 0;
                cur_rows = 0;
            }
            REC_TEXT => {
                elem = ElemKind::Text;
                cur_text.clear();
                cur_xy.clear();
            }
            REC_STRANS if payload.len() == 2 => {
                cur_strans = u16::from_be_bytes([payload[0], payload[1]]);
            }
            REC_ANGLE if payload.len() == 8 => {
                let mut b = [0u8; 8];
                b.copy_from_slice(payload);
                let deg = ibm_real8_to_f64(b);
                if !deg.is_finite() {
                    return Err(GdsError {
                        message: "GDSII ANGLE record is non-finite".into(),
                    });
                }
                cur_angle_mdeg = (deg * 1_000.0).round() as i32;
            }
            REC_COLROW if payload.len() == 4 => {
                cur_cols = i16::from_be_bytes([payload[0], payload[1]]);
                cur_rows = i16::from_be_bytes([payload[2], payload[3]]);
            }
            REC_LAYER if payload.len() == 2 => {
                cur_layer = i16::from_be_bytes([payload[0], payload[1]]);
            }
            REC_DATATYPE | REC_TEXTTYPE if payload.len() == 2 => {
                cur_dt = i16::from_be_bytes([payload[0], payload[1]]);
            }
            REC_SNAME => cur_sname = parse_str(payload),
            REC_STRING => cur_text = parse_str(payload),
            REC_XY if payload.len().is_multiple_of(8) => {
                cur_xy.clear();
                for chunk in payload.as_chunks::<8>().0 {
                    let x = i32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    let y = i32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                    cur_xy.push((x, y));
                }
            }
            REC_ENDEL => {
                if let Some(c) = cur_cell.as_mut() {
                    match elem {
                        ElemKind::Boundary => {
                            if cur_xy.len() >= 4 {
                                let mut x0 = i32::MAX;
                                let mut y0 = i32::MAX;
                                let mut x1 = i32::MIN;
                                let mut y1 = i32::MIN;
                                for &(x, y) in &cur_xy {
                                    x0 = x0.min(x);
                                    y0 = y0.min(y);
                                    x1 = x1.max(x);
                                    y1 = y1.max(y);
                                }
                                if let Some(layer) = Sky130Layer::from_gds_pair(cur_layer, cur_dt) {
                                    let _ = RectNm::new(x0, y0, x1, y1);
                                    c.add_rect(layer, x0, y0, x1, y1);
                                }
                            }
                        }
                        ElemKind::Sref => {
                            if cur_sname.is_empty() {
                                return Err(GdsError {
                                    message: "GDSII SREF missing SNAME".into(),
                                });
                            }
                            if let Some(&(ox, oy)) = cur_xy.first() {
                                c.add_ref_transformed(
                                    cur_sname.clone(),
                                    ox,
                                    oy,
                                    cur_strans,
                                    cur_angle_mdeg,
                                );
                            } else {
                                return Err(GdsError {
                                    message: "GDSII SREF missing XY origin".into(),
                                });
                            }
                        }
                        ElemKind::Aref => {
                            if cur_sname.is_empty() {
                                return Err(GdsError {
                                    message: "GDSII AREF missing SNAME".into(),
                                });
                            }
                            if cur_cols <= 0 || cur_rows <= 0 {
                                return Err(GdsError {
                                    message: format!(
                                        "GDSII AREF invalid COLROW {cur_cols}x{cur_rows}"
                                    ),
                                });
                            }
                            if cur_xy.len() < 3 {
                                return Err(GdsError {
                                    message: format!(
                                        "GDSII AREF requires 3 XY points, got {}",
                                        cur_xy.len()
                                    ),
                                });
                            }
                            let (ox, oy) = cur_xy[0];
                            let (cx_end, cy_end) = cur_xy[1];
                            let (rx_end, ry_end) = cur_xy[2];
                            let cols_i = i32::from(cur_cols);
                            let rows_i = i32::from(cur_rows);
                            c.add_aref(ArrayRef {
                                cell_name: cur_sname.clone(),
                                origin_x_nm: ox,
                                origin_y_nm: oy,
                                cols: cur_cols,
                                rows: cur_rows,
                                col_step_x_nm: (cx_end - ox) / cols_i,
                                col_step_y_nm: (cy_end - oy) / cols_i,
                                row_step_x_nm: (rx_end - ox) / rows_i,
                                row_step_y_nm: (ry_end - oy) / rows_i,
                                strans: cur_strans,
                                angle_mdeg: cur_angle_mdeg,
                            });
                        }
                        ElemKind::Text => {
                            if let (Some(&(tx, ty)), Some(layer)) = (
                                cur_xy.first(),
                                Sky130Layer::from_gds_pair(cur_layer, cur_dt),
                            ) {
                                c.add_label(layer, tx, ty, cur_text.clone());
                            }
                        }
                        ElemKind::None => {}
                    }
                }
                elem = ElemKind::None;
            }
            REC_ENDSTR => {
                if let Some(c) = cur_cell.take() {
                    cells.push(c);
                }
            }
            REC_ENDLIB => {
                saw_endlib = true;
                break;
            }
            _ => {}
        }
    }

    if !saw_endlib {
        return Err(GdsError {
            message: "GDSII stream missing ENDLIB terminator".into(),
        });
    }

    Ok(LayoutLibrary {
        name: lib_name,
        cells,
    })
}

/// Pure-Rust FIPS 180-4 SHA-256 hex digest (zero external crate dependencies).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0x00);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let deltas = [a, b, c, d, e, f, g, hh];
        for i in 0..8 {
            h[i] = h[i].wrapping_add(deltas[i]);
        }
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

/// Complete SHA-256 sealed silicon tape-out bundle (`.gds` + post-layout `.spice` + signoff).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FabricationBundle {
    pub top_cell: String,
    pub signoff_pass: bool,
    pub drc: DrcReport,
    pub lvs: LvsReport,
    pub rcx: RcxReport,
    pub spice_netlist: String,
    pub spice_sha256: String,
    pub gdsii_bytes: Vec<u8>,
    pub gdsii_sha256: String,
}

/// Run the full physical signoff pipeline (Flatten -> DRC -> Extract -> RCX -> SPICE -> LVS -> GDSII).
pub fn build_fabrication_bundle(
    lib: &LayoutLibrary,
    top_cell: &str,
    golden_schematic: &LvsSchematic,
) -> Result<FabricationBundle, String> {
    let flat = lib.flatten(top_cell)?;
    let drc = run_drc(&flat);
    let extracted = extract_layout_netlist(&flat);
    let rcx = extract_rcx(&extracted);
    let lvs = run_lvs(golden_schematic, &extracted, LvsOptions::default());
    let spice_netlist = export_extracted_spice(&extracted, &rcx, &golden_schematic.ports);
    let gdsii_bytes = write_gdsii(lib);

    let spice_sha256 = sha256_hex(spice_netlist.as_bytes());
    let gdsii_sha256 = sha256_hex(&gdsii_bytes);
    let signoff_pass = drc.clean && lvs.clean;

    Ok(FabricationBundle {
        top_cell: top_cell.to_string(),
        signoff_pass,
        drc,
        lvs,
        rcx,
        spice_netlist,
        spice_sha256,
        gdsii_bytes,
        gdsii_sha256,
    })
}
