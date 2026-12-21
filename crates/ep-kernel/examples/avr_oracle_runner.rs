//! Track 6D — `ep-avr` ATmega328P Differential Oracle Runner.
//!
//! Loads an ATmega328P Intel HEX firmware image (compiled live by `avr-gcc` +
//! `avr-objcopy`, or a built-in `--self-test` image for local Windows checks),
//! executes `ep_avr::Atmega328p` at 16 MHz until `BREAK` or `CLI` + `SLEEP`
//! (`cpu_Done` parity with `simavr`), and prints a canonical JSON architectural
//! snapshot on stdout for byte-for-byte differential verification against
//! `libsimavr`.
//!
//! Usage:
//!   cargo run --locked -p ep-kernel --example avr_oracle_runner -- --hex <path> [--max-cycles 2000000]
//!   cargo run --locked -p ep-kernel --example avr_oracle_runner -- --self-test

use ep_avr::asm::{add, io_out, ldi, mul, rjmp, sts, CLI, SLEEP};
use ep_avr::{encode_words_to_intel_hex, extract_pwm_duties, Atmega328p, StepStatus};
use serde_json::json;
use std::env;
use std::fs;
use std::process;

const MAILBOX_ADDR: usize = 0x0400;
const MAILBOX_LEN: usize = 16;

// ATmega328P data-space register addresses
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

struct RunnerStimulus {
    usart_rx_start_cycle: u64,
    usart_rx_step_cycles: u64,
    usart_rx_bytes: Vec<u8>,
    adc_mv: Vec<(usize, u32)>,
}

