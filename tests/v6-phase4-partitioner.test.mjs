import test from 'node:test';
import assert from 'node:assert/strict';
import { partitionMultiDomainNetlist } from '../apps/electrophysics-3d/src/compiler/partitioner.mjs';

test('Phase 4B: ATmega328P PWM -> Analog RC -> DC Motor injects DAC bridge and seals deterministically', () => {
  const graphA = {
    components: [
      {
        id: 'mcu1',
        kind: 'atmega328p',
        ports: [
          { name: 'vcc', direction: 'bidir' },
          { name: 'gnd', direction: 'bidir' },
          { name: 'pd6_pwm', direction: 'output' },
          { name: 'pc0_adc', direction: 'input' },
        ],
        params: { rOnOhm: 25.0, cPinF: 10e-12 },
      },
      { id: 'r1', kind: 'resistor', ports: ['a', 'b'], params: { rOhm: 1000 } },
      { id: 'c1', kind: 'capacitor', ports: ['a', 'b'], params: { cF: 100e-9 } },
      { id: 'm1', kind: 'dc_motor', ports: ['p', 'n'], params: { rOhm: 2.0 } },
      { id: 'vcc_src', kind: 'vsource', ports: ['p', 'gnd'], params: { v: 5.0 } },
    ],
    wires: [
      { fromComponent: 'vcc_src', fromPort: 'p', toComponent: 'mcu1', toPort: 'vcc' },
      { fromComponent: 'vcc_src', fromPort: 'gnd', toComponent: 'mcu1', toPort: 'gnd' },
      { fromComponent: 'mcu1', fromPort: 'pd6_pwm', toComponent: 'r1', toPort: 'a' },
      { fromComponent: 'r1', fromPort: 'b', toComponent: 'c1', toPort: 'a' },
      { fromComponent: 'c1', fromPort: 'a', toComponent: 'm1', toPort: 'p' },
      { fromComponent: 'c1', fromPort: 'a', toComponent: 'mcu1', toPort: 'pc0_adc' },
      { fromComponent: 'c1', fromPort: 'b', toComponent: 'vcc_src', toPort: 'gnd' },
      { fromComponent: 'm1', fromPort: 'n', toComponent: 'vcc_src', toPort: 'gnd' },
    ],
  };

  const resA = partitionMultiDomainNetlist(graphA);
  assert.equal(resA.ok, true);
  assert.deepEqual(resA.islands.mcu, ['mcu1']);
  assert.deepEqual(resA.islands.analog, ['c1', 'r1', 'vcc_src']);
  assert.deepEqual(resA.islands.coupled, ['m1']);
  assert.equal(resA.bridges.length, 2);
  assert.ok(resA.bridges.some((b) => b.kind === 'dac' && b.port === 'pd6_pwm'));
  assert.ok(resA.bridges.some((b) => b.kind === 'adc' && b.port === 'pc0_adc'));
  assert.equal(resA.provenanceSha256.length, 64);

  // Reversed component & wire order must produce bit-identical provenance SHA-256
  const graphB = {
    components: [...graphA.components].reverse(),
    wires: [...graphA.wires].reverse(),
  };
  const resB = partitionMultiDomainNetlist(graphB);
  assert.equal(resB.provenanceSha256, resA.provenanceSha256);
});

test('Phase 4B: missing ground and floating pins are flagged fail-closed', () => {
  const noGnd = partitionMultiDomainNetlist({
    components: [
      { id: 'r1', kind: 'resistor', ports: ['a', 'b'] },
      { id: 'r2', kind: 'resistor', ports: ['a', 'b'] },
    ],
    wires: [{ fromComponent: 'r1', fromPort: 'a', toComponent: 'r2', toPort: 'a' }],
  });
  assert.equal(noGnd.ok, false);
  assert.ok(noGnd.diagnostics.some((d) => d.code === 'MISSING_GROUND_REFERENCE'));
  assert.ok(noGnd.diagnostics.some((d) => d.code === 'FLOATING_PIN_Z'));
});