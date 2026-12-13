/**
 * v9.0 Track 1 — Canonical Industry-Grade PCB Layout Model (import-free ESM).
 * Produces serde-exact `ep-pcb` `PcbAssembly` payloads for live WASM `pcbManufacture`
 * and `pcbRoute45`, plus geometric pad transforms for synchronized 2D SVG & 3D Three.js views.
 */

let _cadUuidCounter = 0;

/**
 * Generate an immutable internal CAD object identifier decoupled from user-editable refdes.
 */
export function createCadUuid(prefix = 'cad') {
  if (typeof globalThis.crypto?.randomUUID === 'function') {
    return `${prefix}_${globalThis.crypto.randomUUID()}`;
  }
  _cadUuidCounter += 1;
  return `${prefix}_${Date.now().toString(36)}_${_cadUuidCounter.toString(36)}`;
}

/**
 * Ensure every footprint, segment, via, and copper pour in a PcbAssembly has an immutable `uuid`.
 */
export function ensurePcbUuids(assembly) {
  if (!assembly || !assembly.board) return assembly;
  let changed = false;
  const footprints = (Array.isArray(assembly.footprints) ? assembly.footprints : []).map((fp) => {
    if (fp && typeof fp.uuid === 'string' && fp.uuid.length > 0) return fp;
    changed = true;
    return { ...fp, uuid: createCadUuid('fp') };
  });
  const segments = (Array.isArray(assembly.board.segments) ? assembly.board.segments : []).map((seg) => {
    if (seg && typeof seg.uuid === 'string' && seg.uuid.length > 0) return seg;
    changed = true;
    return { ...seg, uuid: createCadUuid('seg') };
  });
  const vias = (Array.isArray(assembly.board.vias) ? assembly.board.vias : []).map((v) => {
    if (v && typeof v.uuid === 'string' && v.uuid.length > 0) return v;
    changed = true;
    return { ...v, uuid: createCadUuid('via') };
  });
  const pours = (Array.isArray(assembly.pours) ? assembly.pours : []).map((p) => {
    if (p && typeof p.uuid === 'string' && p.uuid.length > 0) return p;
    changed = true;
    return { ...p, uuid: createCadUuid('pour') };
  });
  if (!changed) return assembly;
  return {
    ...assembly,
    board: { ...assembly.board, segments, vias },
    footprints,
    pours,
  };
}

/**
 * Collision-safe reference designator rename bound to immutable footprint `uuid`.
 * Fails closed (throws Error) if the target refdes is empty or collides with another part.
 */
export function renameFootprintRefdes(footprints, targetUuid, nextRefdes) {
  const clean = String(nextRefdes ?? '').trim();
  if (!clean) throw new Error('Reference designator cannot be empty');
  const list = Array.isArray(footprints) ? footprints : [];
  const target = list.find((f) => f && f.uuid === targetUuid);
  if (!target) throw new Error(`Footprint uuid "${String(targetUuid)}" not found`);
  const collision = list.find((f) => f && f.uuid !== targetUuid && f.refdes === clean);
  if (collision) {
    throw new Error(`Reference designator collision: "${clean}" is already assigned to ${collision.uuid}`);
  }
  return list.map((f) => (f && f.uuid === targetUuid ? { ...f, refdes: clean } : f));
}

export const PCB_NET_CLASSES = Object.freeze([
  { id: 'Default', label: 'Signal (0.20mm)', widthMm: 0.20, clearanceMm: 0.15, viaDiamMm: 0.60, viaDrillMm: 0.30, isPower: false },
  { id: 'Power', label: 'Power (0.50mm)', widthMm: 0.50, clearanceMm: 0.25, viaDiamMm: 0.80, viaDrillMm: 0.40, isPower: true },
  { id: 'USB_90R', label: 'USB 90Ω (0.22mm)', widthMm: 0.22, clearanceMm: 0.20, viaDiamMm: 0.55, viaDrillMm: 0.25, isPower: false },
]);

export const PCB_PACKAGE_CATALOG = Object.freeze([
  { id: 'Smd0805', label: '0805 SMD', defaultVal: '1kΩ', defaultMpn: 'RC0805FR-071KL', prefix: 'R' },
  { id: 'Smd0603', label: '0603 SMD', defaultVal: '100nF', defaultMpn: 'CL10B104KB8NNNC', prefix: 'C' },
  { id: 'Smd1206', label: '1206 LED/R', defaultVal: 'LED_GRN', defaultMpn: 'LTST-C150GKT', prefix: 'D' },
  { id: 'Sot23', label: 'SOT-23 BJT', defaultVal: '2N2222', defaultMpn: 'MMBT2222A', prefix: 'Q' },
  { id: 'Sot223', label: 'SOT-223 LDO', defaultVal: 'AMS1117-3.3', defaultMpn: 'AMS1117-3.3', prefix: 'U' },
  { id: 'Soic8', label: 'SOIC-8 IC', defaultVal: 'LM358', defaultMpn: 'LM358DR', prefix: 'U' },
  { id: 'Qfn24', label: 'QFN-24 MCU', defaultVal: 'MCU-QFN24', defaultMpn: 'ATMEGA328P-MU', prefix: 'U' },
  { id: 'UsbCReceptacle', label: 'USB-C 16P', defaultVal: 'USB-C', defaultMpn: 'TYPE-C-31-M-12', prefix: 'J' },
  { id: 'Dip8', label: 'DIP-8 THT', defaultVal: 'NE555', defaultMpn: 'NE555P', prefix: 'U' },
  { id: 'To220', label: 'TO-220 Reg', defaultVal: 'LM7805', defaultMpn: 'L7805CV', prefix: 'U' },
  { id: 'AxialTht', label: 'Axial THT', defaultVal: '1kΩ', defaultMpn: 'CFR-25JB-52-1K', prefix: 'R' },
  { id: 'MountingHoleM3', label: 'M3 Hole', defaultVal: 'M3', defaultMpn: 'M3_NPTH', prefix: 'H' },
]);

