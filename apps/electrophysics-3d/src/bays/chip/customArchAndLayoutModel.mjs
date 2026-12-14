/**
 * Wave 8B (#180 / audit Sec. 5) — Custom ISA/Datapath/Blank-Chip Floorplan &
 * Freeform Transistor-to-Layout SKY130A Preset Library and Fail-Closed Validators.
 */

export const SUPPORTED_OP_SEMANTICS = Object.freeze([
  'add', 'sub', 'mul', 'and', 'or', 'xor', 'shl', 'shr',
  'addi', 'movi', 'load', 'store', 'beq', 'bne', 'blt', 'jmp', 'nop', 'halt',
]);

export const CUSTOM_ARCH_PRESETS = Object.freeze({
  ep_risc16_sum: {
    id: 'ep_risc16_sum',
    title: 'EP-RISC16 (5-Stage Pipelined Loop + Dual-Block Die)',
    description: '16-bit custom RISC ISA with forwarding, RAM store/load, and 4x4 mm blank-chip floorplan.',
    request: {
      isa: {
        name: 'EP-RISC16',
        wordBits: 16,
        regCount: 8,
        r0HardwiredZero: true,
        pipelineStages: 5,
        forwarding: true,
        ramWords: 64,
        vddV: 1.0,
        clockHz: 100e6,
        cEffFPerOp: 15e-12,
        instructions: [
          { mnemonic: 'MOVI', opcode: 1, semantics: 'movi', latencyCycles: 1 },
          { mnemonic: 'ADD', opcode: 2, semantics: 'add', latencyCycles: 1 },
          { mnemonic: 'ADDI', opcode: 3, semantics: 'addi', latencyCycles: 1 },
          { mnemonic: 'BNE', opcode: 4, semantics: 'bne', latencyCycles: 1 },
          { mnemonic: 'ST', opcode: 5, semantics: 'store', latencyCycles: 2 },
          { mnemonic: 'LD', opcode: 6, semantics: 'load', latencyCycles: 2 },
          { mnemonic: 'HALT', opcode: 63, semantics: 'halt', latencyCycles: 1 },
        ],
      },
      assembly: [
        '; Sum 1..10 = 55 and verify RAM round-trip',
        'MOVI r1, 0',
        'MOVI r2, 10',
        'loop:',
        'ADD r1, r1, r2',
        'ADDI r2, r2, -1',
        'BNE r2, r0, loop',
        'ST r1, r0, 4',
        'LD r3, r0, 4',
        'HALT',
      ].join('\n'),
      maxCycles: 500,
      breakpoints: [],
      floorplan: {
        dieWMm: 4.0,
        dieHMm: 4.0,
        blocks: [
          { id: 'core0', kind: 'core', xMm: 0.2, yMm: 0.2, wMm: 1.5, hMm: 1.5, powerMw: 110.0 },
          { id: 'sram0', kind: 'sram', xMm: 2.0, yMm: 0.2, wMm: 1.6, hMm: 2.0, powerMw: 55.0 },
          { id: 'io_ring', kind: 'io', xMm: 0.2, yMm: 2.5, wMm: 3.4, hMm: 1.1, powerMw: 35.0 },
        ],
      },
    },
  },
  dsp_mac32_custom: {
    id: 'dsp_mac32_custom',
    title: 'DSP-32 Custom Dot-Product ISA (3-Cycle MUL)',
    description: '32-bit custom DSP ISA with 3-cycle multiplier, bit-ops, and 6x5 mm accelerator die floorplan.',
    request: {
      isa: {
        name: 'EP-DSP32',
        wordBits: 32,
        regCount: 16,
        r0HardwiredZero: true,
        pipelineStages: 5,
        forwarding: true,
        ramWords: 128,
        vddV: 0.95,
        clockHz: 250e6,
        cEffFPerOp: 22e-12,
        instructions: [
          { mnemonic: 'LDI', opcode: 1, semantics: 'movi', latencyCycles: 1 },
          { mnemonic: 'MUL32', opcode: 2, semantics: 'mul', latencyCycles: 3 },
          { mnemonic: 'ACC', opcode: 3, semantics: 'add', latencyCycles: 1 },
          { mnemonic: 'SUBI', opcode: 4, semantics: 'addi', latencyCycles: 1 },
          { mnemonic: 'JNZ', opcode: 5, semantics: 'bne', latencyCycles: 1 },
          { mnemonic: 'STW', opcode: 6, semantics: 'store', latencyCycles: 2 },
          { mnemonic: 'STOP', opcode: 62, semantics: 'halt', latencyCycles: 1 },
        ],
      },
      assembly: [
        '; Dot product: 4 iterations of (r2 * r3) accumulated into r4 -> 4*(7*6)=168',
        'LDI r1, 4',
        'LDI r2, 7',
        'LDI r3, 6',
        'LDI r4, 0',
        'mac_loop:',
        'MUL32 r5, r2, r3',
        'ACC r4, r4, r5',
        'SUBI r1, r1, -1',
        'JNZ r1, r0, mac_loop',
        'STW r4, r0, 0',
        'STOP',
      ].join('\n'),
      maxCycles: 400,
      breakpoints: [],
      floorplan: {
        dieWMm: 6.0,
        dieHMm: 5.0,
        blocks: [
          { id: 'dsp_core', kind: 'core', xMm: 0.4, yMm: 0.4, wMm: 2.2, hMm: 2.0, powerMw: 240.0 },
          { id: 'mac_array', kind: 'accelerator', xMm: 3.0, yMm: 0.4, wMm: 2.5, hMm: 2.0, powerMw: 380.0 },
          { id: 'scratch_sram', kind: 'sram', xMm: 0.4, yMm: 2.8, wMm: 5.1, hMm: 1.6, powerMw: 120.0 },
        ],
      },
    },
  },
});

