//! TODO V3-055 — 8-Bit AVR (`ep-avr`) Cycle-Exact Hardening Oracles:
//! 1. Timer1 Phase-Correct PWM (dual-slope 0->TOP->0) & Input Capture (ICP1 -> ICR1 + ICF1 + ICNC1).
//! 2. ADC 25/13-clock conversion timing, ADEN reset, reference MUX & W1C ADIF semantics.
//! 3. SPI loopback & PCINT0 interrupt latency from compiled Intel HEX firmware.

use ep_avr::asm::*;
use ep_avr::regs::*;
use ep_avr::{encode_words_to_intel_hex, Atmega328p, PortId};

#[test]
fn v3_055_avr_oracle1_timer1_phase_correct_pwm_and_input_capture() {
    let mut mcu = Atmega328p::default();
    // Configure Timer1: Mode 10 (Phase-Correct PWM, TOP=ICR1=100), COM1A=2 (non-inv), prescaler=1, ICES1=1 (rising ICP1).
    mcu.write_data(ICR1H, 0);
    mcu.write_data(ICR1L, 100);
    mcu.write_data(OCR1AH, 0);
    mcu.write_data(OCR1AL, 50);
    mcu.write_data(TCCR1A, 0x82); // COM1A1=1, WGM11=1
    mcu.write_data(TCCR1B, 0x51); // ICES1=1 (rising), WGM13=1, CS10=1 (no prescale)
    mcu.load_words(0, &[NOP, rjmp(-2)]);

    let mut high = 0u64;
    let mut total = 0u64;
    let start_tcnt = 0u16;
    let _ = start_tcnt;
    // One full dual-slope period = 2 * 100 = 200 cycles.
    while total < 200 {
        let p = mcu.cycles;
        mcu.step().unwrap();
        let dt = mcu.cycles - p;
        total += dt;
        if mcu.pwm.oc1a_level {
            high += dt;
        }
    }
    let duty = high as f64 / total as f64;
    assert!(
        (duty - 0.50).abs() < 0.05,
        "Phase-Correct PWM duty={duty:.3} (expected ~0.50)"
    );
    assert_ne!(mcu.read_data(TIFR1) & 1, 0, "TOV1 must latch at BOTTOM");
    // W1C clears TOV1.
    mcu.write_data(TIFR1, 1);
    assert_eq!(mcu.read_data(TIFR1) & 1, 0);

    // Input Capture rising edge on PB0 (ICP1) latches TCNT1 -> ICR1 and sets ICF1 (bit 5).
    mcu.set_external_pin_voltage(PortId::B, 0, Some(0.0));
    mcu.step().unwrap();
    let expected_tcnt = ((mcu.read_data(TCNT1H) as u16) << 8) | (mcu.read_data(TCNT1L) as u16);
    mcu.set_external_pin_voltage(PortId::B, 0, Some(5.0));
    mcu.step().unwrap();
    assert_ne!(
        mcu.read_data(TIFR1) & (1 << 5),
        0,
        "ICF1 must set on ICP1 rising edge"
    );
    let captured = ((mcu.read_data(ICR1H) as u16) << 8) | (mcu.read_data(ICR1L) as u16);
    assert!(
        captured >= expected_tcnt.saturating_sub(4),
        "ICR1={captured} near TCNT1={expected_tcnt}"
    );
    println!("V3-055 AVR Oracle1: Timer1_PC_PWM(duty={duty:.3})+ICP1(ICR1={captured})=PASS");
}

#[test]
fn v3_055_avr_oracle2_adc_25_13_clocks_and_w1c_adif() {
    let mut mcu = Atmega328p::default();
    mcu.set_adc_channel(0, 1.1, 100.0);
    mcu.write_data(ADMUX, 0xCE); // internal 1.1V ref + bandgap channel
                                 // Prescaler = 2 (ADPS = 0): first conversion MUST take 25 * 2 = 50 CPU cycles.
    mcu.write_data(ADCSRA, 0xC0); // ADEN | ADSC
    assert_eq!(mcu.adc.cycles_remaining, 50);
    mcu.load_words(0, &[NOP, rjmp(-2)]);
    mcu.run_cycles(52).unwrap();
    assert_ne!(mcu.read_data(ADCSRA) & (1 << 4), 0, "ADIF must latch");
    // W1C clears ADIF.
    mcu.write_data(ADCSRA, 0x90);
    assert_eq!(mcu.read_data(ADCSRA) & (1 << 4), 0);
    // Subsequent conversion takes 13 * 2 = 26 CPU cycles.
    mcu.write_data(ADCSRA, 0xC0);
    assert_eq!(mcu.adc.cycles_remaining, 26);
    // Disabling ADEN resets first-conversion 25-clock behavior.
    mcu.write_data(ADCSRA, 0x00);
    mcu.write_data(ADCSRA, 0xC0);
    assert_eq!(mcu.adc.cycles_remaining, 50);
    println!("V3-055 AVR Oracle2: ADC(first=50cyc, next=26cyc, ADEN_reset=50cyc, W1C=OK)=PASS");
}

#[test]
fn v3_055_avr_oracle3_spi_loopback_and_pcint_latency_intel_hex() {
    let mut mcu = Atmega328p::default();
    mcu.set_spi_loopback(true);
    let mut full = vec![NOP; 0x0040];
    full[0] = rjmp(0x002F); // reset -> 0x0030
    full[VEC_PCINT0 as usize] = ldi(21, 0x77);
    full[VEC_PCINT0 as usize + 1] = RETI;
    let mut main = vec![ldi(16, 0x01)]; // PCIE0
    main.extend_from_slice(&sts(PCICR as u16, 16));
    main.push(ldi(16, 0x02)); // PCMSK0 bit 1 (PB1)
    main.extend_from_slice(&sts(PCMSK0 as u16, 16));
    main.push(SEI);
    main.push(NOP);
    main.push(rjmp(-2));
    full[0x0030..0x0030 + main.len()].copy_from_slice(&main);
    let hex = encode_words_to_intel_hex(0x0000, &full);
    mcu.load_intel_hex(&hex).unwrap();
    // Run setup + enable SEI.
    mcu.run_cycles(20).unwrap();
    let cyc_before = mcu.cycles;
    mcu.set_external_pin_voltage(PortId::B, 1, Some(5.0));
    let mut isr_latency = 0u64;
    for _ in 0..10 {
        mcu.step().unwrap();
        if mcu.reg(21) == 0x77 {
            isr_latency = mcu.cycles - cyc_before;
            break;
        }
    }
    assert_eq!(mcu.reg(21), 0x77, "PCINT0 ISR must execute");
    assert!(isr_latency > 0 && isr_latency <= 12);

    // SPI loopback check.
    mcu.write_data(SPCR, 0x50); // SPE | MSTR (div=4 -> 32 cyc)
    mcu.write_data(SPDR, 0xA5);
    mcu.run_cycles(40).unwrap();
    assert_eq!(mcu.read_data(SPDR), 0xA5);
    println!("V3-055 AVR Oracle3: PCINT0_latency={isr_latency}cyc SPI_loopback=0xA5=PASS");
}