function rectSilk(hx, hy) {
  return [
    { x1_mm: -hx, y1_mm: -hy, x2_mm: hx, y2_mm: -hy },
    { x1_mm: hx, y1_mm: -hy, x2_mm: hx, y2_mm: hy },
    { x1_mm: hx, y1_mm: hy, x2_mm: -hx, y2_mm: hy },
    { x1_mm: -hx, y1_mm: hy, x2_mm: -hx, y2_mm: -hy },
  ];
}

function buildGeometry(pkg) {
  switch (pkg) {
    case 'Smd0603':
      return {
        pads: [
          { pin: '1', kind: 'Smd', shape: 'Rect', x_mm: -0.80, y_mm: 0, width_mm: 0.85, height_mm: 0.95, drill_mm: 0 },
          { pin: '2', kind: 'Smd', shape: 'Rect', x_mm: 0.80, y_mm: 0, width_mm: 0.85, height_mm: 0.95, drill_mm: 0 },
        ],
        silk: rectSilk(1.35, 0.65),
        cw: 3.10, ch: 1.60,
      };
    case 'Smd0805':
      return {
        pads: [
          { pin: '1', kind: 'Smd', shape: 'Rect', x_mm: -0.95, y_mm: 0, width_mm: 1.00, height_mm: 1.30, drill_mm: 0 },
          { pin: '2', kind: 'Smd', shape: 'Rect', x_mm: 0.95, y_mm: 0, width_mm: 1.00, height_mm: 1.30, drill_mm: 0 },
        ],
        silk: rectSilk(1.60, 0.85),
        cw: 3.60, ch: 2.00,
      };
    case 'Smd1206':
      return {
        pads: [
          { pin: '1', kind: 'Smd', shape: 'Rect', x_mm: -1.50, y_mm: 0, width_mm: 1.15, height_mm: 1.70, drill_mm: 0 },
          { pin: '2', kind: 'Smd', shape: 'Rect', x_mm: 1.50, y_mm: 0, width_mm: 1.15, height_mm: 1.70, drill_mm: 0 },
        ],
        silk: rectSilk(2.25, 1.05),
        cw: 4.90, ch: 2.40,
      };
    case 'Sot23':
      return {
        pads: [
          { pin: '1', kind: 'Smd', shape: 'Rect', x_mm: -0.95, y_mm: -1.10, width_mm: 0.60, height_mm: 0.90, drill_mm: 0 },
          { pin: '2', kind: 'Smd', shape: 'Rect', x_mm: 0.95, y_mm: -1.10, width_mm: 0.60, height_mm: 0.90, drill_mm: 0 },
          { pin: '3', kind: 'Smd', shape: 'Rect', x_mm: 0.0, y_mm: 1.10, width_mm: 0.60, height_mm: 0.90, drill_mm: 0 },
        ],
        silk: rectSilk(1.55, 0.70),
        cw: 3.60, ch: 3.40,
      };
    case 'Sot223':
      return {
        pads: [
          { pin: '1', kind: 'Smd', shape: 'Rect', x_mm: -2.30, y_mm: -3.15, width_mm: 1.10, height_mm: 1.80, drill_mm: 0 },
          { pin: '2', kind: 'Smd', shape: 'Rect', x_mm: 0.0, y_mm: -3.15, width_mm: 1.10, height_mm: 1.80, drill_mm: 0 },
          { pin: '3', kind: 'Smd', shape: 'Rect', x_mm: 2.30, y_mm: -3.15, width_mm: 1.10, height_mm: 1.80, drill_mm: 0 },
          { pin: '4', kind: 'Smd', shape: 'Rect', x_mm: 0.0, y_mm: 3.15, width_mm: 3.40, height_mm: 1.80, drill_mm: 0 },
        ],
        silk: rectSilk(3.35, 1.85),
        cw: 7.20, ch: 8.60,
      };
    case 'Soic8': {
      const pads = [];
      for (let i = 0; i < 4; i++) {
        pads.push({ pin: String(i + 1), kind: 'Smd', shape: 'Rect', x_mm: -2.70, y_mm: 1.905 - i * 1.27, width_mm: 1.55, height_mm: 0.60, drill_mm: 0 });
      }
      for (let i = 0; i < 4; i++) {
        pads.push({ pin: String(i + 5), kind: 'Smd', shape: 'Rect', x_mm: 2.70, y_mm: -1.905 + i * 1.27, width_mm: 1.55, height_mm: 0.60, drill_mm: 0 });
      }
      return { pads, silk: rectSilk(1.95, 2.50), cw: 7.40, ch: 5.40 };
    }
    case 'Qfn24': {
      const pads = [];
      const pitch = 0.50, span = 2.5 * pitch, off = 1.95;
      for (let i = 0; i < 6; i++) pads.push({ pin: String(i + 1), kind: 'Smd', shape: 'Rect', x_mm: -off, y_mm: span - i * pitch, width_mm: 0.80, height_mm: 0.28, drill_mm: 0 });
      for (let i = 0; i < 6; i++) pads.push({ pin: String(i + 7), kind: 'Smd', shape: 'Rect', x_mm: -span + i * pitch, y_mm: -off, width_mm: 0.28, height_mm: 0.80, drill_mm: 0 });
      for (let i = 0; i < 6; i++) pads.push({ pin: String(i + 13), kind: 'Smd', shape: 'Rect', x_mm: off, y_mm: -span + i * pitch, width_mm: 0.80, height_mm: 0.28, drill_mm: 0 });
      for (let i = 0; i < 6; i++) pads.push({ pin: String(i + 19), kind: 'Smd', shape: 'Rect', x_mm: span - i * pitch, y_mm: off, width_mm: 0.28, height_mm: 0.80, drill_mm: 0 });
      pads.push({ pin: 'EP', kind: 'Smd', shape: 'Rect', x_mm: 0, y_mm: 0, width_mm: 2.45, height_mm: 2.45, drill_mm: 0 });
      return { pads, silk: rectSilk(2.05, 2.05), cw: 5.20, ch: 5.20 };
    }
    case 'UsbCReceptacle': {
      const signals = ['GND1', 'VBUS1', 'SBU2', 'CC1', 'DN2', 'DP1', 'DN1', 'DP2', 'CC2', 'SBU1', 'VBUS2', 'GND2'];
      const pads = signals.map((pin, i) => ({
        pin, kind: 'Smd', shape: 'Rect', x_mm: -2.75 + i * 0.50, y_mm: 3.10, width_mm: 0.30, height_mm: 1.15, drill_mm: 0,
      }));
      [[-4.32, 2.30], [4.32, 2.30], [-4.32, -1.50], [4.32, -1.50]].forEach(([sx, sy], idx) => {
        pads.push({ pin: `SH${idx + 1}`, kind: 'ThroughHole', shape: 'Oval', x_mm: sx, y_mm: sy, width_mm: 1.40, height_mm: 2.10, drill_mm: 0.85 });
      });
      return { pads, silk: rectSilk(4.50, 3.65), cw: 9.60, ch: 8.20 };
    }
    case 'Dip8': {
      const pads = [];
      for (let i = 0; i < 4; i++) pads.push({ pin: String(i + 1), kind: 'ThroughHole', shape: i === 0 ? 'Rect' : 'Circle', x_mm: -3.81, y_mm: 3.81 - i * 2.54, width_mm: 1.60, height_mm: 1.60, drill_mm: 0.80 });
      for (let i = 0; i < 4; i++) pads.push({ pin: String(i + 5), kind: 'ThroughHole', shape: 'Circle', x_mm: 3.81, y_mm: -3.81 + i * 2.54, width_mm: 1.60, height_mm: 1.60, drill_mm: 0.80 });
      return { pads, silk: rectSilk(3.00, 4.90), cw: 9.72, ch: 10.20 };
    }
    case 'To220':
      return {
        pads: [
          { pin: '1', kind: 'ThroughHole', shape: 'Rect', x_mm: -2.54, y_mm: 0, width_mm: 1.80, height_mm: 1.80, drill_mm: 1.00 },
          { pin: '2', kind: 'ThroughHole', shape: 'Circle', x_mm: 0, y_mm: 0, width_mm: 1.80, height_mm: 1.80, drill_mm: 1.00 },
          { pin: '3', kind: 'ThroughHole', shape: 'Circle', x_mm: 2.54, y_mm: 0, width_mm: 1.80, height_mm: 1.80, drill_mm: 1.00 },
        ],
        silk: rectSilk(5.10, 2.30),
        cw: 10.80, ch: 5.20,
      };
    case 'AxialTht':
      return {
        pads: [
          { pin: '1', kind: 'ThroughHole', shape: 'Circle', x_mm: -5.08, y_mm: 0, width_mm: 1.60, height_mm: 1.60, drill_mm: 0.80 },
          { pin: '2', kind: 'ThroughHole', shape: 'Circle', x_mm: 5.08, y_mm: 0, width_mm: 1.60, height_mm: 1.60, drill_mm: 0.80 },
        ],
        silk: rectSilk(3.40, 1.30),
        cw: 12.20, ch: 3.00,
      };
    case 'MountingHoleM3':
      return {
        pads: [{ pin: '1', kind: 'ThroughHole', shape: 'Circle', x_mm: 0, y_mm: 0, width_mm: 5.80, height_mm: 5.80, drill_mm: 3.20 }],
        silk: rectSilk(3.10, 3.10),
        cw: 6.40, ch: 6.40,
      };
    default:
      return buildGeometry('Smd0805');
  }
}

