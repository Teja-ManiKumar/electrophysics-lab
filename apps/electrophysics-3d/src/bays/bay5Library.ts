import * as THREE from 'three';
import { MAT } from './materials.js';
import { createBeveledSlab } from './cadGeometry.js';
import type { IntegrityResult, ReferenceManifest } from '../data/reference.js';

export type SpecCategory =
  | 'all'
  | 'constants'
  | 'materials-pdk'
  | 'multiradix-cells'
  | 'quantum'
  | 'architecture'
  | 'failures';

export interface SpecCatalogEntry {
  id: string;
  file: string;
  sourceId: string;
  title: string;
  category: Exclude<SpecCategory, 'all'>;
  domain: string;
  path: string;
  valueText: string;
  unit: string;
  note: string;
  citation: string;
  sourceUrl: string;
  license: string;
  provenanceStatus: string;
  sha256: string;
}

export interface FlaggedDataset {
  file: string;
  reason: string;
  expectedSha256: string;
  actualSha256: string;
}

export interface VerifiedSpecCatalog {
  entries: SpecCatalogEntry[];
  flagged: FlaggedDataset[];
  verifiedCount: number;
  totalCount: number;
  allVerified: boolean;
}

const DATASET_META: Record<string, { title: string; category: Exclude<SpecCategory, 'all'>; color: number }> = {
  '01_fundamental_constants.json': { title: 'Fundamental Constants (CODATA 2022)', category: 'constants', color: 0x4fc3f7 },
  '02_semiconductor_pdk_silicon.json': { title: 'Semiconductor PDK & Silicon Materials', category: 'materials-pdk', color: 0xffc107 },
  '03_multiradix_logic_baselines.json': { title: 'Multi-Radix Logic Baselines', category: 'multiradix-cells', color: 0x8ef0b2 },
  '04_quantum_hardware_modalities.json': { title: 'Quantum Hardware Modalities', category: 'quantum', color: 0xff6d8a },
  '05_chip_architecture_benchmarks.json': { title: 'Chip Architecture Benchmarks', category: 'architecture', color: 0xb08cff },
  '06_failure_physics_thresholds.json': { title: 'Failure Physics Thresholds', category: 'failures', color: 0xff9d5c },
  '07_soc_interposer_memory_baselines.json': { title: 'SoC Interposer & Memory Baselines', category: 'architecture', color: 0x6fd0ff },
  '08_standard_and_multiradix_cells.json': { title: 'Standard & Multi-Radix Cells', category: 'multiradix-cells', color: 0xa6f08e },
  '09_embedded_sensors_actuators.json': { title: 'Embedded Sensors & Actuators (38 Modules)', category: 'architecture', color: 0x38bdf8 },
};

const UNIT_SUFFIXES: Array<[RegExp, string]> = [
  [/_v$/, 'V'],
  [/_mv$/, 'mV'],
  [/_w$/, 'W'],
  [/_mw$/, 'mW'],
  [/_c$/, '°C'],
  [/_k$/, 'K'],
  [/_nm$/, 'nm'],
  [/_um$/, 'µm'],
  [/_mm$/, 'mm'],
  [/_ns$/, 'ns'],
  [/_us$/, 'µs'],
  [/_khz$/, 'kHz'],
  [/_mhz$/, 'MHz'],
  [/_ghz$/, 'GHz'],
  [/_ohm_m(?:_at_300k)?$/i, 'Ω·m'],
  [/_ohm$/i, 'Ω'],
  [/_per_k$/, 'K⁻¹'],
  [/_dec_per_v$/, 'dec/V'],
  [/_w_per_m_k$/, 'W/(m·K)'],
  [/_j_per_kg_k$/, 'J/(kg·K)'],
  [/_kg_per_m3$/, 'kg/m³'],
  [/_gb_per_s$/, 'GB/s'],
  [/_tops$/, 'TOPS'],
];

function inferUnit(pathKey: string, explicitUnit?: unknown): string {
  if (typeof explicitUnit === 'string' && explicitUnit.trim()) return explicitUnit.trim();
  const leaf = pathKey.split('.').pop() ?? '';
  for (const [re, unit] of UNIT_SUFFIXES) {
    if (re.test(leaf)) return unit;
  }
  return '';
}

function fmtValue(v: unknown): string {
  if (typeof v === 'number') {
    if (!Number.isFinite(v)) throw new RangeError('Non-finite numeric value in reference dataset');
    if (Number.isInteger(v)) return String(v);
    if (Math.abs(v) >= 1e5 || (Math.abs(v) < 1e-3 && v !== 0)) return v.toExponential(4);
    return String(Number(v.toPrecision(6)));
  }
  if (Array.isArray(v)) {
    return v.map((x) => (typeof x === 'number' ? fmtValue(x) : typeof x === 'object' ? JSON.stringify(x) : String(x))).join(', ');
  }
  if (typeof v === 'object' && v !== null) return JSON.stringify(v);
  return String(v);
}

