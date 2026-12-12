#!/usr/bin/env node
/**
 * Wave 3B (#175) — Zero-dependency CycloneDX 1.5 JSON SBOM generator for
 * Electrophysics Lab (Rust Cargo.lock workspaces + Node package-lock.json).
 */

import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const DEFAULT_REPO_ROOT = path.resolve(__dirname, '..', '..');

export function sha256Hex(text) {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

export function cargoPurl(name, version) {
  return `pkg:cargo/${encodeURIComponent(name)}@${encodeURIComponent(version)}`;
}

export function npmPurl(name, version) {
  if (name.startsWith('@') && name.includes('/')) {
    const slash = name.indexOf('/');
    const scope = name.slice(0, slash);
    const pkg = name.slice(slash + 1);
    return `pkg:npm/${encodeURIComponent(scope)}/${encodeURIComponent(pkg)}@${encodeURIComponent(version)}`;
  }
  return `pkg:npm/${encodeURIComponent(name)}@${encodeURIComponent(version)}`;
}

/**
 * Decode an npm SRI string (e.g. "sha512-...") into a CycloneDX hash entry.
 */
export function parseSriIntegrity(integrity) {
  if (typeof integrity !== 'string') return null;
  const first = integrity.trim().split(/\s+/)[0];
  const m = /^(sha256|sha384|sha512)-([A-Za-z0-9+/=]+)$/.exec(first);
  if (!m) return null;
  const algMap = { sha256: 'SHA-256', sha384: 'SHA-384', sha512: 'SHA-512' };
  return {
    alg: algMap[m[1]],
    content: Buffer.from(m[2], 'base64').toString('hex'),
  };
}

/**
 * Parse a Cargo.lock (v3/v4) file into package records with exact checksums and dependency edges.
 */
export function parseCargoLock(tomlText) {
  const packages = [];
  const blocks = tomlText.split(/^\[\[package\]\]\s*$/m).slice(1);

  for (const rawBlock of blocks) {
    const block = rawBlock.split(/^\[/m)[0];
    const nameMatch = /^name\s*=\s*"([^"]+)"/m.exec(block);
    const versionMatch = /^version\s*=\s*"([^"]+)"/m.exec(block);
    if (!nameMatch || !versionMatch) continue;

    const sourceMatch = /^source\s*=\s*"([^"]+)"/m.exec(block);
    const checksumMatch = /^checksum\s*=\s*"([a-f0-9]{64})"/m.exec(block);

    const deps = [];
    const depsBlock = /^dependencies\s*=\s*\[([\s\S]*?)\]/m.exec(block);
    if (depsBlock) {
      const depStrings = depsBlock[1].matchAll(/"([^"]+)"/g);
      for (const dm of depStrings) {
        deps.push(dm[1]);
      }
    }

    packages.push({
      name: nameMatch[1],
      version: versionMatch[1],
      source: sourceMatch ? sourceMatch[1] : null,
      checksum: checksumMatch ? checksumMatch[1] : null,
      rawDependencies: deps,
    });
  }

  return packages;
}

/**
 * Build a CycloneDX 1.5 JSON document from parsed Cargo.lock packages.
 */
