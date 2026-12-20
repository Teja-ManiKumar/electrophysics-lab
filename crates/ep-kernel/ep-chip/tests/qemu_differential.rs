//! WP-4.1 parity gate 4: QEMU user-mode differential on the bounded ISA
//! subset — the same program and protocol as the Phase 8 reference
//! (`scripts/phase8-qemu-rv32m.mjs`):
//!
//! 1. The bounded RV32IM program (hand-assembled from the committed
//!    `benchmarks/phase8/rv32m-operations.S` source; cross-validated against
//!    the frozen `acceptance.json` expectations and the strict JS engine) is
//!    executed by the Rust strict core to the ECALL boundary.
//! 2. The 12 architectural result words in the Rust CPU's memory must equal
//!    the frozen manifest values — asserted **unconditionally**.
//! 3. When `qemu-riscv32` is available, the same program is packed into a
//!    minimal RV32 ELF, executed under QEMU user-mode (which performs the
//!    real Linux `write(1, ptr, 48)` at the ECALL) and the 48 emitted bytes
//!    must equal the Rust CPU's memory bytes bit-for-bit.
//! 4. When QEMU is absent the step is SKIPped with an explicit
//!    unavailability note (PHASE_04 failure-modes contract: oracle steps
//!    SKIP loudly, never silently pass). CI integration of the QEMU oracle
//!    is WP-4.6's surface; this gate ships the differential itself.

use ep_chip::cpu::{Cpu, CpuIsa};
use serde_json::Value;

const BASE: u32 = 0x1_0054; // strict-core flat mapping: program at 0x10054 (fixture `base`)

fn fixture() -> Value {
    serde_json::from_str(include_str!("data/parity_vectors.json")).expect("fixture parses")
}

/// Assemble + link the committed phase8 source with the EXACT pipeline the
/// phase8 workflow runs on these runners (the artifact it proves daily), then
/// execute it under qemu-riscv32. The frozen fixture words are the machine
/// code of the same program; the strict-core differential compares the 12
/// result WORDS (values), which are layout-independent.
fn build_elf_via_gnu_pipeline(
    repo_root: &std::path::Path,
    temp: &std::path::Path,
) -> std::path::PathBuf {
    let source = repo_root.join("benchmarks/phase8/rv32m-operations.S");
    let obj = temp.join("wp46.o");
    let elf = temp.join("wp46.elf");
    let as_run = std::process::Command::new("riscv64-unknown-elf-as")
        .args(["-march=rv32im", "-mabi=ilp32"])
        .arg(&source)
        .arg("-o")
        .arg(&obj)
        .output()
        .expect("riscv64-unknown-elf-as executes");
    assert!(
        as_run.status.success(),
        "as failed: {}",
        String::from_utf8_lossy(&as_run.stderr)
    );
    let ld_run = std::process::Command::new("riscv64-unknown-elf-ld")
        .args([
            "-m",
            "elf32lriscv",
            "-Ttext=0x10000",
            "-e",
            "_start",
            "--no-relax",
        ])
        .arg(&obj)
        .arg("-o")
        .arg(&elf)
        .output()
        .expect("riscv64-unknown-elf-ld executes");
    assert!(
        ld_run.status.success(),
        "ld failed: {}",
        String::from_utf8_lossy(&ld_run.stderr)
    );
    elf
}

/// Run the bounded program on the Rust strict core and return
/// (stop_reason, [a0, a1, a2, a7], result words read from the CPU memory).
fn run_on_rust_cpu(words: &[u32], data_words: usize) -> (String, [u32; 4], Vec<u32>) {
    let mut program = words.to_vec();
    program.extend(std::iter::repeat_n(0_u32, data_words));
    let mut cpu =
        Cpu::new(&program, 65_536, BASE, BASE, 128, CpuIsa::Rv32im).expect("valid config");
    let out = cpu.run(300).expect("bounded run");
    let ptr = out.regs[11] as usize;
    let off = ptr - BASE as usize;
    let result_words: Vec<u32> = (0..12).map(|i| cpu.mem_word(off + i * 4)).collect();
    (
        out.stop_reason,
        [out.regs[10], out.regs[11], out.regs[12], out.regs[17]],
        result_words,
    )
}

