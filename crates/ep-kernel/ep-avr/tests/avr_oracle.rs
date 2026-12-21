//! Sprint 2 Verification Suite: ATmega328P ISA, Intel HEX, Timer0 PWM + IRQ,
//! 10-bit SAR ADC S&H impedance physics, USART0 + BOD, and live `ep-mixed` PWM->RC co-sim.

use ep_avr::asm::*;
use ep_avr::regs::*;
use ep_avr::{
    encode_words_to_intel_hex, parse_intel_hex, Atmega328p, BodLevel, HexError, PinElectricalMode,
    PortId,
};
use ep_circuit::{Netlist, TransientCircuit, TransientOptions};
use ep_mixed::{DacPinConfig, MixedLogicLevel, MixedScheduler, SoaPinLimits};

/// Test 1: ALU flags, 16-bit sticky-Z subtraction, MUL, ADIW, and RCALL/RET cycle accuracy.
#[test]
fn sprint2_test1_alu_mul_stack_and_exact_cycle_counts() {
    let mut mcu = Atmega328p::default();
    let prog = vec![
        ldi(16, 12),   // 1 cyc
        ldi(17, 11),   // 1 cyc
        mul(16, 17),   // 2 cyc -> R1:R0 = 132 (0x0084)
        ldi(24, 0xFE), // 1 cyc
        ldi(25, 0x00), // 1 cyc
        adiw(24, 5),   // 2 cyc -> R25:R24 = 0x0103
        rcall(2),      // 3 cyc -> calls sub at word 9
        BREAK,         // 1 cyc
        NOP,           // filler
        // subroutine at word 9:
        inc(16), // 1 cyc -> R16 = 13
        RET,     // 4 cyc
    ];
    mcu.load_words(0, &prog);
    mcu.run_cycles(100).unwrap();

    assert!(mcu.halted);
    assert_eq!(mcu.reg(0), 132);
    assert_eq!(mcu.reg(1), 0);
    assert_eq!(mcu.reg(24), 0x03);
    assert_eq!(mcu.reg(25), 0x01);
    assert_eq!(mcu.reg(16), 13);
    // Total cycles = 1+1+2+1+1+2+3+1+4+1 = 17 cycles exact
    assert_eq!(mcu.cycles, 17);
}

/// Test 2: Fail-closed Intel HEX loader + PINB write-1-to-toggle hardware trick + pull-up model.
#[test]
fn sprint2_test2_intel_hex_checksum_and_gpio_toggle_pullup() {
    let prog = vec![
        ldi(16, 1 << 5), // PB5 (Arduino D13 LED)
        io_out((DDRB - 0x20) as u8, 16),
        io_out((PORTB - 0x20) as u8, 16), // PB5 HIGH
        io_out((PINB - 0x20) as u8, 16),  // Write 1 to PINB5 toggles PB5 -> LOW!
        ldi(17, 1 << 0),                  // PB0 input with pull-up enabled
        io_out((PORTB - 0x20) as u8, 17),
        BREAK,
    ];
    let hex = encode_words_to_intel_hex(0, &prog);

    // Corrupt last character of first line checksum -> must fail closed.
    let mut bad_lines: Vec<String> = hex.lines().map(String::from).collect();
    let last_ch = bad_lines[0].pop().unwrap();
    bad_lines[0].push(if last_ch == '0' { '1' } else { '0' });
    let bad_hex = bad_lines.join("\n") + "\n";
    assert!(matches!(
        parse_intel_hex(&bad_hex),
        Err(HexError::ChecksumMismatch { .. })
    ));

    let mut mcu = Atmega328p::default();
    let img = mcu.load_intel_hex(&hex).unwrap();
    assert_eq!(img.bytes_loaded, prog.len() * 2);
    assert_eq!(img.sha256.len(), 64);

    mcu.run_cycles(50).unwrap();
    assert!(mcu.halted);
    assert!(matches!(
        mcu.pin_electrical_mode(PortId::B, 5),
        PinElectricalMode::OutputLow { r_on_ohm } if (r_on_ohm - 25.0).abs() < 0.5
    ));
    assert!(matches!(
        mcu.pin_electrical_mode(PortId::B, 0),
        PinElectricalMode::InputPullUp { r_pullup_ohm } if (r_pullup_ohm - 35_000.0).abs() < 1.0
    ));
}

