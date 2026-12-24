//! TODO V2-3.3 — Native CLI GDB Remote Serial Protocol (RSP) TCP Debug Bridge.
//!
//! Usage:
//!   ep-gdb-stub --bind 127.0.0.1:3333 [--once]
//!   Connect from GDB with: `target remote 127.0.0.1:3333`

use ep_chip::gdb_rsp::{gdb_demo_program, serve_gdb_rsp_tcp_once, GdbRspStub};
use ep_chip::{CpuIsa, OnChipTraceBuffer, PmpUnit, PrivilegeMode, SignalProbe, TriggerCondition};
use std::env;
use std::net::TcpListener;

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut bind_addr = "127.0.0.1:3333".to_string();
    let mut once = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--bind" => {
                if let Some(addr) = args.get(i + 1) {
                    bind_addr = addr.clone();
                    i += 2;
                    continue;
                }
            }
            "--once" => {
                once = true;
                i += 1;
                continue;
            }
            "--help" | "-h" => {
                println!(
                    "ep-gdb-stub: electrophysics-lab RV32IM GDB Remote Serial Protocol (RSP) bridge\n\
                     Usage: ep-gdb-stub [--bind 127.0.0.1:3333] [--once]"
                );
                return;
            }
            _ => {}
        }
        i += 1;
    }

    let listener = TcpListener::bind(&bind_addr)
        .unwrap_or_else(|e| panic!("failed to bind GDB RSP TCP listener on {bind_addr}: {e}"));
    eprintln!("ep-gdb-stub listening on {bind_addr} (connect with `target remote {bind_addr}`)");

    loop {
        let prog = gdb_demo_program();
        let mut stub = GdbRspStub::new(
            &prog,
            4096,
            0,
            0,
            CpuIsa::Rv32im,
            PrivilegeMode::Machine,
            PmpUnit::new(),
        )
        .expect("initialize RV32IM GDB stub");
        if let Ok(trace) = OnChipTraceBuffer::new(
            vec![
                SignalProbe {
                    name: "pc".into(),
                    width: 16,
                },
                SignalProbe {
                    name: "mem_addr".into(),
                    width: 16,
                },
            ],
            32,
            8,
            TriggerCondition::Equals {
                signal: "mem_addr".into(),
                value: 0x100,
            },
        ) {
            stub.attach_trace_buffer(trace);
        }

        match serve_gdb_rsp_tcp_once(&listener, &mut stub) {
            Ok(pkts) => eprintln!("ep-gdb-stub session closed ({pkts} RSP packets handled)"),
            Err(e) => eprintln!("ep-gdb-stub session error: {e}"),
        }
        if once {
            break;
        }
    }
}
