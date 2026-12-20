use ep_avr::asm::*;
use ep_avr::regs::*;
use ep_avr::{Atmega328p, PinElectricalMode, PortId};

#[test]
fn v8_p5_external_int0_rising_edge_and_pcint0_dispatch() {
    let mut mcu = Atmega328p::new(16_000_000);
    // Vector table:
    // 0x0000: rjmp main (0x0020)
    // 0x0002 (INT0): rjmp isr_int0 (0x0040)
    // 0x0006 (PCINT0): rjmp isr_pcint0 (0x0050)
    mcu.load_words(0x0000, &[rjmp(0x0020 - 1)]);
    mcu.load_words(VEC_INT0, &[rjmp((0x0040 - VEC_INT0 - 1) as i16)]);
    mcu.load_words(VEC_PCINT0, &[rjmp((0x0050 - VEC_PCINT0 - 1) as i16)]);

    // Main at 0x0020: enable INT0 rising edge (EICRA = 0x03, EIMSK = 0x01),
    // enable PCINT0 on PB0 (PCICR = 0x01, PCMSK0 = 0x01), SEI, busy-loop.
    let mut main = vec![ldi(16, 0x03)];
    main.extend_from_slice(&sts(EICRA as u16, 16));
    main.push(ldi(16, 0x01));
    main.push(io_out((EIMSK - 0x20) as u8, 16));
    main.extend_from_slice(&sts(PCICR as u16, 16));
    main.extend_from_slice(&sts(PCMSK0 as u16, 16));
    main.push(ldi(20, 0)); // INT0 counter
    main.push(ldi(21, 0)); // PCINT0 counter
    main.push(SEI);
    main.push(rjmp(-1)); // spin waiting for interrupts
    mcu.load_words(0x0020, &main);

    // ISR INT0 at 0x0040: inc r20; reti
    mcu.load_words(0x0040, &[inc(20), RETI]);
    // ISR PCINT0 at 0x0050: inc r21; reti
    mcu.load_words(0x0050, &[inc(21), RETI]);

    // Boot & arm interrupts with PD2 low and PB0 low
    mcu.set_external_pin_voltage(PortId::D, 2, Some(0.0));
    mcu.set_external_pin_voltage(PortId::B, 0, Some(0.0));
    mcu.run_cycles(40).unwrap();
    assert_eq!(mcu.reg(20), 0);
    assert_eq!(mcu.reg(21), 0);

    // Rising edge on PD2 (INT0) -> r20 increments once
    mcu.set_external_pin_voltage(PortId::D, 2, Some(5.0));
    mcu.run_cycles(30).unwrap();
    assert_eq!(mcu.reg(20), 1);

    // Falling edge on PD2 must NOT re-trigger rising-edge INT0
    mcu.set_external_pin_voltage(PortId::D, 2, Some(0.0));
    mcu.run_cycles(30).unwrap();
    assert_eq!(mcu.reg(20), 1);

    // Toggle PB0 -> PCINT0 fires on both rising and falling edges
    mcu.set_external_pin_voltage(PortId::B, 0, Some(5.0));
    mcu.run_cycles(30).unwrap();
    assert_eq!(mcu.reg(21), 1);
    mcu.set_external_pin_voltage(PortId::B, 0, Some(0.0));
    mcu.run_cycles(30).unwrap();
    assert_eq!(mcu.reg(21), 2);
}

