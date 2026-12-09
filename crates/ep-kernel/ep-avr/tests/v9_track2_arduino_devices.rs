use ep_avr::asm::*;
use ep_avr::regs::*;
use ep_avr::{
    extract_board_pins, extract_pwm_duties, parse_arduino_pin_name, Atmega328p, BoardProfile,
    PortId, Ssd1306Oled,
};

#[test]
fn v9_t2_ssd1306_i2c_oled_decodes_commands_and_gddram_from_live_avr() {
    let mut mcu = Atmega328p::new(BoardProfile::UnoR3.f_cpu_hz());
    mcu.register_twi_slave(0x3C, &[]);
    let mut oled = Ssd1306Oled::new(0x3C);

    // Build AVR program sending two I2C transactions to 0x3C:
    // Tx 1: [0x00, 0xAF, 0x20, 0x00, 0xB0, 0x00, 0x10] (Display ON, Horizontal mode, Page 0, Col 0)
    // Tx 2: [0x40, 0xFF, 0xAA, 0x55] (Draw 3 vertical pixel columns in GDDRAM)
    let mut prog = Vec::new();
    let emit_tx = |p: &mut Vec<u16>, bytes: &[u8]| {
        // START: TWCR = 0xA4
        p.push(ldi(16, 0xA4));
        p.extend_from_slice(&sts(TWCR as u16, 16));
        // SLA+W (0x3C << 1 = 0x78)
        p.push(ldi(16, 0x78));
        p.extend_from_slice(&sts(TWDR as u16, 16));
        p.push(ldi(16, 0x84));
        p.extend_from_slice(&sts(TWCR as u16, 16));
        for &b in bytes {
            p.push(ldi(16, b));
            p.extend_from_slice(&sts(TWDR as u16, 16));
            p.push(ldi(16, 0x84));
            p.extend_from_slice(&sts(TWCR as u16, 16));
        }
        // STOP: TWCR = 0x94
        p.push(ldi(16, 0x94));
        p.extend_from_slice(&sts(TWCR as u16, 16));
    };

    emit_tx(&mut prog, &[0x00, 0xAF, 0x20, 0x00, 0xB0, 0x00, 0x10]);
    emit_tx(&mut prog, &[0x40, 0xFF, 0xAA, 0x55]);
    prog.push(BREAK);

    mcu.load_words(0, &prog);
    let mut cursor = 0usize;
    while !mcu.halted && mcu.cycles < 5000 {
        mcu.step().unwrap();
        if mcu.twi.active_addr != Some(0x3C) {
            if let Some(buf) = mcu.twi.slave_tx.get(&0x3C) {
                if buf.len() > cursor {
                    oled.feed_packet(&buf[cursor..]);
                    cursor = buf.len();
                }
            }
        }
    }

    assert!(mcu.halted);
    assert!(oled.display_on);
    assert_eq!(oled.transactions_received, 2);
    assert_eq!(oled.gddram[0], 0xFF);
    assert_eq!(oled.gddram[1], 0xAA);
    assert_eq!(oled.gddram[2], 0x55);
    assert!(oled.pixel_at(0, 0) && oled.pixel_at(0, 7));
    assert!(!oled.pixel_at(1, 0) && oled.pixel_at(1, 1));
    assert_eq!(oled.lit_pixel_count(), 16);
}

#[test]
fn v9_t2_board_pins_pwm_duties_and_profiles() {
    assert_eq!(parse_arduino_pin_name("D13"), Some((PortId::B, 5)));
    assert_eq!(parse_arduino_pin_name("a0"), Some((PortId::C, 0)));
    assert_eq!(parse_arduino_pin_name("D2"), Some((PortId::D, 2)));
    assert_eq!(BoardProfile::ProMini3v3.f_cpu_hz(), 8_000_000);

    let mut mcu = Atmega328p::new(16_000_000);
    // Set D13 (PB5) HIGH and D6 (PD6/OC0A) Fast-PWM 50% (128/255)
    let prog = vec![
        ldi(16, 1 << 5),
        io_out((DDRB - 0x20) as u8, 16),
        io_out((PORTB - 0x20) as u8, 16),
        ldi(16, 1 << 6),
        io_out((DDRD - 0x20) as u8, 16),
        ldi(16, 128),
        io_out((OCR0A - 0x20) as u8, 16),
        ldi(16, 0x83),
        io_out((TCCR0A - 0x20) as u8, 16),
        BREAK,
    ];
    mcu.load_words(0, &prog);
    mcu.run_cycles(500).unwrap();

    let pwm = extract_pwm_duties(&mcu);
    assert!((pwm["D6"] - 128.0 / 255.0).abs() < 1e-6);

    let pins = extract_board_pins(&mcu);
    assert_eq!(pins.len(), 20);
    let d13 = pins.iter().find(|p| p.name == "D13").unwrap();
    assert!(d13.is_output && d13.high && (d13.voltage_v - 5.0).abs() < 1e-6);
}
