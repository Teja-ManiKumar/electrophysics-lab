import test from 'node:test';
import assert from 'node:assert/strict';
import {
  TRACK6C_DUMP_FORMAT,
  parseKicadDrcReport,
  sha256Hex,
  verifyTrack6cDumpIntegrity,
} from '../scripts/v4-oracles/track6c-pcb-oracle.mjs';

test('Track 6C KiCad DRC JSON parser distinguishes clean, copper-short errors, and unconnected items', () => {
  const clean = parseKicadDrcReport({
    kicad_version: '7.0.11',
    violations: [{ severity: 'warning', type: 'silk_over_copper' }],
    unconnected_items: [],
  });
  assert.equal(clean.clean, true);
  assert.equal(clean.errorCount, 0);
  assert.equal(clean.warningCount, 1);
  assert.equal(clean.unconnectedCount, 0);

  const shorted = parseKicadDrcReport({
    kicad_version: '7.0.11',
    violations: [{ severity: 'error', type: 'shorting_items' }],
    unconnected_items: [],
  });
  assert.equal(shorted.clean, false);
  assert.equal(shorted.errorCount, 1);
  assert.deepEqual(shorted.errorTypes, ['shorting_items']);

  const unconn = parseKicadDrcReport({
    kicad_version: '7.0.11',
    violations: [],
    unconnected_items: [{ type: 'unconnected_items' }],
  });
  assert.equal(unconn.clean, false);
  assert.equal(unconn.unconnectedCount, 1);
});

test('Track 6C dump integrity verifier accepts valid seals and fails closed on tampered KiCad PCB or ZIP', () => {
  const pcb = '(kicad_pcb (version 20221018) (generator pcbnew))\n';
  const zip = Buffer.from([0x50, 0x4b, 0x05, 0x06, 0x00, 0x00]);
  const goodCase = {
    id: 'c1',
    expectDrcClean: true,
    expectPiPass: true,
    expectOverallPass: true,
    kicadPcb: pcb,
    kicadPcbSha256: sha256Hex(Buffer.from(pcb, 'utf8')),
    jlcpcbZipBase64: zip.toString('base64'),
    jlcpcbZipByteLen: zip.length,
    jlcpcbZipSha256: sha256Hex(zip),
    epPcbReport: { drcClean: true, piPass: true, overallSignoffPass: true },
  };
  verifyTrack6cDumpIntegrity({
    format: TRACK6C_DUMP_FORMAT,
    cases: [goodCase, goodCase, goodCase],
  });

  const badPcb = { ...goodCase, kicadPcbSha256: '0'.repeat(64) };
  assert.throws(
    () => verifyTrack6cDumpIntegrity({ format: TRACK6C_DUMP_FORMAT, cases: [badPcb, goodCase, goodCase] }),
    /kicadPcb SHA-256 mismatch/,
  );

  const badZip = { ...goodCase, jlcpcbZipSha256: 'f'.repeat(64) };
  assert.throws(
    () => verifyTrack6cDumpIntegrity({ format: TRACK6C_DUMP_FORMAT, cases: [badZip, goodCase, goodCase] }),
    /JLCPCB ZIP SHA-256 mismatch/,
  );
});