export function createPlacedFootprint({
  uuid,
  refdes,
  value,
  mpn,
  pkg,
  xMm,
  yMm,
  rotationDeg = 0,
  bottomSide = false,
  pinNets = {},
}) {
  const g = buildGeometry(pkg);
  return {
    uuid: typeof uuid === 'string' && uuid.length > 0 ? uuid : createCadUuid('fp'),
    refdes,
    value,
    mpn,
    package: pkg,
    x_mm: Number(xMm.toFixed(3)),
    y_mm: Number(yMm.toFixed(3)),
    rotation_deg: ((rotationDeg % 360) + 360) % 360,
    bottom_side: Boolean(bottomSide),
    courtyard_w_mm: g.cw,
    courtyard_h_mm: g.ch,
    local_pads: g.pads,
    local_silk: g.silk,
    pin_nets: { ...pinNets },
  };
}

export function getAbsolutePads(fp) {
  const rad = ((fp.rotation_deg || 0) * Math.PI) / 180;
  const c = Math.cos(rad);
  const s = Math.sin(rad);
  const rot90 = Math.abs(Math.round(fp.rotation_deg / 90) % 2) === 1;
  return fp.local_pads.map((p) => {
    const lx = fp.bottom_side ? -p.x_mm : p.x_mm;
    const ly = p.y_mm;
    const rx = lx * c - ly * s;
    const ry = lx * s + ly * c;
    return {
      refdes: fp.refdes,
      pin: p.pin,
      net: fp.pin_nets[p.pin] ?? `UNCONNECTED_${fp.refdes}_${p.pin}`,
      kind: p.kind,
      shape: p.shape,
      bottom_side: fp.bottom_side,
      x_mm: fp.x_mm + rx,
      y_mm: fp.y_mm + ry,
      width_mm: rot90 ? p.height_mm : p.width_mm,
      height_mm: rot90 ? p.width_mm : p.height_mm,
      drill_mm: p.drill_mm,
    };
  });
}

