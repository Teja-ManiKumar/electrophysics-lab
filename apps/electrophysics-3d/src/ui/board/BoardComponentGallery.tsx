import React, { useState } from 'react';
import { JUMPER_COLORS } from '../../bays/board/schematicSync.js';
import { ACTIVE_PARTS_CATALOG, type ActivePartKind } from '../../bays/board/activePartsCatalog.mjs';

export type BoardPartKind = 'resistor' | 'led' | 'capacitor' | 'button' | ActivePartKind;

interface Props {
  partKind: BoardPartKind;
  partOhm: string;
  activeTool: 'select' | 'place' | 'wire' | 'probe';
  jumpColor: string;
  onPickPart: (kind: BoardPartKind) => void;
  onChangeOhm: (ohm: string) => void;
  onArmWire: (colorHex: string) => void;
  onQuickBridge: (fromHole: string, toHole: string, colorHex: string, label: string) => void;
}

const CATALOG: Array<{
  id: BoardPartKind | 'jumper';
  name: string;
  spec: string;
  tags: string;
  svg: React.ReactNode;
}> = [
  {
    id: 'resistor',
    name: 'Resistor',
    spec: 'Axial 1/4W EIA',
    tags: 'resistor ohm pullup current limit',
    svg: (
      <svg width="42" height="22" viewBox="0 0 42 22">
        <line x1="2" y1="11" x2="10" y2="11" stroke="#94a3b8" strokeWidth="2" />
        <line x1="32" y1="11" x2="40" y2="11" stroke="#94a3b8" strokeWidth="2" />
        <rect x="10" y="5" width="22" height="12" rx="3" fill="#d6b07c" />
        <rect x="14" y="5" width="2.5" height="12" fill="#8b4513" />
        <rect x="19" y="5" width="2.5" height="12" fill="#111827" />
        <rect x="24" y="5" width="2.5" height="12" fill="#dc2626" />
        <rect x="28.5" y="5" width="2" height="12" fill="#d4af37" />
      </svg>
    ),
  },
  {
    id: 'led',
    name: 'LED 5mm',
    spec: 'Vf 1.8V · 120Ω',
    tags: 'led diode light indicator',
    svg: (
      <svg width="42" height="22" viewBox="0 0 42 22">
        <line x1="16" y1="15" x2="16" y2="21" stroke="#94a3b8" strokeWidth="2" />
        <line x1="26" y1="15" x2="26" y2="21" stroke="#94a3b8" strokeWidth="2" />
        <path d="M13 15 V9 A8 8 0 0 1 29 9 V15 Z" fill="#22c55e" stroke="#86efac" strokeWidth="1.2" />
      </svg>
    ),
  },
  {
    id: 'capacitor',
    name: 'Capacitor',
    spec: 'Electrolytic',
    tags: 'capacitor cap filter rc decouple',
    svg: (
      <svg width="42" height="22" viewBox="0 0 42 22">
        <line x1="17" y1="16" x2="17" y2="21" stroke="#94a3b8" strokeWidth="2" />
        <line x1="25" y1="16" x2="25" y2="21" stroke="#94a3b8" strokeWidth="2" />
        <rect x="13" y="3" width="16" height="13" rx="2" fill="#1d4ed8" stroke="#60a5fa" strokeWidth="1" />
        <rect x="24" y="3" width="3" height="13" fill="#93c5fd" />
      </svg>
    ),
  },
  {
    id: 'button',
    name: 'Pushbutton',
    spec: 'SPST Tactile',
    tags: 'button switch tactile input',
    svg: (
      <svg width="42" height="22" viewBox="0 0 42 22">
        <rect x="11" y="7" width="20" height="12" rx="2" fill="#1e293b" stroke="#64748b" strokeWidth="1.2" />
        <circle cx="21" cy="13" r="4" fill="#ef4444" />
        <line x1="8" y1="10" x2="11" y2="10" stroke="#cbd5e1" strokeWidth="2" />
        <line x1="31" y1="10" x2="34" y2="10" stroke="#cbd5e1" strokeWidth="2" />
      </svg>
    ),
  },
  {
    id: 'jumper',
    name: 'DuPont Wire',
    spec: 'Pin-to-Pin 3D',
    tags: 'wire jumper dupont cable route uno',
    svg: (
      <svg width="42" height="22" viewBox="0 0 42 22">
        <rect x="4" y="13" width="5" height="7" fill="#11151b" />
        <rect x="33" y="13" width="5" height="7" fill="#11151b" />
        <path d="M6.5 13 Q21 -2 35.5 13" fill="none" stroke="#38bdf8" strokeWidth="2.4" />
      </svg>
    ),
  },
  ...ACTIVE_PARTS_CATALOG.map((part) => ({
    id: part.id as BoardPartKind,
    name: part.name,
    spec: part.spec,
    tags: part.tags,
    svg:
      part.category === 'semiconductor' ? (
        <svg width="42" height="22" viewBox="0 0 42 22">
          <line x1="3" y1="11" x2="14" y2="11" stroke="#94a3b8" strokeWidth="1.8" />
          <line x1="28" y1="11" x2="39" y2="11" stroke="#94a3b8" strokeWidth="1.8" />
          <polygon points="14,5 26,11 14,17" fill="#38bdf8" stroke="#bae6fd" strokeWidth="1" />
          <line x1="27" y1="5" x2="27" y2="17" stroke="#f59e0b" strokeWidth="2" />
        </svg>
      ) : part.category === 'display' ? (
        <svg width="42" height="22" viewBox="0 0 42 22">
          <rect x="7" y="3" width="28" height="16" rx="2" fill="#0f172a" stroke="#38bdf8" strokeWidth="1.2" />
          <rect x="11" y="6" width="20" height="10" rx="1" fill="#022c22" stroke="#34d399" strokeWidth="1" />
          <text x="21" y="14" textAnchor="middle" fill="#6ee7b7" fontSize="7" fontFamily="monospace">88</text>
        </svg>
      ) : (
        <svg width="42" height="22" viewBox="0 0 42 22">
          <rect x="10" y="4" width="22" height="14" rx="2" fill="#1e293b" stroke="#94a3b8" strokeWidth="1.2" />
          <circle cx="14" cy="8" r="1.4" fill="#cbd5e1" />
          <line x1="13" y1="1" x2="13" y2="4" stroke="#cbd5e1" strokeWidth="1.5" />
          <line x1="19" y1="1" x2="19" y2="4" stroke="#cbd5e1" strokeWidth="1.5" />
          <line x1="25" y1="1" x2="25" y2="4" stroke="#cbd5e1" strokeWidth="1.5" />
          <line x1="13" y1="18" x2="13" y2="21" stroke="#cbd5e1" strokeWidth="1.5" />
          <line x1="19" y1="18" x2="19" y2="21" stroke="#cbd5e1" strokeWidth="1.5" />
          <line x1="25" y1="18" x2="25" y2="21" stroke="#cbd5e1" strokeWidth="1.5" />
        </svg>
      ),
  })),
];