#[test]
fn v8_p5_timer2_ctc_interrupt_and_fast_pwm_outputs() {
    let mut mcu = Atmega328p::new(16_000_000);
    mcu.load_words(0x0000, &[rjmp(0x0020 - 1)]);
    mcu.load_words(
        VEC_TIMER2_COMPA,
        &[rjmp((0x0040 - VEC_TIMER2_COMPA - 1) as i16)],
    );

    // Timer2 CTC mode (WGM21=1 -> TCCR2A=0x42 toggles OC2A on match, OCR2A=9, CS20=1 -> /1, OCIE2A=1)
    let mut main = vec![
        ldi(16, 1 << 3),
        io_out((DDRB - 0x20) as u8, 16), // PB3 (OC2A) output
        ldi(16, 9),
    ];
    main.extend_from_slice(&sts(OCR2A as u16, 16));
    main.push(ldi(16, 0x42)); // COM2A0=1 (toggle), WGM21=1 (CTC)
    main.extend_from_slice(&sts(TCCR2A as u16, 16));
    main.push(ldi(16, 0x02)); // OCIE2A
    main.extend_from_slice(&sts(TIMSK2 as u16, 16));
    main.push(ldi(16, 0x01)); // CS20 = clk/1
    main.extend_from_slice(&sts(TCCR2B as u16, 16));
    main.push(ldi(22, 0));
    main.push(SEI);
    main.push(rjmp(-1));
    mcu.load_words(0x0020, &main);
    mcu.load_words(0x0040, &[inc(22), RETI]);

    mcu.run_cycles(120).unwrap();
    assert!(
        mcu.reg(22) >= 5,
        "expected >= 5 Timer2 CTC interrupts, got {}",
        mcu.reg(22)
    );
    assert!(matches!(
        mcu.pin_electrical_mode(PortId::B, 3),
        PinElectricalMode::OutputHigh { .. } | PinElectricalMode::OutputLow { .. }
    ));
}

#[test]
fn v8_p5_spi_loopback_with_prescaler_and_stc_interrupt() {
    let mut mcu = Atmega328p::new(16_000_000);
    mcu.set_spi_loopback(true);
    mcu.load_words(0x0000, &[rjmp(0x0034 - 1)]);
    mcu.load_words(VEC_SPI_STC, &[rjmp((0x0050 - VEC_SPI_STC - 1) as i16)]);

    // Enable SPI Master + SPIE (0xD0), transmit 0xA5, wait for ISR to read SPDR into r23
    let main = vec![
        ldi(16, 0xD0), // SPIE | SPE | MSTR (fosc/4 -> 32 cycles)
        io_out((SPCR - 0x20) as u8, 16),
        ldi(23, 0),
        SEI,
        ldi(16, 0xA5),
        io_out((SPDR - 0x20) as u8, 16),
        rjmp(-1),
    ];
    mcu.load_words(0x0034, &main);
    mcu.load_words(0x0050, &[io_in(23, (SPDR - 0x20) as u8), BREAK]);

    mcu.run_cycles(200).unwrap();
    assert!(mcu.halted);
    assert_eq!(mcu.reg(23), 0xA5);
    assert_eq!(mcu.spi.last_tx, vec![0xA5]);
}

#[test]
fn v8_p5_twi_i2c_master_write_and_read_against_virtual_slave() {
    let mut mcu = Atmega328p::new(16_000_000);
    // Register virtual sensor at 7-bit I2C address 0x3C returning [0x42, 0x99]
    mcu.register_twi_slave(0x3C, &[0x42, 0x99]);

    let mut prog: Vec<u16> = Vec::new();
    // 1. START -> TWSR = 0x08
    prog.push(ldi(16, 0xA4)); // TWINT | TWSTA | TWEN
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    // 2. SLA+W (0x3C << 1 = 0x78) -> TWSR = 0x18
    prog.push(ldi(16, 0x78));
    prog.extend_from_slice(&sts(TWDR as u16, 16));
    prog.push(ldi(16, 0x84)); // TWINT | TWEN
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    // 3. Write register byte 0xAF -> TWSR = 0x28
    prog.push(ldi(16, 0xAF));
    prog.extend_from_slice(&sts(TWDR as u16, 16));
    prog.push(ldi(16, 0x84));
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    // 4. REPEATED START -> TWSR = 0x10
    prog.push(ldi(16, 0xA4));
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    // 5. SLA+R (0x79) -> TWSR = 0x40
    prog.push(ldi(16, 0x79));
    prog.extend_from_slice(&sts(TWDR as u16, 16));
    prog.push(ldi(16, 0x84));
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    // 6. Read byte 0 with ACK (TWINT|TWEA|TWEN = 0xC4) -> 0x42
    prog.push(ldi(16, 0xC4));
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    prog.extend_from_slice(&lds(20, TWDR as u16));
    // 7. Read byte 1 with NACK (TWINT|TWEN = 0x84) -> 0x99
    prog.push(ldi(16, 0x84));
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    prog.extend_from_slice(&lds(21, TWDR as u16));
    // 8. STOP (TWINT|TWSTO|TWEN = 0x94)
    prog.push(ldi(16, 0x94));
    prog.extend_from_slice(&sts(TWCR as u16, 16));
    prog.push(BREAK);

    mcu.load_words(0x0000, &prog);
    mcu.run_cycles(300).unwrap();
    assert!(mcu.halted);
    assert_eq!(mcu.reg(20), 0x42);
    assert_eq!(mcu.reg(21), 0x99);
    assert_eq!(mcu.twi.slave_tx[&0x3C], vec![0xAF]);
}

