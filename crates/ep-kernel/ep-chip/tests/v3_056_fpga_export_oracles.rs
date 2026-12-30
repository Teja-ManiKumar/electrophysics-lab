//! TODO V3-056 — FPGA Prototyping Export & Virtual Host-Bridge Logic Analyzer Oracles.

use ep_chip::{
    export_fpga_prototype, reference_rv32_uart_spi_soc_spec, BridgeTxnKind, CaptureState,
    CsrAccessPolicy, FpgaArchFamily, OnChipTraceBuffer, PinConstraint, SignalProbe,
    TriggerCondition, VirtualHostBridge,
};

#[test]
fn v3_056_oracle1_fpga_bundle_ports_and_constraints() {
    let (soc, board, _rtl) = reference_rv32_uart_spi_soc_spec();
    let bundle = export_fpga_prototype(&soc, &board).expect("nominal FPGA export must succeed");

    assert_eq!(bundle.top_module_name, "ep_fpga_top_ep_rv32_uart_spi_soc");
    assert_eq!(bundle.arch_family, FpgaArchFamily::GenericLut6SramFpga);
    assert_eq!(bundle.validated_port_count, soc.ports.len());
    assert_eq!(bundle.validated_pin_count, board.pins.len());
    assert_eq!(bundle.clock_divider, 4);
    assert!((bundle.osc_period_ns - 10.0).abs() < 1e-9);
    assert!((bundle.soc_period_ns - 40.0).abs() < 1e-9);

    // Every SoC port must appear in wrapper Verilog and constraint files.
    assert!(bundle.clk_rst_mgr_verilog.contains("rst_sync_ff1"));
    assert!(bundle.clk_rst_mgr_verilog.contains("rst_sync_ff2"));
    assert!(bundle
        .wrapper_verilog
        .contains("ep_fpga_clk_rst_mgr u_clk_rst"));
    assert!(bundle
        .wrapper_verilog
        .contains("ep_rv32_uart_spi_soc u_soc_core"));
    for port in &soc.ports {
        assert!(
            bundle.wrapper_verilog.contains(&format!(".{}(", port.name)),
            "wrapper missing port connection for {}",
            port.name
        );
    }
    for pc in &board.pins {
        assert!(
            bundle.xdc_constraints.contains(&pc.package_pin),
            "XDC missing pin {}",
            pc.package_pin
        );
        assert!(
            bundle.pcf_constraints.contains(&pc.package_pin),
            "PCF missing pin {}",
            pc.package_pin
        );
    }
    assert!(bundle
        .sdc_constraints
        .contains("create_clock -name sys_clk -period 40.000"));
    assert!(bundle
        .xdc_constraints
        .contains("set_false_path -from [get_ports rst_n]"));
    println!(
        "V3-056 O1: ports={} pins={} div={} osc={}ns soc={}ns PASS",
        bundle.validated_port_count,
        bundle.validated_pin_count,
        bundle.clock_divider,
        bundle.osc_period_ns,
        bundle.soc_period_ns
    );
}