function hasInvalidNumbers(node: unknown): boolean {
  if (typeof node === 'number') return !Number.isFinite(node);
  if (typeof node === 'string') return /^s*(NaN|Infinity|-Infinity|TODO|TBD)s*$/i.test(node);
  if (Array.isArray(node)) return node.some(hasInvalidNumbers);
  if (node && typeof node === 'object') return Object.values(node).some(hasInvalidNumbers);
  return false;
}

function flattenSpecNode(
  meta: {
    file: string;
    sourceId: string;
    title: string;
    category: Exclude<SpecCategory, 'all'>;
    domain: string;
    citation: string;
    sourceUrl: string;
    license: string;
    provenanceStatus: string;
    sha256: string;
  },
  node: unknown,
  curPath: string,
  out: SpecCatalogEntry[]
): void {
  if (node === null || node === undefined) return;
  if (typeof node !== 'object') {
    out.push({
      id: `${meta.sourceId}:${curPath}`,
      ...meta,
      path: curPath,
      valueText: fmtValue(node),
      unit: inferUnit(curPath),
      note: '',
    });
    return;
  }
  if (Array.isArray(node)) {
    const primitives = node.every((x) => typeof x !== 'object' || x === null);
    if (primitives) {
      out.push({
        id: `${meta.sourceId}:${curPath}`,
        ...meta,
        path: curPath,
        valueText: fmtValue(node),
        unit: inferUnit(curPath),
        note: '',
      });
      return;
    }
    node.forEach((item, idx) => {
      const label =
        item && typeof item === 'object' && 'cell_name' in item
          ? String((item as Record<string, unknown>).cell_name)
          : String(idx);
      flattenSpecNode(meta, item, `${curPath}.${label}`, out);
    });
    return;
  }
  const obj = node as Record<string, unknown>;
  if ('value' in obj && (typeof obj.value === 'number' || typeof obj.value === 'string' || Array.isArray(obj.value))) {
    out.push({
      id: `${meta.sourceId}:${curPath}`,
      ...meta,
      path: curPath,
      valueText: fmtValue(obj.value),
      unit: inferUnit(curPath, obj.unit),
      note: typeof obj.note === 'string' ? obj.note : typeof obj.source === 'string' ? obj.source : '',
    });
    return;
  }
  if ('typical' in obj && typeof obj.typical === 'number') {
    const rangeNote =
      typeof obj.min === 'number' && typeof obj.max === 'number'
        ? `Range ${fmtValue(obj.min)} – ${fmtValue(obj.max)}${typeof obj.note === 'string' ? ' · ' + obj.note : ''}`
        : typeof obj.note === 'string'
        ? obj.note
        : '';
    out.push({
      id: `${meta.sourceId}:${curPath}`,
      ...meta,
      path: curPath,
      valueText: fmtValue(obj.typical),
      unit: inferUnit(curPath, obj.unit),
      note: rangeNote,
    });
    return;
  }
  for (const [k, v] of Object.entries(obj)) {
    flattenSpecNode(meta, v, curPath ? `${curPath}.${k}` : k, out);
  }
}

/**
 * Fail-closed engineering spec catalog builder:
 * verifies every dataset against SHA-256 integrity details and structural schema.
 * Tampered or malformed datasets are flagged and their values are withheld.
 */
