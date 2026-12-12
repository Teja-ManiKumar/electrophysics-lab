import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  generateRepoSboms,
  npmPurl,
  parseSriIntegrity,
  validateCycloneDx,
} from '../scripts/security/generate-cyclonedx-sbom.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..');

test('Wave 3B: generates valid CycloneDX 1.5 SBOMs for Rust workspaces and web app with SHA-256 manifest', () => {
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), 'ep-sbom-'));
  try {
    const manifest = generateRepoSboms({
      repoRoot,
      outDir: tmpDir,
      timestamp: '2026-12-12T00:00:00.000Z',
    });

    assert.equal(manifest.specVersion, '1.5');
    for (const file of [
      'sbom-rust-kernel.cdx.json',
      'sbom-rust-tauri.cdx.json',
      'sbom-web-app.cdx.json',
      'sbom-combined.cdx.json',
    ]) {
      assert.ok(manifest.files[file], `missing manifest entry for ${file}`);
      assert.match(manifest.files[file].sha256, /^[a-f0-9]{64}$/);
      assert.ok(manifest.files[file].components > 0, `${file} must contain components`);
      const parsed = JSON.parse(readFileSync(path.join(tmpDir, file), 'utf8'));
      validateCycloneDx(parsed, file);
    }

    const combined = JSON.parse(readFileSync(path.join(tmpDir, 'sbom-combined.cdx.json'), 'utf8'));
    assert.ok(
      combined.components.some((c) => c.name === 'ep-circuit' && c.purl.startsWith('pkg:cargo/ep-circuit@')),
      'combined SBOM must include ep-circuit crate',
    );
    assert.ok(
      combined.components.some((c) => c.name === 'three' && c.purl.startsWith('pkg:npm/three@')),
      'combined SBOM must include three npm package',
    );
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('Wave 3B: scoped npm PURL encoding and SRI integrity hex conversion are spec-compliant', () => {
  assert.equal(npmPurl('@types/three', '0.170.0'), 'pkg:npm/%40types/three@0.170.0');
  assert.equal(npmPurl('vite', '6.4.6'), 'pkg:npm/vite@6.4.6');

  const h = parseSriIntegrity('sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=');
  assert.equal(h.alg, 'SHA-256');
  assert.equal(h.content, 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');
});

test('Wave 3B: supply-chain CI workflow and governance docs are present and fail-closed', () => {
  const wfPath = path.join(repoRoot, '.github', 'workflows', 'supply-chain-security.yml');
  const secPath = path.join(repoRoot, 'SECURITY.md');
  const govPath = path.join(repoRoot, 'docs', 'GOVERNANCE.md');

  assert.ok(existsSync(wfPath), 'missing .github/workflows/supply-chain-security.yml');
  assert.ok(existsSync(secPath), 'missing SECURITY.md');
  assert.ok(existsSync(govPath), 'missing docs/GOVERNANCE.md');

  const wf = readFileSync(wfPath, 'utf8');
  assert.ok(wf.includes('cargo audit'), 'workflow must run cargo audit');
  assert.ok(wf.includes('npm audit'), 'workflow must run npm audit');
  assert.ok(wf.includes('generate-cyclonedx-sbom.mjs'), 'workflow must generate CycloneDX SBOM');
});