// The home page's ground: paper under the ink sky, stippled like a print. The sky comes down
// into the paper grain by grain, and the paper keeps a light grain of its own. The symbolon
// lying on it is drawn in the page (Symbolon.astro); this scene only sets its clock: the
// host's data-phase is 'intro' for under four seconds, while the token's halves join, then
// 'rest', after which nothing moves and nothing is drawn again. Reduced motion: 'rest' at once.
import {
  BufferAttribute, BufferGeometry, PerspectiveCamera, Points, Scene, ShaderMaterial, WebGLRenderer,
} from 'three';

const INTRO = 3.8; // seconds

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
  uniform float pixelRatio, grain;
  varying float vFade;
  void main() {
    vec4 mv = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mv;
    float height = gl_Position.y / gl_Position.w;
    // A light grain on the paper; far away the ground gives way to the sky.
    float want = 0.035 * (1.0 - smoothstep(0.45, 0.8, height));
    float size = seed.x < want ? (1.5 + 1.7 * seed.y) * grain * pixelRatio * (15.0 / -mv.z) : 0.0;
    if (position.y > 0.5) {
      // A grain of the sky: placed on the frame itself, not on the ground.
      gl_Position = vec4(position.x, position.z, 0.0, 1.0);
      height = 1.0;
      size = (1.6 + 2.2 * seed.y) * grain * pixelRatio;
    }
    if (size <= 0.0) gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    gl_PointSize = size;
    // Dissolve into the page at the bottom edge.
    vFade = smoothstep(-1.0, -0.72, height);
  }
`;
const fragment = /* glsl */ `
  uniform vec3 inkColor;
  varying float vFade;
  void main() {
    float d = length(gl_PointCoord - 0.5);
    float a = (1.0 - smoothstep(0.34, 0.5, d)) * vFade * 0.92;
    if (a < 0.02) discard;
    gl_FragColor = vec4(inkColor * a, a);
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
    pixelRatio: { value: 1 }, grain: { value: 1 }, inkColor: { value: rgb('#1739b8') },
  };
  const material = new ShaderMaterial({
    uniforms, vertexShader: vertex, fragmentShader: fragment,
    transparent: true, depthWrite: false, depthTest: false, premultipliedAlpha: true,
  });
  const grains = new Points(geometry, material);
  grains.frustumCulled = false;
  scene.add(grains);

  let raf = 0, last = 0, clock = still ? INTRO : 0, visible = true, stopped = false;
  const draw = () => {
    renderer.render(scene, camera);
    const now = clock < INTRO ? 'intro' : 'rest';
    if (host.dataset.phase !== now) host.dataset.phase = now;
  };
  // The picture itself never changes; the loop only runs the intro's clock, then stops.
  const tick = (now: number) => {
    raf = 0;
    if (stopped || !visible || document.hidden) return;
    clock = Math.min(INTRO, clock + Math.max(0, Math.min(0.05, (now - last) / 1000)));
    last = now;
    const now2 = clock < INTRO ? 'intro' : 'rest';
    if (host.dataset.phase !== now2) host.dataset.phase = now2;
    if (clock < INTRO) raf = requestAnimationFrame(tick);
  };
  const wake = () => {
    if (stopped || still || raf || !visible || document.hidden || clock >= INTRO) return;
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
    const tan = Math.tan((camera.fov * Math.PI) / 360);
    const s = Math.max(0.74, 8.0 / (tan * camera.aspect) / Math.hypot(6.5, 13));
    camera.position.set(0, 8.6 * s, 11 * s);
    camera.lookAt(0, 0, 0.2 * s);
    camera.updateProjectionMatrix();
    draw(); // a resize clears the canvas
  };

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
      geometry.dispose(); material.dispose(); renderer.dispose();
    },
  };
}
