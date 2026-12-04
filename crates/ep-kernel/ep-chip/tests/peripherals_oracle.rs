//! WP-10.2 Hard Acceptance Gate — Standalone MCU peripheral bus Rust oracle
//! (`cargo test -p ep-chip --test peripherals_oracle --locked`).

use ep_chip::{
    compile_board_firmware, GpioMode, McuCore, PeripheralBus, PeripheralError, REG_GPIO_FAULT,
    REG_GPIO_IN,
};

#[test]
fn adc_conversion_pwm_duty_and_gpio_debounce_are_exact() {
    let mut bus = PeripheralBus::new(16_000_000, 3.3);
    bus.debounce_cycles = 5;
    bus.configure_gpio(2, GpioMode::Input, 3.3).unwrap();

    // Mechanical contact bounce shorter than 5 cycles MUST NOT flip debounced input
    bus.apply_gpio_voltage(2, 3.3).unwrap();
    bus.tick(3);
    assert_eq!(bus.mmio_read(REG_GPIO_IN).unwrap() & (1 << 2), 0);
    bus.apply_gpio_voltage(2, 0.0).unwrap();
    bus.tick(2);
    assert_eq!(bus.mmio_read(REG_GPIO_IN).unwrap() & (1 << 2), 0);

    // Sustained press >= 5 cycles flips debounced input cleanly
    bus.apply_gpio_voltage(2, 3.3).unwrap();
    bus.tick(5);
    assert_ne!(bus.mmio_read(REG_GPIO_IN).unwrap() & (1 << 2), 0);

    // 12-bit ADC exact conversion: 1.65 V / 3.3 V * 4095 = 2047.5 -> 2048
    let code_mid = bus.set_adc_voltage(0, 1.65).unwrap();
    assert_eq!(code_mid, 2048);
    assert_eq!(bus.set_adc_voltage(1, 0.0).unwrap(), 0);
    assert_eq!(bus.set_adc_voltage(2, 3.3).unwrap(), 4095);

    // Hardware PWM exact duty & frequency
    let pwm = bus.set_pwm(0, 1600, 400).unwrap();
    assert!((pwm.duty_ratio - 0.25).abs() < 1e-12);
    assert!((pwm.frequency_hz - 10_000.0).abs() < 1e-9);
}

#[test]
fn flags_5v_into_3v3_gpio_over_voltage_without_silent_clamping() {
    let mut bus = PeripheralBus::new(16_000_000, 3.3);
    bus.configure_gpio(4, GpioMode::Input, 3.3).unwrap();
    bus.apply_gpio_voltage(4, 5.0).unwrap();

    assert_ne!(bus.mmio_read(REG_GPIO_FAULT).unwrap() & (1 << 4), 0);
    assert!(
        bus.faults
            .iter()
            .any(|f| f.kind == "gpio_over_voltage" && f.pin_label == "GPIO4"),
        "expected explicit gpio_over_voltage fault on GPIO4"
    );

    // ADC over-voltage (> 3.6 V) must also emit explicit fault
    let _ = bus.set_adc_voltage(3, 5.0).unwrap();
    assert!(
        bus.faults
            .iter()
            .any(|f| f.kind == "adc_over_voltage" && f.pin_label == "ADC3"),
        "expected explicit adc_over_voltage fault on ADC3"
    );
}

#[test]
fn onewire_i2c_spi_uart_framing_and_unmapped_bus_refusals() {
    let mut bus = PeripheralBus::new(16_000_000, 3.3);
    bus.attach_onewire_device(0xBE, vec![0x90, 0x01, 0x4B, 0x46]);
    bus.attach_i2c_device(0x48, vec![0x19, 0x80]);
    bus.attach_spi_device(0, vec![0xA5, 0x5A]);
    bus.timer_echo_us = 580; // ~10.0 cm ultrasonic echo

    // Unmapped addresses & slave devices fail closed
    assert_eq!(
        bus.mmio_read(0x4000_07FC),
        Err(PeripheralError::UnmappedAddress(0x4000_07FC))
    );
    assert_eq!(
        bus.i2c_transfer(0x70, 0, 1),
        Err(PeripheralError::UnmappedI2cAddress(0x70))
    );
    assert_eq!(
        bus.spi_transfer(2, &[0xFF]),
        Err(PeripheralError::UnmappedSpiDevice(2))
    );

    // 1-Wire CRC-8 sanity
    let crc = PeripheralBus::onewire_crc8(&[0x28, 0xFF, 0x10, 0x20]);
    assert_ne!(crc, 0);

    // Run real compiled RV32IM firmware exercising GPIO, ADC, PWM, Timer, 1-Wire, I2C, SPI, UART
    bus.set_adc_voltage(0, 1.65).unwrap();
    let fw = r#"
        GPIO_DIR 0x0001
        GPIO_OUT 0x0001
        ADC_READ 0
        PWM_SET 0 1000 500
        TIMER_TRIG
        OW_CMD 0xBE
        I2C_READ 0x48 0x00
        SPI_XFER 0 0x9F
        UART_PRINT "EP_MCU_OK"
    "#;
    let prog = compile_board_firmware(fw).unwrap();
    let mut core = McuCore::new(&prog, bus);
    let report = core.run(10_000).unwrap();

    assert_eq!(report.registers[10], 2048); // ADC0 -> x10
    assert_eq!(report.registers[11], 0x90); // 1-Wire RX -> x11
    assert_eq!(report.registers[12], 0x19); // I2C RX -> x12
    assert_eq!(report.registers[13], 0xA5); // SPI RX -> x13
    assert_eq!(report.registers[14], 580); // Echo timer us -> x14
    assert_eq!(report.gpio_out_mask & 1, 1);
    assert_eq!(report.serial_monitor, "EP_MCU_OK\n");

    let channels: std::collections::BTreeSet<&str> = report
        .trace_events
        .iter()
        .map(|e| e.channel.as_str())
        .collect();
    for expected in [
        "GPIO0",
        "PWM0",
        "TIMER_TRIG",
        "TIMER_ECHO",
        "OW_DQ",
        "I2C_SCL",
        "I2C_SDA",
        "SPI_SCK",
        "SPI_MOSI",
        "UART_TX",
    ] {
        assert!(
            channels.contains(expected),
            "expected protocol trace channel {expected}"
        );
    }
}
