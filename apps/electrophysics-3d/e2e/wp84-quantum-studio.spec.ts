import { chromium, expect, test, type Page, type TestInfo } from '@playwright/test';

async function capture(page: Page, info: TestInfo, label: string) {
  const target = info.outputPath(label + '.png');
  const png = await page.screenshot({ path: target });
  expect(png.subarray(1, 4).toString()).toBe('PNG');
  await info.attach(label, { path: target, contentType: 'image/png' });
}

test('WP-8.4 Quantum Lab live studio: OpenQASM/DRAG, Hybrid RV32IM, 500q QEC, Offline MPS & refusals', async ({ page }, info) => {
  test.setTimeout(120_000);

  const endpoint = process.env.EP_WP84_DESKTOP_CDP;
  const desktop = endpoint ? await chromium.connectOverCDP(endpoint) : null;
  if (desktop) {
    const nativePage = desktop
      .contexts()
      .flatMap((c) => c.pages())
      .find((candidate) => new URL(candidate.url()).hostname === 'tauri.localhost');
    if (!nativePage) throw new Error('Native WebView2 workbench missing');
    page = nativePage;
  }

  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));
  page.on('console', (msg) => {
    if (msg.type() === 'error' && !/favicon/i.test(msg.text())) errors.push(msg.text());
  });

  try {
    if (desktop) {
      await page.evaluate(() => localStorage.clear());
      await page.reload();
    } else {
      await page.goto('/');
    }

    await expect(page.getByText('SHA-256 9/9 ✓', { exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('kernel-status-badge')).toContainText(
      desktop ? 'KERNEL: NATIVE RUST' : 'KERNEL: WASM',
      { timeout: 30_000 },
    );

    // Ensure Quantum Lab workspace is active and slide open the right Inspector drawer ([Tab] toggle).
    await page.getByRole('button', { name: 'Quantum Lab', exact: true }).click();
    const isOpen = await page.evaluate(() => Boolean((window as any).__lab?.store?.get?.().inspectorOpen));
    if (!isOpen) {
      await page.keyboard.press('Tab');
    }
    await expect
      .poll(async () => await page.evaluate(() => Boolean((window as any).__lab?.store?.get?.().inspectorOpen)), {
        timeout: 10_000,
      })
      .toBe(true);

    await expect(page.getByTestId('quantum-studio')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('qasm-run-btn')).toBeInViewport({ timeout: 10_000 });
    await expect(page.getByTestId('quantum-studio-backend-badge')).toHaveText(
      desktop ? 'KERNEL: NATIVE RUST' : 'KERNEL: WASM',
      { timeout: 15_000 },
    );

    // Verify modality switching binds directly to bay1 3D rig.
    await page.getByTestId('quantum-modality-mzi').click();
    expect(await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getMode())).toBe('mzi');
    await page.getByTestId('quantum-modality-fridge').click();
    expect(await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getMode())).toBe('fridge');

    const suffix = desktop ? 'native' : 'wasm';

    // -------------------------------------------------------------------------
    // MODE 1: OpenQASM 2/3 + DRAG + dense 7-qubit refusal
    // -------------------------------------------------------------------------
    await page.getByTestId('qasm-preset-bell').click();
    await page.getByTestId('qasm-run-btn').click();
    await expect(page.getByTestId('qasm-bits')).toContainText(/bits: \[(0, 0|1, 1)\]/, { timeout: 15_000 });

    await page.getByTestId('qasm-preset-ghz').click();
    await page.getByTestId('qasm-run-btn').click();
    await expect(page.getByTestId('qasm-bits')).toContainText(/bits: \[(0, 0, 0|1, 1, 1)\]/, { timeout: 15_000 });

    await page.getByTestId('qasm-preset-drag').click();
    await page.getByTestId('qasm-run-btn').click();
    await expect(page.getByTestId('qasm-drag-fidelity')).toContainText(/DRAG X-fidelity:/, { timeout: 15_000 });
    await expect(page.getByTestId('quantum-provenance-badge')).toHaveText('SIMULATED_NOISY_QUANTUM');
    const qasmTelem = await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getStudioTelemetry());
    expect(qasmTelem.mode).toBe('qasm');
    await capture(page, info, `wp84-mode1-qasm-drag-${suffix}`);

    // Dense 7-qubit refusal
    await page.getByTestId('qasm-preset-refuse7q').click();
    await page.getByTestId('qasm-run-btn').click();
    await expect(page.getByTestId('quantum-refusal-reason')).toContainText(/7|6|interactive|qubit/i, {
      timeout: 15_000,
    });

    // -------------------------------------------------------------------------
    // MODE 2: Hybrid RV32IM Feedback (both branches + cryo heat telemetry)
    // -------------------------------------------------------------------------
    await page.getByTestId('quantum-tab-hybrid').click();
    await expect(page.getByTestId('quantum-panel-hybrid')).toBeVisible();
    let sawBranch0 = false;
    let sawBranch1 = false;
    for (let seed = 0; seed < 20 && !(sawBranch0 && sawBranch1); seed++) {
      await page.getByTestId('hybrid-seed').fill(String(seed));
      await page.getByTestId('hybrid-run-btn').click();
      await expect(page.getByTestId('hybrid-outcome')).toBeVisible({ timeout: 15_000 });
      const txt = (await page.getByTestId('hybrid-outcome').textContent()) ?? '';
      if (txt.includes('bits: [0')) sawBranch0 = true;
      if (txt.includes('bits: [1')) sawBranch1 = true;
    }
    expect(sawBranch0 && sawBranch1).toBe(true);
    await expect(page.getByTestId('hybrid-timing')).toContainText(/RV32IM:/);
    await expect(page.getByTestId('hybrid-thermal')).toContainText(/Cryo 15 mK:/);
    const hybridTelem = await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getStudioTelemetry());
    expect(hybridTelem.mode).toBe('hybrid');
    expect(hybridTelem.mixingChamberMk).toBeGreaterThan(0);
    await capture(page, info, `wp84-mode2-hybrid-rv32im-${suffix}`);

    // -------------------------------------------------------------------------
    // MODE 3: 500-Qubit Surface-Code QEC Visualizer
    // -------------------------------------------------------------------------
    await page.getByTestId('quantum-tab-qec').click();
    await expect(page.getByTestId('quantum-panel-qec')).toBeVisible();
    await page.getByTestId('qec-frame-qubits').fill('500');
    await page.getByTestId('qec-distance').selectOption('5');
    await page.getByTestId('qec-run-btn').click();
    await expect(page.getByTestId('qec-frame-summary')).toContainText('500q', { timeout: 15_000 });
    await expect(page.getByTestId('qec-frame-summary')).toContainText('denseAllocated: false');
    await expect(page.getByTestId('qec-decoder-summary')).toContainText('d=5 (mwpm)');
    await expect(page.getByTestId('qec-syndrome-grid').locator('span')).toHaveCount(24);
    const qecTelem = await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getStudioTelemetry());
    expect(qecTelem.mode).toBe('qec');
    expect(qecTelem.qecFrameQubits).toBe(500);
    await capture(page, info, `wp84-mode3-qec-500q-${suffix}`);

    // -------------------------------------------------------------------------
    // MODE 4: Offline MPS (exact GHZ, truncated random, mid-run cancel, over-budget refusal)
    // -------------------------------------------------------------------------
    await page.getByTestId('quantum-tab-mps').click();
    await expect(page.getByTestId('quantum-panel-mps')).toBeVisible();

    await page.getByTestId('mps-qubits').fill('20');
    await page.getByTestId('mps-chi').fill('4');
    await page.getByTestId('mps-circuit').selectOption('ghz');
    await page.getByTestId('mps-layers').fill('1');
    await page.getByTestId('mps-run-btn').click();
    await expect(page.getByTestId('mps-truncation')).toContainText('prov=SIMULATED_PHYSICS_MODEL', {
      timeout: 15_000,
    });

    await page.getByTestId('mps-qubits').fill('10');
    await page.getByTestId('mps-chi').fill('2');
    await page.getByTestId('mps-circuit').selectOption('random');
    await page.getByTestId('mps-layers').fill('4');
    await page.getByTestId('mps-seed').fill('19');
    await page.getByTestId('mps-run-btn').click();
    await expect(page.getByTestId('mps-truncation')).toContainText('prov=SIMULATED_NOISY_QUANTUM', {
      timeout: 20_000,
    });
    await expect(page.getByTestId('quantum-provenance-badge')).toHaveText('SIMULATED_NOISY_QUANTUM');
    const mpsTelem = await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getStudioTelemetry());
    expect(mpsTelem.mode).toBe('mps');
    await capture(page, info, `wp84-mode4-mps-truncated-${suffix}`);

    // Mid-run cancel on 8-layer MPS job
    await page.getByTestId('mps-qubits').fill('14');
    await page.getByTestId('mps-chi').fill('4');
    await page.getByTestId('mps-layers').fill('8');
    await page.getByTestId('mps-run-btn').click();
    await page.getByTestId('mps-cancel-btn').click();
    await expect(page.getByTestId('mps-progress')).toContainText('CANCELLED', { timeout: 10_000 });

    // Over-budget MPS refusal (600 qubits)
    await page.getByTestId('mps-overbudget-btn').click();
    await expect(page.getByTestId('quantum-refusal-reason')).toContainText(/500|600|MPS|budget|exceed/i, {
      timeout: 15_000,
    });

    expect(errors).toEqual([]);
  } finally {
    if (desktop) await desktop.close();
  }
});