export function makeStackup(layerCount = 4) {
  if (layerCount === 2) {
    return {
      name: 'FR4-2L-1oz-1.6mm',
      layer_count: 2,
      board_thickness_mm: 1.6,
      outer_dielectric_h_mm: 1.53,
      outer_copper_um: 35.0,
      inner_copper_um: 0.0,
      er: 4.4,
      tan_delta: 0.02,
      via_plating_um: 25.0,
      tg_c: 130.0,
    };
  }
  return {
    name: 'FR4-4L-1oz-1.6mm',
    layer_count: 4,
    board_thickness_mm: 1.6,
    outer_dielectric_h_mm: 0.20,
    outer_copper_um: 35.0,
    inner_copper_um: 17.5,
    er: 4.4,
    tan_delta: 0.02,
    via_plating_um: 25.0,
    tg_c: 130.0,
  };
}

export function makeGroundPour(id, net, layer, widthMm, heightMm, insetMm = 0.5) {
  return {
    id,
    net,
    layer,
    x0_mm: insetMm,
    y0_mm: insetMm,
    x1_mm: Math.max(insetMm + 1, widthMm - insetMm),
    y1_mm: Math.max(insetMm + 1, heightMm - insetMm),
    clearance_mm: 0.25,
    thermal_spoke_width_mm: 0.30,
    thermal_gap_mm: 0.25,
    solid_connect: false,
  };
}