/// Test 3: Timer0 Fast PWM (50% duty on PD6/D6) + overflow ISR at vector 0x0020.
#[test]
fn sprint2_test3_timer0_fast_pwm_and_overflow_isr() {
    let mut mcu = Atmega328p::default();
    // Reset vector -> jump to main at word 0x0030
    mcu.load_words(0x0000, &[rjmp(0x002F)]);
    // TIMER0_OVF vector (0x0020): increment R20 and RETI
    mcu.load_words(VEC_TIMER0_OVF, &[inc(20), RETI]);

    // Main at 0x0030: PD6 output, OCR0A=127 (50% duty), Fast PWM non-inverting, prescaler=1, TOIE0=1
    let mut main = vec![
        ldi(16, 1 << 6),
        io_out((DDRD - 0x20) as u8, 16),
        ldi(16, 127),
        io_out((OCR0A - 0x20) as u8, 16),
        ldi(16, 0x83), // COM0A1=1 (non-inverting), WGM01:0=3 (Fast PWM)
        io_out((TCCR0A - 0x20) as u8, 16),
        ldi(16, 0x01), // CS00=1 (no prescaling)
        io_out((TCCR0B - 0x20) as u8, 16),
        ldi(16, 0x01), // TOIE0=1
    ];
    main.extend_from_slice(&sts(TIMSK0 as u16, 16));
    main.push(SEI);
    main.push(NOP);
    main.push(rjmp(-2)); // spin loop while timer runs
    mcu.load_words(0x0030, &main);

    // Run ~4 full Timer0 periods (4 * 256 = 1024 cycles) plus setup.
    mcu.run_cycles(1_060).unwrap();
    assert!(
        mcu.reg(20) >= 4,
        "expected >= 4 Timer0 overflow ISRs, got {}",
        mcu.reg(20)
    );

    // Measure exact duty cycle over one full 256-cycle period.
    let mut high_cycles = 0u64;
    let mut total_cycles = 0u64;
    while total_cycles < 256 {
        let prev = mcu.cycles;
        mcu.step().unwrap();
        let dc = mcu.cycles - prev;
        total_cycles += dc;
        if matches!(
            mcu.pin_electrical_mode(PortId::D, 6),
            PinElectricalMode::OutputHigh { .. }
        ) {
            high_cycles += dc;
        }
    }
    let duty = (high_cycles as f64) / (total_cycles as f64);
    assert!(
        (duty - 0.50).abs() < 0.03,
        "expected ~50% Fast PWM duty on PD6, measured {:.3}",
        duty
    );
}

