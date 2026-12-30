//! TODO V3-050 — Composable SoC Interconnect Fabric, Wishbone B4, AXI4 Bursts/OOO/Exclusives,
//! 2D Mesh & Ring NoC Wormhole + CDG Deadlock Audit, CSR Compiler, and Multi-Master Stress Oracles.

use ep_chip::bus_fabric::{
    audit_verilog_ready_valid_loops, axi4_next_addr, compile_csr_and_memory_map,
    run_multi_master_contention_stress, simulate_wormhole_noc, verify_noc_cdg_deadlock_free,
    Axi4Interconnect, AxiBurstKind, AxiResp, CsrBitAccess, CsrBitFieldSpec, CsrRegisterBankSim,
    CsrRegisterSpec, MemoryRegionSpec, NocTopology, SocSlaveRole, WishboneB4Bus, WishboneReq,
};

#[test]
fn v3_050_oracle1_wishbone_b4_and_axi4_bursts_ooo_exclusives() {
    // 1. Wishbone B4 pipelined (with stall backpressure) + ROM write ERR + unmapped ERR.
    let mut wb = WishboneB4Bus::new(
        vec![(0x0000_0000, 0x1000, false), (0x0001_0000, 0x100, true)],
        true,
    )
    .expect("wb");
    wb.preload_word(0x0001_0000, 0xCAFE_BABE).unwrap();
    let w_ok = wb.tick(WishboneReq {
        cyc: true,
        stb: true,
        we: true,
        adr: 0x0000_0010,
        dat_w: 0x1234_5678,
        sel: 0x0F,
    });
    assert!(w_ok.ack && !w_ok.err);
    let r_ok = wb.tick(WishboneReq {
        cyc: true,
        stb: true,
        we: false,
        adr: 0x0000_0010,
        dat_w: 0,
        sel: 0x0F,
    });
    assert!(r_ok.ack && r_ok.data == 0x1234_5678);
    let r_rom = wb.tick(WishboneReq {
        cyc: true,
        stb: true,
        we: false,
        adr: 0x0001_0000,
        dat_w: 0,
        sel: 0x0F,
    });
    assert!(r_rom.ack && r_rom.data == 0xCAFE_BABE);
    let w_rom = wb.tick(WishboneReq {
        cyc: true,
        stb: true,
        we: true,
        adr: 0x0001_0000,
        dat_w: 0xDEAD,
        sel: 0x0F,
    });
    assert!(w_rom.err && !w_rom.ack);
    let r_oob = wb.tick(WishboneReq {
        cyc: true,
        stb: true,
        we: false,
        adr: 0xDEAD_0000,
        dat_w: 0,
        sel: 0x0F,
    });
    assert!(r_oob.err && !r_oob.ack);
    wb.stall_every_n = 2; // Cycle 6 hits stall=true and MUST hold back new STB.
    let stalled = wb.tick(WishboneReq {
        cyc: true,
        stb: true,
        we: false,
        adr: 0x0000_0010,
        dat_w: 0,
        sel: 0x0F,
    });
    assert!(stalled.stall && !stalled.ack);

    // 2. AXI4 FIXED / INCR / WRAP burst boundary math.
    assert_eq!(
        axi4_next_addr(0x100C, 0, 4, 4, AxiBurstKind::Wrap).unwrap(),
        0x100C
    );
    assert_eq!(
        axi4_next_addr(0x100C, 1, 4, 4, AxiBurstKind::Wrap).unwrap(),
        0x1000
    );
    assert_eq!(
        axi4_next_addr(0x100C, 2, 4, 4, AxiBurstKind::Wrap).unwrap(),
        0x1004
    );
    assert_eq!(
        axi4_next_addr(0x100C, 3, 4, 4, AxiBurstKind::Wrap).unwrap(),
        0x1008
    );

    // 3. AXI4 OOO completion across IDs + strict same-ID order + exclusive EXOKAY vs contested OKAY.
    let mut axi = Axi4Interconnect::new(vec![
        ("slow_sram".into(), 0x0000_0000, 0x1000, 8),
        ("fast_sram".into(), 0x0001_0000, 0x1000, 1),
    ])
    .unwrap();
    // ID 1 hits slow slave (finish ~9); ID 2 hits fast slave (finish ~3 -> overtakes ID 1!).
    axi.issue_write_burst(1, 0x0000_0000, AxiBurstKind::Incr, &[(0xAA, 0xF)], false)
        .unwrap();
    axi.issue_write_burst(2, 0x0001_0000, AxiBurstKind::Incr, &[(0xBB, 0xF)], false)
        .unwrap();
    let b = axi.drain_b_responses();
    assert_eq!(
        b[0].bid, 2,
        "fast ID 2 must complete out-of-order ahead of slow ID 1"
    );
    assert_eq!(b[1].bid, 1);

    // Uncontested exclusive load/store -> EXOKAY and updates memory.
    axi.issue_read_burst(3, 0x0001_0010, 1, AxiBurstKind::Incr, true)
        .unwrap();
    assert_eq!(axi.drain_r_beats()[0].resp, AxiResp::ExOkay);
    axi.issue_write_burst(3, 0x0001_0010, AxiBurstKind::Incr, &[(0x7777, 0xF)], true)
        .unwrap();
    assert_eq!(axi.drain_b_responses()[0].resp, AxiResp::ExOkay);

    // Contested exclusive: master 4 arms, master 5 intervenes, master 4 store returns OKAY without mutating!
    axi.issue_read_burst(4, 0x0001_0010, 1, AxiBurstKind::Incr, true)
        .unwrap();
    let _ = axi.drain_r_beats();
    axi.issue_write_burst(5, 0x0001_0010, AxiBurstKind::Incr, &[(0x9999, 0xF)], false)
        .unwrap();
    let _ = axi.drain_b_responses();
    axi.issue_write_burst(4, 0x0001_0010, AxiBurstKind::Incr, &[(0x1111, 0xF)], true)
        .unwrap();
    assert_eq!(axi.drain_b_responses()[0].resp, AxiResp::Okay);
    axi.issue_read_burst(4, 0x0001_0010, 1, AxiBurstKind::Incr, false)
        .unwrap();
    assert_eq!(
        axi.drain_r_beats()[0].data,
        0x9999,
        "failed exclusive write must NOT mutate memory"
    );

    // Unmapped DECERR.
    axi.issue_read_burst(6, 0xF000_0000, 1, AxiBurstKind::Incr, false)
        .unwrap();
    assert_eq!(axi.drain_r_beats()[0].resp, AxiResp::DecErr);
    println!("V3-050 Oracle1: WB_B4+AXI4(FIXED/INCR/WRAP, OOO_id2<id1, EXOKAY/OKAY/DECERR)=PASS");
}

