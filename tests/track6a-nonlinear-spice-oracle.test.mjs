import test from 'node:test';
import assert from 'node:assert/strict';
import {
  TRACK6A_DUMP_FORMAT,
  buildNonlinearDcDeck,
  buildNonlinearTranDeck,
  interpolateSeries,
  parseNgspiceOpOutput,
  parseWrdata,
  verifyTopologyChecks,
  waveformMetrics,
} from '../scripts/v4-oracles/ngspice-nonlinear-differential.mjs';

test('Track 6A harness builds valid DC and TRAN ngspice decks without duplicate .end', () => {
  const dcDeck = buildNonlinearDcDeck({
    spiceDeck: '* test\nV1 in 0 DC 5\nD1 in 0 D1\n.end\n',
    probeNodes: ['in'],
  });
  assert.match(dcDeck, /temp=26\.85 tnom=26\.85/);
  assert.match(dcDeck, /print v\(in\)/);
  assert.equal(dcDeck.match(/^\.end$/gm)?.length, 1);

  const tranDeck = buildNonlinearTranDeck(
    {
      spiceDeck: '* tran\nV1 in 0 PULSE(0 5 0 1u 1u 50u 100u)\n.end',
      probeNodes: ['in', 'out'],
      dtS: 1e-6,
      tStopS: 200e-6,
    },
    'C:\\tmp\\case.dat',
  );
  assert.match(tranDeck, /wrdata C:\/tmp\/case\.dat v\(in\) v\(out\)/);
  assert.match(tranDeck, /set wr_singlescale/);
  assert.equal(tranDeck.match(/^\.end$/gm)?.length, 1);
});

test('Track 6A harness parses ngspice .op output and wrdata waveforms accurately', () => {
  const op = parseNgspiceOpOutput(
    'v(out) = 6.912345678901e-01\nv(col) = 1.120000000000e-01\n',
    ['out', 'col'],
  );
  assert.ok(Math.abs(op.out - 0.6912345678901) < 1e-12);
  assert.ok(Math.abs(op.col - 0.112) < 1e-12);

  const raw = [
    'time v(n1) v(out)',
    '0.000000e+00 0.000000e+00 0.000000e+00',
    '1.000000e-03 5.000000e+00 2.000000e+00',
    '2.000000e-03 5.000000e+00 4.000000e+00',
  ].join('\n');
  const parsed = parseWrdata(raw, ['n1', 'out']);
  assert.equal(parsed.times.length, 3);
  const interp = interpolateSeries(parsed.times, parsed.series.out, [0, 0.5e-3, 1.5e-3, 2e-3]);
  assert.deepEqual(interp, [0, 1, 3, 4]);

  const m = waveformMetrics([0, 1.01, 2.99, 4], interp);
  assert.ok(m.rmseV < 0.01);
  assert.ok(m.maxAbsV <= 0.0100001);
});

test('Track 6A topology verification fails closed when any diagnostic mismatches', () => {
  const bad = verifyTopologyChecks({
    format: TRACK6A_DUMP_FORMAT,
    topologyChecks: [
      { id: 'topo-floating-island', expectValid: false, valid: true },
      { id: 'topo-floating-mosfet-gate', expectValid: false, valid: false },
      { id: 'topo-vsource-loop', expectValid: false, valid: false },
      { id: 'topo-valid-bjt-amp', expectValid: true, valid: true },
    ],
  });
  assert.equal(bad.length, 1);
  assert.match(bad[0], /topo-floating-island/);
});