export function createUsbMcu4LayerPreset() {
  const width = 60.0;
  const height = 42.0;
  const footprints = [
    createPlacedFootprint({
      refdes: 'J1', value: 'USB-C', mpn: 'TYPE-C-31-M-12', pkg: 'UsbCReceptacle',
      xMm: 10.0, yMm: 21.0, rotationDeg: 270,
      pinNets: { VBUS1: 'VBUS', VBUS2: 'VBUS', GND1: 'GND', GND2: 'GND', SH1: 'GND', SH2: 'GND', SH3: 'GND', SH4: 'GND', DP1: 'USB_DP', DN1: 'USB_DN' },
    }),
    createPlacedFootprint({
      refdes: 'U1', value: 'AMS1117-3.3', mpn: 'AMS1117-3.3', pkg: 'Sot223',
      xMm: 24.0, yMm: 21.0, rotationDeg: 0,
      pinNets: { '1': 'GND', '2': '3V3', '3': 'VBUS', '4': '3V3' },
    }),
    createPlacedFootprint({
      refdes: 'C1', value: '10uF', mpn: 'CL21A106KAYNNNE', pkg: 'Smd0805',
      xMm: 24.0, yMm: 11.0, rotationDeg: 0,
      pinNets: { '1': 'VBUS', '2': 'GND' },
    }),
    createPlacedFootprint({
      refdes: 'C2', value: '100nF', mpn: 'CL10B104KB8NNNC', pkg: 'Smd0603',
      xMm: 35.0, yMm: 11.0, rotationDeg: 0,
      pinNets: { '1': '3V3', '2': 'GND' },
    }),
    createPlacedFootprint({
      refdes: 'U2', value: 'ATMEGA328P', mpn: 'ATMEGA328P-MU', pkg: 'Qfn24',
      xMm: 42.0, yMm: 21.0, rotationDeg: 0,
      pinNets: { '4': '3V3', '5': 'GND', '12': 'LED_NET', EP: 'GND' },
    }),
    createPlacedFootprint({
      refdes: 'R1', value: '330Ω', mpn: 'RC0805FR-07330RL', pkg: 'Smd0805',
      xMm: 52.0, yMm: 14.0, rotationDeg: 90,
      pinNets: { '1': 'LED_NET', '2': 'LED_A' },
    }),
    createPlacedFootprint({
      refdes: 'D1', value: 'LED_GRN', mpn: 'LTST-C150GKT', pkg: 'Smd1206',
      xMm: 52.0, yMm: 28.0, rotationDeg: 90,
      pinNets: { '1': 'LED_A', '2': 'GND' },
    }),
    createPlacedFootprint({
      refdes: 'H1', value: 'M3', mpn: 'M3_NPTH', pkg: 'MountingHoleM3',
      xMm: 4.5, yMm: 4.5, rotationDeg: 0, pinNets: { '1': 'GND' },
    }),
    createPlacedFootprint({
      refdes: 'H2', value: 'M3', mpn: 'M3_NPTH', pkg: 'MountingHoleM3',
      xMm: 55.5, yMm: 37.5, rotationDeg: 0, pinNets: { '1': 'GND' },
    }),
  ];

  // Pre-route power rails with DRC-clean 0.20mm fine-pitch fanouts & 45° corners
  const segments = [
    { id: 'T_VBUS_0', net: 'VBUS', layer: 'FCu', x1_mm: 13.1, y1_mm: 18.75, x2_mm: 16.0, y2_mm: 18.75, width_mm: 0.20, is_power_net: true, max_voltage_v: 5.0 },
    { id: 'T_VBUS_1', net: 'VBUS', layer: 'FCu', x1_mm: 16.0, y1_mm: 18.75, x2_mm: 16.0, y2_mm: 11.0, width_mm: 0.40, is_power_net: true, max_voltage_v: 5.0 },
    { id: 'T_VBUS_2', net: 'VBUS', layer: 'FCu', x1_mm: 16.0, y1_mm: 11.0, x2_mm: 23.05, y2_mm: 11.0, width_mm: 0.40, is_power_net: true, max_voltage_v: 5.0 },
    { id: 'T_VBUS_3', net: 'VBUS', layer: 'FCu', x1_mm: 23.05, y1_mm: 11.0, x2_mm: 26.3, y2_mm: 14.25, width_mm: 0.40, is_power_net: true, max_voltage_v: 5.0 },
    { id: 'T_VBUS_4', net: 'VBUS', layer: 'FCu', x1_mm: 26.3, y1_mm: 14.25, x2_mm: 26.3, y2_mm: 17.85, width_mm: 0.40, is_power_net: true, max_voltage_v: 5.0 },
    { id: 'T_3V3_1', net: '3V3', layer: 'FCu', x1_mm: 24.0, y1_mm: 24.15, x2_mm: 37.5, y2_mm: 24.15, width_mm: 0.40, is_power_net: true, max_voltage_v: 3.3 },
    { id: 'T_3V3_2', net: '3V3', layer: 'FCu', x1_mm: 37.5, y1_mm: 24.15, x2_mm: 37.5, y2_mm: 20.75, width_mm: 0.20, is_power_net: true, max_voltage_v: 3.3 },
    { id: 'T_3V3_3', net: '3V3', layer: 'FCu', x1_mm: 37.5, y1_mm: 20.75, x2_mm: 40.05, y2_mm: 20.75, width_mm: 0.20, is_power_net: true, max_voltage_v: 3.3 },
    { id: 'T_LED_1', net: 'LED_A', layer: 'FCu', x1_mm: 52.0, y1_mm: 14.95, x2_mm: 52.0, y2_mm: 26.5, width_mm: 0.25, is_power_net: false, max_voltage_v: 3.3 },
  ];

  const vias = [
    { id: 'V_GND_1', net: 'GND', x_mm: 21.7, y_mm: 15.5, drill_mm: 0.30, pad_diameter_mm: 0.65 },
    { id: 'V_GND_2', net: 'GND', x_mm: 38.0, y_mm: 28.0, drill_mm: 0.30, pad_diameter_mm: 0.65 },
  ];

  return {
    board: {
      name: 'EP_USB_MCU_4L',
      width_mm: width,
      height_mm: height,
      stackup: makeStackup(4),
      segments,
      vias,
    },
    footprints,
    pours: [
      makeGroundPour('POUR_GND_IN1', 'GND', 'In1Cu', width, height, 0.50),
      makeGroundPour('POUR_3V3_IN2', '3V3', 'In2Cu', width, height, 0.50),
    ],
  };
}

