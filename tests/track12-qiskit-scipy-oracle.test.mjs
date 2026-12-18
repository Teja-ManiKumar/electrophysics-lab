import test from 'node:test';
import assert from 'node:assert/strict';
import { sha256Hex, verifyTrack12DumpIntegrity } from '../scripts/v4-oracles/track12-qiskit-scipy-oracle.mjs';

function makeValidEnvelope() {
  const payloadObj = {
    transmonProfile: { name: 'Superconducting Transmon (04-Vault)' },
    nThermalPhotons: 0.0038,
    qutritDrag: { dragConfig: {}, rhoFromKet0: {} },
    twoTransmonCz: { cz_gate_fidelity: 0.9996 },
    dispersiveReadoutIq: { shotsPerState: 20000, report: {} },
    kickmixUnitary6q: { outStates: [] },
    kickmixGidneyHmr3q: { outStates: [] },
  };
  const payloadJson = JSON.stringify(payloadObj);
  return {
    schema: 'track12-qiskit-scipy-oracle-v1',
    payloadSha256: sha256Hex(payloadJson),
    payloadJson,
  };
}

test('Track 12 dump integrity verifier accepts valid SHA-256 sealed envelope and rejects 1-byte tamper', () => {
  const env = makeValidEnvelope();
  assert.equal(verifyTrack12DumpIntegrity(env).ok, true);

  const tampered = {
    ...env,
    payloadJson: env.payloadJson.replace('0.9996', '0.9997'),
  };
  const res = verifyTrack12DumpIntegrity(tampered);
  assert.equal(res.ok, false);
  assert.match(res.errors[0], /SHA-256 mismatch/);
});

test('Track 12 dump integrity verifier fails closed on wrong schema or missing section', () => {
  const badSchema = { ...makeValidEnvelope(), schema: 'wrong-schema' };
  assert.equal(verifyTrack12DumpIntegrity(badSchema).ok, false);

  const partialJson = JSON.stringify({ qutritDrag: {} });
  const partialEnv = {
    schema: 'track12-qiskit-scipy-oracle-v1',
    payloadSha256: sha256Hex(partialJson),
    payloadJson: partialJson,
  };
  const res = verifyTrack12DumpIntegrity(partialEnv);
  assert.equal(res.ok, false);
  assert.ok(res.errors.some((e) => e.includes('kickmixGidneyHmr3q')));
});