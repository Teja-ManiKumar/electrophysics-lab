import React, { useRef, useState } from 'react';
import schema from '../../../../../docs/master-plan/schemas/experiment-bundle.schema.json';
import curriculumManifest from '../../../../../data/curriculum/MANIFEST.json';
import curriculumText from '../../../../../data/curriculum/01_academy_missions.json?raw';
import { compareArchitectures, systolicMatmul } from '../../../../../packages/chip-engine/src/index.mjs';
import { SILICON_TAPEOUT_CELLS, generateSiliconTapeout } from '../../../../../packages/chip-engine/src/siliconTapeout.mjs';
import { REFERENCE, verifyReferenceIntegrity } from '../../data/reference.js';
import type { LabState } from '../../state/store.js';
import {
  BUNDLE_MAX_BYTES, buildEvidenceDossier, buildExperimentBundle, importExperimentBundle,
  replayExperimentBundle, requestFromWorkbench, serializeExperimentBundle, sha256BundleText,
} from '../../state/experimentBundle.js';
import {
  buildDeterministicEplabArchive,
  diffEplabArchives,
  verifyAndImportEplabArchive,
} from '../../state/project.js';

type Bundle = Awaited<ReturnType<typeof importExperimentBundle>>;
type BundleView = {
  bundle: Bundle;
  status: 'exported' | 'imported' | 'replayed';
};

async function loadRuntime() {
  const [integrity, quantum, thresholds, forensics, curriculumHash] = await Promise.all([
    verifyReferenceIntegrity(),
    import('../../../../../packages/quantum-engine/src/index.mjs'),
    import('../../../../../packages/physics-engine/src/thresholds.mjs'),
    import('../../../../../packages/physics-engine/src/forensics.mjs'),
    sha256BundleText(curriculumText),
  ]);
  const lockedCurriculum = curriculumManifest.files.find(file => file.file === '01_academy_missions.json');
  const curriculum = lockedCurriculum?.sha256 === curriculumHash
    && lockedCurriculum.size_bytes === new TextEncoder().encode(curriculumText).byteLength
    ? { sha256: curriculumHash, document: JSON.parse(curriculumText) } : undefined;
  const documents = {
    '02_semiconductor_pdk_silicon.json': REFERENCE.semiconductor,
    '04_quantum_hardware_modalities.json': REFERENCE.quantum,
    '05_chip_architecture_benchmarks.json': REFERENCE.architecture,
    '06_failure_physics_thresholds.json': REFERENCE.failures,
    '07_soc_interposer_memory_baselines.json': REFERENCE.socMemory,
  };
  const references = Object.fromEntries(integrity.details
    .filter(entry => entry.ok && Object.hasOwn(documents, entry.file))
    .map(entry => [entry.file, { sha256: entry.actual, document: documents[entry.file as keyof typeof documents] }]));
  return { schema, references, curriculum, engines: {
    TransmonDevice: quantum.TransmonDevice, spsa: quantum.spsa, nelderMead: quantum.nelderMead,
    compareArchitectures, systolicMatmul,
    evaluateThresholds: thresholds.evaluateThresholds, buildForensicReport: forensics.buildForensicReport,
  } };
}

let runtime: ReturnType<typeof loadRuntime> | undefined;

function runtimeForBundle() {
  runtime ??= loadRuntime().catch(error => { runtime = undefined; throw error; });
  return runtime;
}

const button: React.CSSProperties = {
  background: '#212a36', border: '1px solid #435267', color: '#eceff4',
  cursor: 'pointer', padding: '5px 9px', borderRadius: 7, fontSize: 12, whiteSpace: 'nowrap',
};
const card: React.CSSProperties = {
  color: '#eceff4', background: '#14171c', border: '1px solid #435267',
  borderRadius: 10, width: 'min(490px, 88vw)', padding: 18, fontFamily: 'inherit',
};

type TapeoutResult = Awaited<ReturnType<typeof generateSiliconTapeout>>;

