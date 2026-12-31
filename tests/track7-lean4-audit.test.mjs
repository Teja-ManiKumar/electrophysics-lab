import test from 'node:test';
import assert from 'node:assert/strict';
import {
  auditLeanSourceText,
  EXPECTED_THEOREMS,
  MIN_EXPECTED_THEOREMS,
  parsePrintAxiomsOutput,
  verifyAxiomMap,
} from '../scripts/v4-oracles/track7-lean4-audit.mjs';

test('Track 7 theorem inventory enforces >= 35 audited theorems (V3-095)', () => {
  assert.ok(EXPECTED_THEOREMS.length >= MIN_EXPECTED_THEOREMS);
  assert.equal(new Set(EXPECTED_THEOREMS).size, EXPECTED_THEOREMS.length);
});

test('Track 7 static gate accepts clean proofs and rejects sorry/native_decide/axiom', () => {
  const clean = `
/- comments mentioning sorry or native_decide are ignored -/
-- another comment mentioning axiom
theorem ok (b : Bool) : !(!b) = b := by
  cases b <;> rfl
`;
  assert.deepEqual(auditLeanSourceText('Clean.lean', clean), []);

  assert.equal(auditLeanSourceText('Bad1.lean', 'theorem t : True := by sorry').length, 1);
  assert.equal(auditLeanSourceText('Bad2.lean', 'theorem t : 1 = 1 := by native_decide').length, 1);
  assert.equal(auditLeanSourceText('Bad3.lean', 'axiom cheat : False').length, 1);
});

test('Track 7 axiom parser accepts zero-axiom, single/multi-line core axioms and rejects sorryAx/ofReduceBool', () => {
  const sampleOut = `
'EpFormal.A' does not depend on any axioms
'EpFormal.B' depends on axioms: [propext, Quot.sound]
'EpFormal.C' depends on axioms: [propext,
 Classical.choice,
 Quot.sound]
`;
  const parsed = parsePrintAxiomsOutput(sampleOut);
  assert.equal(verifyAxiomMap(parsed, ['EpFormal.A', 'EpFormal.B', 'EpFormal.C']).ok, true);

  const badOut = `
'EpFormal.A' depends on axioms: [sorryAx]
'EpFormal.B' depends on axioms: [Lean.ofReduceBool]
`;
  const badParsed = parsePrintAxiomsOutput(badOut);
  const res = verifyAxiomMap(badParsed, ['EpFormal.A', 'EpFormal.B']);
  assert.equal(res.ok, false);
  assert.equal(res.errors.length, 2);
});