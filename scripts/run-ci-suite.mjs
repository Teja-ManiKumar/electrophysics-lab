import { spawnSync } from 'node:child_process';
import { readdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const testsDir = path.join(repoRoot, 'tests');
const files = readdirSync(testsDir)
  .filter((f) => f.endsWith('.test.mjs'))
  .sort()
  .map((f) => path.join('tests', f));

const res = spawnSync(process.execPath, ['--test', '--test-reporter=tap', ...files], {
  cwd: repoRoot,
  encoding: 'utf8',
});

const out = (res.stdout ?? '') + (res.stderr ?? '');
const extract = (label) => {
  const m = out.match(new RegExp(`^# ${label}\\s+(\\d+)`, 'm'));
  return m ? Number(m[1]) : 0;
};

const total = extract('tests');
const pass = extract('pass');
const fail = extract('fail');
const skipped = extract('skipped');

const failures = out.split('\n').filter((l) => l.startsWith('not ok '));
if (failures.length > 0) {
  console.error(failures.slice(0, 40).join('\n'));
}

const summary = `Node ${process.version} — tests: ${total}, pass: ${pass}, fail: ${fail}, skipped: ${skipped}`;
console.log(summary);
if (process.env.GITHUB_STEP_SUMMARY) {
  const { appendFileSync } = await import('node:fs');
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `- ${summary}\n`);
}
process.exit(res.status ?? (fail > 0 ? 1 : 0));