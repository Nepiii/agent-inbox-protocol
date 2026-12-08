// The home page's painting, drawn with WebGL. It is the same picture as the hero's <img>, laid
// out the same way (object-fit: cover, anchored at the bottom), but it arrives differently: the
// paint develops out of the paper from the point where the two hands meet, the clouds settling
// as it spreads, and a spark lights in the gap between the fingertips. The host's data-phase is
// 'intro' for under four seconds, then 'rest', after which nothing moves and nothing is drawn
// again, unless the visitor scrolls: then the painting dissolves back into the paper, from its
// edges toward the hands. Reduced motion: the finished painting at once, and no dissolve.
import {
  Mesh, OrthographicCamera, PlaneGeometry, Scene, ShaderMaterial, Texture, TextureLoader, Vector2, Vector3,
  WebGLRenderer,
} from 'three';

const INTRO = 3.8;                       // seconds
const SPARK = new Vector2(0.627, 0.259); // the gap between the fingertips, in the picture (0..1, from the top left)

const rgb = (hex: string) => new Vector3(...[1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255));

const vertex = /* glsl */ `
  void main() { gl_Position = vec4(position.xy, 0.0, 1.0); }
`;
// Colours are used as stored (no colour-space conversion), so the paper matches the page's CSS.
const fragment = /* glsl */ `
  uniform sampler2D map;
  uniform vec2 res, img, pos, spark;
  uniform float progress, dissolve, pixelRatio;
  uniform vec3 paper, ink, gold;

  float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
  float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1, 0)), u.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), u.x), u.y);
  }
  float fbm(vec2 p) {
    float v = 0.0, a = 0.5;
    for (int k = 0; k < 5; k++) { v += a * noise(p); p *= 2.03; a *= 0.5; }
    return v;
  }

  void main() {
    // Where this pixel falls in the picture, as object-fit: cover with object-position 'pos'.
    vec2 p = vec2(gl_FragCoord.x, res.y - gl_FragCoord.y);
    float s = max(res.x / img.x, res.y / img.y);
    vec2 drawn = img * s;
    vec2 uv = (p - (res - drawn) * pos) / drawn;

    float aspect = img.x / img.y;
    float n = fbm(uv * vec2(aspect, 1.0) * 3.2);
    // Distance from the meeting point, roughened so the paint spreads in brushy tongues.
    float d = length((uv - spark) * vec2(aspect, 1.0));
    float front = d + (n - 0.5) * 0.42;

    // While the paint is wet, the clouds still drift; they settle as it dries.
    float wet = 1.0 - progress;
    vec2 drift = (vec2(fbm(uv * 4.0 + 7.1), fbm(uv * 4.0 + 3.3)) - 0.5) * 0.018 * wet * wet;
    vec2 t = clamp(uv + drift, 0.0, 1.0);
    vec3 color = texture2D(map, vec2(t.x, 1.0 - t.y)).rgb; // textures are stored bottom row first

    // The reveal: paint present where the front has passed.
    float reach = (1.0 - pow(1.0 - progress, 3.0)) * 1.55;
    float shown = 1.0 - smoothstep(reach - 0.09, reach, front);
    // A wet edge of ultramarine runs ahead of the colour.
    float edge = (1.0 - smoothstep(0.0, 0.05, abs(front - reach + 0.045))) * (1.0 - smoothstep(0.8, 1.0, progress));
    color = mix(color, ink, edge * 0.55);
    shown = max(shown, edge * 0.7);

    // Scrolling: the painting goes back into the paper, from its edges toward the hands.
    float back = dissolve * 1.5;
    shown *= smoothstep(back - 0.1, back, 1.35 - front);

    // The picture floats in the paper: its sky fades into the page above, its clouds below.
    float y = p.y / res.y;
    float mist = y < 0.12 ? mix(1.0, 0.72, y / 0.12)
               : y < 0.30 ? mix(0.72, 0.0, (y - 0.12) / 0.18)
               : y < 0.76 ? 0.0
               : mix(0.0, 1.0, (y - 0.76) / 0.24);
    color = mix(color, paper, mist);

    vec3 outc = mix(paper, color, shown);

    // The spark in the gap: it flares as the paint reaches it, then keeps a soft glow.
    vec2 g = (uv - spark) * vec2(aspect, 1.0);
    float flare = smoothstep(0.45, 0.75, progress) * (1.0 + 1.4 * (1.0 - smoothstep(0.75, 1.0, progress)));
    float glow = exp(-dot(g, g) / 0.0004) * 0.75 + exp(-(g.x * g.x / 0.01 + g.y * g.y / 0.00003)) * 0.35;
    outc += gold * glow * flare * (1.0 - dissolve);

    // A fixed grain, as on canvas.
    outc += (hash(floor(gl_FragCoord.xy / pixelRatio)) - 0.5) * 0.025;
    gl_FragColor = vec4(outc, 1.0);
  }
`;