#[test]
fn v3_050_oracle2_mesh_ring_noc_wormhole_credits_and_cdg_proof() {
    let mesh = NocTopology::Mesh2dXy { cols: 3, rows: 3 };
    let mesh_pkts = vec![
        (0, 8, vec![0xA0, 0xA1, 0xA2]),
        (2, 6, vec![0xB0, 0xB1]),
        (8, 0, vec![0xC0, 0xC1, 0xC2, 0xC3]),
    ];
    let m_rep = simulate_wormhole_noc(mesh, &mesh_pkts, 4).expect("3x3 XY mesh");
    assert!(m_rep.cdg_audit.deadlock_free);
    assert!(m_rep.credits_conserved);
    assert_eq!(m_rep.flits_delivered, m_rep.flits_injected);

    let ring = NocTopology::RingDateline2Vc { nodes: 8 };
    let ring_pkts = vec![
        (5, 2, vec![1, 2, 3]),
        (7, 1, vec![4, 5]),
        (0, 6, vec![6, 7]),
    ];
    let r_rep = simulate_wormhole_noc(ring, &ring_pkts, 4).expect("8-node 2-VC ring");
    assert!(r_rep.cdg_audit.deadlock_free);
    assert!(r_rep.credits_conserved);
    assert_eq!(r_rep.flits_delivered, r_rep.flits_injected);

    // Cyclic 1-VC ring MUST fail closed!
    let bad_ring = NocTopology::RingCyclic1Vc { nodes: 8 };
    let bad_cdg = verify_noc_cdg_deadlock_free(bad_ring);
    assert!(!bad_cdg.deadlock_free && !bad_cdg.cycle_witness.is_empty());
    assert!(simulate_wormhole_noc(bad_ring, &ring_pkts, 4).is_err());

    println!(
        "V3-050 Oracle2: mesh_3x3(hops={}, credits={}=={}) ring_8_2vc(hops={}, credits={}=={}) cyclic_1vc=REJECTED",
        m_rep.total_hops,
        m_rep.credits_initial,
        m_rep.credits_final,
        r_rep.total_hops,
        r_rep.credits_initial,
        r_rep.credits_final
    );
}

