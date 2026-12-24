//! TODO V2-3.3 — Synthesizable Bus Fabric, CDC Audit, On-Chip Logic Capture &
//! GDB Remote Serial Protocol (RSP) + Loopback TCP Bridge Tests.

use ep_chip::gdb_rsp::{
    frame_rsp_packet, gdb_demo_program, parse_rsp_packet, run_gdb_rsp_demo_session,
    serve_gdb_rsp_tcp_once, GdbRspStub,
};
use ep_chip::{
    default_soc_fabric_spec, generate_fabric_rtl, BusFabricSim, CaptureState, CpuIsa,
    OnChipTraceBuffer, PmpUnit, PrivilegeMode, SignalProbe, TriggerCondition,
};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

#[test]
fn v2_3_3_typed_bus_fabric_emits_verilog_enforces_cdc_and_executes_wb_axil_csr_stream() {
    // 1. Safe CDC multi-protocol fabric -> clean CDC + valid Verilog-2005 RTL
    let safe_spec = default_soc_fabric_spec(true);
    let art = generate_fabric_rtl(&safe_spec).expect("safe fabric must generate");
    assert!(art.cdc_audit.clean);
    assert_eq!(art.cdc_audit.unsafe_crossings, 0);
    assert!(art.verilog_rtl.contains("module ep_soc_v2_fabric"));
    assert!(art.verilog_rtl.contains("m0_wb_cyc"));
    assert!(art.verilog_rtl.contains("m1_awvalid"));
    assert!(art.verilog_rtl.contains("st0_in_tvalid"));
    assert!(art.verilog_rtl.contains("module ep_cdc_2ff_sync"));

    // 2. Unsafe CDC fabric -> audit MUST flag both multi-bit 2-FF and unbridged stream violations
    let unsafe_spec = default_soc_fabric_spec(false);
    let bad_art = generate_fabric_rtl(&unsafe_spec).expect("audit still returns artifact");
    assert!(!bad_art.cdc_audit.clean);
    assert_eq!(bad_art.cdc_audit.unsafe_crossings, 2);

    // 3. Behavioral simulation across Wishbone SRAM, CSR (RW / W1C / RO), AXI-Lite MMIO, and Stream
    let mut sim = BusFabricSim::new(safe_spec).unwrap();
    sim.write32("rv32_cpu", 0x0000_0020, 0xDEAD_BEEF).unwrap();
    assert_eq!(sim.read32("dma_engine", 0x0000_0020).unwrap(), 0xDEAD_BEEF);

    // CSR RW (ctrl @ 0x1000_0000)
    assert_eq!(sim.read32("rv32_cpu", 0x1000_0000).unwrap(), 1);
    sim.write32("rv32_cpu", 0x1000_0000, 0x5A).unwrap();
    assert_eq!(sim.read32("rv32_cpu", 0x1000_0000).unwrap(), 0x5A);

    // CSR W1C (irq_status @ 0x1000_0004 resets to 0xF; writing 0x5 clears bits 0 & 2 -> 0xA)
    sim.write32("rv32_cpu", 0x1000_0004, 0x05).unwrap();
    assert_eq!(sim.read32("rv32_cpu", 0x1000_0004).unwrap(), 0x0A);

    // CSR RO (chip_id @ 0x1000_0008 ignores writes)
    sim.write32("rv32_cpu", 0x1000_0008, 0).unwrap();
    assert_eq!(sim.read32("rv32_cpu", 0x1000_0008).unwrap(), 0xE932_0002);

    // Unmapped address -> fail-closed DECERR
    assert!(sim.read32("rv32_cpu", 0xDEAD_0000).is_err());

    // AXI-Stream push/pop
    sim.stream_push("dma_to_tpu_axis", 0x1122_3344, false)
        .unwrap();
    sim.stream_push("dma_to_tpu_axis", 0x5566_7788, true)
        .unwrap();
    assert_eq!(
        sim.stream_pop("dma_to_tpu_axis").unwrap(),
        Some((0x1122_3344, false))
    );
    assert_eq!(
        sim.stream_pop("dma_to_tpu_axis").unwrap(),
        Some((0x5566_7788, true))
    );
}

