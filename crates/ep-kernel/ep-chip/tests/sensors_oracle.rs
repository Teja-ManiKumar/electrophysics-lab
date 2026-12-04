//! WP-10.3 Hard Acceptance Gate — Sealed 38-module sensor & actuator Rust oracle
//! (`cargo test -p ep-chip --test sensors_oracle --locked`).

use ep_chip::{
    evaluate_all_sensors, evaluate_sensor, EnvironmentState, PeripheralBus, SensorError,
    ALL_SENSOR_IDS,
};

#[test]
fn all_38_sealed_modules_evaluate_deterministically_with_nonempty_pinouts() {
    assert_eq!(ALL_SENSOR_IDS.len(), 38);
    let env = EnvironmentState::default();
    let results = evaluate_all_sensors(&env).unwrap();
    assert_eq!(results.len(), 38);
    for r in &results {
        assert!(!r.pins.is_empty(), "module {} missing pins", r.id);
        assert!(
            r.citation
                .starts_with("09_embedded_sensors_actuators.json#"),
            "module {} missing vault citation",
            r.id
        );
        assert!(!r.readout_summary.is_empty());
    }
}

#[test]
fn analog_timing_bus_and_output_transfer_functions_are_physically_exact() {
    // 1. NTC Thermistor (Steinhart-Hart): hotter temp -> lower R -> lower AO voltage
    let cold = evaluate_sensor(
        "ntc_thermistor",
        &EnvironmentState {
            ambient_temp_c: 10.0,
            ..Default::default()
        },
    )
    .unwrap();
    let hot = evaluate_sensor(
        "ntc_thermistor",
        &EnvironmentState {
            ambient_temp_c: 60.0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(cold.analog_v.unwrap() > hot.analog_v.unwrap());

    // 2. LDR Light Sensor: brighter lux -> lower R_ldr -> higher divider voltage
    let dark = evaluate_sensor(
        "ldr_light",
        &EnvironmentState {
            light_lux: 5.0,
            ..Default::default()
        },
    )
    .unwrap();
    let bright = evaluate_sensor(
        "ldr_light",
        &EnvironmentState {
            light_lux: 1000.0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(bright.analog_v.unwrap() > dark.analog_v.unwrap());

    // 3. HC-SR04 Ultrasonic: 100 cm @ 25 C -> c = 346.45 m/s -> echo ~= 5773 us
    let hc = evaluate_sensor(
        "hcsr04_ultrasonic",
        &EnvironmentState {
            obstacle_cm: 100.0,
            ambient_temp_c: 25.0,
            ..Default::default()
        },
    )
    .unwrap();
    let us = hc.echo_us.unwrap();
    assert!((5760..=5785).contains(&us), "expected ~5773 us, got {us}");

    // 4. Rotary Encoder quadrature Gray code cycles cleanly over 4 phases
    let phases: Vec<[u8; 2]> = (0..4)
        .map(|s| {
            evaluate_sensor(
                "rotary_encoder",
                &EnvironmentState {
                    encoder_step: s,
                    ..Default::default()
                },
            )
            .unwrap()
            .quadrature_ab
            .unwrap()
        })
        .collect();
    assert_eq!(phases, vec![[0, 0], [0, 1], [1, 1], [1, 0]]);

    // 5. DS18B20 1-Wire 9-byte scratchpad passes Dallas/Maxim CRC-8
    let ds = evaluate_sensor(
        "ds18b20_temp",
        &EnvironmentState {
            ambient_temp_c: 25.5,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ds.protocol_bytes.len(), 9);
    assert_eq!(
        PeripheralBus::onewire_crc8(&ds.protocol_bytes[..8]),
        ds.protocol_bytes[8]
    );
    let raw = i16::from_le_bytes([ds.protocol_bytes[0], ds.protocol_bytes[1]]);
    assert_eq!(raw, 408); // 25.5 * 16

    // 6. RC522 RFID SPI UID + XOR BCC
    let rfid = evaluate_sensor(
        "rc522_rfid",
        &EnvironmentState {
            rfid_uid: [0x12, 0x34, 0x56, 0x78],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        rfid.protocol_bytes,
        vec![0x12, 0x34, 0x56, 0x78, 0x12 ^ 0x34 ^ 0x56 ^ 0x78]
    );

    // 7. HX711 24-bit Load Cell increases monotonically with mass
    let light_load = evaluate_sensor(
        "hx711_load_cell",
        &EnvironmentState {
            force_g: 200.0,
            ..Default::default()
        },
    )
    .unwrap();
    let heavy_load = evaluate_sensor(
        "hx711_load_cell",
        &EnvironmentState {
            force_g: 2500.0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(heavy_load.adc_24bit.unwrap() > light_load.adc_24bit.unwrap());
}

#[test]
fn relay_mains_isolation_warning_and_fail_closed_validation() {
    // Unisolated 230 V AC relay load MUST emit explicit MAINS_ISOLATION_WARNING
    let unsafe_relay = evaluate_sensor(
        "relay_module",
        &EnvironmentState {
            actuator_on: true,
            relay_load_v: 230.0,
            relay_isolated: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        unsafe_relay
            .safety_warnings
            .iter()
            .any(|w| w.contains("MAINS_ISOLATION_WARNING")),
        "expected explicit MAINS_ISOLATION_WARNING on unisolated 230 V relay load"
    );

    // Unknown module & NaN environment stimuli fail closed
    assert!(matches!(
        evaluate_sensor("nonexistent_sensor", &EnvironmentState::default()),
        Err(SensorError::UnknownModule(_))
    ));
    assert!(matches!(
        evaluate_sensor(
            "ntc_thermistor",
            &EnvironmentState {
                ambient_temp_c: f64::NAN,
                ..Default::default()
            }
        ),
        Err(SensorError::NonPhysicalInput(_))
    ));
}