export const FREEFORM_LAYOUT_PRESETS = Object.freeze({
  cmos_inv_freeform: {
    id: 'cmos_inv_freeform',
    title: 'CMOS Inverter (2T SKY130A)',
    description: 'Freeform 2-transistor inverter compiled from schematic netlist to DRC/LVS/RCX/GDSII.',
    request: {
      cellName: 'freeform_inv1',
      ports: ['A', 'Y', 'VDD', 'VSS'],
      devices: [
        { name: 'MN0', channel: 'NMOS', gate: 'A', src: 'VSS', drn: 'Y', wNm: 420, lNm: 150 },
        { name: 'MP0', channel: 'PMOS', gate: 'A', src: 'VDD', drn: 'Y', wNm: 840, lNm: 150 },
      ],
      extraRects: [],
      extraLabels: [],
    },
  },
  cmos_nand2_freeform: {
    id: 'cmos_nand2_freeform',
    title: 'CMOS NAND2 (4T SKY130A)',
    description: '4-transistor custom NAND2 compiled with automatic Met1/Via1/Met2 routing & LVS isomorphism.',
    request: {
      cellName: 'freeform_nand2',
      ports: ['A', 'B', 'Y', 'VDD', 'VSS'],
      devices: [
        { name: 'MN1', channel: 'NMOS', gate: 'A', src: 'VSS', drn: 'MID', wNm: 420, lNm: 150 },
        { name: 'MN2', channel: 'NMOS', gate: 'B', src: 'MID', drn: 'Y', wNm: 420, lNm: 150 },
        { name: 'MP1', channel: 'PMOS', gate: 'A', src: 'VDD', drn: 'Y', wNm: 840, lNm: 150 },
        { name: 'MP2', channel: 'PMOS', gate: 'B', src: 'VDD', drn: 'Y', wNm: 840, lNm: 150 },
      ],
      extraRects: [],
      extraLabels: [],
    },
  },
  cmos_nor2_freeform: {
    id: 'cmos_nor2_freeform',
    title: 'CMOS NOR2 (4T SKY130A)',
    description: '4-transistor custom NOR2 (series PMOS, parallel NMOS) compiled to clean SKY130A GDSII.',
    request: {
      cellName: 'freeform_nor2',
      ports: ['A', 'B', 'Y', 'VDD', 'VSS'],
      devices: [
        { name: 'MN1', channel: 'NMOS', gate: 'A', src: 'VSS', drn: 'Y', wNm: 420, lNm: 150 },
        { name: 'MN2', channel: 'NMOS', gate: 'B', src: 'VSS', drn: 'Y', wNm: 420, lNm: 150 },
        { name: 'MP1', channel: 'PMOS', gate: 'A', src: 'VDD', drn: 'PMOS_MID', wNm: 840, lNm: 150 },
        { name: 'MP2', channel: 'PMOS', gate: 'B', src: 'PMOS_MID', drn: 'Y', wNm: 840, lNm: 150 },
      ],
      extraRects: [],
      extraLabels: [],
    },
  },
  cmos_tx_gate_freeform: {
    id: 'cmos_tx_gate_freeform',
    title: 'CMOS Transmission Gate + Inverter (4T SKY130A)',
    description: 'Analog/digital bidirectional pass gate with complementary enable inverter.',
    request: {
      cellName: 'freeform_txgate',
      ports: ['IN', 'OUT', 'EN', 'VDD', 'VSS'],
      devices: [
        { name: 'MN_INV', channel: 'NMOS', gate: 'EN', src: 'VSS', drn: 'ENB', wNm: 420, lNm: 150 },
        { name: 'MP_INV', channel: 'PMOS', gate: 'EN', src: 'VDD', drn: 'ENB', wNm: 840, lNm: 150 },
        { name: 'MN_PASS', channel: 'NMOS', gate: 'EN', src: 'IN', drn: 'OUT', wNm: 600, lNm: 150 },
        { name: 'MP_PASS', channel: 'PMOS', gate: 'ENB', src: 'IN', drn: 'OUT', wNm: 960, lNm: 150 },
      ],
      extraRects: [],
      extraLabels: [],
    },
  },
});