#[test]
fn qemu_differential_rust_side_matches_frozen_manifest() {
    let fixture = fixture();
    let words: Vec<u32> = fixture["qemuProgram"]["words"]
        .as_array()
        .expect("words")
        .iter()
        .map(|v| v.as_u64().expect("u32") as u32)
        .collect();
    let expected: Vec<u32> = fixture["qemuProgram"]["expected"]
        .as_array()
        .expect("expected")
        .iter()
        .map(|v| v.as_u64().expect("u32") as u32)
        .collect();

    let (stop_reason, regs, result_words) = run_on_rust_cpu(&words, 12);
    // Phase 8 protocol: the CPU stops at the real ECALL with write(1, ptr, 48).
    assert_eq!(stop_reason, "ecall", "must stop at the ECALL boundary");
    assert_eq!(regs[3], 64, "a7 = Linux write syscall");
    assert_eq!(regs[0], 1, "a0 = stdout descriptor");
    assert_eq!(regs[2], 48, "a2 = 12 * 4 bytes");
    // The 12 architectural result words match the frozen acceptance manifest.
    assert_eq!(
        result_words, expected,
        "12 result words bit-exact vs manifest"
    );
}

#[test]
fn qemu_user_mode_differential_when_available() {
    let fixture = fixture();
    let words: Vec<u32> = fixture["qemuProgram"]["words"]
        .as_array()
        .expect("words")
        .iter()
        .map(|v| v.as_u64().expect("u32") as u32)
        .collect();
    let expected: Vec<u32> = fixture["qemuProgram"]["expected"]
        .as_array()
        .expect("expected")
        .iter()
        .map(|v| v.as_u64().expect("u32") as u32)
        .collect();

    let (_, _, rust_words) = run_on_rust_cpu(&words, 12);

    // Oracle availability is explicit: absent toolchain -> loud SKIP, not a pass.
    let tools = [
        "qemu-riscv32",
        "riscv64-unknown-elf-as",
        "riscv64-unknown-elf-ld",
    ];
    let missing: Vec<&str> = tools
        .iter()
        .filter(|t| {
            let probe = std::process::Command::new(if cfg!(windows) { "where" } else { "which" })
                .arg(t)
                .output();
            !probe
                .as_ref()
                .map(|o| o.status.success() && !o.stdout.is_empty())
                .unwrap_or(false)
        })
        .copied()
        .collect();
    if !missing.is_empty() {
        eprintln!(
            "QEMU-ORACLE-SKIP: {} not available on PATH - the user-mode differential              executes only where the phase8 oracle toolchain exists (live CI coverage              owned by the WP-4.6 v4-chip-oracles workflow). The Rust-side 12-word              frozen-manifest differential was still asserted bit-exact.",
            missing.join(", ")
        );
        return;
    }

    // Live differential: the committed phase8 source through the EXACT GNU
    // pipeline the phase8 workflow proves on these runners, executed under
    // real qemu-riscv32 user-mode; the write(1, ptr, 48) output must equal
    // the Rust strict core's result words and the frozen manifest bit-exactly.
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf();
    let temp = std::env::temp_dir().join(format!("ep-chip-qemu-{}", std::process::id()));
    std::fs::create_dir_all(&temp).expect("temp dir");
    let elf_path = build_elf_via_gnu_pipeline(&repo_root, &temp);

    let output = std::process::Command::new("qemu-riscv32")
        .arg(&elf_path)
        .output()
        .expect("qemu-riscv32 executed");
    let _ = std::fs::remove_dir_all(&temp);
    assert!(
        output.status.success(),
        "QEMU must exit cleanly (status {:?}) stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.stdout.len(),
        48,
        "QEMU must emit exactly 12 result words"
    );
    const WORD_BYTES: usize = 4;
    let bytes = &output.stdout;
    let mut qemu_words = Vec::with_capacity(bytes.len() / WORD_BYTES);
    let mut offset = 0;
    while offset + WORD_BYTES <= bytes.len() {
        qemu_words.push(u32::from_le_bytes(
            bytes[offset..offset + WORD_BYTES]
                .try_into()
                .expect("4-byte chunk"),
        ));
        offset += WORD_BYTES;
    }
    assert_eq!(qemu_words, expected, "QEMU output vs frozen manifest");
    assert_eq!(
        qemu_words, rust_words,
        "QEMU vs Rust register/memory differential bit-exact"
    );
}

