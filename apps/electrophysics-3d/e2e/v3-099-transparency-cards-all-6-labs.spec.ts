import { expect, test } from '@playwright/test';

const LAB_EXPECTATIONS = [
  { tab: 'workspace-tab-silicon', labId: 'silicon', eqSubstring: 'BSIM4' },
  { tab: 'workspace-tab-soc', labId: 'soc', eqSubstring: 'RV32IMAC' },
  { tab: 'workspace-tab-quantum', labId: 'quantum', eqSubstring: 'Sparse Blossom' },
  { tab: 'workspace-tab-logic', labId: 'logic', eqSubstring: 'IEEE 1364/1800' },
  { tab: 'workspace-tab-board', labId: 'board', eqSubstring: 'Djordjevic-Sarkar' },
];

test('V3-099 renders live PhysicsTransparencyCard across all 6 labs and interactive Academy guided workflow with zero errors', async ({ page }) => {
  const errors: string[] = [];
  const onError = (err: Error) => errors.push(`pageerror: ${err.message}`);
  const onConsole = (msg: { type(): string; text(): string }) => {
    if (msg.type() === 'error') {
      errors.push(`console.error: ${msg.text()}`);
    }
  };
  page.on('pageerror', onError);
  page.on('console', onConsole);

  await page.goto('/');
  await page.waitForSelector('[data-testid="workspace-tab-silicon"]', { timeout: 30_000 });

  // 1. Verify 5 primary studio labs (Silicon, SoC, Quantum, Logic, Board)
  for (const entry of LAB_EXPECTATIONS) {
    await page.getByTestId(entry.tab).click();
    const card = page.locator(`[data-testid="physics-transparency-card"][data-lab="${entry.labId}"]`).first();
    await expect(card).toBeVisible({ timeout: 15_000 });
    // Compact collapsed header must immediately show tier pill + 1-line equation summary.
    await expect(card.getByTestId('validation-tier-pill')).toContainText('MODEL_PREDICTED_PRE_HARDWARE');
    await expect(card.getByTestId('transparency-equations')).toContainText(entry.eqSubstring);
    await expect(card).not.toHaveAttribute('open', '');
    // Expanding Details reveals full ExecutionProfile, Unmodeled Risks, Spec, and Scorecard links.
    await card.locator('summary').click();
    await expect(card.getByTestId('transparency-exec-profile')).toContainText('native_desktop');
    await expect(card.getByTestId('transparency-unmodeled-risks')).toContainText('Unmodeled Risks');
    await expect(card.getByTestId('transparency-spec-link')).toBeVisible();
    await expect(card.getByTestId('transparency-scorecard-link')).toBeVisible();
  }

  // 2. Verify 6th studio lab: Multiphysics (promoted top-level tab + BottomDock V6MultiPhysicsStudio)
  await page.getByTestId('workspace-tab-multiphysics').click();
  const mpTopCard = page.locator('[data-testid="physics-transparency-card"][data-lab="multiphysics"]').first();
  await expect(mpTopCard).toBeVisible({ timeout: 15_000 });
  await expect(mpTopCard.getByTestId('validation-tier-pill')).toContainText('MODEL_PREDICTED_PRE_HARDWARE');
  await expect(mpTopCard.getByTestId('transparency-equations')).toContainText('Radau IIA-5');
  await mpTopCard.locator('summary').click();
  await expect(mpTopCard.getByTestId('transparency-unmodeled-risks')).toContainText('Unmodeled Risks');

  await page.getByTestId('workspace-tab-silicon').click();
  await page.evaluate(() => {
    window.dispatchEvent(new CustomEvent('ep:open-v6-studio'));
  });
  const mpCard = page.locator('[data-testid="v6-multiphysics-studio"] [data-testid="physics-transparency-card"][data-lab="multiphysics"]').first();
  await expect(mpCard).toBeVisible({ timeout: 15_000 });
  await expect(mpCard.getByTestId('validation-tier-pill')).toContainText('MODEL_PREDICTED_PRE_HARDWARE');
  await expect(mpCard.getByTestId('transparency-equations')).toContainText('Radau IIA-5');
  await mpCard.locator('summary').click();
  await expect(mpCard.getByTestId('transparency-unmodeled-risks')).toContainText('Unmodeled Risks');

  // 3. Verify guided interactive "Invent -> Simulate -> Stress -> Export" workflow inside AcademyDrawer
  await page.getByRole('button', { name: 'Academy', exact: true }).click();
  const wf = page.getByTestId('academy-guided-workflow');
  await expect(wf).toBeVisible({ timeout: 10_000 });
  await wf.getByTestId('workflow-lab-quantum').click();
  await wf.getByTestId('workflow-param-input').fill('9.5');
  await expect(wf.getByTestId('workflow-param-input')).toHaveValue('9.5');
  await wf.getByTestId('workflow-notes-input').fill('Custom transmon sweep note');
  await expect(wf.getByTestId('workflow-notes-input')).toHaveValue('Custom transmon sweep note');
  await expect(wf.getByTestId('workflow-progress-count')).toContainText('0/4 stages');
  await wf.getByTestId('workflow-stage-invent').check();
  await wf.getByTestId('workflow-stage-simulate').check();
  await expect(wf.getByTestId('workflow-progress-count')).toContainText('2/4 stages');
  await page.getByRole('button', { name: 'Close Academy' }).click();

  page.off('pageerror', onError);
  page.off('console', onConsole);
  expect(errors).toEqual([]);
});
