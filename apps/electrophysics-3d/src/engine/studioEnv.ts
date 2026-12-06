// @ts-nocheck
// Dependency injection keeps the studio's resource lifecycle testable in Node.
// The renderer supplies the workbench's installed Three.js namespace.

const softboxes = [
  { position: [7, 10, 8], size: [6, 4], color: 0xfff4e6, radiance: 5.4 },
  { position: [-8, 4, 6], size: [5, 5], color: 0xd4e6ff, radiance: 2.8 },
  { position: [-4, 7, -9], size: [3.5, 7], color: 0xdcebff, radiance: 4.5 },
  { position: [1, 9, -1], size: [8, 2.5], color: 0xf6f3ed, radiance: 3.4 },
];

const cycloramaVertex = `
  varying vec3 worldPosition;
  void main() {
    vec4 world = modelMatrix * vec4(position, 1.0);
    worldPosition = world.xyz;
    gl_Position = projectionMatrix * viewMatrix * world;
  }
`;

const cycloramaFragment = `
  uniform vec3 horizon;
  uniform vec3 zenith;
  uniform vec3 floorColor;
  varying vec3 worldPosition;

  void main() {
  #ifdef STUDIO_FLOOR
    vec2 ground = worldPosition.xz;
    float radial = length(ground - cameraPosition.xz);
    float nearGround = 1.0 - smoothstep(10.0, 46.0, radial);

    // Minor (1 unit) and major (5 unit) anti-aliased engineering workbench grid
    vec2 cellMinor = abs(fract(ground + 0.5) - 0.5);
    vec2 aaMinor = max(fwidth(ground), vec2(0.0001));
    vec2 lineMinor = 1.0 - smoothstep(vec2(0.0), aaMinor * 1.15, cellMinor);
    float gridMinor = max(lineMinor.x, lineMinor.y) * (1.0 - smoothstep(0.06, 0.25, max(aaMinor.x, aaMinor.y)));

    vec2 gMajor = ground * 0.2;
    vec2 cellMajor = abs(fract(gMajor + 0.5) - 0.5);
    vec2 aaMajor = max(fwidth(gMajor), vec2(0.0001));
    vec2 lineMajor = 1.0 - smoothstep(vec2(0.0), aaMajor * 1.35, cellMajor);
    float gridMajor = max(lineMajor.x, lineMajor.y) * (1.0 - smoothstep(0.04, 0.2, max(aaMajor.x, aaMajor.y)));

    // Soft studio contact shadow anchored beneath the active workbench rig
    vec2 footprint = ground / vec2(5.8, 4.2);
    float contact = 1.0 - smoothstep(0.06, 1.0, dot(footprint, footprint));
    vec3 floorShade = floorColor * (1.0 + 0.08 * gridMinor + 0.16 * gridMajor - 0.36 * contact);
    vec3 color = mix(horizon, floorShade, nearGround);
  #else
    float elevation = normalize(worldPosition - cameraPosition).y;
    vec3 color = mix(horizon, zenith, smoothstep(0.0, 0.78, elevation));
  #endif
    gl_FragColor = vec4(color, 1.0);
    #include <tonemapping_fragment>
    #include <colorspace_fragment>
  }
`;

/** Bake the light dome once and mount the workbench's shared backdrop and lights. */
export function mountStudioEnvironment(THREE, renderer, scene) {
  const horizon = new THREE.Color(0x232a36);
  const dome = new THREE.Scene();
  dome.background = new THREE.Color(0x1b212c);
  const panelGeometry = new THREE.PlaneGeometry(1, 1);
  const panels = softboxes.map(({ position, size, color, radiance }) => {
    const material = new THREE.MeshBasicMaterial({
      color: new THREE.Color(color).multiplyScalar(radiance),
      side: THREE.DoubleSide,
      toneMapped: false,
    });
    const panel = new THREE.Mesh(panelGeometry, material);
    panel.position.set(...position);
    panel.scale.set(size[0], size[1], 1);
    panel.lookAt(0, 0, 0);
    dome.add(panel);
    return panel;
  });
  const pmrem = new THREE.PMREMGenerator(renderer);
  let target;
  try {
    target = pmrem.fromScene(dome, 0.015);
  } finally {
    pmrem.dispose();
    panelGeometry.dispose();
    for (const panel of panels) panel.material.dispose();
  }
  target.texture.name = 'studio-softbox-pmrem';
  scene.environment = target.texture;
  scene.environmentIntensity = 0.85;
  scene.background = horizon;

  const studio = new THREE.Group();
  studio.name = 'studio-cyclorama';
  const uniforms = {
    horizon: { value: horizon },
    zenith: { value: new THREE.Color(0x0e131c) },
    floorColor: { value: new THREE.Color(0x1c232f) },
  };
  const sky = new THREE.Mesh(
    new THREE.SphereGeometry(95, 24, 12),
    new THREE.ShaderMaterial({
      uniforms,
      vertexShader: cycloramaVertex,
      fragmentShader: cycloramaFragment,
      side: THREE.BackSide,
      depthWrite: false,
    }),
  );
  sky.name = 'studio-sky';
  sky.renderOrder = -20;
  const floor = new THREE.Mesh(
    new THREE.PlaneGeometry(240, 240),
    new THREE.ShaderMaterial({
      uniforms,
      vertexShader: cycloramaVertex,
      fragmentShader: cycloramaFragment,
      defines: { STUDIO_FLOOR: 1 },
    }),
  );
  floor.name = 'studio-floor';
  floor.renderOrder = -10;
  floor.rotation.x = -Math.PI / 2;
  studio.add(sky, floor);

  const key = new THREE.DirectionalLight(0xfff4e6, 2.35);
  key.position.set(7, 10, 8);
  key.castShadow = true;
  key.shadow.mapSize.set(2048, 2048);
  key.shadow.camera.left = -14;
  key.shadow.camera.right = 14;
  key.shadow.camera.top = 14;
  key.shadow.camera.bottom = -14;
  key.shadow.camera.far = 40;
  key.shadow.bias = -0.00035;
  key.shadow.normalBias = 0.02;
  const fill = new THREE.DirectionalLight(0xd4e6ff, 0.72);
  fill.position.set(-8, 4, 6);
  const rim = new THREE.DirectionalLight(0xdcebff, 0.7);
  rim.position.set(-4, 7, -9);
  studio.add(key, fill, rim, new THREE.HemisphereLight(0xf6f3ed, 0x262d3a, 0.78));
  scene.add(studio);

  return () => {
    scene.remove(studio);
    scene.environment = null;
    target.dispose();
    key.shadow.dispose();
    for (const mesh of [sky, floor]) {
      mesh.geometry.dispose();
      mesh.material.dispose();
    }
  };
}