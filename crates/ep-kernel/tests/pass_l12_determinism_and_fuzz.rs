//! Pass L12 (`TODO 7.2.1` & `TODO 7.2.2`):
//! 1. Native cross-domain 5-lab determinism & sealed manifest bit-exact SHA-256 verification
//!    (paired with `tests/pass-l12-native-wasm-determinism.test.mjs` for live `wasm32` parity).
//! 2. Negative-control & deterministic fuzzing audit on all 8 Rust untrusted input parsers
//!    (SPICE, Verilog, ELF32, Intel HEX, PCB S-expr/STEP, GDSII, OpenQASM, JSON live payloads)
//!    guaranteeing zero panics (`catch_unwind`) and fail-closed error handling.

use ep_avr::parse_intel_hex;
use ep_chip::gdsii::read_gdsii;
use ep_circuit::spice_io::parse_spice;
use ep_core::parse_elf32;
use ep_kernel::dispatch_mixed_binary;
use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use ep_kernel::rtl_to_gds::compile_rtl_to_gds;
use ep_pcb::{
    parse_kicad_pcb, parse_kicad_pcb_assembly, parse_kicad_sch, parse_step_sandboxed, PcbStackup,
};
use ep_quantum::qasm::parse_qasm;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn normalize_raw_dispatch_json(raw: &str, backend: &str) -> String {
    let s = raw
        .replace(
            &format!("\"backend\":\"{backend}\""),
            "\"backend\":\"parity\"",
        )
        .replace(&format!("ep-kernel/{backend}"), "ep-kernel/parity");
    let needle = "\"frameId\":";
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos + needle.len()]);
        let after = &rest[pos + needle.len()..];
        let digits_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 {
            out.push('0');
            rest = &after[digits_len..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root")
        .to_path_buf()
}

struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = (self.next_u64() as usize) % (max_len + 1);
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push((self.next_u64() & 0xFF) as u8);
        }
        out
    }

    fn next_ascii(&mut self, alphabet: &[u8], max_len: usize) -> String {
        let len = (self.next_u64() as usize) % (max_len + 1);
        let mut out = String::with_capacity(len);
        for _ in 0..len {
            let idx = (self.next_u64() as usize) % alphabet.len();
            out.push(alphabet[idx] as char);
        }
        out
    }
}

#[test]
fn todo_7_2_1_native_cross_domain_determinism_matches_sealed_manifest() {
    let manifest_path = repo_root()
        .join("benchmarks")
        .join("evidence")
        .join("pass-l12-native-wasm-manifest.json");
    let raw_manifest = std::fs::read_to_string(&manifest_path)
        .expect("read benchmarks/evidence/pass-l12-native-wasm-manifest.json");
    let manifest: Value = serde_json::from_str(&raw_manifest).expect("parse manifest JSON");

    assert_eq!(
        manifest["protocolVersion"].as_str(),
        Some(KERNEL_PROTOCOL_VERSION)
    );
    let cases = manifest["cases"].as_array().expect("manifest.cases array");
    assert_eq!(cases.len(), 10, "expected 10 cases across all 5 labs");

    for case in cases {
        let id = case["id"].as_str().expect("case id");
        let req_str = case["request"].to_string();
        let expected_sha = case["canonicalSha256"].as_str().expect("canonicalSha256");
        let expected_bytes = case["canonicalBytes"].as_u64().expect("canonicalBytes") as usize;

        let raw_1 = dispatch_json(&req_str, "parity");
        let raw_2 = dispatch_json(&req_str, "parity");
        let canonical = normalize_raw_dispatch_json(&raw_1, "parity");
        let canonical_2 = normalize_raw_dispatch_json(&raw_2, "parity");
        assert_eq!(
            canonical, canonical_2,
            "native determinism broken on case {id}"
        );

        let v1: Value = serde_json::from_str(&canonical).expect("valid response JSON");
        assert_eq!(v1["admitted"], true, "case {id} must admit");
        assert_eq!(
            canonical.len(),
            expected_bytes,
            "byte length drifted on case {id}"
        );
        assert_eq!(
            sha256_hex(canonical.as_bytes()),
            expected_sha,
            "native SHA-256 drifted from sealed manifest on case {id}"
        );
    }

    let epwf = &manifest["epwfBinary"];
    let epwf_req = epwf["request"].to_string();
    let bin1 = dispatch_mixed_binary(&epwf_req).expect("native EPWF binary");
    let bin2 = dispatch_mixed_binary(&epwf_req).expect("native EPWF binary repeat");
    assert_eq!(bin1, bin2, "native EPWF binary non-deterministic");
    assert_eq!(bin1.len() as u64, epwf["byteLen"].as_u64().unwrap());
    assert_eq!(
        sha256_hex(&bin1),
        epwf["sha256"].as_str().unwrap(),
        "native EPWF binary SHA-256 drifted from manifest"
    );
}