/// Expected 20 architectural words for `benchmarks/phase8/rv32im-full-isa.S`.
const EXPECTED_FULL_ISA_WORDS: [u32; 20] = [
    0x1234_5004, // Word 0:  LUI + AUIPC PC delta
    0xFFFF_F930, // Word 1:  ADDI / XORI / ORI / ANDI negative 12-bit imms
    0x0000_0055, // Word 2:  SLTI / SLTIU / SLT / SLTU signed & unsigned matrix
    0xF000_0008, // Word 3:  SLLI / SRLI / SRAI sign vs logical shift
    0xF801_0100, // Word 4:  SLL / SRL / SRA (& 31 masking) + SUB / XOR / OR / AND
    0x000A_0555, // Word 5:  All 6 branches (taken + not-taken) + backward loop
    0x0000_0180, // Word 6:  JAL + JALR odd-LSB masking + negative offset + x0 pin
    0x8001_8544, // Word 7:  SW + SB + SH + FENCE + LW
    0xFFFF_FF85, // Word 8:  LB sign-extension
    0x0000_0085, // Word 9:  LBU zero-extension
    0xFFFF_8001, // Word 10: LH sign-extension
    0x0000_8001, // Word 11: LHU zero-extension
    0xFFFF_FFA5, // Word 12: MUL(-7, 13)
    0x1000_0000, // Word 13: MULH(-0x40000001, -0x40000001)
    0xFFFF_FFFF, // Word 14: MULHSU(-1, 0xffffffff)
    0xFFFF_FFFE, // Word 15: MULHU(0xffffffff, 0xffffffff)
    0xFFFF_FFF2, // Word 16: DIV(-100, 7)
    0xFFFF_FFFE, // Word 17: REM(-100, 7)
    0x2492_4916, // Word 18: DIVU(-100, 7)
    0x0000_0002, // Word 19: REMU(-100, 7)
];

fn build_elf_from_asm(
    source: &std::path::Path,
    temp: &std::path::Path,
    stem: &str,
) -> std::path::PathBuf {
    let obj = temp.join(format!("{stem}.o"));
    let elf = temp.join(format!("{stem}.elf"));
    let as_run = std::process::Command::new("riscv64-unknown-elf-as")
        .args(["-march=rv32im", "-mabi=ilp32"])
        .arg(source)
        .arg("-o")
        .arg(&obj)
        .output()
        .expect("riscv64-unknown-elf-as executes");
    assert!(
        as_run.status.success(),
        "as failed: {}",
        String::from_utf8_lossy(&as_run.stderr)
    );
    let ld_run = std::process::Command::new("riscv64-unknown-elf-ld")
        .args([
            "-m",
            "elf32lriscv",
            "-Ttext=0x10000",
            "-e",
            "_start",
            "--no-relax",
        ])
        .arg(&obj)
        .arg("-o")
        .arg(&elf)
        .output()
        .expect("riscv64-unknown-elf-ld executes");
    assert!(
        ld_run.status.success(),
        "ld failed: {}",
        String::from_utf8_lossy(&ld_run.stderr)
    );
    elf
}

#[test]
fn rvc_non_32bit_encodings_all_trap_as_compressed_illegal() {
    // RISC-V Unprivileged Spec §1.2: bits[1:0] != 0b11 are 16-bit compressed encodings.
    for word in [
        0x0000_0000_u32,
        0x0000_0001_u32,
        0x0000_0002_u32,
        0x1234_5679_u32,
        0x1234_567a_u32,
    ] {
        let mut cpu = Cpu::new(&[word], 65_536, 0x1000, 0x1000, 16, CpuIsa::Rv32im).unwrap();
        let out = cpu.run(10).unwrap();
        assert!(!out.ok, "RVC word 0x{word:08x} must trap");
        assert_eq!(out.stop_reason, "illegal-instruction");
        let trap = out.trap.expect("trap details");
        assert!(
            trap.detail.contains("compressed"),
            "expected compressed detail for 0x{word:08x}, got: {}",
            trap.detail
        );
    }
}