#[test]
fn v3_050_oracle3_csr_compiler_semantics_overlap_and_handshake_audit() {
    let regs = vec![CsrRegisterSpec {
        name: "CTRL".into(),
        offset: 0x00,
        description: "Control".into(),
        fields: vec![
            CsrBitFieldSpec {
                name: "EN".into(),
                bit_offset: 0,
                bit_width: 1,
                access: CsrBitAccess::Rw,
                reset_value: 1,
                description: "Enable".into(),
            },
            CsrBitFieldSpec {
                name: "DOORBELL".into(),
                bit_offset: 1,
                bit_width: 1,
                access: CsrBitAccess::Wo,
                reset_value: 0,
                description: "WO pulse".into(),
            },
            CsrBitFieldSpec {
                name: "IRQ_PEND".into(),
                bit_offset: 4,
                bit_width: 4,
                access: CsrBitAccess::W1c,
                reset_value: 0xA,
                description: "Write-1-clear".into(),
            },
            CsrBitFieldSpec {
                name: "REV".into(),
                bit_offset: 24,
                bit_width: 8,
                access: CsrBitAccess::Ro,
                reset_value: 0x5A,
                description: "Revision".into(),
            },
        ],
    }];
    let mut bank = CsrRegisterBankSim::new(&regs).unwrap();
    assert_eq!(bank.read(0x00).unwrap(), 0x5A00_00A1);
    bank.write(0x00, 0xFF00_0023).unwrap(); // WO bit sets silently (reads 0), RO ignored, W1C clears bit 5, RW sets bit 0
    assert_eq!(bank.read(0x00).unwrap(), 0x5A00_0081);

    let regions = vec![
        MemoryRegionSpec {
            name: "sram".into(),
            role: SocSlaveRole::Sram,
            base_addr: None,
            size_bytes: 0x4000,
        },
        MemoryRegionSpec {
            name: "csr".into(),
            role: SocSlaveRole::CsrBank,
            base_addr: Some(0x1000_0000),
            size_bytes: 0x100,
        },
    ];
    let bundle = compile_csr_and_memory_map("ep_v3_soc", &regions, 0x1000_0000, &regs).unwrap();
    assert!(bundle.ready_valid_loop_free);
    assert!(bundle.c_header.contains("#ifndef EP_V3_SOC_REGS_H"));
    assert!(bundle.svd_xml.contains("<peripherals>"));
    assert!(bundle.json_map.contains("CSR_BANK") || bundle.json_map.contains("csrBaseAddr"));
    assert!(bundle
        .verilog_interconnect
        .contains("module ep_v3_soc_interconnect"));

    // Combinational ready->valid loop MUST be caught.
    let bad_rtl = "assign m_valid = m_ready & s_valid;";
    assert!(!audit_verilog_ready_valid_loops(bad_rtl).is_empty());

    // Overlapping memory map MUST fail closed.
    let overlap = vec![
        MemoryRegionSpec {
            name: "a".into(),
            role: SocSlaveRole::Sram,
            base_addr: Some(0x1000),
            size_bytes: 0x2000,
        },
        MemoryRegionSpec {
            name: "b".into(),
            role: SocSlaveRole::MmioPeripheral,
            base_addr: Some(0x2000),
            size_bytes: 0x1000,
        },
    ];
    assert!(compile_csr_and_memory_map("bad", &overlap, 0x1000_0000, &regs).is_err());

    // Compose heterogeneous SoC with declarative fabric, CDG audit & CSR bundle.
    let soc_spec = ep_chip::CustomSocSpec {
        name: "ep_v3_composed".into(),
        die_w_mm: 8.0,
        die_h_mm: 8.0,
        ambient_temp_c: 25.0,
        r_th_package_c_per_w: 0.5,
        r_th_spread_c_mm2_per_w: 4.0,
        lateral_coupling_mm: 2.0,
        tdp_budget_w: 20.0,
        dvfs_throttle_c: 125.0,
        thermal_runaway_c: 200.0,
        tiles: vec![ep_chip::SocTileSpec {
            id: "cpu0".into(),
            kind: ep_chip::HeterogeneousTileKind::CpuCore,
            x_mm: 1.0,
            y_mm: 1.0,
            w_mm: 2.5,
            h_mm: 2.5,
            vdd_v: 0.85,
            clock_ghz: 2.0,
            dynamic_power_w: 2.0,
            leakage_power_w: 0.1,
            sram_kb: 0,
            peak_gops: 128.0,
            noc_port_bw_gbps: 64.0,
        }],
        noc_links: vec![],
        corners: vec![],
    };
    let good_fabric = ep_chip::SocFabricComposeSpec {
        protocol: ep_chip::BusProtocol::Axi4Lite,
        noc_topology: NocTopology::Mesh2dXy { cols: 3, rows: 3 },
        csr_base_addr: 0x1000_0000,
        memory_regions: regions.clone(),
        csr_registers: regs.clone(),
    };
    let rep = ep_chip::compose_custom_soc_with_fabric(&soc_spec, &good_fabric, 42).unwrap();
    assert!(rep.noc_cdg_audit.as_ref().unwrap().deadlock_free);
    assert!(rep.csr_bundle.as_ref().unwrap().ready_valid_loop_free);
    let bad_fabric = ep_chip::SocFabricComposeSpec {
        noc_topology: NocTopology::RingCyclic1Vc { nodes: 4 },
        ..good_fabric
    };
    assert!(ep_chip::compose_custom_soc_with_fabric(&soc_spec, &bad_fabric, 42).is_err());
    println!("V3-050 Oracle3: CSR(RO/RW/WO/W1C) + C/SVD/JSON/Verilog + loop_free=true + overlap=REJECTED + compose_fabric=PASS");
}

#[test]
fn v3_050_oracle4_multi_master_contention_stress_coherence() {
    let rep = run_multi_master_contention_stress(240).expect("contention stress");
    assert_eq!(rep.master_count, 4);
    assert_eq!(rep.total_transactions, 480);
    assert_eq!(rep.lost_transactions, 0);
    assert!(rep.byte_coherence_ok);
    println!(
        "V3-050 Oracle4: masters={} txns={} beats={} lost={} byte_coherent={}",
        rep.master_count,
        rep.total_transactions,
        rep.total_beats,
        rep.lost_transactions,
        rep.byte_coherence_ok
    );
}
