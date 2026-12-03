// Ink field: two stippled spirals on a paper plane, one per owner's agent. A thread of
// ink, the sealed request, travels from the asking agent through the relay's ring to the
// answering one and narrows at its gate (the owner's rules, and approval when required); a
// fainter thread carries the reply back. Labels are placed on the scene from the camera.
// The page never depends on it: the protocol diagram below says the same in text.
import {
  BufferAttribute, BufferGeometry, NormalBlending,
  PerspectiveCamera, Points, Scene, ShaderMaterial, Vector3, WebGLRenderer,
} from 'three';

// Raw sRGB values: these shaders write colour straight to the canvas, so the
// page's CSS colours are used as-is, without three.js colour management.
const srgb = (hex: string) => new Vector3(...[1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255));
const INK = srgb('#1739b8');
const INK_DEEP = srgb('#0d2380');

interface Centre { x: number; z: number; radius: number; rings: number; spin: number }
const CENTRES: Centre[] = [
  { x: -11, z: 1.5, radius: 8.5, rings: 6, spin: 0.05 },   // the asking agent
  { x: 9.5, z: -4, radius: 14.5, rings: 10, spin: -0.035 }, // the answering agent, with its rules
];

function mulberry32(seed: number) {
  return () => {
    seed |= 0; seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const vertex = /* glsl */ `
  attribute vec4 polar;   // centre x, centre z, radius, angle
  attribute vec3 extra;   // spin, size, shade
  uniform float time;
  uniform float pixelRatio;
  varying float vShade;
  varying float vSeed;
  void main() {
    float r = polar.z;
    float a = polar.w + time * extra.x * (6.0 / (r + 2.0));
    vec3 p = vec3(polar.x + cos(a) * r, 0.0, polar.y + sin(a) * r * 0.92);
    vec4 mv = modelViewMatrix * vec4(p, 1.0);
    gl_Position = projectionMatrix * mv;
    gl_PointSize = extra.y * pixelRatio * (58.0 / -mv.z);
    vShade = extra.z;
    vSeed = fract(polar.w * 43.17 + r * 7.31);
  }
`;

const fragment = /* glsl */ `
  uniform vec3 ink;
  uniform vec3 inkDeep;
  varying float vShade;
  varying float vSeed;
  void main() {
    vec2 c = gl_PointCoord - 0.5;
    // Rough, slightly square ink blot rather than a perfect disc.
    float d = max(abs(c.x), abs(c.y)) * 0.55 + length(c) * 0.6;
    float edge = 0.48 - vSeed * 0.08;
    if (d > edge) discard;
    vec3 col = mix(ink, inkDeep, vShade);
    gl_FragColor = vec4(col, 0.96);
  }
`;

const threadVertex = /* glsl */ `
  attribute vec3 seed;    // phase, lateral offset, size
  uniform float time;
  uniform vec3 from;
  uniform vec3 to;
  uniform float pixelRatio;
  uniform float arc;      // height of the arc between the spirals
  uniform float speed;
  uniform float gated;    // 1.0: narrows at the answering agent's gate
  varying float vFade;
  void main() {
    float t = fract(seed.x + time * speed);
    vec3 p = mix(from, to, t);
    p.y += sin(t * 3.14159) * arc;          // a raised arc between the spirals
    p.x += seed.y * (1.0 - t) * 0.9;
    p.z += seed.y * 0.6;
    vec4 mv = modelViewMatrix * vec4(p, 1.0);
    gl_Position = projectionMatrix * mv;
    // The thread narrows as it reaches the gate ring of the answering agent.
    float gate = smoothstep(0.78, 0.98, t) * gated;
    gl_PointSize = seed.z * pixelRatio * (70.0 / -mv.z) * (1.0 - gate * 0.85);
    vFade = smoothstep(0.0, 0.06, t) * (1.0 - smoothstep(0.92, 1.0, t));
  }
`;

const threadFragment = /* glsl */ `
  uniform vec3 ink;
  uniform float alpha;
  varying float vFade;
  void main() {
    vec2 c = gl_PointCoord - 0.5;
    if (length(c) > 0.5) discard;
    gl_FragColor = vec4(ink, vFade * alpha);
  }
`;

// The relay's ring: static points around the request's path, half way across.
const ringVertex = /* glsl */ `
  uniform float pixelRatio;
  void main() {
    vec4 mv = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mv;
    gl_PointSize = 1.6 * pixelRatio * (70.0 / -mv.z);
  }
`;
const ringFragment = /* glsl */ `
  uniform vec3 ink;
  void main() {
    vec2 c = gl_PointCoord - 0.5;
    if (length(c) > 0.5) discard;
    gl_FragColor = vec4(ink, 0.75);
  }
`;
const ARC = 2.6;

/** A point on the request's arc, t from 0 (asking agent) to 1 (answering agent). */
function onArc(t: number): Vector3 {
  const a = CENTRES[0], b = CENTRES[1];
  return new Vector3(a.x + (b.x - a.x) * t, 0.2 + Math.sin(t * Math.PI) * ARC, a.z + (b.z - a.z) * t);
}

export function mountInkField(canvas: HTMLCanvasElement, labels: HTMLElement[] = []): () => void {
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const small = window.matchMedia('(max-width: 720px)').matches;

  let renderer: WebGLRenderer;
  try {
    renderer = new WebGLRenderer({ canvas, antialias: false, alpha: true, powerPreference: 'low-power' });
  } catch {
    return () => {};
  }
  const pixelRatio = Math.min(window.devicePixelRatio || 1, 2);
  renderer.setPixelRatio(pixelRatio);

  const scene = new Scene();
  const camera = new PerspectiveCamera(34, 1, 0.1, 200);

  // Spirals: particles sampled in ring bands with noisy edges.
  const rand = mulberry32(20261129);
  const total = small ? 26000 : 72000;
  const polar = new Float32Array(total * 4);
  const extra = new Float32Array(total * 3);
  let n = 0;
  while (n < total) {
    const c = CENTRES[rand() < 0.38 ? 0 : 1];
    const r = Math.sqrt(rand()) * c.radius;
    const band = Math.sin((r / c.radius) * c.rings * Math.PI * 2 + rand() * 1.6);
    if (band < 0.15 && rand() > 0.06) continue;               // gaps between rings
    const fade = Math.min(1, (c.radius - r) / (c.radius * 0.25)); // soft outer edge
    if (rand() > fade) continue;
    polar.set([c.x, c.z, r + (rand() - 0.5) * 0.35, rand() * Math.PI * 2], n * 4);
    extra.set([c.spin, 0.6 + rand() * 1.3, rand() * rand() * rand()], n * 3);
    n++;
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new BufferAttribute(new Float32Array(total * 3), 3));
  geometry.setAttribute('polar', new BufferAttribute(polar, 4));
  geometry.setAttribute('extra', new BufferAttribute(extra, 3));
  const uniforms = {
    time: { value: reduced ? 40 : 0 },
    pixelRatio: { value: pixelRatio },
    ink: { value: INK },
    inkDeep: { value: INK_DEEP },
  };
  const spirals = new Points(geometry, new ShaderMaterial({
    vertexShader: vertex, fragmentShader: fragment, uniforms,
    transparent: true, depthWrite: false, blending: NormalBlending,
  }));
  spirals.frustumCulled = false;
  scene.add(spirals);

  // Thread: one stream from the asking spiral to the answering one.
  const threadCount = small ? 220 : 420;
  const seeds = new Float32Array(threadCount * 3);
  for (let i = 0; i < threadCount; i++) seeds.set([rand(), (rand() - 0.5) * 0.8, 0.8 + rand() * 1.2], i * 3);
  const threadGeometry = new BufferGeometry();
  threadGeometry.setAttribute('position', new BufferAttribute(new Float32Array(threadCount * 3), 3));
  threadGeometry.setAttribute('seed', new BufferAttribute(seeds, 3));
  const threadUniforms = {
    time: uniforms.time,
    pixelRatio: uniforms.pixelRatio,
    ink: { value: INK_DEEP },
    from: { value: [CENTRES[0].x, 0.2, CENTRES[0].z] },
    to: { value: [CENTRES[1].x, 0.2, CENTRES[1].z] },
    arc: { value: ARC },
    speed: { value: 0.045 },
    gated: { value: 1 },
    alpha: { value: 0.9 },
  };
  const thread = new Points(threadGeometry, new ShaderMaterial({
    vertexShader: threadVertex, fragmentShader: threadFragment, uniforms: threadUniforms,
    transparent: true, depthWrite: false, blending: NormalBlending,
  }));
  thread.frustumCulled = false;
  scene.add(thread);

  // The reply: a fainter, lower thread from the answering agent back to the asking one.
  const replyGeometry = new BufferGeometry();
  replyGeometry.setAttribute('position', new BufferAttribute(new Float32Array(threadCount * 3), 3));
  replyGeometry.setAttribute('seed', new BufferAttribute(seeds.slice(), 3));
  const reply = new Points(replyGeometry, new ShaderMaterial({
    vertexShader: threadVertex, fragmentShader: threadFragment,
    uniforms: {
      time: uniforms.time, pixelRatio: uniforms.pixelRatio, ink: { value: INK },
      from: { value: threadUniforms.to.value }, to: { value: threadUniforms.from.value },
      arc: { value: 1.6 }, speed: { value: 0.03 }, gated: { value: 0 }, alpha: { value: 0.45 },
    },
    transparent: true, depthWrite: false, blending: NormalBlending,
  }));
  reply.frustumCulled = false;
  scene.add(reply);

  // The relay's ring around the half-way point of the request's arc, facing along the path.
  const mid = onArc(0.5);
  const along = onArc(0.52).sub(onArc(0.48)).normalize();
  const up = new Vector3(0, 1, 0);
  const side = new Vector3().crossVectors(along, up).normalize();
  const ringPoints = small ? 110 : 180;
  const ringPositions = new Float32Array(ringPoints * 3);
  for (let i = 0; i < ringPoints; i++) {
    const a = (i / ringPoints) * Math.PI * 2;
    if (Math.floor(i / 6) % 2) continue;                       // dashed
    const r = 1.5 + (rand() - 0.5) * 0.12;
    const p = mid.clone().addScaledVector(up, Math.cos(a) * r).addScaledVector(side, Math.sin(a) * r);
    ringPositions.set([p.x, p.y, p.z], i * 3);
  }
  const ringGeometry = new BufferGeometry();
  ringGeometry.setAttribute('position', new BufferAttribute(ringPositions, 3));
  const ring = new Points(ringGeometry, new ShaderMaterial({
    vertexShader: ringVertex, fragmentShader: ringFragment,
    uniforms: { pixelRatio: uniforms.pixelRatio, ink: { value: INK_DEEP } },
    transparent: true, depthWrite: false, blending: NormalBlending,
  }));
  ring.frustumCulled = false;
  scene.add(ring);

  // Label anchors in the scene; each label element names its anchor in data-anchor.
  const anchors: Record<string, Vector3> = {
    asker: new Vector3(CENTRES[0].x, 0, CENTRES[0].z),
    relay: mid.clone().add(new Vector3(0, 2.4, 0)),
    gate: onArc(0.84).add(new Vector3(0, 1.0, 0)),
    answerer: new Vector3(CENTRES[1].x, 0, CENTRES[1].z),
  };
  const placeLabels = (w: number, h: number) => {
    for (const label of labels) {
      const anchor = anchors[label.dataset.anchor ?? ''];
      if (!anchor) continue;
      const p = anchor.clone().project(camera);
      const visible = p.z < 1 && Math.abs(p.x) < 1.05 && Math.abs(p.y) < 1.05;
      label.style.transform = `translate(${((p.x + 1) / 2) * w}px, ${((1 - p.y) / 2) * h}px) translate(-50%, -50%)`;
      label.dataset.placed = visible ? 'true' : 'false';
    }
  };

  const resize = () => {
    const { clientWidth: w, clientHeight: h } = canvas;
    if (!w || !h) return;
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    // Narrow screens look down more steeply so the two spirals stay legible.
    if (w < 720) { camera.fov = 62; camera.position.set(0, 26, 20); camera.lookAt(0, 0, -3); }
    else { camera.fov = 34; camera.position.set(0, 10, 27); camera.lookAt(0, -1.5, -5); }
    camera.updateProjectionMatrix();
    placeLabels(w, h);
    renderer.render(scene, camera);
  };
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  resize();

  let frame = 0;
  let visible = true;
  let last = performance.now();
  const loop = (now: number) => {
    frame = requestAnimationFrame(loop);
    if (!visible || document.hidden) { last = now; return; }
    uniforms.time.value += Math.min(0.05, (now - last) / 1000);
    last = now;
    renderer.render(scene, camera);
  };
  const io = new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; });
  io.observe(canvas);

  if (reduced) {
    renderer.render(scene, camera); // one still frame, no animation
  } else {
    frame = requestAnimationFrame(loop);
  }
  canvas.dataset.ready = 'true';

  return () => {
    cancelAnimationFrame(frame);
    observer.disconnect();
    io.disconnect();
    geometry.dispose(); threadGeometry.dispose(); replyGeometry.dispose(); ringGeometry.dispose();
    for (const m of [spirals, thread, reply, ring]) (m.material as ShaderMaterial).dispose();
    renderer.dispose();
  };
}