/** Forward-annotate canonical breadboard/schematic netlist components onto a 2-layer PCB. */
export function buildPcbFromSchematicNetlist(netlist, boardName = 'EP_SCHEMATIC_2L') {
  const width = 64.0;
  const height = 42.0;
  const comps = Array.isArray(netlist?.components) ? netlist.components : [];
  const footprints = comps.map((c, idx) => {
    const col = idx % 4;
    const row = Math.floor(idx / 4);
    const xMm = 12.0 + col * 13.0;
    const yMm = 12.0 + row * 12.0;
    let pkg = 'Smd0805';
    if (c.kind === 'led') pkg = 'Smd1206';
    else if (c.kind === 'capacitor') pkg = 'Smd0603';
    else if (c.kind === 'bjt_npn' || c.kind === 'bjt_pnp') pkg = 'Sot23';
    else if (c.kind === 'opamp' || c.kind === 'timer555') pkg = 'Soic8';
    else if (c.kind === 'reg_7805') pkg = 'To220';
    return createPlacedFootprint({
      refdes: c.label || `U${idx + 1}`,
      value: c.valueOhm ? `${c.valueOhm}Ω` : (c.kind || 'PART').toUpperCase(),
      mpn: `EP-${pkg.toUpperCase()}`,
      pkg,
      xMm,
      yMm,
      rotationDeg: 0,
      pinNets: {
        '1': c.netA || 'VDD',
        '2': c.netB || 'GND',
      },
    });
  });

  return {
    board: {
      name: boardName,
      width_mm: width,
      height_mm: height,
      stackup: makeStackup(2),
      segments: [],
      vias: [],
    },
    footprints,
    pours: [makeGroundPour('POUR_GND_BOT', 'gnd', 'BCu', width, height, 0.50)],
  };
}

/** Deterministic sorted-key JSON for canonical PCB revision hashing. */
export function canonicalPcbJson(value) {
  if (value === null || typeof value !== 'object') return JSON.stringify(value);
  if (Array.isArray(value)) return '[' + value.map((v) => canonicalPcbJson(v)).join(',') + ']';
  const keys = Object.keys(value).sort();
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + canonicalPcbJson(value[k])).join(',') + '}';
}

/**
 * Synchronous deterministic 64-bit hex revision digest over a PcbAssembly.
 * Any edit to footprints, segments, vias, pours, or stackup produces a new revision hash.
 */
export function computePcbRevisionHash(assembly) {
  const s = canonicalPcbJson(assembly ?? {});
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    h1 ^= c;
    h1 = Math.imul(h1, 0x01000193) >>> 0;
    h2 ^= (c + ((i & 0xff) << 1));
    h2 = Math.imul(h2, 0x85ebca6b) >>> 0;
  }
  return (h1 >>> 0).toString(16).padStart(8, '0') + (h2 >>> 0).toString(16).padStart(8, '0');
}

/**
 * Collision-safe reference designator allocator.
 * Finds the highest existing numeric suffix for `prefix` and returns `${prefix}${max + 1}`.
 */
export function nextUniqueRefdes(footprints, prefix) {
  const list = Array.isArray(footprints) ? footprints : [];
  const escaped = String(prefix).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const re = new RegExp(`^${escaped}(\\d+)$`);
  let maxNum = 0;
  const used = new Set();
  for (const fp of list) {
    const ref = typeof fp?.refdes === 'string' ? fp.refdes : '';
    if (!ref) continue;
    used.add(ref);
    const m = re.exec(ref);
    if (m) {
      const n = Number.parseInt(m[1], 10);
      if (Number.isFinite(n) && n > maxNum) maxNum = n;
    }
  }
  let candidate = maxNum + 1;
  while (used.has(`${prefix}${candidate}`)) candidate++;
  return `${prefix}${candidate}`;
}

export const PCB_MAX_SUPPORTED_STANDARD_FR4_VOLTAGE_V = 60.0;

/**
 * Resolve a net's worst-case voltage envelope from:
 *   1) live DC/transient simulation node voltages (worst-case |V|, capturing boost/inductive spikes),
 *   2) existing routed segments on the same net,
 *   3) explicit rail-name tokens (3V3, 1V8, 5V, 12V, 24V, 48V, VBUS),
 *   4) active board supply fallback.
 * Flags `unsupportedOvervoltage` when peak voltage exceeds standard FR-4 clearance assumptions (> 60 V).
 */
