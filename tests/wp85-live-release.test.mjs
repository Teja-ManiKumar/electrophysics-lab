import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(fileURLToPath(new URL('..', import.meta.url)));
const read = (rel) => readFileSync(join(root, rel), 'utf8');

test('WP-8.5 desktop release version is aligned (>= 1.1.0) across npm, Cargo, and Tauri manifests', () => {
  const pkg = JSON.parse(read('apps/electrophysics-3d/package.json'));
  const lock = JSON.parse(read('apps/electrophysics-3d/package-lock.json'));
  const tauri = JSON.parse(read('apps/electrophysics-3d/src-tauri/tauri.conf.json'));
  const cargoToml = read('apps/electrophysics-3d/src-tauri/Cargo.toml');
  const cargoLock = read('apps/electrophysics-3d/src-tauri/Cargo.lock');

  const parts = pkg.version.split('.').map(Number);
  assert.ok(/^\d+\.\d+\.\d+$/.test(pkg.version) && (parts[0] > 1 || (parts[0] === 1 && parts[1] >= 1)), `expected semver >= 1.1.0, got ${pkg.version}`);
  assert.equal(lock.version, pkg.version);
  assert.equal(lock.packages[''].version, pkg.version);
  assert.equal(tauri.version, pkg.version);
  assert.match(cargoToml, new RegExp(`^version = "${pkg.version.replace(/\./g, "\\.")}"$`, "m"));
  assert.match(cargoLock, new RegExp(`name = "electrophysics-lab"\r?\nversion = "${pkg.version.replace(/\./g, "\\.")}"`));
});

test('WP-8.5 Co-Inventor contracts, studio UI, and dock wiring are present', () => {
  const liveRs = read('crates/ep-kernel/src/live.rs');
  assert.match(liveRs, /CoInventor\s*\{/);
  assert.match(liveRs, /struct SiliconTraceObjective/);
  assert.match(liveRs, /struct SocPlacementObjective/);
  assert.match(liveRs, /DragGateObjective::new_builtin/);

  const contracts = read('apps/electrophysics-3d/src/desktop/contracts.ts');
  assert.match(contracts, /kind:\s*'coInventor'/);
  assert.match(contracts, /export interface CoInventorResult/);

  const studio = read('apps/electrophysics-3d/src/ui/cad/CoInventorStudio.tsx');
  assert.match(studio, /data-testid="coinventor-studio"/);
  assert.match(studio, /data-testid="coinventor-replay"/);
  assert.match(studio, /data-testid="coinventor-apply"/);
  assert.match(studio, /publishRefusal/);

  const dock = read('apps/electrophysics-3d/src/ui/cad/BottomDock.tsx');
  assert.match(dock, /<CoInventorStudio\s*\/>/);
});

test('WP-8.5 release scripts enforce v4.0.0, native Co-Inventor dispatch, and intact root Cargo.toml', () => {
  const buildPs1 = read('scripts/v4-release/build-desktop-release.ps1');
  assert.doesNotMatch(buildPs1, /Cargo\.kernel-workspace\.toml/);
  assert.match(buildPs1, /originalCargoSha/);

  const pkg = JSON.parse(read('apps/electrophysics-3d/package.json'));
  const escVer = pkg.version.replace(/\./g, '\\.');

  const smokeRelease = read('scripts/v4-release/smoke-desktop-release.mjs');
  assert.match(smokeRelease, new RegExp(`version\\.appVersion,\\s*'${escVer}'`));
  assert.match(smokeRelease, /wp85-release-coinventor/);

  const smokeWp11 = read('apps/electrophysics-3d/scripts/wp11-desktop-smoke.mjs');
  assert.match(smokeWp11, new RegExp(`version\\.appVersion !== '${escVer}'`));
  assert.match(smokeWp11, /coinventor-smoke-1/);
});

test('WP-8.5 verifyKernelCoInventorBundle validates SHA-256 seals and rejects tampering', async () => {
  const ebSrc = read('apps/electrophysics-3d/src/state/experimentBundle.js');
  const mod = await import(`data:text/javascript;base64,${Buffer.from(ebSrc, 'utf8').toString('base64')}`);
  const payload = {
    kind: 'silicon-trace-width-electrothermal-optimization',
    badge: 'SIMULATED_PHYSICS_MODEL',
    seed: 2024,
    citation: '02_semiconductor_pdk_silicon.json',
    optimizedObjective: 0.42,
  };
  const sha256 = await mod.sha256BundleText(mod.canonicalBundleJson(payload));
  const sealed = { ...payload, sha256 };

  const ok = await mod.verifyKernelCoInventorBundle(sealed);
  assert.equal(ok.verified, true);
  assert.equal(ok.sha256, sha256);

  await assert.rejects(
    () => mod.verifyKernelCoInventorBundle({ ...sealed, optimizedObjective: 0.99 }),
    /SHA-256 seal mismatch/,
  );
});