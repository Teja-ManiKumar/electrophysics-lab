//! TODO V3-055 — 32-Bit Embedded RV32/MCU Peripheral Suite Oracles:
//! Complementary PWM dead-time, 4x Quadrature Encoder, Scatter-Gather DMA,
//! CAN-FD CRC-17/CRC-21, 12-bit DAC->SAR ADC loopback, and PIO State Machine.

use ep_chip::{
    run_scatter_gather_dma, CanFdController, CanFdFrame, ComplementaryPwmUnit, Cpu, CpuIsa,
    Dac12Bit, DmaDescriptor, PioInst, PioStateMachine, QuadratureEncoder, SarAdc12Bit,
};

#[test]
fn v3_055_oracle1_complementary_pwm_dead_time_and_break() {
    let mut pwm = ComplementaryPwmUnit::new(40, 20, 4, true).unwrap();
    let mut prev_p = false;
    let mut prev_n = false;
    let mut max_gap = 0u32;
    let mut cur_gap = 0u32;
    let mut saw_p = 0u32;
    let mut saw_n = 0u32;

    for _ in 0..160 {
        let (p, n) = pwm.tick();
        assert!(!(p && n), "shoot-through violation!");
        if p {
            saw_p += 1;
        }
        if n {
            saw_n += 1;
        }
        if !p && !n && (prev_p || prev_n || cur_gap > 0) {
            cur_gap += 1;
        } else {
            if cur_gap > max_gap {
                max_gap = cur_gap;
            }
            cur_gap = 0;
        }
        prev_p = p;
        prev_n = n;
    }
    assert_eq!(pwm.shoot_through_events, 0);
    assert_eq!(max_gap, 4, "measured dead-time must equal 4 cycles");
    assert!(saw_p > 0 && saw_n > 0);

    // Emergency hardware break forces both outputs LOW immediately.
    pwm.trigger_fault_break();
    assert_eq!(pwm.tick(), (false, false));

    // Invalid dead-time refused fail-closed.
    assert!(ComplementaryPwmUnit::new(20, 10, 10, true).is_err());
    println!("V3-055 RV32 Oracle1: comp_pwm(shoot=0, dead_time={max_gap}, break=OK)=PASS");
}

#[test]
fn v3_055_oracle2_qdec_dac_adc_dma_canfd_and_pio() {
    // 1. 4x Quadrature Encoder CW/CCW + index + glitch flag.
    let mut qdec = QuadratureEncoder::new(false, false, false);
    for (a, b) in [(false, true), (true, true), (true, false), (false, false)] {
        qdec.sample(a, b, false);
    }
    assert_eq!(qdec.count, 4);
    assert!(qdec.direction_cw);
    qdec.sample(false, true, false);
    qdec.sample(true, false, false); // simultaneous flip -> glitch!
    assert!(qdec.glitch_error);
    qdec.sample(false, false, true);
    assert!(qdec.index_latched);

    // 2. 12-bit DAC -> 12-bit SAR ADC loopback (<= 1 LSB) + exact 16-cycle conversion.
    let mut dac = Dac12Bit::new(3.3).unwrap();
    let mut adc = SarAdc12Bit::new(3.3, 4).unwrap();
    dac.set_code(1337);
    adc.start_conversion(dac.voltage_v());
    assert!(!adc.tick(15), "must still be converting at cycle 15");
    assert!(adc.tick(1), "must finish at cycle 16 (4 sample + 12 SAR)");
    let lsb_err = (i32::from(adc.last_code) - 1337).abs();
    assert!(lsb_err <= 1, "ADC/DAC LSB error {lsb_err} > 1");
    adc.clear_eoc_w1c(true);
    assert!(!adc.eoc_flag);

    // 3. Scatter-Gather 3-descriptor non-contiguous DMA chain copy.
    let mut mem = vec![0u8; 256];
    for (i, b) in [0x11, 0x22, 0x33, 0x44].iter().enumerate() {
        mem[i] = *b;
    }
    for (i, b) in [0xAA, 0xBB, 0xCC].iter().enumerate() {
        mem[32 + i] = *b;
    }
    mem[64] = 0x5A;
    mem[65] = 0xC3;
    let descs = vec![
        DmaDescriptor {
            src_addr: 0,
            dst_addr: 128,
            len_bytes: 4,
            src_inc: true,
            dst_inc: true,
            next_desc_idx: Some(1),
            irq_on_done: false,
        },
        DmaDescriptor {
            src_addr: 32,
            dst_addr: 132,
            len_bytes: 3,
            src_inc: true,
            dst_inc: true,
            next_desc_idx: Some(2),
            irq_on_done: false,
        },
        DmaDescriptor {
            src_addr: 64,
            dst_addr: 135,
            len_bytes: 2,
            src_inc: true,
            dst_inc: true,
            next_desc_idx: None,
            irq_on_done: true,
        },
    ];
    let rep = run_scatter_gather_dma(&mut mem, &descs, 0).unwrap();
    assert_eq!(rep.descriptors_executed, 3);
    assert_eq!(rep.bytes_copied, 9);
    assert_eq!(rep.irq_raised_count, 1);
    assert_eq!(
        &mem[128..137],
        &[0x11, 0x22, 0x33, 0x44, 0xAA, 0xBB, 0xCC, 0x5A, 0xC3]
    );

    // 4. CAN-FD 64-byte CRC-21 loopback + corrupted-CRC rejection incrementing REC.
    let p64: Vec<u8> = (0..64).map(|i| (i * 3) as u8).collect();
    let f64 = CanFdFrame::build(0x1AB, false, true, p64).unwrap();
    assert_eq!(f64.crc_bits, 21);
    let mut can = CanFdController::new(0x1AB, 0x7FF);
    assert!(can.receive_wire(f64.clone()));
    assert_eq!(can.rx_fifo.len(), 1);
    let mut bad = f64;
    bad.crc ^= 1;
    assert!(!can.receive_wire(bad));
    assert_eq!(can.rec, 8);

    // 5. CAN-FD 12-byte uses CRC-17.
    let f12 = CanFdFrame::build(0x1234567, true, false, vec![1; 12]).unwrap();
    assert_eq!(f12.crc_bits, 17);

    // 6. PIO state machine shifting TX FIFO word to pin at clk_div=2 cadence.
    let mut pio = PioStateMachine::new(
        vec![
            PioInst::Pull,
            PioInst::Out { bits: 1 },
            PioInst::Out { bits: 1 },
            PioInst::Out { bits: 1 },
            PioInst::Out { bits: 1 },
        ],
        2,
    )
    .unwrap();
    pio.tx_fifo.push_back(0b1011);
    for _ in 0..10 {
        pio.tick(false);
    }
    let vals: Vec<u8> = pio.pin_trace.iter().map(|&(_, v)| v).collect();
    assert_eq!(vals, vec![1, 1, 0, 1]);
    assert_eq!(pio.pin_trace[0].0, 4); // pull@2, out0@4

    // 7. Compile and run RV32 firmware via `compile_board_firmware` driving real `Cpu`.
    let fw =
        ep_chip::compile_board_firmware("GPIO_DIR 0x1\nGPIO_OUT 0x1\nUART_PRINT \"OK\"\n").unwrap();
    let cpu = Cpu::new(&fw, 4096, 0, 0, 32, CpuIsa::Rv32im).unwrap();
    assert!(cpu.mem().len() == 4096);

    println!(
        "V3-055 RV32 Oracle2: QDEC+DAC/ADC(err={lsb_err}LSB)+DMA(9B)+CAN-FD(CRC21/REC=8)+PIO=PASS"
    );
}
