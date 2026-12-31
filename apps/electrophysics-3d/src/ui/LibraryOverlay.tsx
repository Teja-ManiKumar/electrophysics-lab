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
          background: 'var(--ep-bg-void)',
          zIndex: 85,
          padding: '20px 24px 16px',
          boxSizing: 'border-box',
          display: 'flex',
          flexDirection: 'column',
          outline: 'none',
          fontFamily: 'var(--ep-font-sans)',
        }
      : {
          position: 'absolute',
          top: 68,
          left: 0,
          bottom: 30,
          width: Math.min(920, typeof window !== 'undefined' ? window.innerWidth - 40 : 920),
          background: 'var(--ep-bg-void)',
          borderRight: '1px solid var(--ep-border-strong)',
          zIndex: 140,
          padding: '20px 22px 16px',
          boxSizing: 'border-box',
          display: 'flex',
          flexDirection: 'column',
          outline: 'none',
          fontFamily: 'var(--ep-font-sans)',
          boxShadow: '12px 0 36px rgba(0, 0, 0, 0.55)',
        };

  return (
    <section
      data-testid="reference-spec-browser"
      aria-label="Engineering Specification Browser"
      onKeyDown={handleKeyDown}
      style={containerStyle}
    >
      {/* Header & SHA-256 verification status */}
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start', gap: 12, marginBottom: 14 }}>
        <div>
          <h2 style={{ color: 'var(--ep-text-primary)', fontSize: 18, fontWeight: 600, letterSpacing: '-0.015em', margin: 0 }}>
            Engineering Specification Browser
          </h2>
          <div
            data-testid="spec-browser-integrity"
            style={{
              marginTop: 5,
              fontSize: 12,
              color: 'var(--ep-text-secondary)',
              display: 'flex',
              alignItems: 'center',
              flexWrap: 'wrap',
              gap: 8,
            }}
          >
            <span
              className="ep-mono-num"
              style={{
                color: catalog.allVerified && integritySummary.allVerified ? 'var(--ep-ok)' : 'var(--ep-err)',
                fontWeight: 600,
              }}
            >
              {integrityDetails
                ? `SHA-256 ${catalog.verifiedCount}/${catalog.totalCount} ${catalog.allVerified ? '✓' : '✗ INTEGRITY FAILURE'}`
                : 'Verifying SHA-256 vault…'}
            </span>
            <span style={{ color: 'var(--ep-text-muted)' }}>·</span>
            <span>provenance verified_offline_standard</span>
            <span style={{ color: 'var(--ep-text-muted)' }}>·</span>
            <span className="ep-mono-num">manifest {REFERENCE.manifest.generatedAt.slice(0, 10)}</span>
          </div>
        </div>
        {mode === 'modal' && (
          <button
            type="button"
            aria-label="Close specification browser"
            onClick={onClose}
            style={{
              background: 'var(--ep-bg-elevated)',
              border: '1px solid var(--ep-border-strong)',
              borderRadius: 'var(--ep-radius-sm)',
              color: 'var(--ep-text-primary)',
              cursor: 'pointer',
              padding: '4px 10px',
              fontSize: 13,
            }}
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
          className="ep-envelope-banner"
          style={{
            background: 'var(--ep-err-soft)',
            border: '1px solid var(--ep-err-border)',
            marginBottom: 12,
            color: 'var(--ep-err)',
            fontSize: 11.5,
          }}
        >
          Flagged vault datasets (values withheld):{' '}
          {catalog.flagged.map((f) => `${f.file} (${f.reason})`).join('; ')}
        </div>
      )}

      {/* Category tabs & search input */}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginBottom: 10 }} role="tablist" aria-label="Specification categories">
        {CATEGORIES.map((c) => {
          const active = category === c.id;
          return (
            <button
              key={c.id}
              type="button"
              role="tab"
              aria-selected={active}
              data-testid={`spec-cat-${c.id}`}
              onClick={() => setCategory(c.id)}
              style={{
                background: active ? 'var(--ep-accent-soft)' : 'var(--ep-bg-panel)',
                color: active ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
                border: active ? '1px solid var(--ep-accent-border)' : '1px solid var(--ep-border-hairline)',
                borderRadius: 'var(--ep-radius-sm)',
                padding: '5px 11px',
                fontSize: 12,
                cursor: 'pointer',
                fontWeight: active ? 600 : 500,
              }}
            >
              {c.label}
            </button>
          );
        })}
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
          background: 'var(--ep-bg-input)',
          border: '1px solid var(--ep-border-strong)',
          borderRadius: 'var(--ep-radius-md)',
          color: 'var(--ep-text-primary)',
          padding: '8px 12px',
          fontSize: 12.5,
          fontFamily: 'var(--ep-font-sans)',
          marginBottom: 14,
          outline: 'none',
        }}
      />

      {/* Master-detail split view */}
      <div style={{ flex: 1, minHeight: 0, display: 'grid', gridTemplateColumns: 'minmax(320px, 1.2fr) minmax(300px, 1fr)', gap: 16 }}>
        <div
          role="listbox"
          aria-label="Verified specification entries"
          data-testid="spec-results-list"
          className="ep-scroll"
          style={{ overflowY: 'auto', paddingRight: 6 }}
        >
          {filtered.length === 0 && (
            <div style={{ color: 'var(--ep-text-secondary)', fontSize: 12.5, padding: 12 }}>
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
                  padding: '9px 11px',
                  marginBottom: 6,
                  background: active ? 'var(--ep-accent-soft)' : 'var(--ep-bg-panel)',
                  borderRadius: 'var(--ep-radius-md)',
                  border: active ? '1px solid var(--ep-accent-border)' : '1px solid var(--ep-border-hairline)',
                  cursor: 'pointer',
                  display: 'block',
                }}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                  <span className="ep-mono-num" style={{ color: active ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)', fontSize: 11 }}>{e.path}</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>{e.sourceId}</span>
                </div>
                <div className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 13, fontWeight: 500, marginTop: 4, wordBreak: 'break-word' }}>
                  {e.valueText}
                  {e.unit && <span style={{ color: 'var(--ep-accent)' }}> {e.unit}</span>}
                </div>
              </button>
            );
          })}
        </div>

        {/* Citation & Provenance Inspector */}
        <div
          data-testid="spec-detail-pane"
          className="ep-scroll"
          style={{
            background: 'var(--ep-bg-panel)',
            border: '1px solid var(--ep-border-hairline)',
            borderRadius: 'var(--ep-radius-lg)',
            padding: 16,
            overflowY: 'auto',
          }}
        >
          {selectedEntry ? (
            <>
              <div style={{ color: 'var(--ep-accent)', fontSize: 11, fontWeight: 600, letterSpacing: '0.04em', textTransform: 'uppercase', marginBottom: 4 }}>
                {selectedEntry.title}
              </div>
              <div className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 13.5, fontWeight: 600, wordBreak: 'break-word' }}>
                {selectedEntry.path}
              </div>
              <div
                style={{
                  marginTop: 12,
                  padding: '11px 13px',
                  background: 'var(--ep-bg-elevated)',
                  borderRadius: 'var(--ep-radius-md)',
                  border: '1px solid var(--ep-border-hairline)',
                }}
              >
                <div style={{ color: 'var(--ep-text-muted)', fontSize: 10, fontWeight: 600, letterSpacing: '0.06em', textTransform: 'uppercase' }}>
                  Verified Value
                </div>
                <div className="ep-mono-num" style={{ color: 'var(--ep-ok)', fontSize: 19, fontWeight: 700, marginTop: 4 }}>
                  <span data-testid="spec-detail-value">{selectedEntry.valueText}</span>
                  {selectedEntry.unit && (
                    <span data-testid="spec-detail-unit" style={{ color: 'var(--ep-accent)', fontSize: 14, fontWeight: 600 }}>
                      {' '}{selectedEntry.unit}
                    </span>
                  )}
                </div>
              </div>
              {selectedEntry.note && (
                <div style={{ marginTop: 12, color: 'var(--ep-text-secondary)', fontSize: 12.5, lineHeight: 1.55 }}>
                  {selectedEntry.note}
                </div>
              )}
              <div
                style={{
                  marginTop: 14,
                  borderTop: '1px solid var(--ep-border-hairline)',
                  paddingTop: 12,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 6,
                  fontSize: 12,
                  lineHeight: 1.5,
                  color: 'var(--ep-text-secondary)',
                }}
              >
                <div>
                  <strong style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>Source ID:</strong>{' '}
                  <span className="ep-mono-num" data-testid="spec-detail-source-id">{selectedEntry.sourceId}</span>
                </div>
                <div>
                  <strong style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>File:</strong>{' '}
                  <span className="ep-mono-num">{selectedEntry.file}</span>
                </div>
                <div>
                  <strong style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>Citation:</strong>{' '}
                  <span data-testid="spec-detail-citation">{selectedEntry.citation}</span>
                </div>
                <div style={{ wordBreak: 'break-all' }}>
                  <strong style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>Reference URL:</strong>{' '}
                  <span className="ep-mono-num" style={{ fontSize: 11 }}>{selectedEntry.sourceUrl}</span>
                </div>
                <div>
                  <strong style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>License:</strong> {selectedEntry.license}
                </div>
                <div>
                  <strong style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>Provenance:</strong>{' '}
                  <span className="ep-mono-num" style={{ fontSize: 11 }}>{selectedEntry.provenanceStatus}</span>
                </div>
                <div style={{ wordBreak: 'break-all' }}>
                  <strong style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>SHA-256:</strong>{' '}
                  <span className="ep-mono-num" data-testid="spec-detail-sha256" style={{ fontSize: 11, color: 'var(--ep-accent-text)' }}>
                    {selectedEntry.sha256}
                  </span>
                </div>
              </div>
            </>
          ) : (
            <div style={{ color: 'var(--ep-text-secondary)', fontSize: 12.5 }}>
              Select a specification row to inspect its verified citation and SHA-256 digest.
            </div>
          )}
        </div>
      </div>

      <div style={{ color: 'var(--ep-text-muted)', fontSize: 11, marginTop: 10, display: 'flex', justifyContent: 'space-between', gap: 12 }}>
        <span>
          <span className="ep-mono-num">{filtered.length}</span> of <span className="ep-mono-num">{catalog.entries.length}</span> verified entries
        </span>
        <span>Up/Down arrows navigate · Offline vault (zero network requests)</span>
      </div>
    </section>
  );
}
