// The home page's grain: a light film grain over the hero's painting, as on an old print. The
// painting itself is an image in the page (EtherHero.astro); this scene only sets its clock:
// the host's data-phase is 'intro' for under four seconds, while the painting comes up out of
// the dark, then 'rest', after which nothing moves and nothing is drawn again. Reduced motion:
// 'rest' at once.
import {
  BufferAttribute, BufferGeometry, OrthographicCamera, Points, Scene, ShaderMaterial, WebGLRenderer,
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
const rgb = (hex: string) => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255);

// Every grain is one point placed on the frame itself; it is light or dark, small or a little
// larger, from its seed.
const vertex = /* glsl */ `
  attribute vec2 seed;
  uniform float pixelRatio;
  varying float vLight, vAlpha;
  void main() {
    gl_Position = vec4(position.xy, 0.0, 1.0);
    gl_PointSize = (1.0 + 1.4 * seed.y) * pixelRatio;
    vLight = step(0.5, seed.x);
    vAlpha = 0.05 + 0.09 * fract(seed.x * 7.0);
  }
`;
const fragment = /* glsl */ `
  uniform vec3 lightColor, darkColor;
  varying float vLight, vAlpha;
  void main() {
    float d = length(gl_PointCoord - 0.5);
    float a = (1.0 - smoothstep(0.3, 0.5, d)) * vAlpha;
    if (a < 0.01) discard;
    gl_FragColor = vec4(mix(darkColor, lightColor, vLight) * a, a);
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
  const camera = new OrthographicCamera(-1, 1, 1, -1, 0, 1);

  const rand = mulberry32(11);
  const pos: number[] = [], seed: number[] = [];
  for (let i = small ? 30000 : 90000; i > 0; i--) {
    pos.push(rand() * 2 - 1, rand() * 2 - 1, 0);
    seed.push(rand(), rand());
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new BufferAttribute(new Float32Array(pos), 3));
  geometry.setAttribute('seed', new BufferAttribute(new Float32Array(seed), 2));
  const uniforms = {
    pixelRatio: { value: 1 }, lightColor: { value: rgb('#f2c879') }, darkColor: { value: rgb('#050d33') },
  };
  const material = new ShaderMaterial({
    uniforms, vertexShader: vertex, fragmentShader: fragment,
    transparent: true, depthWrite: false, depthTest: false, premultipliedAlpha: true,
  });
  const grains = new Points(geometry, material);
  grains.frustumCulled = false;
  scene.add(grains);

  let raf = 0, last = 0, clock = still ? INTRO : 0, visible = true, stopped = false;
  const phase = () => {
    const now = clock < INTRO ? 'intro' : 'rest';
    if (host.dataset.phase !== now) host.dataset.phase = now;
  };
  // The picture itself never changes; the loop only runs the intro's clock, then stops.
  const tick = (now: number) => {
    raf = 0;
    if (stopped || !visible || document.hidden) return;
    clock = Math.min(INTRO, clock + Math.max(0, Math.min(0.05, (now - last) / 1000)));
    last = now;
    phase();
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
    renderer.setSize(w, h, false);
    renderer.render(scene, camera); // a resize clears the canvas
    phase();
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