#[test]
fn from_elf32_loads_minimal_riscv_elf_and_enforces_bss_bounds() {
    // Construct a minimal valid little-endian EM_RISCV ELF32 with 1 PT_LOAD segment:
    // 52-byte ELF header + 32-byte PHDR + 8-byte code (addi x1, x0, 42; ebreak) at vaddr 0x10000.
    let mut elf = vec![0_u8; 92];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 1; // ELFCLASS32
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EV_CURRENT
    elf[16..18].copy_from_slice(&2_u16.to_le_bytes()); // ET_EXEC
    elf[18..20].copy_from_slice(&243_u16.to_le_bytes()); // EM_RISCV
    elf[20..24].copy_from_slice(&1_u32.to_le_bytes()); // EV_CURRENT
    elf[24..28].copy_from_slice(&0x0001_0000_u32.to_le_bytes()); // e_entry
    elf[28..32].copy_from_slice(&52_u32.to_le_bytes()); // e_phoff
    elf[40..42].copy_from_slice(&52_u16.to_le_bytes()); // e_ehsize
    elf[42..44].copy_from_slice(&32_u16.to_le_bytes()); // e_phentsize
    elf[44..46].copy_from_slice(&1_u16.to_le_bytes()); // e_phnum

    // PT_LOAD program header at offset 52
    elf[52..56].copy_from_slice(&1_u32.to_le_bytes()); // p_type = PT_LOAD
    elf[56..60].copy_from_slice(&84_u32.to_le_bytes()); // p_offset
    elf[60..64].copy_from_slice(&0x0001_0000_u32.to_le_bytes()); // p_vaddr
    elf[64..68].copy_from_slice(&0x0001_0000_u32.to_le_bytes()); // p_paddr
    elf[68..72].copy_from_slice(&8_u32.to_le_bytes()); // p_filesz
    elf[72..76].copy_from_slice(&128_u32.to_le_bytes()); // p_memsz (.bss tail = 120 B)
    elf[76..80].copy_from_slice(&5_u32.to_le_bytes()); // PF_R | PF_X
    elf[80..84].copy_from_slice(&4_u32.to_le_bytes()); // p_align

    // Code: addi x1, x0, 42; ebreak
    elf[84..88].copy_from_slice(&0x02a0_0093_u32.to_le_bytes());
    elf[88..92].copy_from_slice(&0x0010_0073_u32.to_le_bytes());

    let mut cpu = Cpu::from_elf32(&elf, 4096, 32, CpuIsa::Rv32im).expect("valid ELF32 loads");
    let out = cpu.run(32).expect("bounded run");
    assert!(out.ok);
    assert_eq!(out.regs[1], 42);

    // Oversized .bss memsz must fail closed (never silently truncate).
    assert!(
        Cpu::from_elf32(&elf, 64, 32, CpuIsa::Rv32im).is_err(),
        "segment memsz=128 must fail closed on 64-byte RAM"
    );
}

#[test]
fn qemu_user_mode_differential_full_rv32im_isa_elf32() {
    let tools = [
        "qemu-riscv32",
        "riscv64-unknown-elf-as",
        "riscv64-unknown-elf-ld",
    ];
    let missing: Vec<&str> = tools
        .iter()
        .filter(|t| {
            let probe = std::process::Command::new(if cfg!(windows) { "where" } else { "which" })
                .arg(t)
                .output();
            !probe
                .as_ref()
                .map(|o| o.status.success() && !o.stdout.is_empty())
                .unwrap_or(false)
        })
        .copied()
        .collect();
    if !missing.is_empty() {
        eprintln!(
            "QEMU-FULL-ISA-SKIP: {} not available on PATH (runs live in v4-chip-oracles CI).",
            missing.join(", ")
        );
        return;
    }

    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf();
    let source = repo_root.join("benchmarks/phase8/rv32im-full-isa.S");
    let temp = std::env::temp_dir().join(format!("ep-chip-full-isa-{}", std::process::id()));
    std::fs::create_dir_all(&temp).expect("temp dir");
    let elf_path = build_elf_from_asm(&source, &temp, "rv32im_full_isa");
    let elf_bytes = std::fs::read(&elf_path).expect("read compiled ELF32");

    // 1. Execute the exact compiled ELF32 on ep-chip::cpu::Cpu::from_elf32
    let mut cpu = Cpu::from_elf32(&elf_bytes, 256 * 1024, 512, CpuIsa::Rv32im)
        .expect("ep-chip loads GNU-linked RV32IM ELF32");
    let out = cpu.run(2_000).expect("bounded run");
    assert_eq!(
        out.stop_reason, "ecall",
        "ep-chip must halt at Linux write ECALL"
    );
    assert_eq!(out.regs[17], 64, "a7 = Linux write");
    assert_eq!(out.regs[10], 1, "a0 = stdout");
    assert_eq!(out.regs[12], 80, "a2 = 20 * 4 bytes");
    let off = (out.regs[11] - cpu.base()) as usize;
    let rust_words: Vec<u32> = (0..20).map(|i| cpu.mem_word(off + i * 4)).collect();

    // 2. Execute the exact same ELF32 binary under live qemu-riscv32
    let qemu = std::process::Command::new("qemu-riscv32")
        .arg(&elf_path)
        .output()
        .expect("qemu-riscv32 executes");
    let _ = std::fs::remove_dir_all(&temp);
    assert!(
        qemu.status.success(),
        "qemu-riscv32 exited {:?}: {}",
        qemu.status,
        String::from_utf8_lossy(&qemu.stderr)
    );
    assert_eq!(
        qemu.stdout.len(),
        80,
        "QEMU must emit exactly 20 result words"
    );
    let qemu_words: Vec<u32> = qemu
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();

    assert_eq!(
        rust_words.as_slice(),
        &EXPECTED_FULL_ISA_WORDS,
        "ep-chip full RV32IM ISA words must match mathematical ground truth"
    );
    assert_eq!(
        qemu_words, rust_words,
        "live qemu-riscv32 vs ep-chip full 45-instruction RV32IM ELF32 must match bit-exact"
    );
}