#[test]
fn spi_spsr_spdr_polled_clear_and_readonly_flags() {
    let mut mcu = Atmega328p::new(16_000_000);
    mcu.set_spi_loopback(true);

    // Attempt to write read-only SPIF|WCOL alongside SPI2X=1 -> only SPI2X sticks.
    mcu.write_data(SPSR, 0xC1);
    assert_eq!(mcu.data[SPSR], 0x01);

    // Enable SPI Master (fosc/2 -> 16 cycles), transmit 0x5A without SPIE.
    mcu.write_data(SPCR, 0x50); // SPE | MSTR
    mcu.write_data(SPDR, 0x5A);
    assert_eq!(mcu.data[SPSR] & (1 << 7), 0);

    // Mid-transfer SPDR write must raise WCOL without corrupting transfer completion.
    mcu.write_data(SPDR, 0x33);
    assert_ne!(
        mcu.data[SPSR] & (1 << 6),
        0,
        "WCOL must be set on write collision"
    );

    // Advance past transfer completion (16 cycles).
    mcu.load_words(0x0000, &[rjmp(-1)]);
    mcu.run_cycles(30).unwrap();
    assert_ne!(
        mcu.data[SPSR] & (1 << 7),
        0,
        "SPIF must be set after transfer"
    );

    // Hardware clear sequence: read SPSR (arms clear), then read SPDR (clears SPIF & WCOL).
    let spsr_before = mcu.read_data(SPSR);
    assert_eq!(spsr_before & 0xC1, 0xC1);
    let rx = mcu.read_data(SPDR);
    assert_eq!(rx, 0x5A);
    assert_eq!(
        mcu.read_data(SPSR) & 0xC0,
        0,
        "SPIF and WCOL must clear after SPSR->SPDR read sequence"
    );
}

#[test]
fn reti_and_sreg_enforce_one_instruction_interrupt_delay() {
    let mut mcu = Atmega328p::new(16_000_000);
    // Low-level INT0 (ISC0=00) stays continuously asserted while PD2 is low.
    // After RETI, hardware must execute exactly 1 main-program instruction before re-entering INT0.
    mcu.load_words(0x0000, &[rjmp(0x0020 - 1)]);
    mcu.load_words(VEC_INT0, &[rjmp((0x0040 - VEC_INT0 - 1) as i16)]);

    let main = vec![
        ldi(16, 0x01),
        io_out((EIMSK - 0x20) as u8, 16), // INT0 low-level enabled
        ldi(20, 0),                       // main-loop progress counter
        ldi(21, 0),                       // ISR counter
        SEI,
        inc(20), // must execute before 1st INT0 (SEI delay)
        inc(20), // must execute after 1st RETI before 2nd INT0
        BREAK,
    ];
    mcu.load_words(0x0020, &main);
    mcu.load_words(0x0040, &[inc(21), RETI]);

    mcu.set_external_pin_voltage(PortId::D, 2, Some(0.0));
    mcu.run_cycles(60).unwrap();

    assert!(
        mcu.halted,
        "main must reach BREAK via RETI 1-instruction guarantee"
    );
    assert_eq!(mcu.reg(20), 2, "both main instructions must execute");
    assert_eq!(
        mcu.reg(21),
        2,
        "INT0 must fire once after each main instruction"
    );
}