export function buildCargoCycloneDx(tomlText, meta) {
  const pkgs = parseCargoLock(tomlText);
  if (pkgs.length === 0) {
    throw new Error(`No [[package]] entries found in ${meta.lockfilePath}`);
  }

  const byName = new Map();
  for (const p of pkgs) {
    if (!byName.has(p.name)) byName.set(p.name, []);
    byName.get(p.name).push(p);
  }

  const components = [];
  const dependencies = [];
  const seenRefs = new Set();

  for (const p of pkgs) {
    const ref = cargoPurl(p.name, p.version);
    if (seenRefs.has(ref)) continue;
    seenRefs.add(ref);

    const comp = {
      'bom-ref': ref,
      type: 'library',
      name: p.name,
      version: p.version,
      purl: ref,
      scope: 'required',
    };
    if (p.checksum) {
      comp.hashes = [{ alg: 'SHA-256', content: p.checksum }];
    }
    if (!p.source) {
      comp.properties = [{ name: 'ep:workspace-member', value: 'true' }];
    }
    components.push(comp);

    const dependsOn = [];
    for (const rawDep of p.rawDependencies) {
      const parts = rawDep.trim().split(/\s+/);
      const depName = parts[0];
      const depVer = parts[1] && /^\d/.test(parts[1]) ? parts[1] : null;
      if (depVer) {
        dependsOn.push(cargoPurl(depName, depVer));
      } else {
        const candidates = byName.get(depName) ?? [];
        if (candidates.length === 1) {
          dependsOn.push(cargoPurl(candidates[0].name, candidates[0].version));
        }
      }
    }
    dependsOn.sort();
    dependencies.push({ ref, dependsOn: Array.from(new Set(dependsOn)) });
  }

  components.sort((a, b) => a['bom-ref'].localeCompare(b['bom-ref']));
  dependencies.sort((a, b) => a.ref.localeCompare(b.ref));

  return {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    version: 1,
    metadata: {
      timestamp: meta.timestamp,
      tools: [
        {
          vendor: 'Electrophysics Lab',
          name: 'generate-cyclonedx-sbom.mjs',
          version: '1.0.0',
        },
      ],
      component: {
        'bom-ref': meta.rootRef,
        type: 'application',
        name: meta.name,
        version: meta.version,
      },
      properties: [{ name: 'ep:lockfile', value: meta.lockfilePath }],
    },
    components,
    dependencies,
  };
}

/**
 * Extract the npm package name from a lockfile v2/v3 key such as
 * "node_modules/@types/three" or "node_modules/a/node_modules/b".
 */
function npmNameFromLockPath(pkgPath, entry) {
  if (typeof entry?.name === 'string' && entry.name.length > 0) return entry.name;
  const idx = pkgPath.lastIndexOf('node_modules/');
  if (idx === -1) return null;
  return pkgPath.slice(idx + 'node_modules/'.length);
}

/**
 * Build a CycloneDX 1.5 JSON document from an npm package-lock.json (v2/v3).
 */
