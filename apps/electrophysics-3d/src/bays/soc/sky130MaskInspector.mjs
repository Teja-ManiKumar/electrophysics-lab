// Track 4B — SKY130A Multi-Cell GDSII Mask Layer Presets & Geometry Helpers.

export const SKY130_CELL_CATALOG = Object.freeze([
  { id: 'sky130_inv1', label: 'sky130_inv1 (CMOS Inverter, 2 FETs)', hierarchical: false },
  { id: 'sky130_nand2', label: 'sky130_nand2 (2-In NAND, 4 FETs)', hierarchical: false },
  { id: 'sky130_nor2', label: 'sky130_nor2 (2-In NOR, 4 FETs)', hierarchical: false },
  { id: 'sky130_buf2', label: 'sky130_buf2 (Hierarchical 2x INV, 4 FETs)', hierarchical: true },
  { id: 'sky130_and2', label: 'sky130_and2 (Multi-Cell NAND2+INV, 6 FETs)', hierarchical: true },
  { id: 'sky130_or2', label: 'sky130_or2 (Multi-Cell NOR2+INV, 6 FETs)', hierarchical: true },
  { id: 'sky130_inv3_chain', label: 'sky130_inv3_chain (Multi-Cell 3x INV, 6 FETs)', hierarchical: true },
]);

export const SKY130_LAYER_GROUPS = Object.freeze({
  all: ['Nwell', 'Diff', 'Tap', 'Nsdm', 'Psdm', 'Poly', 'Licon', 'Li1', 'Mcon', 'Met1', 'Via1', 'Met2'],
  feol: ['Nwell', 'Diff', 'Tap', 'Nsdm', 'Psdm', 'Poly', 'Licon'],
  beol: ['Licon', 'Li1', 'Mcon', 'Met1', 'Via1', 'Met2'],
});

export function filterVisibleRects(rects, hiddenLayers) {
  if (!Array.isArray(rects)) return [];
  const hidden = hiddenLayers instanceof Set ? hiddenLayers : new Set(hiddenLayers ?? []);
  return rects.filter((r) => !hidden.has(r.layer));
}

export function formatAreaUm2(areaUm2) {
  if (!Number.isFinite(areaUm2) || areaUm2 <= 0) return '0.00 um2';
  return `${areaUm2.toFixed(2)} um2`;
}