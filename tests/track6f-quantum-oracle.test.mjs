import test from 'node:test';
import assert from 'node:assert/strict';
import { sha256Hex, verifyTrack6fDumpIntegrity } from '../scripts/v4-oracles/track6f-quantum-oracle.mjs';

function makeValidEnvelope() {
  const payloadObj = {
    mpsUnitary4q: { normSquared: 1.0 },
    lindblad2q: { trace: 1.0 },
    qasmCircuits: { bell: { purity: 0.99 } },
    qecStabilizer: { frameX: [0, 0, 0, 0] },
    cryoStackAndPurcell: { nominalReport: { quench_triggered: false } },
    failClosedNegctrls: { lindblad7qRefused: true },
  };
  const payloadJson = JSON.stringify(payloadObj);
  return {
    schema: 'track6f-quantum-oracle-v1',
    payloadSha256: sha256Hex(payloadJson),
    payloadJson,
  };
}

test('Track 6F quantum dump verifier accepts valid SHA-256 envelope and rejects 1-byte tamper', () => {
  const env = makeValidEnvelope();
  assert.equal(verifyTrack6fDumpIntegrity(env).ok, true);

  const tampered = { ...env, payloadJson: env.payloadJson.replace('0.99', '0.98') };
  const res = verifyTrack6fDumpIntegrity(tampered);
  assert.equal(res.ok, false);
  assert.match(res.errors[0], /SHA-256 mismatch/);
});

test('Track 6F quantum dump verifier fails closed on wrong schema or missing section', () => {
  assert.equal(verifyTrack6fDumpIntegrity({ ...makeValidEnvelope(), schema: 'bad' }).ok, false);
  const partialJson = JSON.stringify({ mpsUnitary4q: {} });
  const partialEnv = {
    schema: 'track6f-quantum-oracle-v1',
    payloadSha256: sha256Hex(partialJson),
    payloadJson: partialJson,
  };
  const res = verifyTrack6fDumpIntegrity(partialEnv);
  assert.equal(res.ok, false);
  assert.ok(res.errors.some((e) => e.includes('lindblad2q')));
});