#[test]
fn v2_3_3_on_chip_logic_capture_pre_post_trigger_ring_buffer_and_vcd() {
    let mut buf = OnChipTraceBuffer::new(
        vec![
            SignalProbe {
                name: "bus_req".into(),
                width: 1,
            },
            SignalProbe {
                name: "bus_addr".into(),
                width: 16,
            },
        ],
        8,
        3,
        TriggerCondition::AllOf {
            conditions: vec![
                TriggerCondition::RisingEdge {
                    signal: "bus_req".into(),
                    bit: 0,
                },
                TriggerCondition::Equals {
                    signal: "bus_addr".into(),
                    value: 0x0100,
                },
            ],
        },
    )
    .unwrap();
    buf.arm();

    for cyc in 0..20u64 {
        let mut v = BTreeMap::new();
        let req = u64::from(cyc >= 6);
        let addr = if cyc == 6 { 0x0100 } else { cyc * 4 };
        v.insert("bus_req".into(), req);
        v.insert("bus_addr".into(), addr);
        buf.sample(cyc, &v);
    }

    let rep = buf.report();
    assert_eq!(rep.state, CaptureState::Captured);
    assert_eq!(rep.trigger_cycle, Some(6));
    assert_eq!(rep.captured_samples, 8);
    // 3 pre-trigger samples (cycles 3, 4, 5) + trigger (6) + 4 post-trigger (7, 8, 9, 10)
    assert_eq!(buf.samples()[0].cycle, 3);
    assert_eq!(buf.samples()[3].cycle, 6);
    assert_eq!(buf.samples()[7].cycle, 10);

    let vcd = buf.export_vcd("soc_bus");
    assert!(vcd.contains("$var wire 1 ! bus_req $end"));
    assert!(vcd.contains("$var wire 16 \" bus_addr $end"));
    assert!(vcd.contains("#6\n"));
}

#[test]
fn v2_3_3_gdb_rsp_session_and_live_tcp_loopback_bridge() {
    // 1. Direct framed session + on-chip capture
    let summary = run_gdb_rsp_demo_session().unwrap();
    assert!(summary.breakpoint_hit);
    assert!(summary.watchpoint_triggered);
    assert_eq!(summary.x2_sum, 15);
    assert_eq!(summary.mem_0x100_word, 15);
    assert!(summary.capture_report.triggered);
    assert!(summary.vcd_line_count > 15);

    // 2. Live native TCP loopback GDB RSP server <-> client round-trip
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        let prog = gdb_demo_program();
        let mut stub = GdbRspStub::new(
            &prog,
            2048,
            0,
            0,
            CpuIsa::Rv32im,
            PrivilegeMode::Machine,
            PmpUnit::new(),
        )
        .unwrap();
        serve_gdb_rsp_tcp_once(&listener, &mut stub).unwrap()
    });

    let mut client = TcpStream::connect(addr).unwrap();
    let send_recv = |stream: &mut TcpStream, cmd: &str| -> String {
        let pkt = frame_rsp_packet(cmd);
        stream.write_all(pkt.as_bytes()).unwrap();
        let mut raw = [0u8; 512];
        let n = stream.read(&mut raw).unwrap();
        let reply = String::from_utf8_lossy(&raw[..n]).to_string();
        parse_rsp_packet(&reply).unwrap().to_string()
    };

    assert_eq!(send_recv(&mut client, "?"), "S05");
    assert_eq!(send_recv(&mut client, "Z0,14,4"), "OK");
    assert!(send_recv(&mut client, "c").contains("swbreak"));
    assert_eq!(send_recv(&mut client, "p2"), "0f000000"); // x2 == 15 LE
    assert_eq!(send_recv(&mut client, "k"), "OK");

    let handled = server.join().unwrap();
    assert_eq!(handled, 5);
}
