import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  PHYSICS_TRANSPARENCY_SPECS,
  STUDIO_LAB_IDS,
  VALIDATION_TIERS,
  WORKFLOW_STAGE_KEYS,
  evaluateEnvelopeStatus,
  getPhysicsTransparencySpec,
  hasBuildSuccessEpistemicBundle,
} from '../apps/electrophysics-3d/src/ui/cad/physicsTransparencyModel.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');

test('V3-099: all 6 studio labs define governing equations, operating envelopes, valid spec links, and unmodeled risks', () => {
  assert.deepEqual([...STUDIO_LAB_IDS], ['silicon', 'logic', 'soc', 'board', 'quantum', 'multiphysics']);
  for (const labId of STUDIO_LAB_IDS) {
    const spec = getPhysicsTransparencySpec(labId);
    assert.equal(spec.labId, labId);
    assert.ok(spec.governingEquations.length >= 20, `${labId} governingEquations must be explicit`);
    assert.ok(spec.modelOrder.length >= 15, `${labId} modelOrder must be explicit`);
    assert.ok(VALIDATION_TIERS.includes(spec.defaultValidationTier));
    assert.equal(spec.defaultValidationTier, 'MODEL_PREDICTED_PRE_HARDWARE');
    assert.ok(spec.operatingEnvelope.length >= 2, `${labId} must declare operating envelope bounds`);
    assert.ok(spec.unmodeledRisks.length >= 2, `${labId} must disclose unmodeled risks`);
    assert.ok(
      existsSync(join(root, spec.specPath)),
      `${labId} specPath missing on disk: ${spec.specPath}`,
    );
    assert.ok(
      existsSync(join(root, spec.scorecardPath)),
      `${labId} scorecardPath missing on disk: ${spec.scorecardPath}`,
    );
    assert.deepEqual(
      spec.workflow.stages.map((s) => s.key),
      [...WORKFLOW_STAGE_KEYS],
      `${labId} guided workflow must cover invent -> simulate -> stress -> export`,
    );
  }
  assert.equal(Object.keys(PHYSICS_TRANSPARENCY_SPECS).length, 6);
});

test('V3-099: operating envelope evaluator flags ok, warning, and exceeded states accurately', () => {
  assert.equal(evaluateEnvelopeStatus('silicon', { vddV: 1.5, junctionC: 45 }).status, 'ok');
  assert.equal(evaluateEnvelopeStatus('silicon', { vddV: 1.82 }).status, 'warning');
  assert.equal(evaluateEnvelopeStatus('silicon', { vddV: 2.1 }).status, 'exceeded');
  assert.equal(evaluateEnvelopeStatus('quantum', { drivePowerMW: 5 }).status, 'ok');
  assert.equal(evaluateEnvelopeStatus('quantum', { drivePowerMW: 10.5 }).status, 'warning');
  assert.equal(evaluateEnvelopeStatus('quantum', { drivePowerMW: 15 }).status, 'exceeded');
  assert.equal(evaluateEnvelopeStatus('board', { pcbC: 270 }).status, 'exceeded');
});

test('V3-099: Build Success % epistemic bundle invariant refuses missing fields fail-closed', () => {
  const valid = {
    buildSuccessPct: 92.5,
    validationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
    totalTrials: 400,
    wilson95LowerPct: 89.5,
    wilson95UpperPct: 94.7,
    unmodeledRiskCount: 2,
  };
  assert.equal(hasBuildSuccessEpistemicBundle(valid), true);
  assert.equal(hasBuildSuccessEpistemicBundle({ ...valid, validationTier: 'UNKNOWN' }), false);
  assert.equal(hasBuildSuccessEpistemicBundle({ ...valid, totalTrials: 0 }), false);
  assert.equal(hasBuildSuccessEpistemicBundle({ ...valid, wilson95LowerPct: 99, wilson95UpperPct: 80 }), false);
  assert.equal(hasBuildSuccessEpistemicBundle({ ...valid, unmodeledRiskCount: 0 }), false);
});

test('V3-099: every UI component displaying Build Success % mounts the epistemic bundle and all 6 labs mount PhysicsTransparencyCard', () => {
  const files = {
    inspector: 'apps/electrophysics-3d/src/ui/InspectorPanels.tsx',
    logic: 'apps/electrophysics-3d/src/ui/logic/LogicStudio.tsx',
    board: 'apps/electrophysics-3d/src/ui/board/BoardStudio.tsx',
    multi: 'apps/electrophysics-3d/src/ui/cad/V6MultiPhysicsStudio.tsx',
    conf: 'apps/electrophysics-3d/src/ui/cad/BuildConfidencePanel.tsx',
    yieldP: 'apps/electrophysics-3d/src/ui/silicon/YieldBreakdownPanel.tsx',
    qpuP: 'apps/electrophysics-3d/src/ui/quantum/PhysicalQpuAndHamiltonianPanel.tsx',
    academy: 'apps/electrophysics-3d/src/ui/academy/AcademyDrawer.tsx',
  };
  const src = Object.fromEntries(
    Object.entries(files).map(([k, rel]) => [k, readFileSync(join(root, rel), 'utf8')]),
  );

  for (const labId of ['quantum', 'silicon', 'soc', 'multiphysics']) {
    assert.ok(
      src.inspector.includes(`labId="${labId}"`),
      `InspectorPanels must mount PhysicsTransparencyCard for ${labId}`,
    );
  }
  assert.ok(src.logic.includes('labId="logic"'));
  assert.ok(src.board.includes('labId="board"'));
  assert.ok(src.multi.includes('labId="multiphysics"'));

  for (const key of ['conf', 'yieldP', 'board', 'qpuP']) {
    assert.ok(
      src[key].includes('data-testid="build-success-epistemic-bundle"'),
      `${files[key]} must wrap Build Success % in build-success-epistemic-bundle`,
    );
  }

  assert.ok(src.academy.includes('data-testid="academy-guided-workflow"'));
  assert.ok(src.academy.includes('data-testid="workflow-param-input"'));
  assert.ok(src.academy.includes('data-testid="workflow-notes-input"'));
  for (const stage of WORKFLOW_STAGE_KEYS) {
    assert.ok(src.academy.includes(`workflow-stage-${stage}`) || src.academy.includes('workflow-stage-${st.key}'));
  }
});
