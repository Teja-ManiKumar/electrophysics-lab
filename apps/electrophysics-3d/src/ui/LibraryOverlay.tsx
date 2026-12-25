import React, { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { REFERENCE, verifyReferenceIntegrity, type IntegrityResult } from '../data/reference.js';
import { buildVerifiedSpecCatalog, type SpecCategory, type SpecCatalogEntry } from '../bays/bay5Library.js';
import { store } from '../state/store.js';

const CATEGORIES: Array<{ id: SpecCategory; label: string }> = [
  { id: 'all', label: 'All' },
  { id: 'constants', label: 'Constants' },
  { id: 'materials-pdk', label: 'Materials & PDK' },
  { id: 'multiradix-cells', label: 'Multi-Radix & Cells' },
  { id: 'quantum', label: 'Quantum' },
  { id: 'architecture', label: 'SoC & Arch' },
  { id: 'failures', label: 'Failure Physics' },
];

const DATASETS_BY_FILE: Record<string, unknown> = {
  '01_fundamental_constants.json': REFERENCE.constants,
  '02_semiconductor_pdk_silicon.json': REFERENCE.semiconductor,
  '03_multiradix_logic_baselines.json': REFERENCE.multiradix,
  '04_quantum_hardware_modalities.json': REFERENCE.quantum,
  '05_chip_architecture_benchmarks.json': REFERENCE.architecture,
  '06_failure_physics_thresholds.json': REFERENCE.failures,
  '07_soc_interposer_memory_baselines.json': REFERENCE.socMemory,
  '08_standard_and_multiradix_cells.json': REFERENCE.cells,
  '09_embedded_sensors_actuators.json': REFERENCE.sensors,
  '10_foundry_device_families.json': REFERENCE.foundryFamilies,
};

// Persist browser state across workspace switches (WP-7.5 failure-mode guard).
const persistedBrowserState: {
  query: string;
  category: SpecCategory;
  selectedId: string | null;
} = {
  query: '',
  category: 'all',
  selectedId: null,
};

let cachedIntegrityPromise: Promise<IntegrityResult> | null = null;
function getIntegrityDetails(): Promise<IntegrityResult> {
  if (!cachedIntegrityPromise) cachedIntegrityPromise = verifyReferenceIntegrity();
  return cachedIntegrityPromise;
}

const getStore = () => store.get();
const subscribeStore = (fn: () => void) => store.subscribe(fn);

interface LibraryOverlayProps {
  onClose: () => void;
  mode?: 'workspace' | 'modal';
}

export function LibraryOverlay({ onClose, mode = 'modal' }: LibraryOverlayProps): React.ReactElement {
  const integritySummary = useSyncExternalStore(subscribeStore, getStore).integrity;
  const [integrityDetails, setIntegrityDetails] = useState<IntegrityResult | null>(null);
  const [query, setQuery] = useState(persistedBrowserState.query);
  const [category, setCategory] = useState<SpecCategory>(persistedBrowserState.category);
  const [selectedId, setSelectedId] = useState<string | null>(persistedBrowserState.selectedId);
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let alive = true;
    void getIntegrityDetails().then((res) => {
      if (alive) setIntegrityDetails(res);
    });
    return () => { alive = false; };
  }, []);

  useEffect(() => {
    persistedBrowserState.query = query;
    persistedBrowserState.category = category;
    persistedBrowserState.selectedId = selectedId;
  }, [query, category, selectedId]);

  const catalog = useMemo(() => {
    if (!integrityDetails) {
      return { entries: [] as SpecCatalogEntry[], flagged: [], verifiedCount: 0, totalCount: REFERENCE.manifest.files.length, allVerified: false };
    }
    return buildVerifiedSpecCatalog(DATASETS_BY_FILE, REFERENCE.manifest, integrityDetails);
  }, [integrityDetails]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return catalog.entries.filter((e) => {
      if (category !== 'all' && e.category !== category) return false;
      if (!q) return true;
      return (
        e.path.toLowerCase().includes(q) ||
        e.valueText.toLowerCase().includes(q) ||
        e.unit.toLowerCase().includes(q) ||
        e.sourceId.toLowerCase().includes(q) ||
        e.title.toLowerCase().includes(q) ||
        e.citation.toLowerCase().includes(q) ||
        e.note.toLowerCase().includes(q)
      );
    });
  }, [catalog.entries, category, query]);

  const selectedEntry = useMemo(() => {
    if (filtered.length === 0) return null;
    return filtered.find((e) => e.id === selectedId) ?? filtered[0];
  }, [filtered, selectedId]);

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      if (filtered.length === 0) return;
      e.preventDefault();
      const idx = selectedEntry ? filtered.findIndex((x) => x.id === selectedEntry.id) : 0;
      const nextIdx =
        e.key === 'ArrowDown'
          ? Math.min(filtered.length - 1, idx + 1)
          : Math.max(0, idx - 1);
      setSelectedId(filtered[nextIdx].id);
    } else if (e.key === 'Enter' && selectedEntry) {
      setSelectedId(selectedEntry.id);
    } else if (e.key === 'Escape') {
      if (mode === 'modal') onClose();
      else if (query) setQuery('');
    }
  };

  const containerStyle: React.CSSProperties =
    mode === 'workspace'
      ? {
          position: 'absolute',
          inset: 0,
          background: '#141518',
          zIndex: 85,
          padding: 18,
          boxSizing: 'border-box',
          display: 'flex',
          flexDirection: 'column',
          outline: 'none',
        }
      : {
          position: 'absolute',
          top: 40,
          left: 0,
          bottom: 30,
          width: Math.min(920, typeof window !== 'undefined' ? window.innerWidth - 40 : 920),
          background: '#141518',
          borderRight: '1px solid #3a4250',
          zIndex: 140,
          padding: 18,
          boxSizing: 'border-box',
          display: 'flex',
          flexDirection: 'column',
          outline: 'none',
        };

  return (
    <section
      data-testid="reference-spec-browser"
      aria-label="Engineering Specification Browser"
      onKeyDown={handleKeyDown}
      style={containerStyle}
    >
      {/* Header & SHA-256 verification status */}
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 12, marginBottom: 10 }}>
        <div>
          <h2 style={{ color: '#eceff4', fontSize: 16, margin: 0 }}>
            Engineering Specification Browser
          </h2>
          <div
            data-testid="spec-browser-integrity"
            style={{
              marginTop: 4,
              fontSize: 12,
              fontFamily: 'monospace',
              color: catalog.allVerified && integritySummary.allVerified ? '#8ef0b2' : '#f07a4f',
            }}
          >
            {integrityDetails
              ? `SHA-256 ${catalog.verifiedCount}/${catalog.totalCount} ${catalog.allVerified ? '✓' : '✗ INTEGRITY FAILURE'}`
              : 'Verifying SHA-256 vault…'}{' '}
            · provenance verified_offline_standard · manifest {REFERENCE.manifest.generatedAt.slice(0, 10)}
          </div>
        </div>
        {mode === 'modal' && (
          <button
            type="button"
            aria-label="Close specification browser"
            onClick={onClose}
            style={{ background: 'none', border: '1px solid rgba(255,255,255,0.1)', borderRadius: 4, color: '#eceff4', cursor: 'pointer', padding: '4px 10px', fontSize: 14 }}
          >
            ✕
          </button>
        )}
      </div>

      {/* Tamper / malformed warning banner */}
      {catalog.flagged.length > 0 && (
        <div
          role="alert"
          data-testid="spec-tamper-alert"
          style={{
            background: 'rgba(179, 32, 32, 0.2)',
            border: '1px solid #f07a4f',
            borderRadius: 4,
            padding: '8px 12px',
            marginBottom: 10,
            color: '#ffb4a0',
            fontSize: 12,
            fontFamily: 'monospace',
          }}
        >
          Flagged vault datasets (values withheld):{' '}
          {catalog.flagged.map((f) => `${f.file} (${f.reason})`).join('; ')}
        </div>
      )}

      {/* Category tabs & search input */}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginBottom: 10 }} role="tablist" aria-label="Specification categories">
        {CATEGORIES.map((c) => (
          <button
            key={c.id}
            type="button"
            role="tab"
            aria-selected={category === c.id}
            data-testid={`spec-cat-${c.id}`}
            onClick={() => setCategory(c.id)}
            style={{
              background: category === c.id ? '#2563eb' : '#1f2128',
              color: '#eceff4',
              border: '1px solid rgba(255,255,255,0.1)',
              borderRadius: 4,
              padding: '4px 10px',
              fontSize: 12,
              cursor: 'pointer',
              fontWeight: category === c.id ? 600 : 400,
            }}
          >
            {c.label}
          </button>
        ))}
      </div>

      <input
        ref={searchRef}
        type="search"
        role="searchbox"
        aria-label="Search engineering specifications"
        data-testid="spec-search-input"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Search constants, PDK parameters, failure thresholds, citations… (e.g. 1.95, 1085, planck, cryo)"
        style={{
          background: '#101114',
          border: '1px solid rgba(255,255,255,0.1)',
          borderRadius: 4,
          color: '#eceff4',
          padding: '8px 12px',
          fontSize: 13,
          marginBottom: 12,
          outline: 'none',
        }}
      />

      {/* Master-detail split view */}
      <div style={{ flex: 1, minHeight: 0, display: 'grid', gridTemplateColumns: 'minmax(320px, 1.2fr) minmax(300px, 1fr)', gap: 14 }}>
        <div
          role="listbox"
          aria-label="Verified specification entries"
          data-testid="spec-results-list"
          style={{ overflowY: 'auto', paddingRight: 4 }}
        >
          {filtered.length === 0 && (
            <div style={{ color: '#8fa0b4', fontSize: 13, padding: 10 }}>
              No verified entries match “{query}”.
            </div>
          )}
          {filtered.slice(0, 200).map((e) => {
            const active = selectedEntry?.id === e.id;
            return (
              <button
                key={e.id}
                type="button"
                role="option"
                aria-selected={active}
                data-testid={`spec-row-${e.id}`}
                onClick={() => setSelectedId(e.id)}
                style={{
                  width: '100%',
                  textAlign: 'left',
                  padding: '8px 10px',
                  marginBottom: 6,
                  background: active ? 'rgba(37, 99, 235, 0.22)' : '#191a1f',
                  borderRadius: 4,
                  border: active ? '1px solid #3b82f6' : '1px solid rgba(255,255,255,0.08)',
                  cursor: 'pointer',
                  display: 'block',
                }}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between', gap: 8 }}>
                  <span style={{ color: '#9fb4cc', fontSize: 11, fontFamily: 'monospace' }}>{e.path}</span>
                  <span style={{ color: '#6f8aa8', fontSize: 10.5 }}>{e.sourceId}</span>
                </div>
                <div style={{ color: '#eceff4', fontSize: 13.5, marginTop: 3, fontFamily: 'monospace', wordBreak: 'break-word' }}>
                  {e.valueText}
                  {e.unit && <span style={{ color: '#6fd0ff' }}> {e.unit}</span>}
                </div>
              </button>
            );
          })}
        </div>

        {/* Citation & Provenance Inspector */}
        <div
          data-testid="spec-detail-pane"
          style={{
            background: 'rgba(22, 28, 37, 0.92)',
            border: '1px solid rgba(255,255,255,0.1)',
            borderRadius: 10,
            padding: 14,
            overflowY: 'auto',
          }}
        >
          {selectedEntry ? (
            <>
              <div style={{ color: '#6fd0ff', fontSize: 11, fontFamily: 'monospace', marginBottom: 4 }}>
                {selectedEntry.title}
              </div>
              <div style={{ color: '#eceff4', fontSize: 14, fontFamily: 'monospace', fontWeight: 700, wordBreak: 'break-word' }}>
                {selectedEntry.path}
              </div>
              <div style={{ marginTop: 12, padding: '10px 12px', background: '#101114', borderRadius: 4, border: '1px solid #2a3646' }}>
                <div style={{ color: '#8fa0b4', fontSize: 10.5, fontFamily: 'monospace' }}>VERIFIED VALUE</div>
                <div style={{ color: '#8ef0b2', fontSize: 18, fontFamily: 'monospace', fontWeight: 700, marginTop: 4 }}>
                  <span data-testid="spec-detail-value">{selectedEntry.valueText}</span>
                  {selectedEntry.unit && (
                    <span data-testid="spec-detail-unit" style={{ color: '#6fd0ff', fontSize: 14 }}>
                      {' '}{selectedEntry.unit}
                    </span>
                  )}
                </div>
              </div>
              {selectedEntry.note && (
                <div style={{ marginTop: 10, color: '#cbd5e1', fontSize: 12, lineHeight: 1.5 }}>
                  {selectedEntry.note}
                </div>
              )}
              <div style={{ marginTop: 14, borderTop: '1px solid #2a3646', paddingTop: 10, fontSize: 11.5, lineHeight: 1.65, fontFamily: 'monospace', color: '#aeb9c8' }}>
                <div>
                  <strong style={{ color: '#eceff4' }}>Source ID:</strong>{' '}
                  <span data-testid="spec-detail-source-id">{selectedEntry.sourceId}</span>
                </div>
                <div>
                  <strong style={{ color: '#eceff4' }}>File:</strong> {selectedEntry.file}
                </div>
                <div>
                  <strong style={{ color: '#eceff4' }}>Citation:</strong>{' '}
                  <span data-testid="spec-detail-citation">{selectedEntry.citation}</span>
                </div>
                <div style={{ wordBreak: 'break-all' }}>
                  <strong style={{ color: '#eceff4' }}>Reference URL:</strong> {selectedEntry.sourceUrl}
                </div>
                <div>
                  <strong style={{ color: '#eceff4' }}>License:</strong> {selectedEntry.license}
                </div>
                <div>
                  <strong style={{ color: '#eceff4' }}>Provenance:</strong> {selectedEntry.provenanceStatus}
                </div>
                <div style={{ wordBreak: 'break-all' }}>
                  <strong style={{ color: '#eceff4' }}>SHA-256:</strong>{' '}
                  <span data-testid="spec-detail-sha256">{selectedEntry.sha256}</span>
                </div>
              </div>
            </>
          ) : (
            <div style={{ color: '#8fa0b4', fontSize: 12.5 }}>Select a specification row to inspect its verified citation and SHA-256 digest.</div>
          )}
        </div>
      </div>

      <div style={{ color: '#6f8aa8', fontSize: 11, marginTop: 8, fontFamily: 'monospace' }}>
        {filtered.length} of {catalog.entries.length} verified entries · Up/Down arrows navigate · offline vault (zero network requests)
      </div>
    </section>
  );
}