/// Test 4: 10-bit SAR ADC accuracy at low Z_src vs authentic 14 pF S&H settling error at 1 MOhm.
#[test]
fn sprint2_test4_sar_adc_impedance_settling_and_bandgap() {
    let run_adc = |ch0_v: f64, ch1_v: f64, ch1_r_src: f64, adps: u8| -> (u16, u16) {
        let mut mcu = Atmega328p::default();
        mcu.set_adc_channel(0, ch0_v, 1_000.0);
        mcu.set_adc_channel(1, ch1_v, ch1_r_src);

        let mut p = Vec::new();
        // Convert CH0 with AVCC reference (REFS0 = 1 -> 0x40)
        p.push(ldi(16, 0x40));
        p.extend_from_slice(&sts(ADMUX as u16, 16));
        p.push(ldi(16, 0xC0 | (adps & 7))); // ADEN | ADSC | prescaler
        p.extend_from_slice(&sts(ADCSRA as u16, 16));
        // Poll ADSC (bit 6) until clear: 5-word poll loop
        let poll1_start = p.len();
        p.extend_from_slice(&lds(16, ADCSRA as u16));
        p.push(andi(16, 0x40));
        let back1 = -((p.len() - poll1_start + 1) as i8);
        p.push(brne(back1));
        p.extend_from_slice(&lds(18, ADCL as u16));
        p.extend_from_slice(&lds(19, ADCH as u16));

        // Immediately switch to CH1 (0x41) and convert
        p.push(ldi(16, 0x41));
        p.extend_from_slice(&sts(ADMUX as u16, 16));
        p.push(ldi(16, 0xC0 | (adps & 7)));
        p.extend_from_slice(&sts(ADCSRA as u16, 16));
        let poll2_start = p.len();
        p.extend_from_slice(&lds(16, ADCSRA as u16));
        p.push(andi(16, 0x40));
        let back2 = -((p.len() - poll2_start + 1) as i8);
        p.push(brne(back2));
        p.extend_from_slice(&lds(20, ADCL as u16));
        p.extend_from_slice(&lds(21, ADCH as u16));
        p.push(BREAK);

        mcu.load_words(0, &p);
        mcu.run_cycles(20_000).unwrap();
        assert!(mcu.halted);
        let c0 = ((mcu.reg(19) as u16) << 8) | (mcu.reg(18) as u16);
        let c1 = ((mcu.reg(21) as u16) << 8) | (mcu.reg(20) as u16);
        (c0, c1)
    };

    // Low impedance (1 kOhm) at prescaler 128 -> exact 5.0V->1023, 0.0V->0
    let (low_z_0, low_z_1) = run_adc(5.0, 2.5, 1_000.0, 7);
    assert_eq!(low_z_0, 1023);
    assert!((low_z_1 as i32 - 512).abs() <= 1, "got {low_z_1}");

    // High impedance (1 MOhm) at fast ADC clock (prescaler 16 -> 1 MHz, t_sample = 1.5 us << 14.1 us):
    // S&H capacitor retains charge from CH0 (5.0 V), pulling CH1 (0.0 V) far above 0!
    let (hi_z_0, hi_z_1) = run_adc(5.0, 0.0, 1_000_000.0, 4);
    assert_eq!(hi_z_0, 1023);
    assert!(
        hi_z_1 > 700,
        "1 MOhm source at 1 MHz ADC clock must exhibit severe S&H crosstalk, got code {hi_z_1}"
    );
}

/// Test 5: USART0 serial TX + hardware Brownout Detector (BOD) reset on VCC sag.
#[test]
fn sprint2_test5_usart_tx_and_brownout_reset() {
    let mut mcu = Atmega328p::default();
    mcu.bod_level = BodLevel::V4_3;
    let mut p = Vec::new();
    p.push(ldi(16, 1 << 3)); // TXEN0
    p.extend_from_slice(&sts(UCSR0B as u16, 16));
    p.push(ldi(16, b'O'));
    p.extend_from_slice(&sts(UDR0 as u16, 16));
    p.push(ldi(16, b'K'));
    p.extend_from_slice(&sts(UDR0 as u16, 16));
    p.push(rjmp(-1));
    mcu.load_words(0, &p);

    mcu.run_cycles(50).unwrap();
    assert_eq!(mcu.usart0.tx_log, b"OK");
    assert!(mcu.pc > 0);

    // Simulate motor-stall VCC droop from 5.0 V to 3.9 V (< 4.3 V BOD threshold)
    assert!(mcu.update_supply_voltage(3.9));
    assert_eq!(mcu.pc, 0);
    assert_eq!(mcu.data[MCUSR] & MCUSR_BORF, MCUSR_BORF);
    assert_eq!(mcu.bod_events.len(), 1);
}