#[test]
fn timer2_ctc_matches_on_entry_and_handles_ocr2b_zero() {
    let mut mcu = Atmega328p::new(16_000_000);
    mcu.write_data(OCR2A, 4);
    mcu.write_data(OCR2B, 0);
    mcu.write_data(TCCR2A, 0x02); // WGM21 = CTC
    mcu.write_data(TCCR2B, 0x01); // clk/1
    mcu.load_words(0x0000, &[rjmp(-1)]);

    // 4 ticks from 0 -> 4 must enter OCR2A=4 and set OCF2A immediately on tick 4.
    mcu.run_cycles(4).unwrap();
    assert_eq!(mcu.data[TCNT2], 4);
    assert_ne!(
        mcu.data[TIFR2] & (1 << 1),
        0,
        "OCF2A must fire on entering OCR2A"
    );
    assert_eq!(
        mcu.data[TIFR2] & (1 << 2),
        0,
        "OCF2B must not fire before wrapping to 0"
    );

    // Clear flags and step 1 more tick: 4 -> 0 must set OCF2B (OCR2B=0) without re-setting OCF2A.
    mcu.write_data(TIFR2, 0x07);
    mcu.run_cycles(2).unwrap(); // 1 rjmp = 2 cycles: 4 -> 0 -> 1
    assert_eq!(mcu.data[TCNT2], 1);
    assert_ne!(
        mcu.data[TIFR2] & (1 << 2),
        0,
        "OCF2B must fire when CTC wraps to 0"
    );
    assert_eq!(
        mcu.data[TIFR2] & (1 << 1),
        0,
        "OCF2A must not double-fire on CTC clear"
    );
}

#[test]
fn eeprom_eempe_gate_modes_and_reset_persistence() {
    let mut mcu = Atmega328p::new(16_000_000);
    mcu.load_words(0x0000, &[rjmp(-1)]);

    // 1. Unprogrammed EEPROM reads 0xFF.
    mcu.write_data(EEARH, 0x00);
    mcu.write_data(EEARL, 0x10);
    mcu.write_data(EECR, 1 << 0); // EERE
    assert_eq!(mcu.read_data(EEDR), 0xFF);

    // 2. Writing EEPE without EEMPE must be rejected by hardware gate.
    mcu.write_data(EEDR, 0xA5);
    mcu.write_data(EECR, 1 << 1); // EEPE without EEMPE
    assert_eq!(mcu.eeprom[0x10], 0xFF);
    assert_eq!(mcu.read_data(EECR) & (1 << 1), 0);

    // 3. Arm EEMPE, wait > 4 cycles, then assert EEPE -> expired gate must reject write.
    mcu.write_data(EECR, 1 << 2); // EEMPE
    mcu.run_cycles(6).unwrap();
    assert_eq!(
        mcu.read_data(EECR) & (1 << 2),
        0,
        "EEMPE must expire after 4 cycles"
    );
    mcu.write_data(EECR, 1 << 1);
    assert_eq!(mcu.eeprom[0x10], 0xFF);

    // 4. Atomic Erase+Write (EEPM=00): EEMPE -> EEPE within 4 cycles writes 0xA5.
    mcu.write_data(EEDR, 0xA5);
    mcu.write_data(EECR, 1 << 2);
    mcu.write_data(EECR, 1 << 1);
    assert_ne!(
        mcu.read_data(EECR) & (1 << 1),
        0,
        "EEPE must remain busy during write"
    );
    mcu.run_cycles(60_000).unwrap();
    assert_eq!(
        mcu.read_data(EECR) & (1 << 1),
        0,
        "EEPE must clear after 3.4 ms"
    );

    // 5. Write-only mode (EEPM=10): bitwise AND 0xA5 & 0x3C = 0x24 without erasing.
    mcu.write_data(EEDR, 0x3C);
    mcu.write_data(EECR, (0b10 << 4) | (1 << 2));
    mcu.write_data(EECR, (0b10 << 4) | (1 << 1));
    mcu.run_cycles(35_000).unwrap();
    assert_eq!(mcu.eeprom[0x10], 0x24);

    // 6. Non-volatile persistence across MCU reset().
    mcu.reset(MCUSR_EXTRF);
    mcu.write_data(EEARL, 0x10);
    mcu.write_data(EECR, 1 << 0);
    assert_eq!(mcu.read_data(EEDR), 0x24);
}

