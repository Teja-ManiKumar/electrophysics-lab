import React, { useEffect, useRef } from 'react';
import * as THREE from 'three';
import { frameStore } from '../../engine/solverFrame.mjs';

export type ViewPreset = 'iso' | 'top' | 'bottom' | 'front' | 'right';

interface Props {
  /** Called with the preset view direction (world-space). */
  onView: (dir: THREE.Vector3, up: THREE.Vector3) => void;
  /** Main-camera orientation sync source (quaternion; bootstrap fallback only). */
  getCameraQuaternion: () => THREE.Quaternion;
  /** Dynamic right inset so the right property inspector never overlaps ViewCube. */
  rightOffsetPx?: number;
  /** Pause gizmo RAF loop while opaque 2D overlays cover the viewport. */
  paused?: boolean;
}

/**
 * Interactive 3D ViewCube gizmo (3D CAD viewport orientation gizmo) — a tiny self-rendered
 * three.js scene whose cube rotation mirrors the main camera; clicking a face
 * snaps the main camera to that view.
 *
 * WP-1.5: the mirror orientation is read from the solver-frame view record
 * (CameraRig publishes the camera quaternion into pre-allocated typed buffers
 * once per rendered frame) — frames, not ad-hoc closures. The prop callback is
 * only a bootstrap fallback for the first frames before the rig's first update.
 * The strip below the cube is the mandatory per-frame provenance badge
 * (Builder Rule 5): solver badge · frame id · sim time · live/replay ·
 * quality-governor level, driven by the same frame buffers.
 */
