#!/usr/bin/env node
/**
 * TODO V3-100 — Deterministic Sovereign Version 1.0 Release Audit Verifier.
 *
 * Audits:
 *   (a) 100/100 checked `- [x] **TODO V3-001` .. `V3-100` in docs/MASTER_PLAN_V3.md
 *   (b) Zero broken relative Markdown links across core release docs
 *   (c) Explicit Tier 4 physical-build honesty gate & zero overstated hardware-qualification claims
 *   (d) SHA-256 & byte-length integrity of benchmarks/calibration/MANIFEST.json
 *       and benchmarks/v3_gallery/MANIFEST.json
 *   (e) Cross-platform desktop release workflow matrix (Windows/Linux/macOS + SHA256SUMS)
 */

import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const AUDIT_DOCS = [
  'README.md',
  'docs/MASTER_PLAN_V3.md',
  'docs/VERIFICATION_STATUS.md',
  'docs/TUTORIALS_INVENT_TO_EXPORT.md',
  'formal/lean/README.md',
];

const OVERSTATED_PATTERNS = [
  /physically qualified for tape-out/i,
  /production silicon certified/i,
  /zero unmodeled risk/i,
  /hardware-qualified release/i,
];

function sha256Hex(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

function checkRelativeMarkdownLinks(root, docRel) {
  const full = path.join(root, docRel);
  if (!existsSync(full)) return [`Missing required doc: ${docRel}`];
  const md = readFileSync(full, 'utf8');
  // Strip fenced code blocks so example snippets aren't misparsed as links.
  const stripped = md.replace(/```[\s\S]*?```/g, '');
  const broken = [];
  const linkRe = /\]\((?![a-z]+:)([^)#\s]+)(?:#[^)]*)?\)/gi;
  for (const [, rawTarget] of stripped.matchAll(linkRe)) {
    const clean = rawTarget.trim();
    if (!clean) continue;
    const resolved = path.resolve(path.dirname(full), clean);
    if (!existsSync(resolved)) {
      broken.push(`${docRel} -> broken relative link: ${clean}`);
    }
  }
  return broken;
}

export function runV3ReleaseAudit(root) {
  const errors = [];
  const summary = {
    checkedTodos: 0,
    uncheckedTodos: 0,
    docsAudited: AUDIT_DOCS.length,
    brokenLinks: 0,
    calibrationDatasetsVerified: 0,
    galleryFilesVerified: 0,
    workflowChecksPassed: 0,
    tier4GateVerified: false,
  };

  // (a) Check 100/100 TODOs in docs/MASTER_PLAN_V3.md
  const mpPath = path.join(root, 'docs', 'MASTER_PLAN_V3.md');
  if (!existsSync(mpPath)) {
    errors.push('Missing docs/MASTER_PLAN_V3.md');
  } else {
    const mp = readFileSync(mpPath, 'utf8');
    for (let i = 1; i <= 100; i += 1) {
      const id = `TODO V3-${String(i).padStart(3, '0')}`;
      const checkedRe = new RegExp(`^- \\[x\\] \\*\\*${id}\\b`, 'm');
      const uncheckedRe = new RegExp(`^- \\[ \\] \\*\\*${id}\\b`, 'm');
      if (checkedRe.test(mp)) {
        summary.checkedTodos += 1;
      } else {
        if (uncheckedRe.test(mp)) summary.uncheckedTodos += 1;
        errors.push(`Unchecked or missing ${id} in docs/MASTER_PLAN_V3.md`);
      }
    }
  }

  // (b) Check zero broken relative Markdown links across core release docs
  for (const rel of AUDIT_DOCS) {
    const broken = checkRelativeMarkdownLinks(root, rel);
    summary.brokenLinks += broken.length;
    errors.push(...broken);
  }

  // (c) Explicit Tier 4 physical-build honesty gate & zero overstated claims
  let gateCount = 0;
  for (const rel of ['README.md', 'docs/VERIFICATION_STATUS.md', 'docs/MASTER_PLAN_V3.md']) {
    const full = path.join(root, rel);
    if (!existsSync(full)) continue;
    const text = readFileSync(full, 'utf8');
    if (
      text.includes('UNQUALIFIED_NO_GO') &&
      text.includes('MODEL_PREDICTED_PRE_HARDWARE') &&
      text.includes('HARDWARE_CALIBRATED') &&
      text.includes('PHYSICALLY_QUALIFIED')
    ) {
      gateCount += 1;
    } else {
      errors.push(`${rel} missing explicit Tier 4 gate tokens (UNQUALIFIED_NO_GO / MODEL_PREDICTED_PRE_HARDWARE / HARDWARE_CALIBRATED / PHYSICALLY_QUALIFIED)`);
    }
    for (const pat of OVERSTATED_PATTERNS) {
      if (pat.test(text)) {
        errors.push(`${rel} contains overstated hardware claim matching ${pat}`);
      }
    }
  }
  summary.tier4GateVerified = gateCount === 3;

  // (d) SHA-256 integrity of benchmarks/calibration/MANIFEST.json & benchmarks/v3_gallery/MANIFEST.json
  const calManifestPath = path.join(root, 'benchmarks', 'calibration', 'MANIFEST.json');
  if (!existsSync(calManifestPath)) {
    errors.push('Missing benchmarks/calibration/MANIFEST.json');
  } else {
    const cal = JSON.parse(readFileSync(calManifestPath, 'utf8'));
    if (!Array.isArray(cal.datasets) || cal.datasets.length === 0) {
      errors.push('benchmarks/calibration/MANIFEST.json has empty datasets array');
    } else {
      for (const ds of cal.datasets) {
        const target = path.join(root, ds.path);
        if (!existsSync(target)) {
          errors.push(`Calibration dataset missing: ${ds.path}`);
          continue;
        }
        const bytes = readFileSync(target);
        if (bytes.length !== ds.sizeBytes) {
          errors.push(`Calibration size mismatch for ${ds.path}: expected ${ds.sizeBytes}, got ${bytes.length}`);
        } else if (sha256Hex(bytes) !== ds.sha256) {
          errors.push(`Calibration SHA-256 mismatch for ${ds.path}`);
        } else {
          summary.calibrationDatasetsVerified += 1;
        }
      }
    }
  }

  const galManifestPath = path.join(root, 'benchmarks', 'v3_gallery', 'MANIFEST.json');
  if (!existsSync(galManifestPath)) {
    errors.push('Missing benchmarks/v3_gallery/MANIFEST.json');
  } else {
    const gal = JSON.parse(readFileSync(galManifestPath, 'utf8'));
    if (gal.invention_count !== 10 || !Array.isArray(gal.files) || gal.files.length === 0) {
      errors.push('benchmarks/v3_gallery/MANIFEST.json must declare 10 inventions and non-empty files');
    } else {
      for (const entry of gal.files) {
        const target = path.join(root, 'benchmarks', 'v3_gallery', entry.file);
        if (!existsSync(target)) {
          errors.push(`Gallery file missing: ${entry.file}`);
          continue;
        }
        const bytes = readFileSync(target);
        if (bytes.length !== entry.size_bytes) {
          errors.push(`Gallery size mismatch for ${entry.file}: expected ${entry.size_bytes}, got ${bytes.length}`);
        } else if (sha256Hex(bytes) !== entry.sha256) {
          errors.push(`Gallery SHA-256 mismatch for ${entry.file}`);
        } else {
          summary.galleryFilesVerified += 1;
        }
      }
    }
  }

  // (e) Cross-platform desktop release workflow audit
  const wfPath = path.join(root, '.github', 'workflows', 'v4-desktop-release.yml');
  if (!existsSync(wfPath)) {
    errors.push('Missing .github/workflows/v4-desktop-release.yml');
  } else {
    const wf = readFileSync(wfPath, 'utf8');
    const checks = [
      ['windows-latest', /runs-on:\s*windows-latest/],
      ['ubuntu-24.04', /runs-on:\s*ubuntu-24\.04/],
      ['macos-15', /runs-on:\s*macos-15/],
      ['windows-msi-exe', /\*\.msi[\s\S]*|\*-setup\.exe/],
      ['linux-appimage-deb', /appimage,deb/],
      ['macos-dmg', /--bundles\s+(?:app,)?dmg/],
      ['sha256-windows', /SHA256SUMS-windows\.txt/],
      ['sha256-linux', /SHA256SUMS-linux\.txt/],
      ['sha256-macos', /SHA256SUMS-macos\.txt/],
      ['sha256-consolidated', /release-checksums:[\s\S]*SHA256SUMS-(?:\$\{\{\s*github\.ref_name\s*\}\}|v\d+\.\d+(?:\.\d+)?)-all-platforms\.txt/],
    ];
    for (const [label, re] of checks) {
      if (re.test(wf)) {
        summary.workflowChecksPassed += 1;
      } else {
        errors.push(`v4-desktop-release.yml missing required cross-platform check: ${label}`);
      }
    }
  }

  return {
    ok: errors.length === 0,
    summary,
    errors,
  };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const root = path.resolve(here, '..');
  const result = runV3ReleaseAudit(root);
  console.log(JSON.stringify(result, null, 2));
  process.exit(result.ok ? 0 : 1);
}
