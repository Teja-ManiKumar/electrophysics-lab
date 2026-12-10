/**
 * v10.0 Track 1 — Verified SPICE Analog Presets (OP, DC Sweep, Linearized AC Bode, Nonlinear .TRAN, .SUBCKT)
 * & Breadboard-to-SPICE Exporter. Shared identically between SpiceAnalogPanel.tsx and Node WASM tests.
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
    tStopS: 0.003,
    dtS: 0.000015,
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
    tStopS: 0.003,
    dtS: 0.000015,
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
    tStopS: 0.003,
    dtS: 0.000015,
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
    tStopS: 0.005,
    dtS: 0.000025,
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
    tStopS: 0.002,
    dtS: 0.00001,
    spice: `* Series RLC Resonant Band-Pass Filter (f0 = 5.03 kHz)
V1 in 0 AC 1
L1 in n1 10m
C1 n1 out 100n
R1 out 0 100
.end`,
  },
  {
    id: 'half_wave_rect',
    label: 'Half-Wave 1N4148 Rectifier + Filter (.TRAN)',
    defaultMode: 'tran',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 10,
    fStartHz: 10,
    fStopHz: 100000,
    tStopS: 0.003,
    dtS: 0.000015,
    spice: `* Nonlinear Half-Wave Diode Rectifier (10Vpk 1kHz -> 1N4148 -> 10uF || 1k)
V1 in 0 SIN(0 10 1k)
D1 in out 1N4148
R1 out 0 1k
C1 out 0 10u
.end`,
  },
  {
    id: 'bjt_ce_ac',
    label: 'Biased 2N2222 CE Amp (Linearized AC Bode)',
    defaultMode: 'acBode',
    sweepSource: 'VIN',
    probeNode: 'out',
    startV: 0,
    stopV: 12,
    fStartHz: 100,
    fStopHz: 100000,
    tStopS: 0.003,
    dtS: 0.000015,
    spice: `* DC-Biased 2N2222 Common-Emitter Amplifier (Small-Signal AC Gain > 20 dB)
VCC vcc 0 DC 12
R1 vcc base 47k
R2 base 0 10k
RC vcc out 2.2k
RE emit 0 470
CE emit 0 100u
VIN in 0 AC 1
CIN in base 10u
Q1 out base emit 2N2222
.end`,
  },
  {
    id: 'subckt_rdiv',
    label: 'Hierarchical .SUBCKT Divider (DC OP)',
    defaultMode: 'op',
    sweepSource: 'V1',
    probeNode: 'mid',
    startV: 0,
    stopV: 10,
    fStartHz: 10,
    fStopHz: 100000,
    tStopS: 0.003,
    dtS: 0.000015,
    spice: `* Hierarchical Subcircuit Voltage Divider (.SUBCKT -> X1)
.subckt rdiv in out gnd
R1 in out 1k
R2 out gnd 1k
.ends
V1 vdd 0 DC 10
X1 vdd mid 0 rdiv
.end`,
  },
  {
    id: 'rc_kbtc_noise',
    label: '10k/100pF Thermal Noise (kT/C .NOISE)',
    defaultMode: 'noise',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 5,
    fStartHz: 100,
    fStopHz: 20000000,
    tStopS: 0.003,
    dtS: 0.000015,
    tempC: 26.85,
    spice: `* Johnson-Nyquist kT/C Thermal Noise Oracle (T=300K -> 6.44 uVrms)
V1 in 0 AC 1
R1 in out 10k
C1 out 0 100p
.end`,
  },
  {
    id: 'rectifier_thd_fft',
    label: '1N4148 Rectifier Harmonics (.FOUR / FFT)',
    defaultMode: 'fft',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 10,
    fStartHz: 10,
    fStopHz: 100000,
    tStopS: 0.003,
    dtS: 0.00001,
    fundamentalHz: 1000,
    spice: `* Nonlinear 1N4148 Half-Wave Rectifier Harmonic Distortion (.FOUR 1k)
.four 1k
V1 in 0 SIN(0 10 1k)
D1 in out 1N4148
R1 out 0 1k
.end`,
  },
  {
    id: 'step_rc_corner',
    label: '.STEP PARAM RC Cutoff Family (AC Bode)',
    defaultMode: 'step',
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 5,
    fStartHz: 10,
    fStopHz: 100000,
    tStopS: 0.003,
    dtS: 0.000015,
    stepAnalysis: 'acBode',
    spice: `* Parametric RC Cutoff Family (.STEP PARAM Rval)
.param Rval=1k
.param Cval={159.155n}
.step param Rval list 500 1k 2k 5k
V1 in 0 AC 1
R1 in out {Rval}
C1 out 0 {Cval}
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