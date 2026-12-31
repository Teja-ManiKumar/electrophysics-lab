/**
 * v7.0 Milestone 4 — Human-Readable Engineering CAD Hover Labels.
 * Maps raw Three.js scene mesh names to crisp hardware & material metadata.
 */

const EXACT_LABELS = {
  'board-breadboard-base': { name: 'Solderless Breadboard (400-Tie)', detail: '2.54 mm Pitch · Dual Power Rails' },
  'breadboard body': { name: 'Solderless Breadboard (400-Tie)', detail: '2.54 mm Pitch · ABS Body' },
  'breadboard-body': { name: 'Solderless Breadboard (400-Tie)', detail: '2.54 mm Pitch · ABS Body' },
  'board-pcb-base': { name: '2-Layer FR-4 PCB', detail: '1 oz Cu · ENIG Finish · Green Soldermask' },
  'board-arduino-uno-dock': { name: 'Arduino Uno R3 Dock', detail: 'ATmega328P · 16 MHz · 5 V Logic' },
  'arduino-uno-pcb': { name: 'Arduino Uno R3 PCB', detail: 'ATmega328P · 16 MHz · 5 V Logic' },
  'arduino-atmega328p-dip28': { name: 'ATmega328P-PU (DIP-28)', detail: '8-Bit AVR MCU · 32 KB Flash · 16 MHz' },
  'arduino-pb5-led': { name: 'Arduino L Indicator LED (PB5)', detail: 'Driven live by D13 / PB5' },
  'logic-carrier-pcb': { name: 'Multi-Radix Test Carrier', detail: '4-Layer FR-4 · ENIG Finish' },
  'logic-enig-ring': { name: 'ENIG Ground Guard Ring', detail: 'Electroless Nickel Immersion Gold' },
  'logic-socket-cavity': { name: 'IC Socket Carrier Bay', detail: 'Matte Black Soldermask · FR-4' },
  'logic-pkg-lid': { name: 'IC Aluminum Heat Spreader', detail: 'Brushed 6061-T6 · Multi-Radix Package' },
  'logic-pkg-silkscreen': { name: 'Active Multi-Radix IC Package', detail: 'Laser-Etched Epoxy Mold · Gull-Wing QFP' },
  'logic-pkg-pin1': { name: 'Package Pin-1 Index', detail: 'Orientation Fiducial' },
  'logic-radix-stripe': { name: 'Radix Domain Indicator', detail: 'Voltage-Level Family Marker' },
  'library-terminal': { name: 'Reference Vault Terminal', detail: 'SHA-256 Verified Offline Spec Store' },
  'library-screen': { name: 'Specification Display', detail: 'Offline Physics & PDK Constants' },
};

const UNO_POWER_DETAILS = {
  UNO_5V: { name: 'Arduino Pin 5V', detail: 'Regulated +5.0 V Power Rail' },
  UNO_3V3: { name: 'Arduino Pin 3.3V', detail: 'Regulated +3.3 V Power Rail' },
  UNO_GND: { name: 'Arduino Pin GND', detail: 'System Ground Reference (0 V)' },
  UNO_VIN: { name: 'Arduino Pin VIN', detail: 'External Input Supply (7–12 V)' },
};

function titleize(raw) {
  return String(raw || 'Component')
    .replace(/^(bay|board|logic|soc|silicon|quantum|mesh)[-_]/i, '')
    .replace(/[-_]+/g, ' ')
    .trim()
    .replace(/\b[a-z]/g, (ch) => ch.toUpperCase());
}

export function formatHoverLabel(rawName, workspace = '') {
  const key = String(rawName ?? '').trim();
  if (!key) return { name: 'CAD Assembly', detail: null };

  if (EXACT_LABELS[key]) return EXACT_LABELS[key];

  // Arduino Uno R3 interactive header pins
  const unoPin = /^uno-pin-(UNO_[A-Z0-9]+)$/i.exec(key);
  if (unoPin) {
    const pinId = unoPin[1].toUpperCase();
    if (UNO_POWER_DETAILS[pinId]) return UNO_POWER_DETAILS[pinId];
    if (pinId === 'UNO_D13') return { name: 'Arduino Pin D13 (PB5)', detail: 'Digital I/O · SCK · Onboard LED' };
    if (/^UNO_A\d$/.test(pinId)) {
      return { name: `Arduino Pin ${pinId.slice(4)}`, detail: '10-Bit ADC Analog Input / GPIO' };
    }
    return { name: `Arduino Pin ${pinId.slice(4)}`, detail: 'ATmega328P Digital I/O' };
  }

  const compMatch = /^board-comp-(.+)$/i.exec(key);
  if (compMatch) {
    return { name: `Component ${compMatch[1].toUpperCase()}`, detail: 'Through-Hole Breadboard Part' };
  }

  const jumpMatch = /^board-jumper-(.+)$/i.exec(key);
  if (jumpMatch) {
    return { name: `DuPont Jumper ${jumpMatch[1]}`, detail: '22 AWG Insulated Wire' };
  }

  const traceMatch = /^pcb-trace-(.+)$/i.exec(key);
  if (traceMatch) {
    return { name: `Copper Trace ${traceMatch[1]}`, detail: 'Top Layer · 1 oz Cu' };
  }

  const logicPkg = /^logic-pkg-(.+)$/i.exec(key);
  if (logicPkg) {
    return { name: `IC Package ${logicPkg[1].toUpperCase()}`, detail: 'Multi-Radix Gull-Wing QFP' };
  }

  const logicPin = /^logic-pin-(.+)$/i.exec(key);
  if (logicPin) {
    return { name: `IC Pin ${logicPin[1]}`, detail: 'Live Voltage-Coupled Lead' };
  }

  const customIc = /^custom-ic-(?:instance|cap)-(.+)$/i.exec(key);
  if (customIc) {
    return { name: `Custom IC ${customIc[1]}`, detail: 'Synthesized Sub-Circuit Package' };
  }

  const clean = titleize(key);
  const wsHint =
    workspace === 'quantum'
      ? 'Dilution Cryostat Assembly'
      : workspace === 'silicon'
        ? 'SKY130A Silicon Stack'
        : workspace === 'soc'
          ? '2.5D Interposer SoC'
          : workspace === 'multiphysics'
            ? 'Coupled DAE / FMI 3.0'
            : null;
  return { name: clean || 'CAD Assembly', detail: wsHint };
}