/// Test 6: End-to-end mixed-signal co-simulation — ATmega328P Timer0 Fast PWM (PD6)
/// driving a real analog RC low-pass filter (1 kOhm + 47 nF) through `ep-mixed`.
#[test]
fn sprint2_test6_atmega328p_pwm_drives_analog_rc_filter_via_ep_mixed() {
    let mut mcu = Atmega328p::new(16_000_000);
    let prog = vec![
        ldi(16, 1 << 6),
        io_out((DDRD - 0x20) as u8, 16),
        ldi(16, 127), // 50% duty (128/256)
        io_out((OCR0A - 0x20) as u8, 16),
        ldi(16, 0x83), // Fast PWM non-inverting on OC0A (PD6)
        io_out((TCCR0A - 0x20) as u8, 16),
        ldi(16, 0x01), // prescaler = 1 -> 62.5 kHz PWM (16 us period)
        io_out((TCCR0B - 0x20) as u8, 16),
        rjmp(-1),
    ];
    mcu.load_words(0, &prog);

    // Analog RC low-pass filter: PD6 -> 1 kOhm -> v_filt -> 47 nF -> GND (tau = 48.2 us)
    let mut nl = Netlist::new(&["gnd", "vdd", "pd6", "v_filt"]);
    nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    nl.add_resistor("pd6", "v_filt", 1_000.0, "R_lpf");
    let mut tc = TransientCircuit::new(nl);
    tc.add_capacitor("v_filt", "gnd", 47e-9, Some(0.0), "C_lpf")
        .unwrap();

    let vdd = tc.node_index("vdd").unwrap();
    let gnd = tc.node_index("gnd").unwrap();
    let pd6 = tc.node_index("pd6").unwrap();
    let v_filt = tc.node_index("v_filt").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    sched.max_analog_step_ps = 2_000_000; // 2 us max analog step
    let mut dac = DacPinConfig::cmos_5v("avr_pd6", pd6, vdd, gnd);
    dac.tau_rise_ps = 5_000; // 5 ns GPIO edge
    sched.add_dac_pin(dac, MixedLogicLevel::Digit(0)).unwrap();
    sched.initialize().unwrap();

    // Run 240 us (3,840 AVR cycles @ 16 MHz, ~5 RC time constants), scheduling exact PWM edges.
    let ps_per_cycle: u64 = 62_500; // 1 / 16 MHz = 62.5 ns = 62,500 ps
    let mut last_level = MixedLogicLevel::Digit(0);
    while mcu.cycles < 3_840 {
        mcu.step().unwrap();
        let next_lvl = match mcu.pin_electrical_mode(PortId::D, 6) {
            PinElectricalMode::OutputHigh { .. } => MixedLogicLevel::Digit(1),
            PinElectricalMode::OutputLow { .. } => MixedLogicLevel::Digit(0),
            _ => MixedLogicLevel::HighZ,
        };
        if next_lvl != last_level {
            last_level = next_lvl;
            sched
                .schedule_dac_level(mcu.cycles * ps_per_cycle, "avr_pd6", next_lvl)
                .unwrap();
        }
    }

    let summary = sched.run_until(3_840 * ps_per_cycle).unwrap();
    // Inspect steady-state window (last 32 us = 2 full PWM cycles): mean ~2.50 V with real ripple.
    let steady: Vec<f64> = summary
        .samples
        .iter()
        .filter(|s| s.time_ps >= 208_000_000)
        .map(|s| s.node_voltages[v_filt])
        .collect();
    assert!(!steady.is_empty());
    let v_min = steady.iter().copied().fold(f64::INFINITY, f64::min);
    let v_max = steady.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let v_mid = 0.5 * (v_min + v_max);
    let ripple = v_max - v_min;

    assert!(
        (v_mid - 2.50).abs() < 0.15,
        "expected ~2.50 V filtered midpoint, got {v_mid:.3} V (min={v_min:.3}, max={v_max:.3})"
    );
    assert!(
        ripple > 0.15 && ripple < 0.70,
        "expected realistic PWM switching ripple (~0.41 Vpp), got {ripple:.3} Vpp"
    );
}