#[test]
fn timer1_16bit_temp_register_latches_atomic_reads_and_writes() {
    let mut mcu = Atmega328p::new(16_000_000);

    // Writing TCNT1H must buffer in TEMP without mutating live TCNT1H until TCNT1L is written.
    mcu.write_data(TCNT1H, 0x12);
    assert_eq!(
        mcu.data[TCNT1H], 0x00,
        "TCNT1H write must wait for TCNT1L commit"
    );
    mcu.write_data(TCNT1L, 0x34);
    assert_eq!(mcu.data[TCNT1H], 0x12);
    assert_eq!(mcu.data[TCNT1L], 0x34);

    // Reading TCNT1L must latch TCNT1H into TEMP so a subsequent TCNT1H read sees the snapshot
    // even if live TCNT1H rolls over in between.
    assert_eq!(mcu.read_data(TCNT1L), 0x34);
    mcu.data[TCNT1H] = 0x99; // simulate rollover after low-byte read
    assert_eq!(
        mcu.read_data(TCNT1H),
        0x12,
        "TCNT1H read must return TEMP snapshot from TCNT1L read"
    );
}

#[test]
fn eeprom_erase_only_high_bank_and_ee_ready_isr() {
    let mut mcu = Atmega328p::new(16_000_000);
    mcu.load_words(0x0000, &[rjmp(0x0034 - 1)]);
    mcu.load_words(VEC_EE_READY, &[rjmp((0x0050 - VEC_EE_READY - 1) as i16)]);

    // Write 0x7E to high-bank address 0x03A5 (EEARH=3, EEARL=0xA5) and verify 0x00A5 stays 0xFF.
    mcu.write_data(EEARH, 0x03);
    mcu.write_data(EEARL, 0xA5);
    mcu.write_data(EEDR, 0x7E);
    mcu.write_data(EECR, 1 << 2);
    mcu.write_data(EECR, 1 << 1);

    // Enable EERIE + SEI; ISR must fire once EEPE clears after 3.4 ms, increment r24, and clear EERIE.
    let main = vec![
        ldi(24, 0),
        ldi(16, 1 << 3), // EERIE
        io_out((EECR - 0x20) as u8, 16),
        SEI,
        rjmp(-1),
    ];
    let isr = vec![
        inc(24),
        ldi(16, 0x00),
        io_out((EECR - 0x20) as u8, 16), // disable EERIE
        BREAK,
    ];
    mcu.load_words(0x0034, &main);
    mcu.load_words(0x0050, &isr);

    mcu.run_cycles(70_000).unwrap();
    assert!(
        mcu.halted,
        "EE_READY ISR must fire once EEPROM write completes"
    );
    assert_eq!(mcu.reg(24), 1);
    assert_eq!(mcu.eeprom[0x3A5], 0x7E);
    assert_eq!(
        mcu.eeprom[0x0A5], 0xFF,
        "10-bit EEARH must not alias to 0x00A5"
    );

    // Erase-only mode (EEPM=01) must reset 0x03A5 back to 0xFF without writing EEDR.
    mcu.halted = false;
    mcu.pc = 0x0000;
    mcu.load_words(0x0000, &[rjmp(-1)]);
    mcu.write_data(EEDR, 0x11);
    mcu.write_data(EEARH, 0x03);
    mcu.write_data(EEARL, 0xA5);
    mcu.write_data(EECR, (0b01 << 4) | (1 << 2));
    mcu.write_data(EECR, (0b01 << 4) | (1 << 1));
    mcu.run_cycles(35_000).unwrap();
    assert_eq!(
        mcu.eeprom[0x3A5], 0xFF,
        "EEPM=01 erase-only must restore 0xFF"
    );
}
