use crate::ir::{Circuit, Op, HALF_TURN_Q128};

#[inline]
fn is_self_inverse(op: Op) -> bool {
    matches!(
        op,
        Op::X(_)
            | Op::Cx(_, _)
            | Op::Ccx(_, _, _)
            | Op::Swap(_, _)
            | Op::Z(_)
            | Op::Cz(_, _)
            | Op::Ccz(_, _, _)
            | Op::Neg
            | Op::BitInvert(_)
    )
}

#[inline]
fn canonicalize_symmetric(op: Op) -> Op {
    match op {
        Op::Swap(a, b) if a > b => Op::Swap(b, a),
        Op::Cz(a, b) if a > b => Op::Cz(b, a),
        Op::Ccx(a, b, t) if a > b => Op::Ccx(b, a, t),
        Op::Ccz(a, b, c) => {
            let mut arr = [a, b, c];
            arr.sort_unstable();
            Op::Ccz(arr[0], arr[1], arr[2])
        }
        Op::ZPow { target, phase_q128 } if phase_q128 == HALF_TURN_Q128 => Op::Z(target),
        other => other,
    }
}

/// Fail-closed peephole optimizer:
/// - Cancels adjacent identical self-inverse gates (`X X`, `CX CX`, `CCX CCX`, `CZ CZ`, `Z Z`, etc.)
/// - Merges consecutive `ZPow` / `Z` diagonal rotations on the same target (dropping 0-turn identities)
/// - Eliminates empty `IF`/`ENDIF` blocks
/// - Never reorders across `HMR`, `Reset`, `IfPush`, `IfPop`, or profiling scopes.
pub fn optimize_peephole(circuit: &Circuit) -> Result<Circuit, String> {
    circuit.validate()?;
    let mut ops = circuit.ops.clone();

    loop {
        let before_len = ops.len();
        let mut out: Vec<Op> = Vec::with_capacity(ops.len());

        for raw_op in ops {
            let op = canonicalize_symmetric(raw_op);
            if matches!(op, Op::ZPow { phase_q128: 0, .. }) {
                continue;
            }

            if let Some(&prev) = out.last() {
                // Drop empty IF/ENDIF blocks
                if matches!(prev, Op::IfPush { .. }) && matches!(op, Op::IfPop) {
                    out.pop();
                    continue;
                }
                // Cancel adjacent identical self-inverse gates
                if is_self_inverse(op) && prev == op {
                    out.pop();
                    continue;
                }
                // Merge adjacent Z / ZPow on the same qubit
                match (prev, op) {
                    (
                        Op::ZPow {
                            target: t1,
                            phase_q128: p1,
                        },
                        Op::ZPow {
                            target: t2,
                            phase_q128: p2,
                        },
                    ) if t1 == t2 => {
                        out.pop();
                        let sum = p1.wrapping_add(p2);
                        if sum == HALF_TURN_Q128 {
                            out.push(Op::Z(t1));
                        } else if sum != 0 {
                            out.push(Op::ZPow {
                                target: t1,
                                phase_q128: sum,
                            });
                        }
                        continue;
                    }
                    (
                        Op::Z(t1),
                        Op::ZPow {
                            target: t2,
                            phase_q128: p2,
                        },
                    )
                    | (
                        Op::ZPow {
                            target: t1,
                            phase_q128: p2,
                        },
                        Op::Z(t2),
                    ) if t1 == t2 => {
                        out.pop();
                        let sum = HALF_TURN_Q128.wrapping_add(p2);
                        if sum == HALF_TURN_Q128 {
                            out.push(Op::Z(t1));
                        } else if sum != 0 {
                            out.push(Op::ZPow {
                                target: t1,
                                phase_q128: sum,
                            });
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            out.push(op);
        }

        ops = out;
        if ops.len() == before_len {
            break;
        }
    }

    let optimized = Circuit {
        num_qubits: circuit.num_qubits,
        num_cbits: circuit.num_cbits,
        scope_names: circuit.scope_names.clone(),
        ops,
    };
    optimized.validate()?;
    Ok(optimized)
}