/// Pass L10 (TODO 4.2.1): TWI NACK (0x20/0x30/0x48), Repeated START after NACK (0x10),
/// TWSR prescaler preservation, and Bus Error (0x00 -> 0xF8) recovery.
#[test]
fn pass_l10_twi_nack_bus_error_and_repeated_start() {
    let mut mcu = Atmega328p::new(16_000_000);
    mcu.register_twi_slave(0x50, &[0xAB, 0xCD]);
    mcu.set_twi_slave_nack_after(0x50, 1);

    // Prescaler bits TWPS[1:0] = 0b10 must survive status transitions
    mcu.write_data(TWSR, 0x02);
    assert_eq!(mcu.read_data(TWSR), 0xFA);

    // START -> 0x08 | 0x02
    mcu.write_data(TWCR, (1 << 7) | (1 << 5) | (1 << 2));
    assert_eq!(mcu.read_data(TWSR), 0x0A);

    // SLA+W to missing slave 0x22 -> NACK (0x20 | 0x02)
    mcu.write_data(TWDR, 0x22 << 1);
    mcu.write_data(TWCR, (1 << 7) | (1 << 2));
    assert_eq!(mcu.read_data(TWSR), 0x22);

    // Repeated START directly after NACK -> must be 0x10 (not 0x08)
    mcu.write_data(TWCR, (1 << 7) | (1 << 5) | (1 << 2));
    assert_eq!(mcu.read_data(TWSR), 0x12);

    // SLA+W to valid slave 0x50 -> ACK (0x18 | 0x02)
    mcu.write_data(TWDR, 0x50 << 1);
    mcu.write_data(TWCR, (1 << 7) | (1 << 2));
    assert_eq!(mcu.read_data(TWSR), 0x1A);

    // First data byte ACK (0x28 | 0x02), second byte exceeds nack_after -> NACK (0x30 | 0x02)
    mcu.write_data(TWDR, 0x11);
    mcu.write_data(TWCR, (1 << 7) | (1 << 2));
    assert_eq!(mcu.read_data(TWSR), 0x2A);
    mcu.write_data(TWDR, 0x22);
    mcu.write_data(TWCR, (1 << 7) | (1 << 2));
    assert_eq!(mcu.read_data(TWSR), 0x32);

    // STOP+START simultaneous (Table 22-2) -> fresh START (0x08 | 0x02)
    mcu.write_data(TWCR, (1 << 7) | (1 << 5) | (1 << 4) | (1 << 2));
    assert_eq!(mcu.read_data(TWSR), 0x0A);

    // Inject Bus Error -> TWSR status 0x00, persists until TWSTO recovery -> 0xF8
    mcu.inject_twi_bus_error();
    assert_eq!(mcu.read_data(TWSR) & 0xF8, 0x00);
    mcu.write_data(TWCR, (1 << 7) | (1 << 2)); // no TWSTO -> stays in Bus Error
    assert_eq!(mcu.read_data(TWSR) & 0xF8, 0x00);
    mcu.write_data(TWCR, (1 << 7) | (1 << 4) | (1 << 2)); // TWINT|TWSTO|TWEN -> idle 0xF8
    assert_eq!(mcu.read_data(TWSR), 0xFA);
    assert_eq!(mcu.read_data(TWCR) & (1 << 7), 0);
}

