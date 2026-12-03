// The home page's protocol scene. Two ink spirals are the two owners' agents. One sealed
// envelope travels from Alice's agent through the relay's ring to Bob's gate, waits while his
// rules decide, then goes in; a few of Bob's facts light up (only what the rule allows); a
// sealed reply goes back through the relay. One fixed timeline, in step with the caption list
// next to it (data-step on the host). Reduced motion: one still frame, no animation.
import {
  BufferAttribute, BufferGeometry, CatmullRomCurve3, CircleGeometry, Color, DoubleSide, Group, Line,
  LineBasicMaterial, Mesh, MeshBasicMaterial, NormalBlending, PerspectiveCamera, PlaneGeometry, Points,
  Scene, ShaderMaterial, TorusGeometry, Vector3, WebGLRenderer,
} from 'three';
import { LOOP, PHASES } from './protocol-phases';

const PAPER = new Color('#efe4cc');
const INK = new Color('#1739b8');
const INK_DEEP = new Color('#0d2380');
const MUTED = new Color('#4b5580');
const srgb = (c: Color) => new Vector3(c.r, c.g, c.b);

const STILL = 7.7; // the still frame for reduced motion: the gate open, facts lit

const ALICE = { x: -7.6, z: 0.2, radius: 3.4, rings: 5, spin: 0.06 };
const BOB = { x: 7.4, z: -0.6, radius: 4.6, rings: 8, spin: -0.04 };
const RELAY = new Vector3(0, 2.3, 0.5);
const GATE = new Vector3(4.6, 1.05, -0.35);

