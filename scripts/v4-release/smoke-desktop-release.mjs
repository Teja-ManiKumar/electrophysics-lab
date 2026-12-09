import { spawn, execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import assert from 'node:assert/strict';

async function freePort() {
  const server = createServer();
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close((err) => err ? reject(err) : resolve(port));
    });
  });
}

async function smoke(app, exe) {
  assert.equal(process.platform, 'win32', 'WebView2 release smoke requires Windows');
  const require = createRequire(join(app, 'package.json'));
  const { chromium } = require('@playwright/test');
  const port = await freePort();
  const profile = mkdtempSync(join(tmpdir(), 'ep-release-webview2-'));
  const endpoint = 'http://127.0.0.1:' + port;
  const exeName = basename(exe);
  const browserArgs = '--remote-debugging-address=127.0.0.1 --remote-debugging-port=' + port;
  const policyBase = 'HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2';
  let policyWritten = false;
  try {
    execFileSync('reg', ['add', policyBase + '\\AdditionalBrowserArguments', '/v', exeName, '/t', 'REG_SZ', '/d', browserArgs, '/f'], { stdio: 'ignore' });
    execFileSync('reg', ['add', policyBase + '\\UserDataFolder', '/v', exeName, '/t', 'REG_SZ', '/d', profile, '/f'], { stdio: 'ignore' });
    policyWritten = true;
  } catch {
    // Non-elevated local dev shell: WEBVIEW2_* env vars apply directly.
  }
  const clearPolicy = () => {
    if (!policyWritten) return;
    try { execFileSync('reg', ['delete', policyBase + '\\AdditionalBrowserArguments', '/v', exeName, '/f'], { stdio: 'ignore' }); } catch {}
    try { execFileSync('reg', ['delete', policyBase + '\\UserDataFolder', '/v', exeName, '/f'], { stdio: 'ignore' }); } catch {}
    policyWritten = false;
  };
  process.on('exit', clearPolicy);
  let exited;
  const child = spawn(exe, [], {
    cwd: dirname(exe), windowsHide: true, stdio: 'ignore',
    env: {
      ...process.env,
      WEBVIEW2_USER_DATA_FOLDER: profile,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: browserArgs,
    },
  });
  child.once('error', (error) => { exited = error.message; });
  child.once('exit', (code) => { exited = 'desktop process exited with ' + code; });
  let browser;
  try {
    const end = Date.now() + 60_000;
    while (!browser && Date.now() < end) {
      assert.ok(!exited, exited);
      try {
        const r = await fetch(endpoint + '/json/version', { signal: AbortSignal.timeout(1000) });
        if (r.ok) browser = await chromium.connectOverCDP(endpoint, { timeout: 5000 });
      } catch {
        await sleep(300);
      }
    }
    assert.ok(browser, 'Desktop WebView2 CDP endpoint timed out');
    let page;
    while (!page && Date.now() < end) {
      assert.ok(!exited, exited);
      page = browser.contexts().flatMap((c) => c.pages()).find((p) => new URL(p.url()).hostname === 'tauri.localhost');
      if (!page) await sleep(300);
    }
    assert.ok(page, 'Packaged workbench page did not load');
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
    // Attach before a fresh document so boot-time errors are also observed.
    await page.reload({ waitUntil: 'domcontentloaded', timeout: 60_000 });
    await page.locator('div[title*="ViewCube"] canvas').waitFor({ state: 'visible', timeout: 60_000 });
    const integrity = page.getByText('SHA-256 9/9 ✓', { exact: true });
    await integrity.waitFor({ state: 'visible', timeout: 60_000 });
    await page.getByRole('button', { name: 'Academy', exact: true }).click({ timeout: 30_000 });
    const academy = page.getByRole('region', { name: 'Guided Academy' });
    await academy.getByTestId('academy-mission-M11-SURFACE-CODE').waitFor({ state: 'visible', timeout: 30_000 });
    assert.equal(await academy.getByTestId(/^academy-mission-/).count(), 11);
    const invoke = (command, args) => page.evaluate(
      ([cmd, payload]) => window.__TAURI__.core.invoke(cmd, payload), [command, args],
    );
    const ping = await invoke('ping', { echo: 'wp65-release' });
    assert.equal(ping.pong, true);
    assert.equal(ping.runtime, 'tauri-desktop');
    assert.equal(ping.echo, 'wp65-release');
    const version = await invoke('version');
    assert.equal(version.os, 'windows');
    assert.equal(version.appVersion, '10.0.0');
    assert.equal(version.kernelAttached, true);
    const admission = await invoke('admission_status');
    assert.equal(admission.admitted, true);
    assert.equal(admission.budgets.quantumMaxQubits, 6);
    const idle = await invoke('kernel_solve', { request: { workload: { type: 'idle' } } });
    assert.equal(idle.admitted, true);
    assert.equal(idle.frame.format, 'invention-lab/solver-frame/1');
    const refused = await invoke('kernel_solve', { request: { workload: { type: 'quantum', qubits: 8 } } });
    assert.equal(refused.admitted, false);
    assert.match(refused.reason, /8 qubits > 6|budget|cap/);
    const ciRaw = await invoke('kernel_dispatch', {
      requestJson: JSON.stringify({
        version: 'ep-kernel/live/1',
        requestId: 'wp85-release-coinventor',
        workspaceId: 'quantum',
        payload: {
          kind: 'coInventor',
          domain: 'quantum',
          seed: 2024,
          spsaIterations: 10,
          nmIterations: 20,
          evalBudget: 180,
        },
      }),
    });
    const ci = JSON.parse(ciRaw);
    assert.equal(ci.admitted, true);
    assert.match(ci.data.bundle.sha256, /^[a-f0-9]{64}$/);
    const mcuRaw = await invoke('kernel_dispatch', {
      requestJson: JSON.stringify({
        version: 'ep-kernel/live/1',
        requestId: 'wp104-release-mcu',
        workspaceId: 'board',
        payload: {
          kind: 'mcuRun',
          vRefV: 3.3,
          adcVoltagesV: [1.65],
          firmware: 'ADC_READ 0\nUART_PRINT "V5_RELEASE_MCU_OK"',
        },
      }),
    });
    const mcu = JSON.parse(mcuRaw);
    assert.equal(mcu.admitted, true);
    assert.match(mcu.data.serialMonitor, /V5_RELEASE_MCU_OK/);
    const sensorRaw = await invoke('kernel_dispatch', {
      requestJson: JSON.stringify({
        version: 'ep-kernel/live/1',
        requestId: 'wp104-release-sensors',
        workspaceId: 'board',
        payload: { kind: 'sensorEval', environment: { ambientTempC: 25 } },
      }),
    });
    const sensors = JSON.parse(sensorRaw);
    assert.equal(sensors.admitted, true);
    assert.equal(sensors.data.moduleCount, 38);
    const yieldRaw = await invoke('kernel_dispatch', {
      requestJson: JSON.stringify({
        version: 'ep-kernel/live/1',
        requestId: 'wp104-release-yield',
        workspaceId: 'board',
        payload: {
          kind: 'yieldReport',
          deviceFamily: 'sky130a',
          trials: 40,
          seed: 5000,
          cornerMode: 'ALL',
          nominalTempC: 65,
          tempSigmaC: 10,
          nominalVddV: 1.8,
          supplyRipple: 'pct_10',
          resistorTol: 'pct_5',
          capacitorTol: 'pct_10',
        },
      }),
    });
    const yld = JSON.parse(yieldRaw);
    assert.equal(yld.admitted, true);
    assert.equal(yld.data.conditionalSimulatedYield.status, 'CALIBRATED');
    for (const label of ['Silicon CAD', 'Logic & Custom ICs', 'SoC Architect', 'Board Lab', 'Reference Library', 'Quantum Lab']) {
      await page.getByRole('button', { name: label, exact: true }).click({ timeout: 30_000 });
    }
    assert.deepEqual(errors, [], 'WebView2 console errors');
    console.log(JSON.stringify({ webview2: true, sha256: '9/9', academyMissions: 11,
      ipc: ['ping', 'version', 'admission_status', 'kernel_solve'],
      version: version.appVersion, kernelAttached: version.kernelAttached, consoleErrors: errors.length }));
  } finally {
    if (child.pid && !exited) {
      try { execFileSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' }); }
      catch { child.kill(); }
    }
    await browser?.close().catch(() => {});
    rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}
const [app, exe] = process.argv.slice(2);
if (!app || !exe) throw Error('usage: smoke-desktop-release.mjs APP_DIR RELEASE_EXE');
await smoke(resolve(app), resolve(exe));