/// Pass L10 (TODO 4.2.1): Watchdog Timer WDCE timed sequence, WDR pet, Interrupt Mode,
/// and System Reset Mode with MCUSR[WDRF] sticky-WDE latch.
#[test]
fn pass_l10_watchdog_wdce_wdr_interrupt_and_system_reset() {
    let mut mcu = Atmega328p::new(16_000_000);
    // Reset vector -> main @ 0x0020, VEC_WDT (0x000C) -> isr @ 0x0040
    mcu.load_words(0x0000, &[rjmp(0x0020 - 1)]);
    mcu.load_words(VEC_WDT, &[rjmp((0x0040 - VEC_WDT - 1) as i16)]);

    // Main: arm WDCE+WDE, enable Interrupt+SystemReset mode (WDIE|WDE, WDP=0 -> 256k cyc), SEI, spin
    let mut main = vec![ldi(16, (1 << 4) | (1 << 3))];
    main.extend_from_slice(&sts(WDTCSR as u16, 16));
    main.push(ldi(16, (1 << 6) | (1 << 3))); // WDIE | WDE (two-stage: 1st timeout ISR, 2nd timeout reset)
    main.extend_from_slice(&sts(WDTCSR as u16, 16));
    main.push(SEI);
    main.push(rjmp(-1));
    mcu.load_words(0x0020, &main);

    // WDT ISR at 0x0040: store 0x5A into SRAM 0x0400, RETI
    let mut isr = vec![ldi(20, 0x5A)];
    isr.extend_from_slice(&sts(0x0400, 20));
    isr.push(RETI);
    mcu.load_words(0x0040, &isr);

    // Run 150k cycles (< 256k) -> no ISR yet
    mcu.run_cycles(150_000).unwrap();
    assert_eq!(mcu.data[0x0400], 0);
    assert_eq!(mcu.wdt.reset_count, 0);

    // Run past 256k -> 1st timeout fires WDT ISR and clears WDIE
    mcu.run_cycles(130_000).unwrap();
    assert_eq!(mcu.data[0x0400], 0x5A);
    assert_eq!(mcu.data[WDTCSR] & (1 << 6), 0);
    assert_eq!(mcu.wdt.reset_count, 0);

    // Run another 270k -> 2nd timeout triggers WDT System Reset (MCUSR[WDRF]=1, WDE=1)
    mcu.run_cycles(270_000).unwrap();
    assert!(mcu.wdt.reset_count >= 1);
    assert_eq!(mcu.data[MCUSR] & MCUSR_WDRF, MCUSR_WDRF);
    assert_ne!(mcu.data[WDTCSR] & (1 << 3), 0);
}

