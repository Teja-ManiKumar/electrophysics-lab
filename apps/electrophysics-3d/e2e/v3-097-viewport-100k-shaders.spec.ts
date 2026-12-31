import { expect, test } from '@playwright/test';

function buildEpwfFrameBytes(tempsK: number[]): number[] {
  const numChannels = 1;
  const numSamples = tempsK.length;
  const headerBytes = 16;
  const totalBytes = headerBytes + numSamples * 8 + numChannels * numSamples * 4;
  const buf = new ArrayBuffer(totalBytes);
  const view = new DataView(buf);
  view.setUint32(0, 0x45505746, true); // "EPWF"
  view.setUint32(4, 1, true);          // version 1
  view.setUint32(8, numChannels, true);
  view.setUint32(12, numSamples, true);
  let off = headerBytes;
  for (let i = 0; i < numSamples; i += 1) {
    view.setFloat64(off, i * 100.0, true);
    off += 8;
  }
  for (let i = 0; i < numSamples; i += 1) {
    view.setFloat32(off, tempsK[i], true);
    off += 4;
  }
  return Array.from(new Uint8Array(buf));
}

test('V3-097 renders 100k+ instanced CAD polygons <= 200 draw calls, live EPWF shaders, and Two-Knob quality tiers with zero errors', async ({ page }) => {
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
  await page.waitForFunction(() => Boolean(window.__epViewportStats), undefined, { timeout: 30_000 });

  // 1. Ingest 100,000-polygon silicon/PCB stress scene and verify instanced draw-call cap.
  const ingestStats = await page.evaluate(() => {
    return window.__epViewportStats!.ingestStressScene(100_000);
  });
  expect(ingestStats.totalPrimitives).toBe(100_000);
  expect(ingestStats.batchCount).toBeLessThanOrEqual(200);
  expect(ingestStats.drawCalls).toBeLessThanOrEqual(200);
  expect(ingestStats.bvhNodeCount).toBeGreaterThan(0);

  // 2. Bind real EPWF binary solver frame (300.0 K .. 435.5 K) to custom GLSL thermal shader (Inferno & Turbo).
  const tempsK = [300.0, 322.5, 361.0, 398.25, 435.5];
  const epwfBytes = buildEpwfFrameBytes(tempsK);
  const infernoLegend = await page.evaluate((bytes) => {
    return window.__epViewportStats!.applyEpwfFrame(bytes, 'thermal', 'inferno');
  }, epwfBytes);
  expect(infernoLegend.unit).toBe('K');
  expect(infernoLegend.minVal).toBeCloseTo(300.0, 4);
  expect(infernoLegend.maxVal).toBeCloseTo(435.5, 4);

  const afterInferno = await page.evaluate(() => window.__epViewportStats!.getStats());
  expect(afterInferno.uniforms.uMinVal).toBeCloseTo(300.0, 4);
  expect(afterInferno.uniforms.uMaxVal).toBeCloseTo(435.5, 4);
  expect(afterInferno.uniforms.uColormap).toBe(0);
  expect(afterInferno.webglDrawCalls).toBeLessThanOrEqual(250);

  // Switch to Turbo + EM streamlines + PDN IR-drop + Fault Beacons cleanly.
  await page.evaluate((bytes) => {
    window.__epViewportStats!.applyEpwfFrame(bytes, 'thermal', 'turbo');
  }, epwfBytes);
  const afterTurbo = await page.evaluate(() => window.__epViewportStats!.getStats());
  expect(afterTurbo.uniforms.uColormap).toBe(1);

  for (const mode of ['em_streamlines', 'pdn_ir_drop', 'fault_beacons', 'thermal'] as const) {
    await page.evaluate((m) => window.__epViewportStats!.setFieldMode(m), mode);
  }

  // 3. Verify Two-Knob quality-tier switching (Ultra -> Low -> High) alters only visual knobs.
  await page.evaluate(() => window.__epViewportStats!.setQualityTier('ultra'));
  const qUltra = await page.evaluate(() => window.__epViewportStats!.getStats());
  expect(qUltra.quality).toBe('ultra');
  expect(qUltra.shadows).toBe(true);
  expect(qUltra.bloom).toBe(true);

  await page.evaluate(() => window.__epViewportStats!.setQualityTier('low'));
  const qLow = await page.evaluate(() => window.__epViewportStats!.getStats());
  expect(qLow.quality).toBe('low');
  expect(qLow.shadows).toBe(false);
  expect(qLow.bloom).toBe(false);
  expect(qLow.lodDistanceScale).toBeLessThan(qUltra.lodDistanceScale);
  expect(qLow.streamlineDensity).toBeLessThan(qUltra.streamlineDensity);

  await page.evaluate(() => window.__epViewportStats!.setQualityTier('high'));
  const qHigh = await page.evaluate(() => window.__epViewportStats!.getStats());
  expect(qHigh.quality).toBe('high');
  expect(qHigh.uniforms.uMinVal).toBeCloseTo(300.0, 4);
  expect(qHigh.uniforms.uMaxVal).toBeCloseTo(435.5, 4);

  // Cleanup stress scene.
  await page.evaluate(() => window.__epViewportStats!.clearStressScene());

  page.off('pageerror', onError);
  page.off('console', onConsole);
  expect(errors).toEqual([]);
});