export function buildNpmCycloneDx(lockJson, meta) {
  const packagesObj = lockJson?.packages;
  if (!packagesObj || typeof packagesObj !== 'object') {
    throw new Error(`Invalid package-lock.json (missing "packages" map) in ${meta.lockfilePath}`);
  }

  const rootEntry = packagesObj[''] ?? {};
  const rootName = rootEntry.name || lockJson.name || meta.name;
  const rootVersion = rootEntry.version || lockJson.version || meta.version;

  const byName = new Map();
  const entries = [];
  for (const [pkgPath, entry] of Object.entries(packagesObj)) {
    if (pkgPath === '' || !entry || typeof entry !== 'object') continue;
    const name = npmNameFromLockPath(pkgPath, entry);
    const version = entry.version;
    if (!name || typeof version !== 'string' || version.length === 0) continue;
    entries.push({ pkgPath, name, version, entry });
    if (!byName.has(name)) byName.set(name, []);
    byName.get(name).push({ pkgPath, version });
  }

  const components = [];
  const dependencies = [];
  const seenRefs = new Set();

  for (const { pkgPath, name, version, entry } of entries) {
    const ref = npmPurl(name, version);
    if (seenRefs.has(ref)) continue;
    seenRefs.add(ref);

    const comp = {
      'bom-ref': ref,
      type: 'library',
      name,
      version,
      purl: ref,
      scope: entry.dev ? 'optional' : 'required',
    };
    const hash = parseSriIntegrity(entry.integrity);
    if (hash) {
      comp.hashes = [hash];
    }
    if (typeof entry.license === 'string' && entry.license.length > 0) {
      comp.licenses = [{ license: { id: entry.license } }];
    }
    components.push(comp);

    const depMap = { ...(entry.dependencies ?? {}), ...(entry.optionalDependencies ?? {}) };
    const dependsOn = [];
    for (const depName of Object.keys(depMap)) {
      const nestedKey = `${pkgPath}/node_modules/${depName}`;
      const nested = packagesObj[nestedKey];
      if (nested && typeof nested.version === 'string') {
        dependsOn.push(npmPurl(depName, nested.version));
        continue;
      }
      const top = packagesObj[`node_modules/${depName}`];
      if (top && typeof top.version === 'string') {
        dependsOn.push(npmPurl(depName, top.version));
        continue;
      }
      const candidates = byName.get(depName) ?? [];
      if (candidates.length === 1) {
        dependsOn.push(npmPurl(depName, candidates[0].version));
      }
    }
    dependsOn.sort();
    dependencies.push({ ref, dependsOn: Array.from(new Set(dependsOn)) });
  }

  components.sort((a, b) => a['bom-ref'].localeCompare(b['bom-ref']));
  dependencies.sort((a, b) => a.ref.localeCompare(b.ref));

  return {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    version: 1,
    metadata: {
      timestamp: meta.timestamp,
      tools: [
        {
          vendor: 'Electrophysics Lab',
          name: 'generate-cyclonedx-sbom.mjs',
          version: '1.0.0',
        },
      ],
      component: {
        'bom-ref': meta.rootRef,
        type: 'application',
        name: rootName,
        version: rootVersion,
      },
      properties: [{ name: 'ep:lockfile', value: meta.lockfilePath }],
    },
    components,
    dependencies,
  };
}

/**
 * Validate CycloneDX 1.5 structural invariants fail-closed.
 */
export function validateCycloneDx(doc, label = 'sbom') {
  if (!doc || typeof doc !== 'object') throw new Error(`${label}: not an object`);
  if (doc.bomFormat !== 'CycloneDX') throw new Error(`${label}: bomFormat must be CycloneDX`);
  if (doc.specVersion !== '1.5') throw new Error(`${label}: specVersion must be 1.5`);
  if (!doc.metadata?.component?.name) throw new Error(`${label}: missing metadata.component.name`);
  if (!Array.isArray(doc.components) || doc.components.length === 0) {
    throw new Error(`${label}: components[] must be non-empty`);
  }
  const seen = new Set();
  for (const c of doc.components) {
    if (!c['bom-ref'] || !c.name || !c.version || !c.purl) {
      throw new Error(`${label}: component missing required fields (${JSON.stringify(c)})`);
    }
    if (!c.purl.startsWith('pkg:')) {
      throw new Error(`${label}: invalid purl "${c.purl}"`);
    }
    if (seen.has(c['bom-ref'])) {
      throw new Error(`${label}: duplicate bom-ref "${c['bom-ref']}"`);
    }
    seen.add(c['bom-ref']);
  }
  return { componentCount: doc.components.length, dependencyCount: (doc.dependencies ?? []).length };
}

/**
 * Generate all repository CycloneDX 1.5 SBOMs and write them to `outDir`.
 */