export interface EtherScene { stop(): void }

export async function mountEtherScene(
  host: HTMLElement, canvas: HTMLCanvasElement, img: HTMLImageElement,
): Promise<EtherScene | null> {
  let renderer: WebGLRenderer;
  try {
    renderer = new WebGLRenderer({ canvas, antialias: false, alpha: false, powerPreference: 'low-power' });
  } catch {
    return null;
  }
  let map: Texture;
  try {
    map = await new TextureLoader().loadAsync(img.currentSrc || img.src);
  } catch {
    renderer.dispose();
    return null;
  }
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  host.dataset.motion = still ? 'reduced' : 'full';

  const position = getComputedStyle(img).objectPosition.split(' ').map(v => parseFloat(v) / 100);
  const uniforms = {
    map: { value: map },
    res: { value: new Vector2(1, 1) },
    img: { value: new Vector2(map.image.width, map.image.height) },
    pos: { value: new Vector2(position[0] ?? 0.5, position[1] ?? 1) },
    spark: { value: SPARK },
    progress: { value: still ? 1 : 0 },
    dissolve: { value: 0 },
    pixelRatio: { value: 1 },
    paper: { value: rgb('#efe4cc') },
    ink: { value: rgb('#1739b8') },
    gold: { value: rgb('#f2c879') },
  };
  const material = new ShaderMaterial({ uniforms, vertexShader: vertex, fragmentShader: fragment, depthTest: false, depthWrite: false });
  const geometry = new PlaneGeometry(2, 2);
  const scene = new Scene();
  scene.add(new Mesh(geometry, material));
  const camera = new OrthographicCamera(-1, 1, 1, -1, 0, 1);

  let raf = 0, last = 0, clock = still ? INTRO : 0, visible = true, stopped = false, pending = false;
  const draw = () => {
    uniforms.progress.value = Math.min(1, clock / INTRO);
    renderer.render(scene, camera);
    const now = clock < INTRO ? 'intro' : 'rest';
    if (host.dataset.phase !== now) host.dataset.phase = now;
  };
  const tick = (now: number) => {
    raf = 0;
    if (stopped || !visible || document.hidden) return;
    clock = Math.min(INTRO, clock + Math.max(0, Math.min(0.05, (now - last) / 1000)));
    last = now;
    draw();
    if (clock < INTRO) raf = requestAnimationFrame(tick);
  };
  const wake = () => {
    if (stopped || still || raf || !visible || document.hidden || clock >= INTRO) return;
    last = performance.now();
    raf = requestAnimationFrame(tick);
  };

  // The dissolve follows the scroll position; it is drawn only when that changes.
  const dissolveNow = () => {
    if (still) return 0;
    const r = host.getBoundingClientRect();
    return Math.min(1, Math.max(0, -r.top / (r.height * 0.85)));
  };
  const onScroll = () => {
    if (pending || stopped) return;
    pending = true;
    requestAnimationFrame(() => {
      pending = false;
      const v = dissolveNow();
      if (v !== uniforms.dissolve.value) { uniforms.dissolve.value = v; if (!raf) draw(); }
    });
  };

  const resize = () => {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    if (!w || !h) return;
    renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 2));
    renderer.setSize(w, h, false);
    const pr = renderer.getPixelRatio();
    uniforms.pixelRatio.value = pr;
    uniforms.res.value.set(w * pr, h * pr);
    draw(); // a resize clears the canvas
  };

  uniforms.dissolve.value = dissolveNow();
  resize();
  const ro = new ResizeObserver(resize);
  ro.observe(canvas);
  host.dataset.ready = 'true';
  const io = new IntersectionObserver(([e]) => { visible = e.isIntersecting; wake(); });
  io.observe(canvas);
  document.addEventListener('visibilitychange', wake);
  addEventListener('scroll', onScroll, { passive: true });
  wake();

  return {
    stop() {
      stopped = true;
      if (raf) cancelAnimationFrame(raf);
      io.disconnect(); ro.disconnect();
      document.removeEventListener('visibilitychange', wake);
      removeEventListener('scroll', onScroll);
      geometry.dispose(); material.dispose(); map.dispose(); renderer.dispose();
    },
  };
}