export function validateCustomArchDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object' || !req.isa) {
    return { valid: false, errors: ['Missing custom ISA request'] };
  }
  const { isa } = req;
  if (!isa.name || !String(isa.name).trim()) errors.push('ISA name must be non-empty');
  if (![8, 16, 32].includes(isa.wordBits)) errors.push('wordBits must be 8, 16, or 32');
  if (!Number.isInteger(isa.regCount) || isa.regCount < 2 || isa.regCount > 32) {
    errors.push('regCount must be an integer in 2..32');
  }
  const mnems = new Set();
  const opcodes = new Set();
  if (!Array.isArray(isa.instructions) || isa.instructions.length === 0) {
    errors.push('ISA must define at least one instruction');
  } else {
    for (const op of isa.instructions) {
      const m = String(op.mnemonic || '').trim().toUpperCase();
      if (!m) errors.push('Instruction mnemonic cannot be empty');
      else if (mnems.has(m)) errors.push(`Duplicate mnemonic '${m}'`);
      else mnems.add(m);

      if (!Number.isInteger(op.opcode) || op.opcode < 0 || op.opcode > 63) {
        errors.push(`Opcode ${op.opcode} out of 0..63 range`);
      } else if (opcodes.has(op.opcode)) {
        errors.push(`Duplicate opcode ${op.opcode}`);
      } else {
        opcodes.add(op.opcode);
      }

      if (!SUPPORTED_OP_SEMANTICS.includes(op.semantics)) {
        errors.push(`Unsupported instruction semantics '${op.semantics}'`);
      }
    }
  }
  if (!req.assembly || !String(req.assembly).trim()) {
    errors.push('Assembly source cannot be empty');
  }
  if (req.floorplan) {
    const fp = req.floorplan;
    if (!Number.isFinite(fp.dieWMm) || fp.dieWMm <= 0 || !Number.isFinite(fp.dieHMm) || fp.dieHMm <= 0) {
      errors.push('Die dimensions must be > 0 mm');
    }
    for (const b of fp.blocks || []) {
      if (b.wMm <= 0 || b.hMm <= 0) errors.push(`Block '${b.id}' dimensions must be > 0`);
    }
  }
  return { valid: errors.length === 0, errors };
}

export function validateFreeformLayoutDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object') {
    return { valid: false, errors: ['Missing freeform layout request'] };
  }
  if (!req.cellName || !String(req.cellName).trim()) errors.push('cellName must be non-empty');
  if (!Array.isArray(req.devices) || req.devices.length === 0 || req.devices.length > 32) {
    errors.push('devices must contain between 1 and 32 transistors');
  } else {
    const names = new Set();
    for (const d of req.devices) {
      if (!d.name || !String(d.name).trim()) errors.push('Transistor name cannot be empty');
      else if (names.has(d.name)) errors.push(`Duplicate transistor name '${d.name}'`);
      else names.add(d.name);

      if (d.channel !== 'NMOS' && d.channel !== 'PMOS') {
        errors.push(`Transistor '${d.name}' channel must be NMOS or PMOS`);
      }
      if (!Number.isFinite(d.wNm) || d.wNm < 150 || !Number.isFinite(d.lNm) || d.lNm < 150) {
        errors.push(`Transistor '${d.name}' W/L must be >= 150 nm for SKY130A`);
      }
      if (!d.gate || !d.src || !d.drn) {
        errors.push(`Transistor '${d.name}' must define gate, src, and drn nets`);
      }
    }
  }
  return { valid: errors.length === 0, errors };
}