export function buildVerifiedSpecCatalog(
  datasetsByFile: Record<string, unknown>,
  manifest: ReferenceManifest,
  integrity: IntegrityResult
): VerifiedSpecCatalog {
  const entries: SpecCatalogEntry[] = [];
  const flagged: FlaggedDataset[] = [];
  const detailsByFile = new Map(integrity.details.map((d) => [d.file, d]));

  for (const mEntry of manifest.files) {
    const file = mEntry.file;
    const check = detailsByFile.get(file);
    if (!check || !check.ok) {
      flagged.push({
        file,
        reason: check ? 'SHA-256 digest mismatch — values withheld' : 'Missing verification receipt — values withheld',
        expectedSha256: mEntry.sha256,
        actualSha256: check?.actual ?? '(unverified)',
      });
      continue;
    }

    const raw = datasetsByFile[file];
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
      flagged.push({
        file,
        reason: 'Malformed JSON root — values withheld',
        expectedSha256: mEntry.sha256,
        actualSha256: check.actual,
      });
      continue;
    }

    const doc = raw as Record<string, unknown>;
    if (
      typeof doc.id !== 'string' ||
      typeof doc.source_citation !== 'string' ||
      typeof doc.source_url !== 'string' ||
      doc.provenance_status !== 'verified_offline_standard' ||
      hasInvalidNumbers(doc)
    ) {
      flagged.push({
        file,
        reason: 'Malformed provenance or non-finite values — values withheld',
        expectedSha256: mEntry.sha256,
        actualSha256: check.actual,
      });
      continue;
    }

    const dsMeta = DATASET_META[file] ?? {
      title: String(doc.domain ?? file),
      category: 'constants' as const,
      color: 0x4fc3f7,
    };
    const meta = {
      file,
      sourceId: doc.id,
      title: dsMeta.title,
      category: dsMeta.category,
      domain: String(doc.domain ?? ''),
      citation: doc.source_citation,
      sourceUrl: doc.source_url,
      license: String(doc.license_or_access ?? 'offline reference'),
      provenanceStatus: doc.provenance_status,
      sha256: check.actual,
    };

    const sections = [
      'parameters',
      'derived',
      'material_properties',
      'failure_thresholds',
      'valid_operating_envelope',
      'verified_sky130a_q4_primitives',
    ] as const;

    for (const sec of sections) {
      if (sec in doc) flattenSpecNode(meta, doc[sec], sec, entries);
    }
    if (Array.isArray(doc.equations)) {
      (doc.equations as unknown[]).forEach((eq, idx) => {
        entries.push({
          id: `${meta.sourceId}:equations.${idx}`,
          ...meta,
          path: `equations.${idx}`,
          valueText: String(eq),
          unit: '',
          note: 'Governing equation',
        });
      });
    }
  }

  return {
    entries,
    flagged,
    verifiedCount: manifest.files.length - flagged.length,
    totalCount: manifest.files.length,
    allVerified: flagged.length === 0 && integrity.allVerified,
  };
}

/** Bay 5 — Studio Reference Library console (8 sealed datasets, zero floating text sprites). */
export class Bay5Library {
  readonly group = new THREE.Group();
  private screenMat: THREE.MeshStandardMaterial;
  private books: Array<{ mesh: THREE.Mesh; file: string; title: string; color: number }> = [];

  constructor() {
    const desk = new THREE.Mesh(createBeveledSlab(2.8, 0.14, 1.7, 0.02), MAT.opticalBench);
    desk.position.y = 1.0;
    desk.castShadow = true;
    desk.receiveShadow = true;
    desk.name = 'library-console-desk';
    this.group.add(desk);

    for (const [dx, dz] of [[-1.15, -0.65], [1.15, -0.65], [-1.15, 0.65], [1.15, 0.65]]) {
      const leg = new THREE.Mesh(new THREE.CylinderGeometry(0.05, 0.06, 1.0, 12), MAT.matteSteel);
      leg.position.set(dx, 0.5, dz);
      leg.castShadow = true;
      leg.name = 'library-console-leg';
      this.group.add(leg);
    }

    const files = Object.entries(DATASET_META);
    for (let i = 0; i < files.length; i++) {
      const [file, info] = files[i];
      const book = new THREE.Mesh(
        createBeveledSlab(0.26, 0.44, 0.24, 0.015),
        new THREE.MeshStandardMaterial({ color: info.color, metalness: 0.2, roughness: 0.45 })
      );
      book.position.set(-1.12 + i * 0.32, 1.29, -0.55);
      book.castShadow = true;
      book.name = `library-volume-${i + 1}`;
      this.group.add(book);
      this.books.push({ mesh: book, file, title: info.title, color: info.color });
    }

    this.screenMat = new THREE.MeshStandardMaterial({
      color: 0x0a2536,
      emissive: 0x1f9d55,
      emissiveIntensity: 0.85,
      transparent: true,
      opacity: 0.88,
    });
    const screen = new THREE.Mesh(new THREE.PlaneGeometry(2.0, 1.1), this.screenMat);
    screen.position.set(0.1, 1.74, -0.15);
    screen.rotation.x = -0.32;
    screen.name = 'library-index-screen';
    this.group.add(screen);
  }

  setFocusedBook(index: number): void {
    this.books.forEach((b, i) => {
      const mat = b.mesh.material as THREE.MeshStandardMaterial;
      mat.emissive.setHex(i === index ? b.color : 0x000000);
      mat.emissiveIntensity = i === index ? 0.6 : 0;
    });
  }

  setIntegrity(allVerified: boolean, done: boolean): void {
    const mat = this.screenMat;
    if (!done) {
      mat.emissive.setHex(0x2a8ac0);
      mat.emissiveIntensity = 0.7;
    } else if (allVerified) {
      mat.emissive.setHex(0x1f9d55);
      mat.emissiveIntensity = 1.0;
    } else {
      mat.emissive.setHex(0xb32020);
      mat.emissiveIntensity = 1.2;
    }
  }

  update(_dt: number, _time: number): void {}
}