export function ViewCube({ onView, getCameraQuaternion, rightOffsetPx = 18, paused = false }: Props): React.ReactElement {
  const mountRef = useRef<HTMLDivElement>(null);
  const badgeRef = useRef<HTMLDivElement>(null);
  const pausedRef = useRef(paused);
  const stateRef = useRef<{ renderer?: THREE.WebGLRenderer; scene?: THREE.Scene; camera?: THREE.PerspectiveCamera; cube?: THREE.Mesh; ray?: THREE.Raycaster }>({});
  const loopCtlRef = useRef<{ start: () => void; stop: () => void } | null>(null);
  const faceNames = ['TOP', 'BOTTOM', 'FRONT', 'BACK', 'RIGHT', 'LEFT'];
  const faceDirs: Array<[THREE.Vector3, THREE.Vector3]> = [
    [new THREE.Vector3(0, 1, 0), new THREE.Vector3(0, 0, 1)],
    [new THREE.Vector3(0, -1, 0), new THREE.Vector3(0, 0, 1)],
    [new THREE.Vector3(0, 0, 1), new THREE.Vector3(0, 1, 0)],
    [new THREE.Vector3(0, 0, -1), new THREE.Vector3(0, 1, 0)],
    [new THREE.Vector3(1, 0, 0), new THREE.Vector3(0, 1, 0)],
    [new THREE.Vector3(-1, 0, 0), new THREE.Vector3(0, 1, 0)],
  ];

  useEffect(() => {
    const mount = mountRef.current;
    if (!mount) return;
    const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
    renderer.setSize(90, 90);
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 1.5));
    mount.appendChild(renderer.domElement);
    const scene = new THREE.Scene();
    const camera = new THREE.PerspectiveCamera(38, 1, 0.1, 20);
    camera.position.set(3.2, 3.2, 3.2);
    camera.lookAt(0, 0, 0);
    const cube = new THREE.Mesh(
      new THREE.BoxGeometry(1.5, 1.5, 1.5),
      new THREE.MeshStandardMaterial({ color: 0x232a35, metalness: 0.4, roughness: 0.4, transparent: true, opacity: 0.9 })
    );
    scene.add(cube);
    const edgeMat = new THREE.LineBasicMaterial({ color: 0x8fa0b4 });
    scene.add(new THREE.LineSegments(new THREE.EdgesGeometry(new THREE.BoxGeometry(1.52, 1.52, 1.52)), edgeMat));
    // Face labels via canvas sprites.
    const labelSprites: Array<{ sprite: THREE.Sprite; dir: THREE.Vector3 }> = [];
    faceNames.forEach((name, i) => {
      const canvas = document.createElement('canvas');
      canvas.width = 128;
      canvas.height = 64;
      const ctx = canvas.getContext('2d')!;
      ctx.fillStyle = '#eceff4';
      ctx.font = '600 26px system-ui';
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(name, 64, 32);
      const tex = new THREE.CanvasTexture(canvas);
      const sprite = new THREE.Sprite(new THREE.SpriteMaterial({ map: tex, depthTest: false }));
      sprite.scale.set(0.9, 0.45, 1);
      sprite.position.copy(faceDirs[i][0]).multiplyScalar(0.85);
      scene.add(sprite);
      labelSprites.push({ sprite, dir: faceDirs[i][0] });
    });
    scene.add(new THREE.AmbientLight(0xeceff4, 1.1));
    const key = new THREE.DirectionalLight(0xf6f7f4, 1.6);
    key.position.set(4, 6, 5);
    scene.add(key);
    const ray = new THREE.Raycaster();
    stateRef.current = { renderer, scene, camera, cube, ray };
    renderer.domElement.addEventListener('pointerdown', (e) => {
      const rect = renderer.domElement.getBoundingClientRect();
      const ndc = new THREE.Vector2(
        ((e.clientX - rect.left) / rect.width) * 2 - 1,
        -(((e.clientY - rect.top) / rect.height) * 2 - 1)
      );
      ray.setFromCamera(ndc, camera);
      const labelHit = ray.intersectObjects(labelSprites.map((l) => l.sprite), false)[0];
      if (labelHit) {
        const found = labelSprites.find((l) => l.sprite === labelHit.object);
        if (found) {
          const idx = labelSprites.indexOf(found);
          onView(faceDirs[idx][0].clone(), faceDirs[idx][1].clone());
          return;
        }
      }
      const hits = ray.intersectObject(cube, false);
      if (hits.length > 0) {
        const n = hits[0].face?.normal.clone().applyQuaternion(cube.quaternion) ?? new THREE.Vector3(0, 1, 0);
        onView(n.clone().normalize(), Math.abs(n.y) > 0.9 ? new THREE.Vector3(0, 0, 1) : new THREE.Vector3(0, 1, 0));
      }
    });

    // Pre-allocated per-tick scratch — the gizmo loop allocates nothing.
    const cubeQuat = new THREE.Quaternion();
    const badgeEl = badgeRef.current;
    let lastBadge = '';

    let frame = 0;
    let running = false;
    let lastRender = 0;
    const tick = () => {
      if (!running || pausedRef.current) {
        running = false;
        return;
      }
      frame = requestAnimationFrame(tick);
      if (performance.now() - lastRender < 33) return; // 30 Hz gizmo is plenty
      lastRender = performance.now();
      // Mirror main camera orientation from the solver-frame view record.
      const view = frameStore.view;
      if (view.frameStamp > 0) {
        cubeQuat.set(view.q[0], view.q[1], view.q[2], view.q[3]);
        cube.quaternion.copy(cubeQuat).invert();
      } else {
        cube.quaternion.copy(getCameraQuaternion()).invert();
      }
      for (const l of labelSprites) {
        l.sprite.position.copy(l.dir).multiplyScalar(0.85).applyQuaternion(cube.quaternion);
      }
      renderer.render(scene, camera);
      // Mandatory per-frame provenance badge (frame-fed, DOM-cheap).
      if (badgeEl) {
        const q = frameStore.quality;
        const text =
          `${frameStore.provenance.badge} · frame ${frameStore.frameId} · ` +
          `${frameStore.tSimS.toFixed(1)} s${frameStore.live ? '' : ' · REPLAY'}` +
          ` · ${q.level}${q.changes > 0 ? ` (${q.changes}↓)` : ''}`;
        if (text !== lastBadge) {
          badgeEl.textContent = text;
          lastBadge = text;
        }
      }
    };
    const start = () => {
      if (running || pausedRef.current) return;
      running = true;
      frame = requestAnimationFrame(tick);
    };
    const stop = () => {
      running = false;
      cancelAnimationFrame(frame);
    };
    loopCtlRef.current = { start, stop };
    start();
    return () => {
      stop();
      loopCtlRef.current = null;
      renderer.dispose();
      mount.removeChild(renderer.domElement);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    pausedRef.current = paused;
    if (paused) loopCtlRef.current?.stop();
    else loopCtlRef.current?.start();
  }, [paused]);

  return (
    <div
      style={{
        position: 'absolute',
        top: 84,
        right: rightOffsetPx,
        zIndex: 60,
        opacity: paused ? 0 : 1,
        pointerEvents: paused ? 'none' : 'auto',
        display: 'flex',
        flexDirection: 'column',
        alignItems: 'flex-end',
        transition: 'right 220ms cubic-bezier(0.25, 0.46, 0.45, 0.94), opacity 140ms ease',
      }}
    >
      <div
        ref={mountRef}
        title="ViewCube — click a face (Iso/Top/Front/Right/Bottom)"
        style={{ width: 90, height: 90, cursor: 'pointer', position: 'relative' }}
      />
      <div
        ref={badgeRef}
        data-testid="frame-provenance-badge"
        className="ep-glass-hud ep-mono-num"
        style={{
          marginTop: 6,
          textAlign: 'right',
          color: frameStore.live ? 'var(--ep-text-secondary)' : 'var(--ep-warn-text)',
          borderRadius: 5,
          padding: '3px 8px',
          fontSize: 9.5,
          lineHeight: '13px',
          pointerEvents: 'none',
          whiteSpace: 'nowrap',
        }}
      >
        provenance: awaiting first solver frame…
      </div>
    </div>
  );
}
