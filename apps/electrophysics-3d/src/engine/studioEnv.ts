// @ts-nocheck
// Dependency injection keeps the studio's resource lifecycle testable in Node.
// The renderer supplies the workbench's installed Three.js namespace.

// Balanced commercial product-studio light dome: rich dark-to-bright specular
// rolloff on brushed gold, copper, aluminum, and dark silicon without clipping white.
const softboxes = [
  { position: [1, 10, -0.5], size: [11, 2.8], color: 0xf7f9fc, radiance: 3.1 }, // overhead soft key strip
  { position: [-8.5, 4.5, 6], size: [5.5, 5], color: 0xd2e4ff, radiance: 2.2 }, // cool fill card
  { position: [-5, 7.5, -9], size: [4, 7.5], color: 0xdfeeff, radiance: 3.4 }, // crisp rear-left rim strip
  { position: [8.5, 6.2, 6.5], size: [5, 3.6], color: 0xfff1de, radiance: 2.5 }, // subtle warm right accent strip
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
    float nearGround = 1.0 - smoothstep(4.5, 18.0, radial);

    // Subtle anti-aliased engineering workbench grid (1-unit minor / 5-unit major)
    vec2 cellMinor = abs(fract(ground + 0.5) - 0.5);
    vec2 aaMinor = max(fwidth(ground), vec2(0.0001));
    vec2 lineMinor = 1.0 - smoothstep(vec2(0.0), aaMinor * 1.1, cellMinor);
    float gridMinor = max(lineMinor.x, lineMinor.y) * (1.0 - smoothstep(0.05, 0.22, max(aaMinor.x, aaMinor.y)));

    vec2 gMajor = ground * 0.2;
    vec2 cellMajor = abs(fract(gMajor + 0.5) - 0.5);
    vec2 aaMajor = max(fwidth(gMajor), vec2(0.0001));
    vec2 lineMajor = 1.0 - smoothstep(vec2(0.0), aaMajor * 1.25, cellMajor);
    float gridMajor = max(lineMajor.x, lineMajor.y) * (1.0 - smoothstep(0.035, 0.18, max(aaMajor.x, aaMajor.y)));

    // Deeper, soft studio contact shadow grounding the centered hardware rig
    vec2 footprint = ground / vec2(5.2, 3.8);
    float d2 = dot(footprint, footprint);
    float contact = 1.0 - smoothstep(0.04, 1.0, d2);
    float contactCore = 1.0 - smoothstep(0.0, 0.34, d2);
    float shadowMask = clamp(0.42 * contact + 0.22 * contactCore, 0.0, 0.62);
    // Subtle warm-neutral hero spotlight pool separating dark hardware from obsidian void
    float spotPool = 1.0 - smoothstep(1.2, 10.5, length(ground));
    vec3 keySheen = vec3(0.042, 0.040, 0.038) * spotPool * (1.0 - 0.8 * contactCore);
    vec3 gridTint = vec3(0.011, 0.012, 0.014) * gridMinor + vec3(0.024, 0.028, 0.033) * gridMajor;
    vec3 floorShade = floorColor * (1.0 - shadowMask) + keySheen + gridTint * (1.0 - 0.45 * contact);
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
  const horizon = new THREE.Color(0x14171d);
  const dome = new THREE.Scene();
  dome.background = new THREE.Color(0x0b0d12);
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
    zenith: { value: new THREE.Color(0x080a0e) },
    floorColor: { value: new THREE.Color(0x101319) },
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

  const key = new THREE.DirectionalLight(0xfff6eb, 1.55);
  key.position.set(7, 10, 8);
  key.castShadow = true;
  key.shadow.mapSize.set(2048, 2048);
  key.shadow.camera.left = -11;
  key.shadow.camera.right = 11;
  key.shadow.camera.top = 11;
  key.shadow.camera.bottom = -11;
  key.shadow.camera.near = 1;
  key.shadow.camera.far = 36;
  key.shadow.radius = 3;
  key.shadow.bias = -0.00025;
  key.shadow.normalBias = 0.018;
  const fill = new THREE.DirectionalLight(0xd8e8ff, 0.55);
  fill.position.set(-8, 4, 6);
  const rim = new THREE.DirectionalLight(0xe2f0ff, 0.85);
  rim.position.set(-4, 7, -9);
  studio.add(key, fill, rim, new THREE.HemisphereLight(0xe8edf5, 0x181c24, 0.48));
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
