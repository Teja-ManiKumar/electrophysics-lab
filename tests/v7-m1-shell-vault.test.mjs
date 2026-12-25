import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const refDir = path.join(repoRoot, 'data', 'reference-library');

test('v7.0 M1: all 9 reference-library JSON files verify SHA-256 and valid provenance root', () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(refDir, 'MANIFEST.json'), 'utf8'));
  assert.equal(manifest.files.length, 10);

  for (const entry of manifest.files) {
    const raw = fs.readFileSync(path.join(refDir, entry.file), 'utf8');
    const digest = crypto.createHash('sha256').update(raw, 'utf8').digest('hex');
    assert.equal(digest, entry.sha256, `SHA-256 mismatch for ${entry.file}`);
    const doc = JSON.parse(raw);
    assert.equal(typeof doc.id, 'string', `${entry.file} missing id`);
    assert.equal(doc.provenance_status, 'verified_offline_standard', `${entry.file} bad provenance_status`);
  }
});

test('v7.0 M1: LibraryOverlay registers all 9 manifest datasets (fixes file 09 withheld bug)', () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(refDir, 'MANIFEST.json'), 'utf8'));
  const overlaySrc = fs.readFileSync(
    path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'LibraryOverlay.tsx'),
    'utf8'
  );
  for (const entry of manifest.files) {
    assert.ok(
      overlaySrc.includes(`'${entry.file}'`),
      `LibraryOverlay.tsx DATASETS_BY_FILE missing ${entry.file}`
    );
  }
});

test('v7.0 M1: 3-pane CAD shell mounts CadMenuBar, CadToolRail, and removes floating BottomDock corner overlaps', () => {
  const appSrc = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'App.tsx'), 'utf8');
  const dockSrc = fs.readFileSync(
    path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'cad', 'BottomDock.tsx'),
    'utf8'
  );
  assert.ok(appSrc.includes('<CadMenuBar'), 'App.tsx must mount CadMenuBar');
  assert.ok(appSrc.includes('<CadToolRail'), 'App.tsx must mount CadToolRail');
  assert.ok(dockSrc.includes('if (!open) return null;'), 'BottomDock must not float corner buttons when collapsed');
  assert.ok(dockSrc.includes('ep:open-v6-studio'), 'BottomDock must open directly to v6 studio on Instruments click');
});