#[test]
fn todo_7_2_2_all_untrusted_parsers_fail_closed_with_zero_panics() {
    let mut rng = XorShift64(0x5EED_0722_CAFE_BABEu64);
    let stackup = PcbStackup::fr4_4layer_1oz();

    // 1. SPICE parser negative controls + fuzz
    let hostile_spice = [
        "",
        "   \n\t  ",
        "* comment only\n.end",
        "R1 n1 n2 NaN\n.end",
        "R1 n1 n2 -100\n.end",
        "V1 n1 0 inf\n.end",
        "X1 a b missing_subckt\n.end",
        ".subckt loop a\nX1 a loop\n.ends\nX0 1 loop\n.end",
        "M1 d g s b unknown_model W=0 L=0\n.end",
        "C1 1 2 1e999999\n.end",
        "\0\x01\x02\x7F",
    ];
    for sample in hostile_spice {
        let res = catch_unwind(AssertUnwindSafe(|| parse_spice(sample)));
        assert!(
            res.is_ok(),
            "parse_spice panicked on hostile sample: {sample:?}"
        );
        if sample.contains("NaN")
            || sample.contains("-100")
            || sample.contains("inf")
            || sample.contains("missing_subckt")
            || sample.contains("W=0")
            || sample.contains("1e999999")
        {
            assert!(
                res.unwrap().is_err(),
                "parse_spice must fail closed on {sample:?}"
            );
        }
    }
    let spice_alpha = b"RVCLMDQX.0123456789+-eE=() \n\t*_#abgn";
    for _ in 0..160 {
        let s = rng.next_ascii(spice_alpha, 180);
        assert!(
            catch_unwind(AssertUnwindSafe(|| parse_spice(&s))).is_ok(),
            "parse_spice panicked on fuzz input"
        );
    }

    // 2. Verilog RTL-to-GDS parser negative controls + fuzz
    let hostile_verilog = [
        "",
        "module ; endmodule",
        "module m(input a, output y); assign y = ; endmodule",
        "module m(input a, output y); assign y = a & (((((; endmodule",
        "module m(input a, output y); unknown_gate g1(y, a); endmodule",
        "module m(input a, output y); assign y = y; endmodule",
    ];
    for sample in hostile_verilog {
        let res = catch_unwind(AssertUnwindSafe(|| {
            compile_rtl_to_gds(sample, 1000, 1, 420, 840, 150, false)
        }));
        assert!(res.is_ok(), "compile_rtl_to_gds panicked on {sample:?}");
        assert!(
            res.unwrap().is_err(),
            "compile_rtl_to_gds must fail closed on {sample:?}"
        );
    }
    let verilog_alpha = b"module endinputoutputwireassign &|^~();,=[]01abc\n ";
    for _ in 0..80 {
        let s = rng.next_ascii(verilog_alpha, 140);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                compile_rtl_to_gds(&s, 1000, 1, 420, 840, 150, false)
            }))
            .is_ok(),
            "compile_rtl_to_gds panicked on fuzz input"
        );
    }

    // 3. ELF32 / DWARF parser negative controls + fuzz
    let mut bad_elf_trunc = [0u8; 52];
    bad_elf_trunc[..7].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 1, 1]);
    let mut bad_elf_overflow = [0u8; 64];
    bad_elf_overflow[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
    bad_elf_overflow[4] = 1;
    bad_elf_overflow[5] = 1;
    bad_elf_overflow[18] = 243;
    bad_elf_overflow[28..32].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
    bad_elf_overflow[44..46].copy_from_slice(&100u16.to_le_bytes());

    for sample in [
        &[][..],
        &[0x7F, b'E', b'L', b'F'][..],
        &bad_elf_trunc[..],
        &bad_elf_overflow[..],
    ] {
        let res = catch_unwind(AssertUnwindSafe(|| parse_elf32(sample)));
        assert!(res.is_ok(), "parse_elf32 panicked on crafted ELF");
        assert!(
            res.unwrap().is_err(),
            "parse_elf32 must fail closed on crafted ELF"
        );
    }
    for _ in 0..200 {
        let mut buf = rng.next_bytes(256);
        if buf.len() >= 4 && (rng.next_u64() & 1) == 0 {
            buf[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
        }
        assert!(
            catch_unwind(AssertUnwindSafe(|| parse_elf32(&buf))).is_ok(),
            "parse_elf32 panicked on fuzzed bytes"
        );
    }

    // 4. Intel HEX parser negative controls + fuzz
    let hostile_hex = [
        "",
        ":02000000000000\n:00000001FF\n",
        ":FF00000000\n",
        ":02000099AABB00\n",
        "NOT_A_HEX_FILE",
        ":ZZZZZZZZZZZZ",
    ];
    for sample in hostile_hex {
        let res = catch_unwind(AssertUnwindSafe(|| parse_intel_hex(sample)));
        assert!(res.is_ok(), "parse_intel_hex panicked on {sample:?}");
        assert!(
            res.unwrap().is_err(),
            "parse_intel_hex must fail closed on {sample:?}"
        );
    }
    let hex_alpha = b":0123456789ABCDEFabcdefGXYZ \r\n";
    for _ in 0..160 {
        let s = rng.next_ascii(hex_alpha, 160);
        assert!(
            catch_unwind(AssertUnwindSafe(|| parse_intel_hex(&s))).is_ok(),
            "parse_intel_hex panicked on fuzz input"
        );
    }

    // 5. KiCad PCB / Schematic S-expr & STEP parsers negative controls + fuzz
    let hostile_sexpr = [
        "",
        "((((((((((((((((((((",
        "))))))",
        "(kicad_pcb (version NaN) (segment (start a b) (end c d)))",
        "(kicad_sch (wire (pts (xy 0 0) (xy NaN inf))))",
    ];
    for sample in hostile_sexpr {
        assert!(catch_unwind(AssertUnwindSafe(|| parse_kicad_pcb(
            sample,
            "fuzz",
            stackup.clone()
        )))
        .is_ok());
        assert!(catch_unwind(AssertUnwindSafe(|| parse_kicad_pcb_assembly(
            sample, "fuzz"
        )))
        .is_ok());
        assert!(catch_unwind(AssertUnwindSafe(|| parse_kicad_sch(sample))).is_ok());
    }
    let hostile_step = [
        "",
        "ISO-10303-21;\nDATA;\n#1=CARTESIAN_POINT('',(NaN,0.,0.));\nENDSEC;\nEND-ISO-10303-21;",
        "NOT_STEP_HEADER",
    ];
    for sample in hostile_step {
        let res = catch_unwind(AssertUnwindSafe(|| parse_step_sandboxed(sample)));
        assert!(res.is_ok(), "parse_step_sandboxed panicked");
        assert!(
            res.unwrap().is_err(),
            "parse_step_sandboxed must fail closed on {sample:?}"
        );
    }
    let sexpr_alpha = b"()\" kicad_pcbschsegmentviaxystartend0123456789.-NaN\n";
    for _ in 0..140 {
        let s = rng.next_ascii(sexpr_alpha, 180);
        assert!(catch_unwind(AssertUnwindSafe(|| parse_kicad_pcb(
            &s,
            "fuzz",
            stackup.clone()
        )))
        .is_ok());
        assert!(catch_unwind(AssertUnwindSafe(|| parse_kicad_pcb_assembly(&s, "fuzz"))).is_ok());
        assert!(catch_unwind(AssertUnwindSafe(|| parse_kicad_sch(&s))).is_ok());
        assert!(catch_unwind(AssertUnwindSafe(|| parse_step_sandboxed(&s))).is_ok());
    }

    // 6. GDSII binary parser negative controls + fuzz
    let hostile_gds: [&[u8]; 4] = [
        &[],
        &[0x00, 0x02, 0x00, 0x02],
        &[0xFF, 0xFF, 0x00, 0x02, 0x00, 0x05],
        &[0x00, 0x06, 0x00, 0x02, 0x02, 0x58],
    ];
    for sample in hostile_gds {
        let res = catch_unwind(AssertUnwindSafe(|| read_gdsii(sample)));
        assert!(res.is_ok(), "read_gdsii panicked on crafted GDS");
        assert!(
            res.unwrap().is_err(),
            "read_gdsii must fail closed on crafted GDS"
        );
    }
    for _ in 0..200 {
        let buf = rng.next_bytes(256);
        assert!(
            catch_unwind(AssertUnwindSafe(|| read_gdsii(&buf))).is_ok(),
            "read_gdsii panicked on fuzzed bytes"
        );
    }

    // 7. OpenQASM parser negative controls + fuzz
    let hostile_qasm = [
        "",
        "OPENQASM 9.9;",
        "OPENQASM 2.0;\nqreg q[999999];",
        "OPENQASM 2.0;\nqreg q[2];\ncx q[0], q[0];",
        "OPENQASM 2.0;\nqreg q[2];\nrz(NaN) q[0];",
        "OPENQASM 2.0;\nqreg q[2];\nunknown_gate q[0];",
        "OPENQASM 2.0;\nqreg q[2];\nh q[99];",
    ];
    for sample in hostile_qasm {
        let res = catch_unwind(AssertUnwindSafe(|| parse_qasm(sample)));
        assert!(res.is_ok(), "parse_qasm panicked on {sample:?}");
        assert!(
            res.unwrap().is_err(),
            "parse_qasm must fail closed on {sample:?}"
        );
    }
    let qasm_alpha = b"OPENQASM2.0;qregcreg[]hcxrzmeasure->,()0123456789pi/+-*\n ";
    for _ in 0..160 {
        let s = rng.next_ascii(qasm_alpha, 160);
        assert!(
            catch_unwind(AssertUnwindSafe(|| parse_qasm(&s))).is_ok(),
            "parse_qasm panicked on fuzz input"
        );
    }

    // 8. Live JSON dispatcher negative controls + fuzz
    let hostile_json = [
        "",
        "{",
        "null",
        "[]",
        r#"{"version":"wrong","requestId":"1","workspaceId":"logic","payload":{"kind":"logicAnalyze","radix":4,"gate":"AND"}}"#,
        r#"{"version":"ep-kernel/live/1","requestId":"2","workspaceId":"logic","payload":{"kind":"noSuchKind"}}"#,
        r#"{"version":"ep-kernel/live/1","requestId":"3","workspaceId":"silicon","payload":{"kind":"thermalStep","cols":99999,"rows":99999,"dtS":0.01,"steps":1,"powerW":1.0}}"#,
        r#"{"version":"ep-kernel/live/1","requestId":"4","workspaceId":"quantum","payload":{"kind":"quantumQasm","qasm":"BAD","seed":0,"readoutFidelity":1.0}}"#,
    ];
    for sample in hostile_json {
        let res = catch_unwind(AssertUnwindSafe(|| dispatch_json(sample, "fuzz")));
        assert!(res.is_ok(), "dispatch_json panicked on {sample:?}");
        let resp: Value = serde_json::from_str(&res.unwrap()).expect("valid JSON error response");
        assert_eq!(
            resp["admitted"], false,
            "hostile JSON must be refused: {sample:?}"
        );
        assert!(
            catch_unwind(AssertUnwindSafe(|| dispatch_mixed_binary(sample))).is_ok(),
            "dispatch_mixed_binary panicked"
        );
    }
    let json_alpha = b"{}[]:,\"truefalsenull0123456789.-eEkindversionpayload\\n ";
    for _ in 0..200 {
        let s = rng.next_ascii(json_alpha, 200);
        let res = catch_unwind(AssertUnwindSafe(|| dispatch_json(&s, "fuzz")));
        assert!(res.is_ok(), "dispatch_json panicked on fuzz string");
        let resp: Value = serde_json::from_str(&res.unwrap()).expect("always returns valid JSON");
        assert_eq!(resp["admitted"], false);
    }
}