function mulberry32(seed: number) {
  return () => {
    seed |= 0; seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const ease = (x: number) => (x < 0 ? 0 : x > 1 ? 1 : x * x * (3 - 2 * x));
const clamp01 = (x: number) => Math.min(1, Math.max(0, x));
const span = (t: number, a: number, b: number) => clamp01((t - a) / (b - a));

const spiralVertex = /* glsl */ `
  attribute vec4 polar;   // centre x, centre z, radius, angle
  attribute vec4 extra;   // spin, size, shade, fact
  uniform float time;
  uniform float pixelRatio;
  uniform float lit;
  varying float vShade;
  varying float vFact;
  void main() {
    float r = polar.z;
    float a = polar.w + time * extra.x * (6.0 / (r + 2.0));
    vec3 p = vec3(polar.x + cos(a) * r, 0.0, polar.y + sin(a) * r * 0.9);
    vec4 mv = modelViewMatrix * vec4(p, 1.0);
    gl_Position = projectionMatrix * mv;
    vFact = extra.w * lit;
    gl_PointSize = extra.y * pixelRatio * (46.0 / -mv.z) * (1.0 + vFact * 2.4);
    vShade = extra.z;
  }
`;
const spiralFragment = /* glsl */ `
  uniform vec3 ink;
  uniform vec3 inkDeep;
  uniform vec3 lightInk;
  varying float vShade;
  varying float vFact;
  void main() {
    vec2 c = gl_PointCoord - 0.5;
    if (length(c) > 0.5) discard;
    vec3 col = mix(mix(ink, inkDeep, vShade), lightInk, vFact);
    gl_FragColor = vec4(col, mix(0.62, 1.0, vFact));
  }
`;
const trailVertex = /* glsl */ `
  attribute float age;
  uniform float pixelRatio;
  varying float vAge;
  void main() {
    vec4 mv = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mv;
    vAge = age;
    gl_PointSize = pixelRatio * (90.0 / -mv.z) * (1.0 - age) * 1.4;
  }
`;
const trailFragment = /* glsl */ `
  uniform vec3 ink;
  varying float vAge;
  void main() {
    vec2 c = gl_PointCoord - 0.5;
    if (length(c) > 0.5) discard;
    gl_FragColor = vec4(ink, (1.0 - vAge) * 0.55);
  }
`;

function spirals(small: boolean) {
  const rand = mulberry32(20261203);
  const total = small ? 5200 : 9000;
  const polar = new Float32Array(total * 4);
  const extra = new Float32Array(total * 4);
  let n = 0;
  while (n < total) {
    const bob = rand() > 0.4;
    const c = bob ? BOB : ALICE;
    const r = (0.08 + 0.92 * Math.sqrt(rand())) * c.radius;
    const angle = rand() * Math.PI * 2;
    // Two arms winding outwards: keep points near an arm, a few in between.
    const arm = Math.cos(2 * angle - (r / c.radius) * c.rings * 1.3);
    if (arm < 0.55 && rand() > 0.07) continue;
    if (rand() > Math.min(1, (c.radius - r) / (c.radius * 0.18))) continue;
    polar.set([c.x, c.z, r + (rand() - 0.5) * 0.18, angle], n * 4);
    const fact = bob && r > c.radius * 0.25 && r < c.radius * 0.75 && rand() < 0.014 ? 1 : 0;
    extra.set([c.spin, 0.5 + rand() * 0.9, rand() * rand(), fact], n * 4);
    n++;
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new BufferAttribute(new Float32Array(total * 3), 3));
  geometry.setAttribute('polar', new BufferAttribute(polar, 4));
  geometry.setAttribute('extra', new BufferAttribute(extra, 4));
  return geometry;
}

function dashedRing(radius: number, colour: Color, dashes: number) {
  const group = new Group();
  const material = new MeshBasicMaterial({ color: colour, transparent: true, opacity: 0.85 });
  for (let i = 0; i < dashes; i++) {
    const arc = new Mesh(new TorusGeometry(radius, 0.045, 6, 10, (Math.PI * 2) / dashes / 1.8), material);
    arc.rotation.z = (i / dashes) * Math.PI * 2;
    group.add(arc);
  }
  group.rotation.y = Math.PI / 2 - 0.75; // faces along the path, turned towards the viewer
  return { group, material };
}

function envelope() {
  const group = new Group();
  const border = new Mesh(new PlaneGeometry(1.24, 0.84), new MeshBasicMaterial({ color: INK, transparent: true }));
  const paper = new Mesh(new PlaneGeometry(1.12, 0.72), new MeshBasicMaterial({ color: PAPER, transparent: true }));
  paper.position.z = 0.002;
  const flap = new Line(
    new BufferGeometry().setFromPoints([new Vector3(-0.56, 0.36, 0.004), new Vector3(0, -0.02, 0.004), new Vector3(0.56, 0.36, 0.004)]),
    new LineBasicMaterial({ color: INK, transparent: true }),
  );
  const seal = new Mesh(new CircleGeometry(0.11, 20), new MeshBasicMaterial({ color: INK_DEEP, transparent: true, side: DoubleSide }));
  seal.position.set(0, -0.02, 0.006);
  group.add(border, paper, flap, seal);
  const materials = [border.material, paper.material, flap.material, seal.material] as MeshBasicMaterial[];
  return { group, setOpacity: (o: number) => materials.forEach(m => { m.opacity = o; }) };
}

/** The point on a curve nearest to `target`, as an arc-length fraction. */
function nearest(curve: CatmullRomCurve3, target: Vector3) {
  let best = 0, distance = Infinity;
  for (let i = 0; i <= 400; i++) {
    const d = curve.getPointAt(i / 400).distanceTo(target);
    if (d < distance) { distance = d; best = i / 400; }
  }
  return best;
}

export interface ProtocolScene { seek(seconds: number): void; setPaused(paused: boolean): void; dispose(): void }

export function mountProtocolScene(host: HTMLElement, canvas: HTMLCanvasElement): ProtocolScene | null {
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const small = window.matchMedia('(max-width: 720px)').matches;
  let renderer: WebGLRenderer;
  try {
    renderer = new WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: 'low-power' });
  } catch {
    return null;
  }
  const pixelRatio = Math.min(window.devicePixelRatio || 1, 2);
  renderer.setPixelRatio(pixelRatio);
  const scene = new Scene();
  const camera = new PerspectiveCamera(34, 1, 0.1, 200);

  const spiralUniforms = {
    time: { value: 0 }, pixelRatio: { value: pixelRatio }, lit: { value: 0 },
    ink: { value: srgb(INK) }, inkDeep: { value: srgb(INK_DEEP) }, lightInk: { value: srgb(new Color('#c8641e')) }, // the facts the rule allows
  };
  const spiralGeometry = spirals(small);
  const spiralPoints = new Points(spiralGeometry, new ShaderMaterial({
    vertexShader: spiralVertex, fragmentShader: spiralFragment, uniforms: spiralUniforms,
    transparent: true, depthWrite: false, blending: NormalBlending,
  }));
  spiralPoints.frustumCulled = false;
  scene.add(spiralPoints);

  const request = new CatmullRomCurve3([
    new Vector3(ALICE.x, 0.7, ALICE.z), new Vector3(-3.8, 2.3, 0.3), new Vector3(0, 2.65, 0.3),
    new Vector3(3.0, 1.9, -0.1), GATE.clone(), new Vector3(BOB.x, 0.5, BOB.z),
  ], false, 'centripetal');
  const reply = new CatmullRomCurve3([
    new Vector3(BOB.x, 0.5, BOB.z), new Vector3(4.0, 1.3, 1.3), new Vector3(0, 1.95, 0.85),
    new Vector3(-4.0, 1.3, 1.2), new Vector3(ALICE.x, 0.7, ALICE.z),
  ], false, 'centripetal');
  const atRelay = nearest(request, new Vector3(0, 2.65, 0.3));
  const atGate = nearest(request, GATE);
  const replyAtRelay = nearest(reply, new Vector3(0, 1.95, 0.85));

  const guideMaterial = new LineBasicMaterial({ color: MUTED, transparent: true, opacity: 0.22 });
  scene.add(new Line(new BufferGeometry().setFromPoints(request.getSpacedPoints(120)), guideMaterial));
  scene.add(new Line(new BufferGeometry().setFromPoints(reply.getSpacedPoints(120)), guideMaterial));

  const relay = dashedRing(1.55, MUTED, 16);
  relay.group.position.copy(RELAY);
  scene.add(relay.group);
  const gate = dashedRing(0.95, INK, 1);
  gate.group.position.copy(GATE);
  gate.group.rotation.y = Math.PI / 2 - 0.85;
  scene.add(gate.group);

  const env = envelope();
  env.group.scale.setScalar(1.45);
  scene.add(env.group);

  const TRAIL = 48;
  const trailPositions = new Float32Array(TRAIL * 3);
  const trailAges = new Float32Array(TRAIL).fill(1);
  const trailGeometry = new BufferGeometry();
  trailGeometry.setAttribute('position', new BufferAttribute(trailPositions, 3));
  trailGeometry.setAttribute('age', new BufferAttribute(trailAges, 1));
  const trail = new Points(trailGeometry, new ShaderMaterial({
    vertexShader: trailVertex, fragmentShader: trailFragment,
    uniforms: { pixelRatio: { value: pixelRatio }, ink: { value: srgb(INK) } },
    transparent: true, depthWrite: false,
  }));
  trail.frustumCulled = false;
  scene.add(trail);

  const labels = [...host.querySelectorAll<HTMLElement>('[data-anchor]')];
  const anchors: Record<string, Vector3> = {
    asker: new Vector3(ALICE.x, -0.2, ALICE.z + ALICE.radius * 0.95),
    relay: RELAY.clone().add(new Vector3(0, -1.95, 0)),
    gate: GATE.clone().add(new Vector3(0.4, 2.1, 0)),
    answerer: new Vector3(BOB.x, -0.2, BOB.z + BOB.radius * 0.95),
  };

  let width = 0, height = 0;
  const frame = (t: number) => {
    // Phase and envelope position.
    const phase = PHASES.findIndex(p => t >= p.start && t < p.end);
    host.dataset.step = String(phase < 0 ? PHASES.length : phase + 1);
    let position: Vector3 | null = null;
    let opacity = 1;
    let relayGlow = 0, gateOpen = 0, gatePulse = 0, lit = 0;
    if (t < PHASES[0].end) {
      position = request.getPointAt(0);
      opacity = ease(span(t, 0, 0.9));
    } else if (t < PHASES[1].end) {
      const u = ease(span(t, PHASES[1].start, PHASES[1].end)) * (atRelay + 0.06);
      position = request.getPointAt(u);
      relayGlow = clamp01(1 - Math.abs(u - atRelay) / 0.07);
    } else if (t < PHASES[2].end) {
      const u = atRelay + 0.06 + ease(span(t, PHASES[2].start, PHASES[2].start + 1.2)) * (atGate - atRelay - 0.08);
      position = request.getPointAt(u);
      gatePulse = Math.max(0, Math.sin(span(t, PHASES[2].start + 1.0, PHASES[2].end) * Math.PI * 3));
    } else if (t < PHASES[3].end) {
      gateOpen = ease(span(t, PHASES[3].start, PHASES[3].start + 0.7));
      const u = atGate - 0.02 + ease(span(t, PHASES[3].start + 0.4, PHASES[3].start + 1.5)) * (1 - atGate + 0.02);
      position = request.getPointAt(Math.min(1, u));
      opacity = 1 - ease(span(t, PHASES[3].start + 1.1, PHASES[3].start + 1.6));
      lit = ease(span(t, PHASES[3].start + 0.6, PHASES[3].start + 1.1)) * (1 - ease(span(t, PHASES[3].end - 0.2, PHASES[3].end + 0.6)));
    } else if (t < PHASES[4].end) {
      const u = ease(span(t, PHASES[4].start, PHASES[4].end));
      position = reply.getPointAt(u);
      opacity = ease(span(t, PHASES[4].start, PHASES[4].start + 0.4)) * (1 - ease(span(t, PHASES[4].end - 0.4, PHASES[4].end)));
      relayGlow = clamp01(1 - Math.abs(u - replyAtRelay) / 0.07);
      gateOpen = 1 - ease(span(t, PHASES[4].start, PHASES[4].start + 1));
      lit = 1 - ease(span(t, PHASES[4].start - 0.2, PHASES[4].start + 0.6));
    }
    env.group.visible = !!position && opacity > 0.01;
    if (position) {
      env.group.position.copy(position);
      env.group.quaternion.copy(camera.quaternion);
      env.setOpacity(opacity);
    }
    relay.material.color.copy(MUTED).lerp(INK, relayGlow);
    relay.group.scale.setScalar(1 + relayGlow * 0.08);
    gate.material.opacity = 0.85 * (1 - gateOpen * 0.7);
    gate.group.scale.setScalar(1 + gatePulse * 0.12 + gateOpen * 0.45);
    spiralUniforms.lit.value = lit;
    spiralUniforms.time.value = reduced ? 30 : t * 0.9 + Math.floor(performance.now() / 1000 / LOOP) * LOOP * 0.9;
    // Trail: recent positions, oldest fading out.
    for (let i = TRAIL - 1; i > 0; i--) {
      trailPositions.copyWithin(i * 3, (i - 1) * 3, i * 3);
      trailAges[i] = Math.min(1, trailAges[i - 1] + 1 / TRAIL);
    }
    if (position && opacity > 0.3 && !reduced) { trailPositions.set([position.x, position.y, position.z], 0); trailAges[0] = 0; }
    else trailAges[0] = 1;
    trailGeometry.attributes.position.needsUpdate = true;
    trailGeometry.attributes.age.needsUpdate = true;
    renderer.render(scene, camera);
  };

  const place = () => {
    for (const label of labels) {
      const anchor = anchors[label.dataset.anchor ?? ''];
      if (!anchor) continue;
      const p = anchor.clone().project(camera);
      label.style.transform = `translate(${((p.x + 1) / 2) * width}px, ${((1 - p.y) / 2) * height}px) translate(-50%, 0)`;
      label.dataset.placed = Math.abs(p.x) < 0.98 && p.y > -1 && p.y < 1 ? 'true' : 'false';
    }
  };
  const resize = () => {
    width = canvas.clientWidth; height = canvas.clientHeight;
    if (!width || !height) return;
    renderer.setSize(width, height, false);
    camera.aspect = width / height;
    // Fit both spirals across the width: half the scene is about 12.6 units wide.
    camera.fov = 34;
    const halfWidth = 12.9; // both spirals, edge to edge
    const distance = halfWidth / (Math.tan((camera.fov * Math.PI) / 360) * camera.aspect);
    camera.position.set(0, distance * 0.78, distance * 0.63);
    camera.lookAt(0, 0.6, 0);
    camera.updateProjectionMatrix();
    place();
    frame(clock);
  };

  let clock = reduced ? STILL : 0;
  let paused = reduced;
  let visible = true;
  let last = performance.now();
  let raf = 0;
  const loop = (now: number) => {
    raf = requestAnimationFrame(loop);
    const dt = Math.min(0.05, (now - last) / 1000);
    last = now;
    if (paused || !visible || document.hidden) return;
    clock = (clock + dt) % LOOP;
    frame(clock);
  };
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  const io = new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; });
  io.observe(canvas);
  resize();
  host.dataset.motion = reduced ? 'reduced' : 'full';
  host.dataset.ready = 'true';
  if (!reduced) raf = requestAnimationFrame(loop);

  return {
    seek(seconds: number) { clock = seconds % LOOP; frame(clock); },
    setPaused(value: boolean) { paused = value || reduced; last = performance.now(); },
    dispose() {
      cancelAnimationFrame(raf); observer.disconnect(); io.disconnect();
      scene.traverse(o => {
        const m = o as Mesh;
        m.geometry?.dispose?.();
        const mat = m.material as MeshBasicMaterial | MeshBasicMaterial[] | undefined;
        if (Array.isArray(mat)) mat.forEach(x => x.dispose()); else mat?.dispose?.();
      });
      renderer.dispose();
    },
  };
}
