/**
 * v10.0 Track 3 — Freeform 2D Schematic Capture layout, orthogonal Manhattan wire router,
 * and canonical WASM schematicErc payload builder.
 */

export const SCHEMATIC_GRID = 12;

export function snapSchematic(val, grid = SCHEMATIC_GRID) {
  return Math.round(val / grid) * grid;
}

export function defaultSchematicPosition(idx) {
  const col = idx % 4;
  const row = Math.floor(idx / 4);
  return {
    x: 60 + col * 80,
    y: 72 + row * 56,
  };
}

export function buildOrthogonalWirePath(x1, y1, x2, y2) {
  const midX = Math.round((x1 + x2) / 2);
  return `M ${x1} ${y1} L ${midX} ${y1} L ${midX} ${y2} L ${x2} ${y2}`;
}

function isVddNet(net) {
  const s = String(net || '').trim().toLowerCase();
  return s === 'vdd' || s === 'vcc' || s === 'top+' || s === 'bot+' || s === '5v' || s === '3v3';
}

function isGndNet(net) {
  const s = String(net || '').trim().toLowerCase();
  return s === 'gnd' || s === '0' || s === 'vss' || s === 'top-' || s === 'bot-';
}

export function computeSchematicNetWires(components, positions) {
  const wires = [];
  const netPins = new Map();

  components.forEach((c, idx) => {
    const pos = positions[c.id] || defaultSchematicPosition(idx);
    const pinAPos = { x: pos.x, y: pos.y - 24 };
    const pinBPos = { x: pos.x, y: pos.y + 24 };

    for (const [tag, net, pt] of [
      ['A', c.netA, pinAPos],
      ['B', c.netB, pinBPos],
    ]) {
      const n = String(net || '').trim();
      if (!n || n.toLowerCase() === 'nc') continue;
      if (isVddNet(n)) {
        wires.push({
          id: `rail_vdd_${c.id}_${tag}`,
          net: n,
          path: `M ${pt.x} ${pt.y} L ${pt.x} 20`,
          color: '#ef4444',
        });
      } else if (isGndNet(n)) {
        wires.push({
          id: `rail_gnd_${c.id}_${tag}`,
          net: n,
          path: `M ${pt.x} ${pt.y} L ${pt.x} 164`,
          color: '#64748b',
        });
      } else {
        if (!netPins.has(n)) netPins.set(n, []);
        netPins.get(n).push({ compId: c.id, tag, ...pt });
      }
    }
  });

  for (const [net, pts] of netPins.entries()) {
    for (let i = 1; i < pts.length; i += 1) {
      const a = pts[i - 1];
      const b = pts[i];
      wires.push({
        id: `net_${net}_${i}`,
        net,
        path: buildOrthogonalWirePath(a.x, a.y, b.x, b.y),
        color: '#38bdf8',
      });
    }
  }

  return wires;
}

export function buildSchematicErcPayload(components, supplyV) {
  return {
    kind: 'schematicErc',
    supplyV: Number.isFinite(supplyV) ? supplyV : 5.0,
    components: (components || []).map((c) => ({
      id: String(c.id),
      kind: String(c.kind || 'resistor'),
      label: String(c.label || c.id),
      valueOhm: typeof c.valueOhm === 'number' ? c.valueOhm : undefined,
      netA: String(c.netA || 'nc'),
      netB: String(c.netB || 'nc'),
    })),
  };
}