function downloadRawFile(data: Uint8Array | string, mime: string, filename: string): void {
  const part: BlobPart = typeof data === 'string' ? data : new Uint8Array(data);
  const url = URL.createObjectURL(new Blob([part], { type: mime }));
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

function downloadBundle(bundle: Bundle): void {
  const url = URL.createObjectURL(new Blob([serializeExperimentBundle(bundle)], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = 'eplab-' + bundle.domain + '-' + bundle.seed + '.json';
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

const WORKSPACE_LABEL: Record<LabState['workspace'], string | null> = {
  quantum: 'Quantum Co-Inventor', silicon: 'Silicon Forensics', logic: null, soc: 'SoC Architecture', board: null, multiphysics: null, library: null,
};

export function BundleExporter({ state, compact = false }: { state: LabState; compact?: boolean }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const running = useRef(false);
  const [busy, setBusy] = useState(false);
  const [view, setView] = useState<BundleView | null>(null);
  const [error, setError] = useState('');
  const [tapeoutCell, setTapeoutCell] = useState<string>('sky130_inv1');
  const [tapeout, setTapeout] = useState<TapeoutResult | null>(null);
  const archiveInput = useRef<HTMLInputElement>(null);
  const [baselineArchive, setBaselineArchive] = useState<Record<string, unknown> | null>(null);
  const [archiveDigest, setArchiveDigest] = useState<string | null>(null);
  const [dossierDigest, setDossierDigest] = useState<string | null>(null);
  const [diffSummary, setDiffSummary] = useState<string | null>(null);

  const buildCurrentArchive = async () => {
    const studio =
      state.workspace === 'logic' || state.workspace === 'soc' || state.workspace === 'board' || state.workspace === 'quantum'
        ? state.workspace
        : 'silicon';
    const scratch = state.scratchpad?.[studio] ?? { components: state.sandboxComponents, wires: [] };
    return buildDeterministicEplabArchive({
      name: `${studio}-design.eplab`,
      studio,
      schematics: { components: scratch.components ?? [], wires: scratch.wires ?? [], nets: [] },
      layouts: {
        footprints: Array.isArray((state.board?.pcbAssembly as { footprints?: unknown[] } | undefined)?.footprints)
          ? (state.board.pcbAssembly as { footprints: unknown[] }).footprints
          : [],
        segments: Array.isArray((state.board?.pcbAssembly as { board?: { segments?: unknown[] } } | undefined)?.board?.segments)
          ? (state.board.pcbAssembly as { board: { segments: unknown[] } }).board.segments
          : [],
        polygons: [],
      },
      equations: { vddSlider: state.vddSlider, drivePowerMW: state.drivePowerMW },
      solverOptions: { workspace: state.workspace, radix: state.soc.radix, arch: state.soc.arch },
      prngSeed: 2026,
      physicsBuildSuccess: null,
      simulationReceipts: [],
    });
  };

  async function exportEplabArchive() {
    setError('');
    try {
      const built = await buildCurrentArchive();
      setBaselineArchive(built.archive);
      setArchiveDigest(built.archiveSha256);
      setDiffSummary(null);
      downloadRawFile(built.jsonText, 'application/json;charset=utf-8', String(built.archive.name));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function exportDossier() {
    setError('');
    try {
      const built = await buildCurrentArchive();
      const payloadHash = await sha256BundleText(built.jsonText);
      const res = await buildEvidenceDossier({
        archive: built.archive,
        simulationReceipts: [
          {
            id: `${built.archive.studio}-snapshot`,
            studio: String(built.archive.studio),
            payloadHash,
            resultHash: built.archiveSha256,
          },
        ],
        notes: 'Exported from BundleExporter (TODO V3-014)',
      });
      setDossierDigest(res.dossierSha256);
      downloadRawFile(res.jsonText, 'application/json;charset=utf-8', `${built.archive.studio}-dossier.json`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function importAndDiffArchive(file: File) {
    setError('');
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const verified = await verifyAndImportEplabArchive(bytes);
      const cur = await buildCurrentArchive();
      const delta = diffEplabArchives(verified.archive, cur.archive);
      setBaselineArchive(verified.archive);
      setArchiveDigest(verified.archiveSha256);
      setDiffSummary(
        `Verified .eplab (${verified.archiveSha256.slice(0, 12)}…) · Structural diff vs current: ` +
        `${delta.summary.totalChanges} changes (comp:+${delta.components.added.length}/-${delta.components.removed.length}/~${delta.components.modified.length}, ` +
        `params:~${delta.parameters.modified.length}, layout:+${delta.layoutDeltas.added.length}/~${delta.layoutDeltas.modified.length})`
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function diffAgainstBaseline() {
    if (!baselineArchive) return;
    setError('');
    try {
      const cur = await buildCurrentArchive();
      const delta = diffEplabArchives(baselineArchive, cur.archive);
      setDiffSummary(
        `Diff vs baseline: ${delta.summary.totalChanges} changes · identical=${String(delta.summary.identical)}`
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }
  const source = WORKSPACE_LABEL[state.workspace];

  async function perform(action: () => Promise<BundleView>) {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setError('');
    setView(null);
    try {
      setView(await action());
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      running.current = false;
      setBusy(false);
    }
  }

  function exportCurrent() {
    void perform(async () => {
      const config = await runtimeForBundle();
      const { request, observed } = requestFromWorkbench(state, config);
      const bundle = await buildExperimentBundle(request, config, observed);
      downloadBundle(bundle);
      return { bundle, status: 'exported' };
    });
  }

  function importFile(file: File) {
    void perform(async () => {
      if (file.size > BUNDLE_MAX_BYTES) throw new Error('Experiment bundle exceeds the 512 KiB import limit');
      const bytes = new Uint8Array(await file.arrayBuffer());
      return { bundle: await importExperimentBundle(bytes, await runtimeForBundle()), status: 'imported' };
    });
  }

  function replayCurrent(bundle: Bundle) {
    void perform(async () => ({
      bundle: await replayExperimentBundle(bundle, await runtimeForBundle()),
      status: 'replayed',
    }));
  }

  async function exportSiliconTapeout() {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setError('');
    try {
      const res = await generateSiliconTapeout(tapeoutCell);
      setTapeout(res);
      downloadRawFile(res.gdsiiBytes, 'application/octet-stream', res.filenameGds);
      downloadRawFile(res.spiceNetlist, 'text/plain;charset=utf-8', res.filenameSpice);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      running.current = false;
      setBusy(false);
    }
  }

  return (
    <div style={compact ? { position: 'absolute', bottom: 31, right: 10, zIndex: 110 } : { marginLeft: 'auto', marginRight: 8 }}>
      <button type="button" style={button} onClick={() => dialog.current?.showModal()}>Experiment bundles</button>
      <dialog ref={dialog} style={card} aria-label="Experiment bundles" onKeyDown={event => event.stopPropagation()}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
          <strong>Experiment bundles</strong>
          <button type="button" style={button} aria-label="Close experiment bundles" onClick={() => dialog.current?.close()}>×</button>
        </div>
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 14 }}>
          {source && <button type="button" style={button} disabled={busy} onClick={exportCurrent}>Export {source}</button>}
          <button type="button" style={button} disabled={busy} onClick={() => fileInput.current?.click()}>Import bundle</button>
          <input type="file" accept=".json,application/json" ref={fileInput} hidden aria-label="Bundle JSON file"
            onChange={event => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = '';
              if (file) importFile(file);
            }} />
        </div>
        {busy && <p role="status" aria-label="Bundle status">Verifying experiment bundle…</p>}
        {error && <p role="alert" style={{ color: '#ffab95', overflowWrap: 'anywhere' }}>{error}</p>}
        {view && (
          <div style={{ marginTop: 12, display: 'grid', gap: 7, fontSize: 12 }}>
            <div role="status" aria-label="Bundle status">
              {view.status === 'imported' && 'SHA-256 seal verified. Ready to replay.'}
              {view.status === 'exported' && 'Experiment bundle exported.'}
              {view.status === 'replayed' && 'Replay matched the original metrics and SHA-256 seal.'}
            </div>
            <div>{view.bundle.badge}</div>
            <code aria-label="Bundle SHA-256" style={{ overflowWrap: 'anywhere' }}>{view.bundle.sha256}</code>
            {view.status !== 'imported' && (
              <div>
                <div>{view.bundle.metrics.score}</div>
                {view.bundle.academyEvidence && <div>Academy evidence · {view.bundle.academyEvidence.missionId}</div>}
                <output aria-label="Experiment scores">{view.bundle.initialFidelity} → {view.bundle.optimizedFidelity}</output>
              </div>
            )}
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              {view.status === 'imported'
                ? <button type="button" style={button} onClick={() => replayCurrent(view.bundle)}>Replay bundle</button>
                : <button type="button" style={button} onClick={() => downloadBundle(view.bundle)}>Download bundle JSON</button>}
            </div>
          </div>
        )}
        {state.workspace === 'silicon' && (
          <div style={{ marginTop: 14, paddingTop: 12, borderTop: '1px solid #2b3544', display: 'grid', gap: 8, fontSize: 12 }}>
            <strong>SKY130A Silicon Tape-Out (.gds + .spice)</strong>
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
              <select
                aria-label="SKY130A Tape-Out Cell"
                value={tapeoutCell}
                onChange={event => setTapeoutCell(event.target.value)}
                style={{ ...button, padding: '5px 8px' }}
              >
                {SILICON_TAPEOUT_CELLS.map(cell => (
                  <option key={cell.id} value={cell.id}>{cell.label}</option>
                ))}
              </select>
              <button type="button" style={button} disabled={busy} onClick={() => void exportSiliconTapeout()}>
                Export .gds + .spice
              </button>
            </div>
            {tapeout && (
              <div style={{ display: 'grid', gap: 4, color: '#b7f5cf' }}>
                <div>Signoff PASS · DRC Clean · LVS Clean ({tapeout.deviceCount} devices) · {tapeout.gdsiiBytes.byteLength} B GDSII</div>
                <code style={{ color: '#9fb2c9', overflowWrap: 'anywhere' }}>GDS SHA-256: {tapeout.gdsiiSha256}</code>
                <code style={{ color: '#9fb2c9', overflowWrap: 'anywhere' }}>SPICE SHA-256: {tapeout.spiceSha256}</code>
              </div>
            )}
          </div>
        )}
        <div
          data-testid="v3-014-archive-dossier-section"
          style={{ marginTop: 14, paddingTop: 12, borderTop: '1px solid #2b3544', display: 'grid', gap: 8, fontSize: 12 }}
        >
          <strong>Deterministic .eplab Archive, Structural Diff &amp; Evidence Dossier</strong>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <button data-testid="v3-014-export-archive-btn" type="button" style={button} disabled={busy} onClick={() => void exportEplabArchive()}>
              Export .eplab Archive
            </button>
            <button data-testid="v3-014-export-dossier-btn" type="button" style={button} disabled={busy} onClick={() => void exportDossier()}>
              Export Evidence Dossier
            </button>
            <button data-testid="v3-014-import-diff-btn" type="button" style={button} disabled={busy} onClick={() => archiveInput.current?.click()}>
              Verify &amp; Diff .eplab
            </button>
            {baselineArchive && (
              <button data-testid="v3-014-diff-baseline-btn" type="button" style={button} disabled={busy} onClick={() => void diffAgainstBaseline()}>
                Diff vs Baseline
              </button>
            )}
            <input
              ref={archiveInput}
              type="file"
              accept=".eplab,.json,application/json"
              hidden
              aria-label="Deterministic .eplab archive file"
              onChange={(event) => {
                const file = event.currentTarget.files?.[0];
                event.currentTarget.value = '';
                if (file) void importAndDiffArchive(file);
              }}
            />
          </div>
          {archiveDigest && (
            <code data-testid="v3-014-archive-sha" style={{ color: '#9fb2c9', overflowWrap: 'anywhere' }}>
              .eplab SHA-256: {archiveDigest}
            </code>
          )}
          {dossierDigest && (
            <code data-testid="v3-014-dossier-sha" style={{ color: '#86efac', overflowWrap: 'anywhere' }}>
              Dossier SHA-256: {dossierDigest}
            </code>
          )}
          {diffSummary && (
            <div data-testid="v3-014-diff-summary" style={{ color: '#bae6fd' }}>
              {diffSummary}
            </div>
          )}
        </div>
      </dialog>
    </div>
  );
}