#[test]
fn v3_056_oracle3_virtual_host_bridge_and_triggered_vcd() {
    let probes = vec![
        SignalProbe {
            name: "pc".into(),
            width: 32,
        },
        SignalProbe {
            name: "bus_valid".into(),
            width: 1,
        },
        SignalProbe {
            name: "bus_addr".into(),
            width: 32,
        },
        SignalProbe {
            name: "bus_wdata".into(),
            width: 32,
        },
        SignalProbe {
            name: "uart_tx".into(),
            width: 8,
        },
        SignalProbe {
            name: "spi_mosi".into(),
            width: 8,
        },
    ];
    let trace = OnChipTraceBuffer::new(
        probes,
        6,
        2,
        TriggerCondition::Equals {
            signal: "bus_addr".into(),
            value: 0x4000_1004,
        },
    )
    .expect("valid trace buffer");
    let mut bridge = VirtualHostBridge::new(trace);

    bridge.register_csr(0x00, "ID", 0xE905_6001, CsrAccessPolicy::ReadOnly);
    bridge.register_csr(0x04, "CTRL", 0x0000_0000, CsrAccessPolicy::ReadWrite);
    bridge.register_csr(
        0x08,
        "IRQ_FLAG",
        0x0000_000F,
        CsrAccessPolicy::WriteOneToClear,
    );

    // Policy enforcement checks.
    assert!(
        bridge.poke_csr(0x00, 0x1234).is_err(),
        "RO CSR must refuse writes"
    );
    assert_eq!(bridge.peek_csr(0x00).unwrap(), 0xE905_6001);
    assert_eq!(bridge.poke_csr(0x04, 0x55AA).unwrap(), 0x55AA);
    assert_eq!(bridge.peek_csr(0x04).unwrap(), 0x55AA);
    assert_eq!(
        bridge.poke_csr(0x08, 0x0005).unwrap(),
        0x000A,
        "W1C must clear only written 1s"
    );

    // UART & SPI virtual host tunneling.
    bridge.uart_tx_host_to_soc(b'H');
    assert_eq!(bridge.uart_pop_for_soc(), Some(b'H'));
    bridge.uart_push_from_soc(b'K');
    assert_eq!(bridge.uart_rx_soc_to_host(), Some(b'K'));
    bridge.spi_queue_miso(0xA5);
    assert_eq!(bridge.spi_transfer(0x5A), 0xA5);

    // Armed pre/post-trigger capture.
    bridge.arm_capture();
    bridge.step_probe(0x100, true, 0x4000_0000, 0x11, b'A', 0x01);
    bridge.step_probe(0x104, true, 0x4000_0004, 0x22, b'B', 0x02);
    bridge.step_probe(0x108, true, 0x4000_0008, 0x33, b'C', 0x03);
    let trigger_cyc = bridge.cycle();
    bridge.step_probe(0x10C, true, 0x4000_1004, 0xDEAD_BEEF, b'D', 0x5A);
    bridge.step_probe(0x110, true, 0x4000_1008, 0x44, b'E', 0x05);
    bridge.step_probe(0x114, true, 0x4000_100C, 0x55, b'F', 0x06);
    bridge.step_probe(0x118, false, 0x4000_1010, 0x66, b'G', 0x07);

    let rep = bridge.capture_report();
    assert_eq!(rep.state, CaptureState::Captured);
    assert!(rep.triggered);
    assert_eq!(rep.trigger_cycle, Some(trigger_cyc));
    assert_eq!(rep.captured_samples, 6);
    let samples = bridge.trace_samples();
    assert_eq!(samples[0].values["bus_addr"], 0x4000_0004);
    assert_eq!(samples[2].values["bus_addr"], 0x4000_1004);
    assert_eq!(samples[2].values["bus_wdata"], 0xDEAD_BEEF);

    let vcd = bridge.export_vcd("ep_fpga_la");
    assert!(vcd.contains("$timescale 1ns $end"));
    assert!(vcd.contains("$scope module ep_fpga_la $end"));
    assert!(vcd.contains("$var wire 32"));
    assert!(vcd.contains(&format!("#{trigger_cyc}")));
    assert!(vcd.contains("11011110101011011011111011101111")); // 0xDEADBEEF

    assert!(bridge
        .audit_log()
        .iter()
        .any(|r| r.kind == BridgeTxnKind::CsrWrite));
    assert!(bridge
        .audit_log()
        .iter()
        .any(|r| r.kind == BridgeTxnKind::UartHostTx));
    assert!(bridge
        .audit_log()
        .iter()
        .any(|r| r.kind == BridgeTxnKind::SpiTransfer));
    println!(
        "V3-056 O3: captured={} trigger_cyc={} audit_entries={} vcd_bytes={} PASS",
        rep.captured_samples,
        trigger_cyc,
        bridge.audit_log().len(),
        vcd.len()
    );
}

#[test]
fn v3_056_oracle4_fail_closed_negative_controls() {
    let (soc, board, _) = reference_rv32_uart_spi_soc_spec();

    // 1. Unknown port referenced in pin constraint.
    let mut bad_port = board.clone();
    bad_port.pins.push(PinConstraint {
        port_name: "ghost_pin".into(),
        bit_index: None,
        package_pin: "Z99".into(),
        io_standard: "LVCMOS33".into(),
    });
    assert!(export_fpga_prototype(&soc, &bad_port)
        .unwrap_err()
        .contains("unknown SoC port"));

    // 2. Physical package pin collision.
    let mut dup_pin = board.clone();
    dup_pin.pins[1].package_pin = dup_pin.pins[0].package_pin.clone();
    assert!(export_fpga_prototype(&soc, &dup_pin)
        .unwrap_err()
        .contains("collision"));

    // 3. Multi-bit width mismatch (out-of-bounds bit_index and missing bit_index).
    let mut bad_bit = board.clone();
    bad_bit.pins[7].bit_index = Some(2);
    assert!(export_fpga_prototype(&soc, &bad_bit)
        .unwrap_err()
        .contains("out of bounds"));
    let mut no_bit = board.clone();
    no_bit.pins[7].bit_index = None;
    assert!(export_fpga_prototype(&soc, &no_bit)
        .unwrap_err()
        .contains("bit_index"));

    // 4. Non-physical clock frequency.
    let mut bad_clk = board.clone();
    bad_clk.target_soc_clk_mhz = 0.0;
    assert!(export_fpga_prototype(&soc, &bad_clk)
        .unwrap_err()
        .contains("> 0"));
    let mut nan_clk = board;
    nan_clk.input_osc_mhz = f64::NAN;
    assert!(export_fpga_prototype(&soc, &nan_clk)
        .unwrap_err()
        .contains("finite"));

    println!("V3-056 O4: all 6 fail-closed negative controls refused PASS");
}
