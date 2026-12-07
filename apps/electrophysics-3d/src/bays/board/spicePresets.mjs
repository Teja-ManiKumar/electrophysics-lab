/**
 * v9.0 Track 3 — Verified SPICE Analog Presets & Breadboard-to-SPICE Exporter.
 * Shared identically between SpiceAnalogPanel.tsx and Node WASM tests.
 */

export const SPICE_ANALOG_PRESETS = Object.freeze([
  {
    id: 'zener_reg',
    label: '5.1V Zener Regulator (DC Sweep)',
    defaultMode: 'dcSweep',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 12,
    fStartHz: 10,
    fStopHz: 100000,
    spice: `* 5.1V Zener Shunt Voltage Regulator
V1 in 0 DC 10
R1 in out 1k
D1 0 out 1N4733A
.model 1N4733A D(IS=1e-14 N=1.0 BV=5.1 IBV=5m)
.end`,
  },
  {
    id: 'bjt_ce',
    label: '2N2222 NPN Common-Emitter (DC Transfer)',
    defaultMode: 'dcSweep',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 5,
    fStartHz: 10,
    fStopHz: 100000,
    spice: `* 2N2222 NPN Common-Emitter Switch / Inverter
VCC vcc 0 DC 5
RC vcc out 1k
V1 in 0 DC 1.5
RB in base 10k
Q1 out base 0 2N2222
.end`,
  },
  {
    id: 'opamp_inv',
    label: 'LM358 Inverting Op-Amp (G = -2)',
    defaultMode: 'dcSweep',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: -2,
    stopV: 2,
    fStartHz: 10,
    fStopHz: 100000,
    spice: `* LM358 Inverting Amplifier (Av = -R2/R1 = -2.0)
V1 in 0 DC 1
R1 in inv 10k
R2 inv out 20k
E1 out 0 0 inv 100000 VMIN=-12 VMAX=12 ROUT=75
.end`,
  },
  {
    id: 'rc_lpf',
    label: '1 kHz RC Low-Pass Filter (AC Bode)',
    defaultMode: 'acBode',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 5,
    fStartHz: 10,
    fStopHz: 100000,
    spice: `* 1st-Order RC Low-Pass Filter (fc = 1 / 2pi*R*C = 1000 Hz)
V1 in 0 AC 1
R1 in out 1k
C1 out 0 159.155n
.end`,
  },
  {
    id: 'rlc_bandpass',
    label: '5 kHz Series RLC Band-Pass (AC Bode)',
    defaultMode: 'acBode',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 5,
    fStartHz: 100,
    fStopHz: 100000,
    spice: `* Series RLC Resonant Band-Pass Filter (f0 = 5.03 kHz)
V1 in 0 AC 1
L1 in n1 10m
C1 n1 out 100n
R1 out 0 100
.end`,
  },
]);

/** Convert canonical Breadboard/Schematic netlist into a clean SPICE .cir deck. */
export function exportBoardNetlistToSpice(netlist, supplyV = 5.0) {
  const lines = [
    `* Electrophysics Lab Breadboard Export (VDD=${Number(supplyV).toFixed(2)}V)`,
    `VDD vdd 0 DC ${Number(supplyV).toFixed(3)}`,
  ];
  const normNode = (n) => (!n || n.toLowerCase() === 'gnd' ? '0' : n.replace(/[^A-Za-z0-9_]/g, '_'));
  const comps = Array.isArray(netlist?.components) ? netlist.components : [];

  comps.forEach((c, idx) => {
    const nA = normNode(c.netA);
    const nB = normNode(c.netB);
    const tag = String(c.label || `X${idx + 1}`).replace(/[^A-Za-z0-9_]/g, '');
    if (c.kind === 'resistor') {
      const rName = tag.startsWith('R') ? tag : `R${tag}`;
      lines.push(`${rName} ${nA} ${nB} ${Number(c.valueOhm || 1000)}`);
    } else if (c.kind === 'led') {
      lines.push(`D${tag} ${nA} ${nB} LED_RED`);
    } else if (c.kind === 'diode') {
      lines.push(`D${tag} ${nA} ${nB} 1N4148`);
    } else if (c.kind === 'zener') {
      lines.push(`D${tag} ${nA} ${nB} 1N4733A`);
    } else if (c.kind === 'capacitor') {
      lines.push(`C${tag} ${nA} ${nB} 100n`);
    } else if (c.kind === 'potentiometer') {
      lines.push(`R${tag} ${nA} ${nB} 10k`);
    } else {
      lines.push(`R${tag} ${nA} ${nB} 1000`);
    }
  });
  lines.push('.model 1N4733A D(IS=1e-14 N=1.0 BV=5.1 IBV=5m)');
  lines.push('.end');
  return lines.join('\n');
}