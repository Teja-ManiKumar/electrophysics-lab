//! Wave 10E (#186) — AVR ELF32 + DWARF C-Source Stepping, Line Breakpoints & SRAM Watchpoints.

use ep_avr::{AvrDebugStopReason, AvrDebugger};
use ep_core::{build_minimal_elf32_with_dwarf, ElfArch};

#[test]
fn wave10e_avr_elf_source_stepping_breakpoints_and_sram_watchpoints() {
    // Program words (little-endian):
    // 0x0000: LDI r16, 0x42   (0xE402)        -> line 10
    // 0x0002: STS 0x0400, r16 (0x9300,0x0400) -> line 11
    // 0x0006: LDI r17, 0x99   (0xE919)        -> line 12
    // 0x0008: STS 0x0401, r17 (0x9310,0x0401) -> line 13
    // 0x000C: BREAK           (0x9598)        -> line 14
    let words: [u16; 7] = [0xE402, 0x9300, 0x0400, 0xE919, 0x9310, 0x0401, 0x9598];
    let mut code = Vec::with_capacity(words.len() * 2);
    for w in words {
        code.extend_from_slice(&w.to_le_bytes());
    }

    let elf = build_minimal_elf32_with_dwarf(
        ElfArch::Avr,
        0x0000,
        0x0000,
        &code,
        &[
            ("main", 0x0000, 14, (1 << 4) | 2),
            ("g_sensor_val", 0x0080_0400, 1, (1 << 4) | 1),
            ("g_status", 0x0080_0401, 1, (1 << 4) | 1),
        ],
        "firmware/avr_sensor.c",
        &[
            (0x0000, 10),
            (0x0002, 11),
            (0x0006, 12),
            (0x0008, 13),
            (0x000C, 14),
        ],
    );

    let mut dbg = AvrDebugger::from_elf(&elf, 16_000_000).expect("load AVR ELF32");
    assert_eq!(dbg.current_location().line, Some(10));
    assert_eq!(dbg.current_location().function.as_deref(), Some("main"));

    let wp_addr = dbg
        .add_watchpoint_symbol("wp_sensor", "g_sensor_val")
        .expect("attach symbol watchpoint");
    assert_eq!(wp_addr, 0x0400);

    let bp_addr = dbg
        .add_breakpoint_line("avr_sensor.c", 13)
        .expect("set line breakpoint");
    assert_eq!(bp_addr, 0x0008);

    // Step 1: source line 10 -> 11
    let r1 = dbg.step_source_line(16).expect("step line 10->11");
    assert_eq!(r1.stop_reason, AvrDebugStopReason::SourceLineChanged);
    assert_eq!(r1.location.line, Some(11));
    assert_eq!(r1.registers[16], 0x42);

    // Step 2: STS 0x0400, r16 trips watchpoint on g_sensor_val
    let r2 = dbg.step_source_line(16).expect("step into watchpoint");
    assert_eq!(r2.stop_reason, AvrDebugStopReason::WatchpointHit);
    let hit = r2.watchpoint_hit.expect("watchpoint hit detail");
    assert_eq!(hit.addr, 0x0400);
    assert_eq!(hit.old_value, 0x00);
    assert_eq!(hit.new_value, 0x42);
    assert_eq!(hit.symbol.as_deref(), Some("g_sensor_val"));
    assert_eq!(hit.line, Some(11));

    // Continue -> stops at line 13 breakpoint (0x0008)
    let r3 = dbg.continue_until_event(1000).expect("continue to bp");
    assert_eq!(r3.stop_reason, AvrDebugStopReason::BreakpointHit);
    assert_eq!(r3.location.line, Some(13));
    assert_eq!(r3.registers[17], 0x99);

    // Continue -> executes line 13 store and hits BREAK at line 14
    let r4 = dbg.continue_until_event(1000).expect("continue to break");
    assert_eq!(r4.stop_reason, AvrDebugStopReason::HaltedOrSleep);
    assert_eq!(dbg.read_symbol_sram("g_status", None).unwrap(), vec![0x99]);
}
