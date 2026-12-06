import type { SnapPoint } from './boardSnap.mjs';

export interface BoardInteractionState {
  hovered: SnapPoint | null;
  pending: SnapPoint | null;
  activeColor: string;
}

export interface BoardToolCallbacks {
  onPlaceTwoHoles: (pinA: string, pinB: string) => void;
  onWireTwoHoles: (fromHole: string, toHole: string) => void;
  onProbeHole: (holeId: string) => void;
}

type Listener = (s: BoardInteractionState) => void;

let state: BoardInteractionState = {
  hovered: null,
  pending: null,
  activeColor: '#38bdf8',
};

let callbacks: BoardToolCallbacks | null = null;
const listeners = new Set<Listener>();

function emit(): void {
  const snap = { ...state };
  for (const fn of listeners) fn(snap);
}

export const boardToolBridge = {
  get(): BoardInteractionState {
    return state;
  },
  subscribe(fn: Listener): () => void {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  },
  registerCallbacks(cb: BoardToolCallbacks | null): void {
    callbacks = cb;
  },
  setHovered(hovered: SnapPoint | null): void {
    if (
      state.hovered?.holeId === hovered?.holeId &&
      state.hovered?.x === hovered?.x &&
      state.hovered?.z === hovered?.z
    ) {
      return;
    }
    state = { ...state, hovered };
    emit();
  },
  setPending(pending: SnapPoint | null): void {
    if (state.pending?.holeId === pending?.holeId && Boolean(state.pending) === Boolean(pending)) {
      return;
    }
    state = { ...state, pending };
    emit();
  },
  setActiveColor(hex: string): void {
    if (state.activeColor === hex) return;
    state = { ...state, activeColor: hex };
    emit();
  },
  clear(): void {
    if (!state.hovered && !state.pending) return;
    state = { ...state, hovered: null, pending: null };
    emit();
  },
  commitPlace(pinA: string, pinB: string): void {
    callbacks?.onPlaceTwoHoles(pinA, pinB);
  },
  commitWire(fromHole: string, toHole: string): void {
    callbacks?.onWireTwoHoles(fromHole, toHole);
  },
  commitProbe(holeId: string): void {
    callbacks?.onProbeHole(holeId);
  },
};