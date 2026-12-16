//! Wave 10E (#186) — Native AVR ELF32 + DWARF Source-Level Debugger Oracle Runner.
//!
//! Loads a real `avr-gcc -g` ELF32 binary directly into `ep_avr::AvrDebugger`,
//! verifies DWARF `.debug_line` & `.symtab` parsing, breakpoints on `main`,
//! executes C-source-line stepping and a hardware SRAM watchpoint on a named C
//! global symbol, runs to `cli; sleep` halt, and prints a canonical JSON snapshot
//! compatible with `track6d-avr-oracle.mjs :: compareAvrSnapshots` against live `libsimavr`.

use ep_avr::{AvrDebugStopReason, AvrDebugger, StepStatus};
use ep_core::{build_minimal_elf32_with_dwarf, ElfArch};
use serde_json::json;
use std::env;
use std::fs;
use std::process;

const MAILBOX_ADDR: usize = 0x0400;
const MAILBOX_LEN: usize = 16;
const DDRB: usize = 0x24;
const PORTB: usize = 0x25;
const DDRC: usize = 0x27;
const PORTC: usize = 0x28;
const DDRD: usize = 0x2A;
const PORTD: usize = 0x2B;
const TCCR0A: usize = 0x44;
const TCCR0B: usize = 0x45;
const OCR0A: usize = 0x47;
const OCR0B: usize = 0x48;

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn run_elf_audit(
    elf_bytes: &[u8],
    watch_symbol: Option<&str>,
    max_cycles: u64,
) -> Result<serde_json::Value, String> {
    let mut dbg = AvrDebugger::from_elf(elf_bytes, 16_000_000)?;
    let has_main = dbg.image.resolve_symbol("main").is_some();
    let dwarf_version = dbg.image.dwarf_version;
    let line_count = dbg.image.line_table.len();
    let sym_count = dbg.image.symbols.len();

    let mut main_hit = false;
    let mut main_line: Option<u32> = None;
    let mut source_step_lines: Vec<u32> = Vec::new();
    let mut watchpoint_hit_val: Option<serde_json::Value> = None;

    if has_main {
        dbg.add_breakpoint_symbol("main")?;
        if dbg.current_location().function.as_deref() == Some("main") {
            main_hit = true;
            main_line = dbg.current_location().line;
        } else {
            let r_main = dbg.continue_until_event(50_000)?;
            if r_main.stop_reason == AvrDebugStopReason::BreakpointHit {
                main_hit = true;
                main_line = r_main.location.line;
            }
        }
        dbg.breakpoints_byte_addr.clear();

        if let Some(l) = main_line {
            source_step_lines.push(l);
        }

        if let Some(wsym) = watch_symbol {
            if dbg.image.resolve_symbol(wsym).is_some() {
                dbg.add_watchpoint_symbol("wp_target", wsym)?;
            }
        }

        for _ in 0..2 {
            let sr = dbg.step_source_line(500)?;
            if let Some(hit) = sr.watchpoint_hit {
                watchpoint_hit_val = Some(serde_json::to_value(hit).unwrap_or_default());
            }
            if let Some(l) = sr.location.line {
                source_step_lines.push(l);
            }
            if sr.stop_reason == AvrDebugStopReason::HaltedOrSleep {
                break;
            }
        }
    }

    let mut halted_cleanly = false;
    let mut halt_reason = "cycle_budget";

    while dbg.mcu.cycles < max_cycles {
        if !dbg.watchpoints.is_empty() && watchpoint_hit_val.is_none() {
            let r = dbg.continue_until_event(max_cycles - dbg.mcu.cycles)?;
            if let Some(hit) = r.watchpoint_hit {
                watchpoint_hit_val = Some(serde_json::to_value(hit).unwrap_or_default());
                dbg.watchpoints.clear();
                continue;
            }
            if r.stop_reason == AvrDebugStopReason::HaltedOrSleep {
                halted_cleanly = true;
                halt_reason = "cli_sleep_or_break";
                break;
            }
            if r.stop_reason == AvrDebugStopReason::CycleBudgetExhausted {
                break;
            }
        } else {
            match dbg.mcu.step() {
                Ok(StepStatus::BreakHit) => {
                    halted_cleanly = true;
                    halt_reason = "break";
                    break;
                }
                Ok(StepStatus::Sleeping { .. }) => {
                    if (dbg.mcu.sreg() & 0x80) == 0 {
                        halted_cleanly = true;
                        halt_reason = "cli_sleep";
                        break;
                    }
                }
                Ok(StepStatus::BrownoutReset) => {
                    halt_reason = "brownout";
                    break;
                }
                Ok(StepStatus::Executed { .. }) => {}
                Err(e) => return Err(format!("AVR error at PC=0x{:04X}: {e}", dbg.mcu.pc)),
            }
        }
    }

    let mailbox = &dbg.mcu.data[MAILBOX_ADDR..MAILBOX_ADDR + MAILBOX_LEN];
    let tx_bytes = &dbg.mcu.usart0.tx_log;
    let tx_utf8 = String::from_utf8_lossy(tx_bytes).into_owned();

    Ok(json!({
        "engine": "ep-avr-elf-debugger",
        "elfSha256": dbg.image.sha256,
        "dwarfVersion": dwarf_version,
        "symbolCount": sym_count,
        "lineEntryCount": line_count,
        "mainBreakpointHit": main_hit,
        "mainLine": main_line,
        "sourceStepLines": source_step_lines,
        "watchpointHit": watchpoint_hit_val,
        "haltedCleanly": halted_cleanly,
        "haltReason": halt_reason,
        "cycles": dbg.mcu.cycles,
        "instructions": dbg.mcu.instructions_executed,
        "mailboxHex": bytes_to_hex(mailbox),
        "gpio": {
            "ddrb": dbg.mcu.data[DDRB],
            "portb": dbg.mcu.data[PORTB],
            "ddrc": dbg.mcu.data[DDRC],
            "portc": dbg.mcu.data[PORTC],
            "ddrd": dbg.mcu.data[DDRD],
            "portd": dbg.mcu.data[PORTD],
        },
        "timer0": {
            "tccr0a": dbg.mcu.data[TCCR0A],
            "tccr0b": dbg.mcu.data[TCCR0B],
            "ocr0a": dbg.mcu.data[OCR0A],
            "ocr0b": dbg.mcu.data[OCR0B],
        },
        "usartTxHex": bytes_to_hex(tx_bytes),
        "usartTxUtf8": tx_utf8,
    }))
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--self-test") {
        let words: [u16; 5] = [0xE50A, 0x9300, 0x0400, 0x94F8, 0x9588];
        let mut code = Vec::new();
        for w in words {
            code.extend_from_slice(&w.to_le_bytes());
        }
        let elf = build_minimal_elf32_with_dwarf(
            ElfArch::Avr,
            0,
            0,
            &code,
            &[
                ("main", 0, 10, (1 << 4) | 2),
                ("g_watch_var", 0x0080_0400, 1, (1 << 4) | 1),
            ],
            "self_test.c",
            &[(0, 10), (2, 11), (6, 12), (8, 13)],
        );
        let snap = run_elf_audit(&elf, Some("g_watch_var"), 10_000).expect("self-test ELF");
        let corrupted_rejected = AvrDebugger::from_elf(b"NOT_AN_ELF_FILE", 16_000_000).is_err();
        let out = json!({
            "selfTestPass": snap["haltedCleanly"] == true && snap["watchpointHit"].is_object() && corrupted_rejected,
            "corruptedElfRejected": corrupted_rejected,
            "snapshot": snap,
        });
        println!("{}", serde_json::to_string(&out).unwrap());
        return;
    }

    let mut elf_path: Option<String> = None;
    let mut watch_sym: Option<String> = None;
    let mut max_cycles: u64 = 1_000_000;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--elf" if i + 1 < args.len() => {
                elf_path = Some(args[i + 1].clone());
                i += 2;
            }
            "--watch" if i + 1 < args.len() => {
                watch_sym = Some(args[i + 1].clone());
                i += 2;
            }
            "--max-cycles" if i + 1 < args.len() => {
                max_cycles = args[i + 1].parse().unwrap_or(1_000_000);
                i += 2;
            }
            _ => i += 1,
        }
    }

    let path = elf_path.unwrap_or_else(|| {
        eprintln!("Usage: wave10e_avr_elf_runner --elf <path> [--watch <sym>] [--max-cycles <n>] | --self-test");
        process::exit(2);
    });
    let bytes = fs::read(&path).unwrap_or_else(|e| {
        eprintln!("Failed to read ELF {path}: {e}");
        process::exit(1);
    });
    match run_elf_audit(&bytes, watch_sym.as_deref(), max_cycles) {
        Ok(val) => println!("{}", serde_json::to_string(&val).unwrap()),
        Err(e) => {
            eprintln!("ELF audit error: {e}");
            process::exit(1);
        }
    }
}
