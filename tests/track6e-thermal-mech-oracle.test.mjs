import test from 'node:test';
import assert from 'node:assert/strict';
import { sha256Hex, verifyTrack6eDumpIntegrity } from '../scripts/v4-oracles/track6e-thermal-mech-oracle.mjs';

function makeValidEnvelope() {
  const payloadObj = {
    thermal2dDirichlet: { maxTempK: 312.5 },
    thermal2dInsulated: { energyStartJ: 1.0, energyEndJ: 1.0 },
    thermalAdmissionNegctrl: { oversizeGridRefused: true },
    cryoDilution: { nominal: { isQuench: false } },
    mechDcMotor: { overtempFault: false },
    mechLockedRotorNegctrl: { overtempFault: true },
    mechEnclosure: { forced: { vaultFlagCount: 0 } },
  };
  const payloadJson = JSON.stringify(payloadObj);
  return {
    schema: 'track6e-thermal-mech-oracle-v1',
    payloadSha256: sha256Hex(payloadJson),
    payloadJson,
  };
}

test('Track 6E dump integrity verifier accepts valid SHA-256 sealed envelope and rejects 1-byte tamper', () => {
  const env = makeValidEnvelope();
  assert.equal(verifyTrack6eDumpIntegrity(env).ok, true);

  const tampered = {
    ...env,
    payloadJson: env.payloadJson.replace('312.5', '312.6'),
  };
  const res = verifyTrack6eDumpIntegrity(tampered);
  assert.equal(res.ok, false);
  assert.match(res.errors[0], /SHA-256 mismatch/);
});

test('Track 6E dump integrity verifier fails closed on missing section or wrong schema', () => {
  const badSchema = { ...makeValidEnvelope(), schema: 'wrong-schema' };
  assert.equal(verifyTrack6eDumpIntegrity(badSchema).ok, false);

  const partialJson = JSON.stringify({ thermal2dDirichlet: {} });
  const partialEnv = {
    schema: 'track6e-thermal-mech-oracle-v1',
    payloadSha256: sha256Hex(partialJson),
    payloadJson: partialJson,
  };
  const res = verifyTrack6eDumpIntegrity(partialEnv);
  assert.equal(res.ok, false);
  assert.ok(res.errors.some((e) => e.includes('cryoDilution')));
});