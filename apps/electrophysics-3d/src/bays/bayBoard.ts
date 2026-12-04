import * as THREE from 'three';
import {
  buildBreadboardBase,
  buildComponentMesh,
  buildJumperOrTraceMesh,
  buildPcbBase,
  type BoardComponent3D,
  type BoardJumper3D,
} from './board/breadboardGeometry.js';
import { buildSensorModuleMesh, type ActiveSensorVisual } from './board/sensorGeometry.js';

export interface Board3DSyncState {
  viewMode: 'breadboard' | 'schematic' | 'pcb';
  components: BoardComponent3D[];
  jumpers: BoardJumper3D[];
  litIds?: Record<string, boolean>;
}

/**
 * Bay 7 — Embedded & Board Lab 3D workbench rig (WP-10.1):
 * Renders either the parametric 30-column solderless 3D Breadboard or the
 * linked 2-layer FR-4 3D PCB view over the exact same canonical netlist.
 */
export class BayBoard {
  readonly group = new THREE.Group();
  private breadboardBase: THREE.Group;
  private pcbBase: THREE.Group;
  private dynamicGroup = new THREE.Group();
  private sensorGroup = new THREE.Group();
  private lastSig = '';

  constructor() {
    this.group.name = 'bay-board';
    this.breadboardBase = buildBreadboardBase();
    this.pcbBase = buildPcbBase();
    this.pcbBase.visible = false;
    this.dynamicGroup.name = 'board-dynamic-parts';
    this.group.add(this.breadboardBase);
    this.group.add(this.pcbBase);
    this.sensorGroup.name = 'board-active-sensor';
    this.group.add(this.dynamicGroup);
    this.group.add(this.sensorGroup);
  }

  sync(state: Board3DSyncState): void {
    const pcbMode = state.viewMode === 'pcb';
    this.breadboardBase.visible = !pcbMode;
    this.pcbBase.visible = pcbMode;

    const sig = JSON.stringify({
      pcbMode,
      components: state.components,
      jumpers: state.jumpers,
      litIds: state.litIds ?? {},
    });
    if (sig === this.lastSig) return;
    this.lastSig = sig;

    while (this.dynamicGroup.children.length > 0) {
      this.dynamicGroup.remove(this.dynamicGroup.children[0]);
    }

    for (const comp of state.components) {
      const lit = Boolean(state.litIds?.[comp.id]);
      this.dynamicGroup.add(buildComponentMesh(comp, pcbMode, lit));
    }
    for (const j of state.jumpers) {
      this.dynamicGroup.add(buildJumperOrTraceMesh(j, pcbMode));
    }
  }

  syncSensor(sensor: ActiveSensorVisual | null): void {
    while (this.sensorGroup.children.length > 0) {
      this.sensorGroup.remove(this.sensorGroup.children[0]);
    }
    if (sensor) {
      this.sensorGroup.add(buildSensorModuleMesh(sensor));
    }
  }
}
