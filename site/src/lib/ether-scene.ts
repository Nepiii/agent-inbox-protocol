// The home page's illustration: paper under the ink sky, stippled like a print. Two solid dots
// are two owners' agents, and a sheaf of lines runs from one to the other: the connection the
// protocol sets up between them. The lines leave the asking agent, fan out, and all meet again
// at the other; dashes travel along them, the way a question does. The straight line between
// the two is the boldest. Above, the sky dissolves into the paper grain by grain.
// The lines grow once from the asking agent to the other, in under four seconds, then the
// picture rests. After that it only answers the visitor: the dashes glide along the lines with
// the pointer and the scroll. Reduced motion: the finished picture, still. The host's
// data-phase is 'intro', then 'rest'.
import {
  BufferAttribute, BufferGeometry, CircleGeometry, Color, Mesh, MeshBasicMaterial, PerspectiveCamera, Points, Scene,
  ShaderMaterial, Vector2, WebGLRenderer,
} from 'three';

const INTRO = 3.8; // seconds
const ALICE = new Vector2(-5.4, 1.1);
const BOB = new Vector2(5.0, -0.1);
const SPAN = 3.9;        // how far the outermost line bows away from the straight one
const GAP = 0.72;        // distance between two lines, where they are widest apart

function mulberry32(seed: number) {
  return () => {
    seed |= 0; seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const clamp01 = (x: number) => Math.min(1, Math.max(0, x));
const smooth = (x: number) => { const c = clamp01(x); return c * c * (3 - 2 * c); };
const rgb = (hex: string) => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255);

// Every grain of the ground is one point. Whether it shows, and how large, comes from how
// much ink the picture wants where it lies: stippling.
const vertex = /* glsl */ `
  attribute vec2 seed;
  uniform vec2 alice, bob;
  uniform float span, gap, phase, front, pixelRatio, grain;
  varying float vDark, vFade;
  void main() {
    vec2 p = position.xz;
    vec2 a = p - alice, b = p - bob;
    float dA = length(a), dB = length(b);
    // Every circle through both agents is one line of the sheaf. bow: how far the one through
    // this grain swings away from the straight line. along: 0 at the asking agent, 1 at the other.
    float angle = acos(clamp(dot(a, b) / max(dA * dB, 1e-4), -1.0, 1.0));
    float bow = 0.5 * distance(alice, bob) * cos(0.5 * angle) / max(sin(0.5 * angle), 1e-3);
    float along = dA / max(dA + dB, 1e-4);
    float line = smoothstep(0.34, 0.74, 0.5 + 0.5 * cos(6.2832 * bow / gap));
    float dash = 0.68 + 0.32 * smoothstep(0.25, 0.75, 0.5 + 0.5 * cos(34.0 * along - phase));
    float dark = 1.0 - smoothstep(0.12, 0.3, bow);
    float ink = line * mix(dash, 1.0, dark) * (1.0 - smoothstep(span - 1.3, span, bow))
      * smoothstep(0.35, 0.8, dA) * smoothstep(0.35, 0.8, dB);
    float reveal = 1.0 - smoothstep(front - 0.1, front, along);
    vec4 mv = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mv;
    float height = gl_Position.y / gl_Position.w;
    // A little grain everywhere, as on paper; ink where the picture wants it. Far away the
    // ground gives way to the sky.
    float want = (0.035 + 0.965 * ink * reveal) * (1.0 - smoothstep(0.45, 0.8, height));
    float size = seed.x < want
      ? (1.5 + 1.7 * seed.y + dark * ink * 0.9) * grain * pixelRatio * (15.0 / -mv.z) : 0.0;
    if (position.y > 0.5) {
      // A grain of the sky: placed on the frame itself, not on the ground.
      gl_Position = vec4(position.x, position.z, 0.0, 1.0);
      height = 1.0; dark = 0.0; ink = 0.0;
      size = (1.6 + 2.2 * seed.y) * grain * pixelRatio;
    }
    if (size <= 0.0) gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    gl_PointSize = size;
    vDark = dark * step(0.5, ink);
    // Dissolve into the page at the bottom edge.
    vFade = smoothstep(-1.0, -0.72, height);
  }
`;
const fragment = /* glsl */ `
  uniform vec3 inkColor, darkColor;
  varying float vDark, vFade;
  void main() {
    float d = length(gl_PointCoord - 0.5);
    float a = (1.0 - smoothstep(0.34, 0.5, d)) * vFade * 0.92;
    if (a < 0.02) discard;
    gl_FragColor = vec4(mix(inkColor, darkColor, vDark) * a, a);
  }
`;

export interface EtherScene { stop(): void }

export function mountEtherScene(host: HTMLElement, canvas: HTMLCanvasElement): EtherScene | null {
  let renderer: WebGLRenderer;
  try {
    renderer = new WebGLRenderer({ canvas, antialias: false, alpha: true, powerPreference: 'low-power' });
  } catch {
    return null;
  }
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  host.dataset.motion = still ? 'reduced' : 'full';
  const small = matchMedia('(max-width: 760px)').matches;
  renderer.setClearColor(0x000000, 0);

  const scene = new Scene();
  const camera = new PerspectiveCamera(34, 2, 0.1, 200);

  // The grains: a jittered grid over the ground, wider than any frame.
  const rand = mulberry32(11);
  const step = small ? 0.09 : 0.07;
  const pos: number[] = [], seed: number[] = [];
  for (let x = -22; x < 22; x += step) {
    for (let z = -12; z < 9; z += step) {
      pos.push(x + (rand() - 0.5) * step, 0, z + (rand() - 0.5) * step);
      seed.push(rand(), rand());
    }
  }
  // The sky's grains: it comes down into the paper grain by grain, thickest just under the
  // top of the frame and thinning out by the middle.
  const haze = (v: number) => smooth(v / 0.1) * (1 - smooth((v - 0.08) / 0.36));
  for (let i = small ? 16000 : 52000; i > 0; i--) {
    const v = rand() * 0.46;
    if (rand() > haze(v)) continue;
    pos.push(rand() * 2 - 1, 1, 1 - 2 * v);
    seed.push(rand(), rand());
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new BufferAttribute(new Float32Array(pos), 3));
  geometry.setAttribute('seed', new BufferAttribute(new Float32Array(seed), 2));
  const uniforms = {
    alice: { value: ALICE }, bob: { value: BOB }, span: { value: SPAN }, gap: { value: GAP }, phase: { value: 0 }, front: { value: 0 },
    pixelRatio: { value: 1 }, grain: { value: 1 },
    inkColor: { value: rgb('#1739b8') }, darkColor: { value: rgb('#0a1d66') },
  };
  const material = new ShaderMaterial({
    uniforms, vertexShader: vertex, fragmentShader: fragment,
    transparent: true, depthWrite: false, depthTest: false, premultipliedAlpha: true,
  });
  const grains = new Points(geometry, material);
  grains.frustumCulled = false;
  scene.add(grains);

  // The two agents: flat, solid dots on the ground, as in the mark.
  const dotMaterial = new MeshBasicMaterial({ color: new Color('#050d33'), depthTest: false });
  const disc = new CircleGeometry(1, 48);
  const dot = (at: Vector2, radius: number) => {
    const mesh = new Mesh(disc, dotMaterial);
    mesh.rotation.x = -Math.PI / 2;
    mesh.position.set(at.x, 0, at.y);
    mesh.userData.radius = radius;
    mesh.renderOrder = 1;
    scene.add(mesh);
    return mesh;
  };
  const aliceDot = dot(ALICE, 0.3), bobDot = dot(BOB, 0.3);

  // phase: where the dashes stand along the lines. It follows the pointer and the scroll, eased.
  let phase = 0, wantPhase = 0, pointer = 0, scrolled = 0;
  let raf = 0, last = 0, clock = still ? INTRO : 0, visible = true, stopped = false;
  const settled = () => clock >= INTRO && Math.abs(wantPhase - phase) < 0.002;
  const draw = () => {
    const k = clamp01(clock / INTRO);
    const front = 1.12 * (1 - (1 - k) * (1 - k)) + (k >= 1 ? 9 : 0); // fast at first, slowing
    uniforms.front.value = front;
    uniforms.phase.value = phase;
    aliceDot.scale.setScalar(aliceDot.userData.radius * (0.001 + smooth(clock / 0.5)));
    bobDot.scale.setScalar(bobDot.userData.radius * (0.001 + smooth((front - 0.95) / 0.15)));
    renderer.render(scene, camera);
    const now = clock < INTRO ? 'intro' : 'rest';
    if (host.dataset.phase !== now) host.dataset.phase = now;
  };
  const tick = (now: number) => {
    raf = 0;
    if (stopped || !visible || document.hidden) return;
    const dt = Math.max(0, Math.min(0.05, (now - last) / 1000));
    last = now;
    clock = Math.min(INTRO, clock + dt);
    phase += (wantPhase - phase) * (1 - Math.exp(-dt * 3));
    draw();
    // Nothing left to move: stop drawing until the visitor moves the pointer or scrolls.
    if (!settled()) raf = requestAnimationFrame(tick);
  };
  const wake = () => {
    if (stopped || still || raf || !visible || document.hidden || settled()) return;
    last = performance.now();
    raf = requestAnimationFrame(tick);
  };

  const resize = () => {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    if (!w || !h) return;
    renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 2));
    uniforms.pixelRatio.value = renderer.getPixelRatio();
    uniforms.grain.value = Math.min(1.25, Math.max(0.7, h / 420));
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    // Step back until both agents and the ring fit the frame's width, at the same angle.
    const tan = Math.tan((camera.fov * Math.PI) / 360);
    const s = Math.max(0.74, 8.0 / (tan * camera.aspect) / Math.hypot(6.5, 13));
    camera.position.set(0, 8.6 * s, 11 * s);
    camera.lookAt(0, 0, 0.2 * s);
    camera.updateProjectionMatrix();
    draw(); // a resize clears the canvas
  };

  const onPointer = (e: PointerEvent) => {
    if (e.pointerType !== 'mouse') return;
    const box = host.getBoundingClientRect();
    pointer = ((e.clientX - box.left) / box.width - 0.5) * 5;
    wantPhase = pointer + scrolled;
    wake();
  };
  const onScroll = () => {
    const box = host.getBoundingClientRect();
    scrolled = clamp01(-box.top / Math.max(1, box.height)) * 9;
    wantPhase = pointer + scrolled;
    wake();
  };
  if (!still) {
    host.addEventListener('pointermove', onPointer, { passive: true });
    addEventListener('scroll', onScroll, { passive: true });
  }

  resize();
  const ro = new ResizeObserver(resize);
  ro.observe(canvas);
  host.dataset.ready = 'true';
  const io = new IntersectionObserver(([e]) => { visible = e.isIntersecting; wake(); });
  io.observe(canvas);
  document.addEventListener('visibilitychange', wake);
  wake();

  return {
    stop() {
      stopped = true;
      if (raf) cancelAnimationFrame(raf);
      io.disconnect(); ro.disconnect();
      document.removeEventListener('visibilitychange', wake);
      host.removeEventListener('pointermove', onPointer);
      removeEventListener('scroll', onScroll);
      geometry.dispose(); material.dispose(); disc.dispose(); dotMaterial.dispose(); renderer.dispose();
    },
  };
}
