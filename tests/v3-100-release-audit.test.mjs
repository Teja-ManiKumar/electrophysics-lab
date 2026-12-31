import test from 'node:test';
import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { runV3ReleaseAudit } from '../scripts/v3-release-audit.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, '..');

test('V3-100: live repository passes full Version 1.0 release audit (100/100 TODOs, 0 broken links, manifests, workflow, Tier 4 gate)', () => {
  const res = runV3ReleaseAudit(root);
  assert.equal(res.ok, true, `Release audit failed:\n${res.errors.join('\n')}`);
  assert.equal(res.summary.checkedTodos, 100);
  assert.equal(res.summary.uncheckedTodos, 0);
  assert.equal(res.summary.brokenLinks, 0);
  assert.equal(res.summary.tier4GateVerified, true);
  assert.equal(res.summary.calibrationDatasetsVerified, 5);
  assert.equal(res.summary.galleryFilesVerified, 18);
  assert.equal(res.summary.workflowChecksPassed, 10);
});

test('V3-100: release audit fails closed on unchecked TODO, broken link, or missing Tier 4 gate', (t) => {
  const scratch = mkdtempSync(path.join(tmpdir(), 'ep-v3-100-audit-'));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));

  mkdirSync(path.join(scratch, 'docs'), { recursive: true });
  mkdirSync(path.join(scratch, 'formal', 'lean'), { recursive: true });
  mkdirSync(path.join(scratch, 'benchmarks', 'calibration'), { recursive: true });
  mkdirSync(path.join(scratch, 'benchmarks', 'v3_gallery'), { recursive: true });
  mkdirSync(path.join(scratch, '.github', 'workflows'), { recursive: true });

  for (const rel of [
    'README.md',
    'docs/MASTER_PLAN_V3.md',
    'docs/VERIFICATION_STATUS.md',
    'docs/TUTORIALS_INVENT_TO_EXPORT.md',
    'formal/lean/README.md',
    '.github/workflows/v4-desktop-release.yml',
  ]) {
    writeFileSync(path.join(scratch, rel), readFileSync(path.join(root, rel)));
  }
  cpSync(path.join(root, 'benchmarks'), path.join(scratch, 'benchmarks'), { recursive: true });

  // Mutate MASTER_PLAN_V3.md: uncheck V3-100
  const mpPath = path.join(scratch, 'docs', 'MASTER_PLAN_V3.md');
  writeFileSync(mpPath, readFileSync(mpPath, 'utf8').replace('- [x] **TODO V3-100', '- [ ] **TODO V3-100'));
  const badTodo = runV3ReleaseAudit(scratch);
  assert.equal(badTodo.ok, false);
  assert.ok(badTodo.errors.some((e) => e.includes('TODO V3-100')));

  // Mutate README.md: inject broken relative link and strip UNQUALIFIED_NO_GO
  writeFileSync(mpPath, readFileSync(path.join(root, 'docs', 'MASTER_PLAN_V3.md')));
  const readmePath = path.join(scratch, 'README.md');
  const origReadme = readFileSync(readmePath, 'utf8');
  writeFileSync(readmePath, `${origReadme.replaceAll('UNQUALIFIED_NO_GO', 'PASSED')}\n[broken](docs/does-not-exist.md)\n`);
  const badDoc = runV3ReleaseAudit(scratch);
  assert.equal(badDoc.ok, false);
  assert.ok(badDoc.errors.some((e) => e.includes('broken relative link')));
  assert.ok(badDoc.errors.some((e) => e.includes('Tier 4 gate')));
});