fn run_hex_snapshot(
    hex_str: &str,
    max_cycles: u64,
    stim: Option<&RunnerStimulus>,
) -> Result<serde_json::Value, String> {
    let mut mcu = Atmega328p::new(16_000_000);
    let img = mcu
        .load_intel_hex(hex_str)
        .map_err(|e| format!("Intel HEX load error: {e}"))?;

    if let Some(s) = stim {
        for &(ch, mv) in &s.adc_mv {
            if ch < 8 {
                mcu.set_adc_input(ch, (mv as f64) * 1e-3, 1_000.0);
            }
        }
    }

    let mut next_rx_idx: usize = 0;
    let mut next_rx_cycle: u64 = stim.map_or(u64::MAX, |s| s.usart_rx_start_cycle);

    let mut halted_cleanly = false;
    let mut halt_reason = "cycle_budget";

    while mcu.cycles < max_cycles {
        if let Some(s) = stim {
            if next_rx_idx < s.usart_rx_bytes.len() && mcu.cycles >= next_rx_cycle {
                mcu.push_usart_rx(s.usart_rx_bytes[next_rx_idx]);
                next_rx_idx += 1;
                next_rx_cycle = next_rx_cycle.saturating_add(s.usart_rx_step_cycles);
            }
        }
        match mcu.step() {
            Ok(StepStatus::BreakHit) => {
                halted_cleanly = true;
                halt_reason = "break";
                break;
            }
            Ok(StepStatus::Sleeping { .. }) => {
                if (mcu.sreg() & 0x80) == 0 {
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
            Err(e) => return Err(format!("AVR execution error at PC=0x{:04X}: {e}", mcu.pc)),
        }
    }

    let mailbox = &mcu.data[MAILBOX_ADDR..MAILBOX_ADDR + MAILBOX_LEN];
    let pwm_duties = extract_pwm_duties(&mcu);
    let tx_bytes = &mcu.usart0.tx_log;
    let tx_utf8 = String::from_utf8_lossy(tx_bytes).into_owned();

    Ok(json!({
        "engine": "ep-avr",
        "fCpuHz": mcu.f_cpu_hz,
        "hexWordCount": img.words.len(),
        "haltedCleanly": halted_cleanly,
        "haltReason": halt_reason,
        "cycles": mcu.cycles,
        "instructions": mcu.instructions_executed,
        "pcWord": mcu.pc,
        "sreg": mcu.sreg(),
        "mailboxAddr": MAILBOX_ADDR,
        "mailboxHex": bytes_to_hex(mailbox),
        "gpio": {
            "ddrb": mcu.data[DDRB],
            "portb": mcu.data[PORTB],
            "ddrc": mcu.data[DDRC],
            "portc": mcu.data[PORTC],
            "ddrd": mcu.data[DDRD],
            "portd": mcu.data[PORTD],
        },
        "timer0": {
            "tccr0a": mcu.data[TCCR0A],
            "tccr0b": mcu.data[TCCR0B],
            "ocr0a": mcu.data[OCR0A],
            "ocr0b": mcu.data[OCR0B],
        },
        "pwmDuties": pwm_duties,
        "usartTxHex": bytes_to_hex(tx_bytes),
        "usartTxUtf8": tx_utf8,
    }))
}

fn run_builtin_self_test() -> Result<serde_json::Value, String> {
    // Minimal deterministic ATmega328P program: 7 * 9 + 5 = 68 (0x44), store to 0x0400 & PORTB, CLI+SLEEP
    let mut words: Vec<u16> = vec![
        ldi(16, 7),
        ldi(17, 9),
        mul(16, 17), // r0 = 63
        ldi(18, 5),
        add(18, 0), // r18 = 68 (0x44)
        ldi(19, 0xFF),
        io_out(0x04, 19), // DDRB = 0xFF
        io_out(0x05, 18), // PORTB = 0x44
    ];
    words.extend_from_slice(&sts(MAILBOX_ADDR as u16, 18));
    words.push(CLI);
    words.push(SLEEP);
    words.push(rjmp(-2));

    let hex = encode_words_to_intel_hex(0, &words);
    let snap = run_hex_snapshot(&hex, 10_000, None)?;
    if snap["haltedCleanly"] != true || snap["gpio"]["portb"] != 0x44 {
        return Err(format!("self-test snapshot mismatch: {snap}"));
    }

    // Fail-closed negative control: corrupt Intel HEX checksum must be rejected
    let mut bad_hex = hex.clone();
    if let Some(pos) = bad_hex.find("\n") {
        let mut bytes = bad_hex.into_bytes();
        let idx = pos.saturating_sub(1);
        bytes[idx] = if bytes[idx] == b'0' { b'1' } else { b'0' };
        bad_hex = String::from_utf8(bytes).expect("ascii hex");
    }
    let bad_rejected = run_hex_snapshot(&bad_hex, 10_000, None).is_err();
    if !bad_rejected {
        return Err("corrupted Intel HEX checksum was unexpectedly accepted".into());
    }

    Ok(json!({
        "selfTestPass": true,
        "corruptedHexRejected": bad_rejected,
        "snapshot": snap,
    }))
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut hex_path: Option<String> = None;
    let mut max_cycles: u64 = 2_000_000;
    let mut self_test = false;
    let mut stim = RunnerStimulus {
        usart_rx_start_cycle: u64::MAX,
        usart_rx_step_cycles: 25_000,
        usart_rx_bytes: Vec::new(),
        adc_mv: Vec::new(),
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--hex" if i + 1 < args.len() => {
                hex_path = Some(args[i + 1].clone());
                i += 2;
            }
            "--max-cycles" if i + 1 < args.len() => {
                max_cycles = args[i + 1].parse::<u64>().unwrap_or(2_000_000);
                i += 2;
            }
            "--usart-rx" if i + 1 < args.len() => {
                // Format: "<start_cycle>:<step_cycles>:<ascii_payload>"
                let parts: Vec<&str> = args[i + 1].splitn(3, ':').collect();
                if parts.len() == 3 {
                    stim.usart_rx_start_cycle = parts[0].parse::<u64>().unwrap_or(10_000);
                    stim.usart_rx_step_cycles = parts[1].parse::<u64>().unwrap_or(25_000);
                    stim.usart_rx_bytes = parts[2].as_bytes().to_vec();
                }
                i += 2;
            }
            "--adc-mv" if i + 1 < args.len() => {
                // Format: "ch0_mv,ch1_mv,ch2_mv,..."
                for (ch, tok) in args[i + 1].split(',').enumerate() {
                    if let Ok(mv) = tok.trim().parse::<u32>() {
                        stim.adc_mv.push((ch, mv));
                    }
                }
                i += 2;
            }
            "--self-test" => {
                self_test = true;
                i += 1;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                process::exit(2);
            }
        }
    }

    let result = if self_test {
        run_builtin_self_test()
    } else if let Some(path) = hex_path {
        fs::read_to_string(&path)
            .map_err(|e| format!("failed to read {path}: {e}"))
            .and_then(|s| run_hex_snapshot(&s, max_cycles, Some(&stim)))
    } else {
        Err("Usage: avr_oracle_runner --hex <path> [--max-cycles N] | --self-test".into())
    };

    match result {
        Ok(val) => println!(
            "{}",
            serde_json::to_string(&val).expect("serialize AVR snapshot")
        ),
        Err(err) => {
            eprintln!("{err}");
            process::exit(1);
        }
    }
}