export function deriveNetVoltageEnvelope(netName, assembly, supplyV = 5.0, simulatedNetVoltages = null) {
  const net = String(netName ?? '').trim();
  const upper = net.toUpperCase();
  const fallbackSupply = Number.isFinite(supplyV) && supplyV >= 0 ? Number(supplyV) : 5.0;

  if (upper === 'GND' || upper === 'AGND' || upper === 'DGND' || upper === 'PGND' || upper === 'VSS' || upper === '0V') {
    return { maxVoltageV: 0.0, source: 'ground_reference', unsupportedOvervoltage: false };
  }

  let simPeak = null;
  if (simulatedNetVoltages && typeof simulatedNetVoltages === 'object') {
    for (const [k, v] of Object.entries(simulatedNetVoltages)) {
      if (typeof v !== 'number' || !Number.isFinite(v)) continue;
      const ku = String(k).trim().toUpperCase();
      if (ku === upper || (upper === 'VCC' && ku === 'VDD') || (upper === 'VBUS' && ku === 'VDD')) {
        const mag = Math.abs(v);
        simPeak = simPeak === null ? mag : Math.max(simPeak, mag);
      }
    }
  }

  const segs = Array.isArray(assembly?.board?.segments) ? assembly.board.segments : [];
  let segMax = null;
  for (const seg of segs) {
    if (seg && seg.net === net && typeof seg.max_voltage_v === 'number' && Number.isFinite(seg.max_voltage_v) && seg.max_voltage_v >= 0) {
      segMax = segMax === null ? seg.max_voltage_v : Math.max(segMax, seg.max_voltage_v);
    }
  }

  let railV = null;
  const vNotation = /(?:^|[^A-Z0-9])(\d+)V(\d+)(?:[^A-Z0-9]|$)/.exec(upper);
  if (vNotation) {
    const parsed = Number(`${vNotation[1]}.${vNotation[2]}`);
    if (Number.isFinite(parsed) && parsed >= 0) railV = parsed;
  }
  if (railV === null) {
    const vDecimal = /(?:^|[^A-Z0-9])(\d+(?:\.\d+)?)V(?:[^A-Z0-9]|$)/.exec(upper);
    if (vDecimal) {
      const parsed = Number(vDecimal[1]);
      if (Number.isFinite(parsed) && parsed >= 0) railV = parsed;
    }
  }
  if (railV === null && (upper === 'VBUS' || upper.includes('USB_5V'))) railV = 5.0;
  if (railV === null && (upper === 'VDD' || upper === 'VCC' || upper === 'VIN' || upper === 'VBAT')) railV = fallbackSupply;

  if (simPeak !== null) {
    const envelopeV = Math.max(simPeak, segMax ?? 0, railV ?? 0);
    return {
      maxVoltageV: Number(envelopeV.toFixed(4)),
      source: simPeak >= (segMax ?? 0) && simPeak >= (railV ?? 0) ? 'simulation' : (segMax !== null && segMax >= (railV ?? 0) ? 'segment' : 'rail_name'),
      unsupportedOvervoltage: envelopeV > PCB_MAX_SUPPORTED_STANDARD_FR4_VOLTAGE_V,
    };
  }
  if (segMax !== null) {
    return {
      maxVoltageV: segMax,
      source: 'segment',
      unsupportedOvervoltage: segMax > PCB_MAX_SUPPORTED_STANDARD_FR4_VOLTAGE_V,
    };
  }
  if (railV !== null) {
    return {
      maxVoltageV: railV,
      source: 'rail_name',
      unsupportedOvervoltage: railV > PCB_MAX_SUPPORTED_STANDARD_FR4_VOLTAGE_V,
    };
  }
  return {
    maxVoltageV: fallbackSupply,
    source: 'supply_fallback',
    unsupportedOvervoltage: fallbackSupply > PCB_MAX_SUPPORTED_STANDARD_FR4_VOLTAGE_V,
  };
}

/**
 * Derive a trace's maxVoltageV from simulation peaks, existing net segments, explicit rail names, or board supply.
 */
export function deriveNetMaxVoltageV(netName, assembly, supplyV = 5.0, simulatedNetVoltages = null) {
  return deriveNetVoltageEnvelope(netName, assembly, supplyV, simulatedNetVoltages).maxVoltageV;
}

/**
 * Fail-closed asynchronous PCB manufacturing revision guard.
 * Guarantees that out-of-order async DRC/fab results or failed recalculations can never
 * leave an obsolete manufacturing ZIP exportable for a modified board.
 */