export function generateRepoSboms({ repoRoot = DEFAULT_REPO_ROOT, outDir, timestamp = new Date().toISOString() }) {
  mkdirSync(outDir, { recursive: true });

  const rootCargoPath = path.join(repoRoot, 'Cargo.lock');
  const tauriCargoPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'src-tauri', 'Cargo.lock');
  const webLockPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'package-lock.json');

  const rootPkg = JSON.parse(readFileSync(path.join(repoRoot, 'package.json'), 'utf8'));
  const webPkg = JSON.parse(readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'package.json'), 'utf8'));

  const rustKernel = buildCargoCycloneDx(readFileSync(rootCargoPath, 'utf8'), {
    name: 'ep-kernel-workspace',
    version: rootPkg.version || '1.0.0',
    rootRef: 'ep:workspace/rust-kernel',
    lockfilePath: 'Cargo.lock',
    timestamp,
  });

  const rustTauri = buildCargoCycloneDx(readFileSync(tauriCargoPath, 'utf8'), {
    name: 'electrophysics-3d-tauri',
    version: webPkg.version || '1.0.0',
    rootRef: 'ep:workspace/rust-tauri',
    lockfilePath: 'apps/electrophysics-3d/src-tauri/Cargo.lock',
    timestamp,
  });

  const webApp = buildNpmCycloneDx(JSON.parse(readFileSync(webLockPath, 'utf8')), {
    name: webPkg.name || 'electrophysics-3d',
    version: webPkg.version || '1.0.0',
    rootRef: 'ep:workspace/web-app',
    lockfilePath: 'apps/electrophysics-3d/package-lock.json',
    timestamp,
  });

  // Merge deduplicated components & dependencies into one platform-wide SBOM
  const mergedCompMap = new Map();
  const mergedDepMap = new Map();
  for (const doc of [rustKernel, rustTauri, webApp]) {
    for (const c of doc.components) {
      if (!mergedCompMap.has(c['bom-ref'])) mergedCompMap.set(c['bom-ref'], c);
    }
    for (const d of doc.dependencies) {
      if (!mergedDepMap.has(d.ref)) {
        mergedDepMap.set(d.ref, new Set(d.dependsOn));
      } else {
        const set = mergedDepMap.get(d.ref);
        for (const dep of d.dependsOn) set.add(dep);
      }
    }
  }

  const combined = {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    version: 1,
    metadata: {
      timestamp,
      tools: [
        {
          vendor: 'Electrophysics Lab',
          name: 'generate-cyclonedx-sbom.mjs',
          version: '1.0.0',
        },
      ],
      component: {
        'bom-ref': 'ep:platform/electrophysics-lab',
        type: 'application',
        name: 'electrophysics-lab',
        version: webPkg.version || rootPkg.version || '1.0.0',
      },
    },
    components: Array.from(mergedCompMap.values()).sort((a, b) => a['bom-ref'].localeCompare(b['bom-ref'])),
    dependencies: Array.from(mergedDepMap.entries())
      .map(([ref, set]) => ({ ref, dependsOn: Array.from(set).sort() }))
      .sort((a, b) => a.ref.localeCompare(b.ref)),
  };

  const outputs = [
    ['sbom-rust-kernel.cdx.json', rustKernel],
    ['sbom-rust-tauri.cdx.json', rustTauri],
    ['sbom-web-app.cdx.json', webApp],
    ['sbom-combined.cdx.json', combined],
  ];

  const manifest = { generatedAt: timestamp, specVersion: '1.5', files: {} };
  for (const [filename, doc] of outputs) {
    const stats = validateCycloneDx(doc, filename);
    const json = JSON.stringify(doc, null, 2) + '\n';
    writeFileSync(path.join(outDir, filename), json, 'utf8');
    manifest.files[filename] = {
      sha256: sha256Hex(json),
      bytes: Buffer.byteLength(json, 'utf8'),
      components: stats.componentCount,
      dependencies: stats.dependencyCount,
    };
  }

  const manifestJson = JSON.stringify(manifest, null, 2) + '\n';
  writeFileSync(path.join(outDir, 'sbom-manifest.sha256.json'), manifestJson, 'utf8');
  return manifest;
}

// CLI entrypoint
if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  const args = process.argv.slice(2);
  let outDir = path.join(DEFAULT_REPO_ROOT, 'artifacts', 'sbom');
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--out-dir' && args[i + 1]) {
      outDir = path.resolve(args[i + 1]);
      i++;
    }
  }
  const manifest = generateRepoSboms({ outDir });
  console.log('Generated CycloneDX 1.5 SBOMs:', JSON.stringify(manifest, null, 2));
}