export function BoardComponentGallery(props: Props): React.ReactElement {
  const [query, setQuery] = useState('');
  const q = query.trim().toLowerCase();
  const visible = CATALOG.filter(
    (c) => !q || c.name.toLowerCase().includes(q) || c.spec.toLowerCase().includes(q) || c.tags.includes(q),
  );

  return (
    <div
      data-testid="board-component-gallery"
      style={{
        background: 'rgba(13,18,26,0.9)',
        border: '1px solid #263040',
        borderRadius: 7,
        padding: 8,
        marginBottom: 8,
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6 }}>
        <span style={{ fontSize: 10.5, fontWeight: 700, letterSpacing: '0.05em', color: '#93c5fd' }}>
          COMPONENT GALLERY
        </span>
        <span style={{ fontSize: 10, color: '#64748b' }}>Click to arm 3D snap</span>
      </div>

      <input
        type="text"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Filter parts (resistor, led, wire)..."
        style={{
          width: '100%',
          boxSizing: 'border-box',
          background: '#0a0f17',
          border: '1px solid #2b3544',
          borderRadius: 5,
          color: '#e2e8f0',
          padding: '4px 7px',
          fontSize: 11,
          marginBottom: 7,
        }}
      />

      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 5 }}>
        {visible.map((item) => {
          const isSelected =
            item.id === 'jumper'
              ? props.activeTool === 'wire'
              : props.activeTool === 'place' && props.partKind === item.id;
          return (
            <button
              key={item.id}
              data-testid={`gallery-part-${item.id}`}
              onClick={() => {
                if (item.id === 'jumper') props.onArmWire(props.jumpColor);
                else props.onPickPart(item.id);
              }}
              style={{
                display: 'flex',
                flexDirection: 'column',
                alignItems: 'center',
                gap: 2,
                padding: '6px 4px',
                borderRadius: 6,
                border: isSelected ? '1px solid #60a5fa' : '1px solid #263040',
                background: isSelected ? 'rgba(46,110,166,0.28)' : '#141a24',
                color: '#e2e8f0',
                cursor: 'pointer',
              }}
            >
              {item.svg}
              <span style={{ fontSize: 11, fontWeight: 600 }}>{item.name}</span>
              <span style={{ fontSize: 9.5, color: '#94a3b8' }}>{item.spec}</span>
            </button>
          );
        })}
      </div>

      {/* Contextual Resistor Preset Chips */}
      {props.partKind === 'resistor' && props.activeTool !== 'wire' && (
        <div style={{ display: 'flex', alignItems: 'center', gap: 4, marginTop: 7 }}>
          <span style={{ fontSize: 10, color: '#94a3b8' }}>Value:</span>
          {['220', '1000', '2200', '10000'].map((val) => (
            <button
              key={val}
              onClick={() => props.onChangeOhm(val)}
              style={{
                flex: 1,
                background: props.partOhm === val ? '#2e6ea6' : '#161d27',
                border: '1px solid #334155',
                borderRadius: 4,
                color: '#e2e8f0',
                fontSize: 10,
                padding: '2px 0',
                cursor: 'pointer',
                fontFamily: 'monospace',
              }}
            >
              {Number(val) >= 1000 ? `${Number(val) / 1000}k` : `${val}Ω`}
            </button>
          ))}
        </div>
      )}

      {/* Contextual Wire Color Swatches */}
      {props.activeTool === 'wire' && (
        <div style={{ display: 'flex', alignItems: 'center', gap: 5, marginTop: 7 }}>
          <span style={{ fontSize: 10, color: '#94a3b8' }}>Wire:</span>
          {JUMPER_COLORS.map((c) => (
            <button
              key={c.id}
              title={c.label}
              onClick={() => props.onArmWire(c.hex)}
              style={{
                width: 18,
                height: 18,
                borderRadius: '50%',
                background: c.hex,
                border: props.jumpColor === c.hex ? '2px solid #f8fafc' : '1px solid #475569',
                cursor: 'pointer',
                padding: 0,
              }}
            />
          ))}
        </div>
      )}

      {/* 1-Click Arduino Uno R3 <-> Breadboard Bridge Presets */}
      <div style={{ marginTop: 8, paddingTop: 7, borderTop: '1px solid #202938' }}>
        <div style={{ fontSize: 9.5, color: '#94a3b8', marginBottom: 4, letterSpacing: '0.04em' }}>
          QUICK UNO R3 → BREADBOARD JUMPERS
        </div>
        <div style={{ display: 'flex', gap: 4 }}>
          <button
            data-testid="quick-uno-5v"
            onClick={() => props.onQuickBridge('UNO_5V', 'top+', '#ef4444', 'Uno 5V → +Rail')}
            style={{
              flex: 1,
              background: '#1c1917',
              border: '1px solid #7f1d1d',
              borderRadius: 4,
              color: '#fca5a5',
              fontSize: 10,
              padding: '3px 4px',
              cursor: 'pointer',
            }}
          >
            +5V Rail
          </button>
          <button
            data-testid="quick-uno-gnd"
            onClick={() => props.onQuickBridge('UNO_GND', 'top-', '#1e293b', 'Uno GND → -Rail')}
            style={{
              flex: 1,
              background: '#111827',
              border: '1px solid #475569',
              borderRadius: 4,
              color: '#cbd5e1',
              fontSize: 10,
              padding: '3px 4px',
              cursor: 'pointer',
            }}
          >
            GND Rail
          </button>
          <button
            data-testid="quick-uno-d13"
            onClick={() => props.onQuickBridge('UNO_D13', 'B10', '#f59e0b', 'Uno D13 → B10')}
            style={{
              flex: 1,
              background: '#1e1b13',
              border: '1px solid #92400e',
              borderRadius: 4,
              color: '#fcd34d',
              fontSize: 10,
              padding: '3px 4px',
              cursor: 'pointer',
            }}
          >
            D13 → B10
          </button>
        </div>
      </div>
    </div>
  );
}