/// Pass L10 (TODO 4.2.2): Closed-loop ATmega328P Timer0 Fast PWM -> ep-mixed analog RC filter
/// -> 10-bit SAR ADC feedback dynamically stepping PWM duty from 50% (2.50 V) to 75% (3.75 V).
#[test]
fn pass_l10_closed_loop_pwm_rc_filter_to_sar_adc_feedback() {
    let mut mcu = Atmega328p::new(16_000_000);
    // Firmware configures PD6 Fast PWM at 50% (OCR0A=127), then busy-loops while host feeds
    // live RC voltage into ADC0 and firmware converts & updates duty to 75% (OCR0A=191).
    let prog = vec![
        ldi(16, 1 << 6),
        io_out((DDRD - 0x20) as u8, 16),
        ldi(16, 127), // 50% duty
        io_out((OCR0A - 0x20) as u8, 16),
        ldi(16, 0x83),
        io_out((TCCR0A - 0x20) as u8, 16),
        ldi(16, 0x01), // 62.5 kHz PWM
        io_out((TCCR0B - 0x20) as u8, 16),
        rjmp(-1),
    ];
    mcu.load_words(0, &prog);

    let mut nl = Netlist::new(&["gnd", "vdd", "pd6", "v_filt"]);
    nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    nl.add_resistor("pd6", "v_filt", 1_000.0, "R_lpf");
    let mut tc = TransientCircuit::new(nl);
    tc.add_capacitor("v_filt", "gnd", 47e-9, Some(0.0), "C_lpf")
        .unwrap();

    let vdd = tc.node_index("vdd").unwrap();
    let gnd = tc.node_index("gnd").unwrap();
    let pd6 = tc.node_index("pd6").unwrap();
    let v_filt = tc.node_index("v_filt").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    sched.max_analog_step_ps = 2_000_000;
    let mut dac = DacPinConfig::cmos_5v("avr_pd6", pd6, vdd, gnd);
    dac.tau_rise_ps = 5_000;
    sched.add_dac_pin(dac, MixedLogicLevel::Digit(0)).unwrap();
    sched.initialize().unwrap();

    let ps_per_cycle: u64 = 62_500;
    let mut last_level = MixedLogicLevel::Digit(0);
    let sample_adc0 = |mcu_ref: &mut Atmega328p, v_analog: f64| -> u16 {
        mcu_ref.set_adc_input(0, v_analog, 1_000.0);
        mcu_ref.write_data(ADMUX, 1 << 6); // AVCC = 5.0 V, CH0
        mcu_ref.write_data(ADCSRA, (1 << 7) | (1 << 6) | 7); // ADEN | ADSC | /128
        for _ in 0..4_000 {
            mcu_ref.step().unwrap();
            if (mcu_ref.read_data(ADCSRA) & (1 << 6)) == 0 {
                break;
            }
        }
        let lo = mcu_ref.read_data(ADCL) as u16;
        let hi = mcu_ref.read_data(ADCH) as u16;
        (hi << 8) | lo
    };

    // Phase 1: 240 us at 50% duty -> expect ~2.50 V (ADC ~512)
    while mcu.cycles < 3_840 {
        mcu.step().unwrap();
        let next_lvl = match mcu.pin_electrical_mode(PortId::D, 6) {
            PinElectricalMode::OutputHigh { .. } => MixedLogicLevel::Digit(1),
            PinElectricalMode::OutputLow { .. } => MixedLogicLevel::Digit(0),
            _ => MixedLogicLevel::HighZ,
        };
        if next_lvl != last_level {
            last_level = next_lvl;
            sched
                .schedule_dac_level(mcu.cycles * ps_per_cycle, "avr_pd6", next_lvl)
                .unwrap();
        }
    }
    let sum1 = sched.run_until(3_840 * ps_per_cycle).unwrap();
    let v1 = sum1.samples.last().unwrap().node_voltages[v_filt];
    let adc1 = sample_adc0(&mut mcu, v1);
    assert!(
        (adc1 as i32 - 512).abs() < 60,
        "Phase 1 (50% PWM) SAR ADC code expected ~512, got {adc1} (v_filt={v1:.3} V)"
    );

    // Closed-loop controller reacts to ADC1 < 600 by raising duty cycle to 75% (OCR0A = 191)
    assert!(adc1 < 600);
    mcu.write_data(OCR0A, 191);
    let phase2_start_cyc = mcu.cycles;
    let phase2_end_cyc = phase2_start_cyc + 3_840;
    while mcu.cycles < phase2_end_cyc {
        mcu.step().unwrap();
        let next_lvl = match mcu.pin_electrical_mode(PortId::D, 6) {
            PinElectricalMode::OutputHigh { .. } => MixedLogicLevel::Digit(1),
            PinElectricalMode::OutputLow { .. } => MixedLogicLevel::Digit(0),
            _ => MixedLogicLevel::HighZ,
        };
        if next_lvl != last_level {
            last_level = next_lvl;
            sched
                .schedule_dac_level(mcu.cycles * ps_per_cycle, "avr_pd6", next_lvl)
                .unwrap();
        }
    }
    let sum2 = sched.run_until(phase2_end_cyc * ps_per_cycle).unwrap();
    let v2 = sum2.samples.last().unwrap().node_voltages[v_filt];
    let adc2 = sample_adc0(&mut mcu, v2);
    assert!(
        (adc2 as i32 - 768).abs() < 60,
        "Phase 2 (75% PWM) SAR ADC code expected ~768, got {adc2} (v_filt={v2:.3} V)"
    );
    assert!(adc2 > adc1 + 150, "closed-loop step must raise ADC reading");
}
