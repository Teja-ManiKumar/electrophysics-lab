/**
 * v9.0 Track 1 — Canonical Industry-Grade PCB Layout Model (import-free ESM).
 * Produces serde-exact `ep-pcb` `PcbAssembly` payloads for live WASM `pcbManufacture`
 * and `pcbRoute45`, plus geometric pad transforms for synchronized 2D SVG & 3D Three.js views.
 */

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

/**
 * Derive a trace's maxVoltageV from existing net segments, explicit rail names, or board supply.
 */
export function deriveNetMaxVoltageV(netName, assembly, supplyV = 5.0) {
  const net = String(netName ?? '').trim();
  const upper = net.toUpperCase();
  const fallbackSupply = Number.isFinite(supplyV) && supplyV >= 0 ? Number(supplyV) : 5.0;

  if (upper === 'GND' || upper === 'AGND' || upper === 'DGND' || upper === 'PGND' || upper === 'VSS' || upper === '0V') {
    return 0.0;
  }

  // 1. Check existing segments on the same net
  const segs = Array.isArray(assembly?.board?.segments) ? assembly.board.segments : [];
  let segMax = null;
  for (const seg of segs) {
    if (seg && seg.net === net && typeof seg.max_voltage_v === 'number' && Number.isFinite(seg.max_voltage_v) && seg.max_voltage_v >= 0) {
      segMax = segMax === null ? seg.max_voltage_v : Math.max(segMax, seg.max_voltage_v);
    }
  }
  if (segMax !== null) return segMax;

  // 2. Parse explicit voltage tokens such as 3V3, 1V8, 5V, 12V, 24V, 3.3V
  const vNotation = /(?:^|[^A-Z0-9])(\d+)V(\d+)(?:[^A-Z0-9]|$)/.exec(upper);
  if (vNotation) {
    const parsed = Number(`${vNotation[1]}.${vNotation[2]}`);
    if (Number.isFinite(parsed) && parsed >= 0) return parsed;
  }
  const vDecimal = /(?:^|[^A-Z0-9])(\d+(?:\.\d+)?)V(?:[^A-Z0-9]|$)/.exec(upper);
  if (vDecimal) {
    const parsed = Number(vDecimal[1]);
    if (Number.isFinite(parsed) && parsed >= 0) return parsed;
  }
  if (upper === 'VBUS' || upper.includes('USB_5V')) return 5.0;
  if (upper === 'VDD' || upper === 'VCC' || upper === 'VIN' || upper === 'VBAT') return fallbackSupply;

  // 3. Default to active board supply voltage
  return fallbackSupply;
}