export function createPcbManufactureRevisionGuard(initialAssembly) {
  let currentRevision = computePcbRevisionHash(initialAssembly);
  let latestReqId = 0;
  let cachedFab = null;

  return {
    getCurrentRevision() {
      return currentRevision;
    },
    getCachedFab() {
      return cachedFab && cachedFab.boardRevision === currentRevision ? cachedFab : null;
    },
    onBoardMutated(nextAssembly) {
      const nextRev = computePcbRevisionHash(nextAssembly);
      currentRevision = nextRev;
      if (cachedFab && cachedFab.boardRevision !== nextRev) {
        cachedFab = null;
      }
      return nextRev;
    },
    beginRequest(targetAssembly) {
      const targetRevision = computePcbRevisionHash(targetAssembly);
      latestReqId += 1;
      return { reqId: latestReqId, targetRevision };
    },
    commitResult(reqId, targetRevision, fabPayload) {
      if (reqId !== latestReqId || targetRevision !== currentRevision) {
        return { accepted: false, reason: 'stale_or_superseded_revision' };
      }
      cachedFab = { ...fabPayload, boardRevision: targetRevision };
      return { accepted: true, reason: null };
    },
    recordFailure(reqId, targetRevision) {
      if (reqId === latestReqId && targetRevision === currentRevision) {
        cachedFab = null;
      }
    },
    canExportZip(assembly) {
      const rev = computePcbRevisionHash(assembly);
      return Boolean(cachedFab && cachedFab.zipBase64 && cachedFab.boardRevision === rev && rev === currentRevision);
    },
  };
}

/**
 * Wave 5B (Audit 3.8) — Map a sealed Logic Studio Custom IC package onto an
 * ep-pcb-compatible footprint (SOIC-8 for <=8 pins, QFN-24 for 9..24 pins)
 * with immutable CAD UUID, collision-safe refdes, and deterministic pin-to-net mapping.
 */
export function customIcToPcbFootprint(pkg, opts = {}) {
  if (!pkg || typeof pkg.icId !== 'string' || !Array.isArray(pkg.pins) || pkg.pins.length < 1) {
    throw new Error('Cannot place Custom IC on PCB: invalid Custom IC package');
  }
  if (typeof pkg.contentSeal !== 'string' || !/^[a-f0-9]{64}$/.test(pkg.contentSeal)) {
    throw new Error(`Cannot place unsealed Custom IC "${pkg.icId}" on PCB`);
  }
  if (pkg.pins.length > 24) {
    throw new Error(`Custom IC "${pkg.icId}" pin count (${pkg.pins.length}) exceeds 24-pin PCB QFN-24 bridge limit`);
  }
  const pkgType = pkg.pins.length <= 8 ? 'Soic8' : 'Qfn24';
  const refdes = typeof opts.refdes === 'string' && opts.refdes.trim() ? opts.refdes.trim() : 'U1';
  const overrides = opts.pinNetOverrides && typeof opts.pinNetOverrides === 'object' ? opts.pinNetOverrides : {};
  const pinNets = {};
  pkg.pins.forEach((pin, idx) => {
    const padKey = String(idx + 1);
    const pName = String(pin.name || `P${idx + 1}`);
    if (overrides[pName]) {
      pinNets[padKey] = String(overrides[pName]);
    } else if (pin.direction === 'power' || pName.toUpperCase() === 'VDD') {
      pinNets[padKey] = 'VDD_1V8';
    } else if (pin.direction === 'ground' || pName.toUpperCase() === 'VSS' || pName.toUpperCase() === 'GND') {
      pinNets[padKey] = 'GND';
    } else {
      pinNets[padKey] = `${refdes}_${pName}`;
    }
  });
  return createPlacedFootprint({
    refdes,
    value: String(pkg.label || pkg.icId).slice(0, 32),
    mpn: `EP-CUSTOM-${pkg.icId.toUpperCase().slice(0, 20)}`,
    pkg: pkgType,
    xMm: Number.isFinite(opts.xMm) ? Number(opts.xMm) : 32.0,
    yMm: Number.isFinite(opts.yMm) ? Number(opts.yMm) : 22.0,
    rotationDeg: Number.isFinite(opts.rotationDeg) ? Number(opts.rotationDeg) : 0,
    pinNets,
  });
}

/**
 * Place a sealed Custom IC package onto an existing PcbAssembly with
 * collision-safe refdes allocation and non-overlapping default placement.
 */
export function placeCustomIcOnPcb(assembly, pkg, opts = {}) {
  const base = ensurePcbUuids(assembly || buildPcbFromSchematicNetlist({ components: [] }, 'EP_CUSTOM_IC_2L'));
  const refdes = typeof opts.refdes === 'string' && opts.refdes.trim()
    ? opts.refdes.trim()
    : nextUniqueRefdes(base.footprints, 'U');
  if (base.footprints.some((fp) => fp.refdes === refdes)) {
    throw new Error(`PCB refdes collision: "${refdes}" already exists on board`);
  }
  const boardW = Number(base.board?.width_mm || 64);
  const boardH = Number(base.board?.height_mm || 42);
  const idx = base.footprints.length;
  const defaultX = Math.min(boardW - 10, 14 + (idx % 4) * 14);
  const defaultY = Math.min(boardH - 10, 12 + Math.floor(idx / 4) * 12);
  const fp = customIcToPcbFootprint(pkg, {
    ...opts,
    refdes,
    xMm: Number.isFinite(opts.xMm) ? opts.xMm : defaultX,
    yMm: Number.isFinite(opts.yMm) ? opts.yMm : defaultY,
  });
  return {
    ...base,
    footprints: [...base.footprints, fp],
  };
}