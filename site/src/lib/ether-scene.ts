// The home page's sky. Two luminous vortices on the horizon are two people's agents; Bob's
// has a ring of light at its heart: his rules. Dust drifts through the whole sky. A comet
// carries Alice's question across, the ring flares while the rules decide, and a warm comet
// carries the answer back. The host's data-phase follows the timeline (ask, check, held,
// reply, done) and data-story the example shown, so the cards in the page can tell the same
// story in words. Reduced motion: one still frame. Offscreen or in a hidden tab: paused.
import {
  BufferAttribute, CustomBlending, OneFactor, AddEquation, BufferGeometry, Color, PerspectiveCamera, Points, Scene,
  ShaderMaterial, Vector3, WebGLRenderer,
} from 'three';

export type Phase = 'rest' | 'ask' | 'check' | 'held' | 'reply' | 'done';
interface Story { held: boolean }
// The two examples of the quickstart: a fact question the rules allow, and a billing question
// that waits for Bob to approve the exact reply.
const STORIES: Story[] = [{ held: false }, { held: true }];

const LOOP = 11; // seconds per story
const ALICE = new Vector3(-5.0, 0, 0.8);
const BOB = new Vector3(4.9, 0, -0.4);
const RING = new Vector3(4.9, 0.55, -0.4);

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

// Every light in the sky is a soft round point; additive, so overlaps glow.
const vertex = /* glsl */ `
  attribute vec4 orbit;   // centre x, centre z, radius, angle (vortex points); unused for dust
  attribute vec4 look;    // size, brightness, warmth, kind (0 dust, 1 vortex, 2 ring)
  uniform float time;
  uniform float pixelRatio;
  uniform float flare;
  uniform float distance;
  varying float vBright;
  varying float vWarm;
  void main() {
    vec3 p = position;
    float bright = look.y;
    if (look.w > 0.5) {
      float r = orbit.z;
      // Inner rings turn faster, as in a whirlpool.
      float a = orbit.w + time * (0.9 / (r + 0.6)) * (look.w > 1.5 ? 2.2 : 1.0);
      p = vec3(orbit.x + cos(a) * r, position.y, orbit.y + sin(a) * r);
      if (look.w > 1.5) bright *= 0.55 + flare * 1.6;
    } else {
      p.y += sin(time * 0.17 + position.x * 0.7) * 0.25;
      bright *= 0.55 + 0.45 * sin(time * (0.6 + look.z) + position.z * 3.0);
    }
    vec4 mv = modelViewMatrix * vec4(p, 1.0);
    gl_Position = projectionMatrix * mv;
    gl_PointSize = look.x * pixelRatio * (30.0 * distance / -mv.z);
    vBright = bright;
    vWarm = look.z;
  }
`;
const fragment = /* glsl */ `
  uniform vec3 cool;
  uniform vec3 warm;
  varying float vBright;
  varying float vWarm;
  void main() {
    float d = length(gl_PointCoord - 0.5);
    float a = exp(-d * d * 18.0);
    if (a < 0.02) discard;
    // Premultiplied light: on the transparent canvas it brightens the sky behind it.
    float k = clamp(vBright * a, 0.0, 1.0);
    gl_FragColor = vec4(mix(cool, warm, vWarm) * k, k);
  }
`;

export interface EtherScene { setStory(i: number): void; setPaused(paused: boolean): void; stop(): void }

// `chosen`: an example the visitor picked before the scene loaded; it is kept from the first frame.
export function mountEtherScene(host: HTMLElement, canvas: HTMLCanvasElement, chosen: number | null = null): EtherScene | null {
  let renderer: WebGLRenderer;
  try {
    renderer = new WebGLRenderer({ canvas, antialias: false, alpha: true, powerPreference: 'low-power' });
  } catch {
    return null;
  }
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  host.dataset.motion = still ? 'reduced' : 'full';
  const small = matchMedia('(max-width: 760px)').matches;
  const rand = mulberry32(7);
  renderer.setClearColor(0x000000, 0);

  const scene = new Scene();
  const camera = new PerspectiveCamera(36, 2, 0.1, 100);
  camera.position.set(0, 8.5, 17);

  // Points: dust, then the two vortices, then Bob's ring.
  const pos: number[] = [], orbit: number[] = [], look: number[] = [];
  const add = (p: number[], o: number[], l: number[]) => { pos.push(...p); orbit.push(...o); look.push(...l); };
  const dust = small ? 700 : 1500;
  for (let i = 0; i < dust; i++) {
    add([(rand() - 0.5) * 34, rand() * 9 - 0.6, (rand() - 0.5) * 16 - 2], [0, 0, 0, 0],
        [0.6 + rand() * 1.6, 0.25 + rand() * 0.55, rand() < 0.12 ? 0.6 : 0, 0]);
  }
  const vortex = (c: Vector3, radius: number, count: number) => {
    const arms = 2;
    for (let i = 0; i < count; i++) {
      const arm = i % arms;
      const core = i % 9 === 0;                      // a soft bright core
      const u = core ? rand() * 0.18 : Math.pow(rand(), 0.8);
      const r = 0.15 + u * radius;
      const a = arm * Math.PI + r * 2.1 + (rand() - 0.5) * (core ? 6 : 0.7);
      const jitter = (rand() - 0.5) * 0.28;
      add([0, (rand() - 0.5) * 0.08, 0], [c.x, c.z, r + jitter, a],
          [0.9 + rand() * 1.9, (0.35 + 0.65 * (1 - u)) * (0.6 + rand() * 0.5), rand() < 0.05 ? 0.5 : 0, 1]);
    }
  };
  vortex(ALICE, 2.5, small ? 1500 : 3000);
  vortex(BOB, 3.4, small ? 2100 : 4200);
  for (let i = 0; i < (small ? 160 : 260); i++) {
    add([0, RING.y + (rand() - 0.5) * 0.05, 0], [RING.x, RING.z, 1.25 + (rand() - 0.5) * 0.08, rand() * Math.PI * 2],
        [1.4 + rand() * 1.4, 0.9, 0.15, 2]);
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new BufferAttribute(new Float32Array(pos), 3));
  geometry.setAttribute('orbit', new BufferAttribute(new Float32Array(orbit), 4));
  geometry.setAttribute('look', new BufferAttribute(new Float32Array(look), 4));
  const uniforms = {
    time: { value: 0 }, pixelRatio: { value: 1 }, flare: { value: 0 }, distance: { value: 1 },
    cool: { value: new Color('#e9eeff') }, warm: { value: new Color('#ffd7a1') },
  };
  const material = new ShaderMaterial({
    uniforms, vertexShader: vertex, fragmentShader: fragment,
    transparent: true, depthWrite: false, blending: CustomBlending,
    blendEquation: AddEquation, blendSrc: OneFactor, blendDst: OneFactor,
    blendSrcAlpha: OneFactor, blendDstAlpha: OneFactor, premultipliedAlpha: true,
  });
  scene.add(new Points(geometry, material));

  // The two comets: a head and a fading tail, moved on the CPU each frame.
  const TAIL = 36;
  const cometGeo = new BufferGeometry();
  const cometPos = new Float32Array(TAIL * 3);
  const cometLook = new Float32Array(TAIL * 4);
  cometGeo.setAttribute('position', new BufferAttribute(cometPos, 3));
  cometGeo.setAttribute('orbit', new BufferAttribute(new Float32Array(TAIL * 4), 4));
  cometGeo.setAttribute('look', new BufferAttribute(cometLook, 4));
  const comet = new Points(cometGeo, material);
  scene.add(comet);

  const arc = (from: Vector3, to: Vector3, lift: number, s: number, out: Vector3) => {
    const k = smooth(s);
    out.lerpVectors(from, to, k);
    out.y += Math.sin(Math.PI * k) * lift;
    return out;
  };
  const tmp = new Vector3();
  const ASK_FROM = new Vector3(ALICE.x, 0.4, ALICE.z);
  const placeComet = (going: boolean, s: number, visible: number) => {
    for (let i = 0; i < TAIL; i++) {
      const back = s - i * 0.012;
      if (going) arc(ASK_FROM, RING, 1.5, back, tmp); else arc(RING, ASK_FROM, 0.5, back, tmp);
      cometPos.set([tmp.x, tmp.y, tmp.z], i * 3);
      const fade = (1 - i / TAIL) * visible * (back < 0 || back > 1 ? 0 : 1);
      cometLook.set([i === 0 ? 30 : 14 * (1 - i / TAIL) + 2, fade, going ? 0.15 : 1, 0], i * 4);
    }
    cometGeo.attributes.position.needsUpdate = true;
    cometGeo.attributes.look.needsUpdate = true;
  };

  // The timeline of one story: the phase and the comet at time t within it.
  const frame = (t: number, story: Story) => {
    const askEnd = 3.4, checkEnd = story.held ? 6.2 : 4.8, replyEnd = checkEnd + 2.6;
    let phase: Phase;
    if (t < 0.6) { phase = 'rest'; placeComet(true, 0, 0); uniforms.flare.value = 0; }
    else if (t < askEnd) { phase = 'ask'; placeComet(true, (t - 0.6) / (askEnd - 0.6), 1); uniforms.flare.value = 0; }
    else if (t < checkEnd) {
      phase = story.held && t > askEnd + 1 ? 'held' : 'check';
      placeComet(true, 1.2, 0);
      uniforms.flare.value = story.held ? 0.55 + 0.25 * Math.sin(t * 4) : smooth((t - askEnd) / 0.5) * (1 - smooth((t - checkEnd + 0.4) / 0.4));
    } else if (t < replyEnd) { phase = 'reply'; placeComet(false, (t - checkEnd) / (replyEnd - checkEnd), 1); uniforms.flare.value = 0; }
    else { phase = 'done'; placeComet(false, 1.2, 0); uniforms.flare.value = 0; }
    return phase;
  };

  let redraw = () => {};
  const resize = () => {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    if (!w || !h) return;
    renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 1.75));
    uniforms.pixelRatio.value = renderer.getPixelRatio();
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    // Narrow screens: step back so both vortices stay in view.
    // Step back until both vortices (x from -7.5 to 8.3) fit the frame's width.
    const halfWidth = Math.tan((camera.fov * Math.PI) / 360) * camera.aspect;
    camera.position.z = Math.max(17, Math.min(40, 9.5 / halfWidth));
    // The same viewing angle from further away, and points that keep their size on screen.
    camera.position.y = 8.5 * camera.position.z / 17;
    uniforms.distance.value = camera.position.z / 17;
    camera.updateProjectionMatrix();
    // Aim so the vortices sit in the middle of the page's stage band (.stage), wherever the
    // copy above it ends: find the look-at height that projects them there.
    const stage = host.querySelector('.stage')?.getBoundingClientRect();
    const box = canvas.getBoundingClientRect();
    const want = stage && box.height ? (stage.top + stage.height * 0.5 - box.top) / box.height : 0.7;
    let lo = -8, hi = 12;
    for (let i = 0; i < 24; i++) {
      const mid = (lo + hi) / 2;
      camera.lookAt(0, mid, 0);
      camera.updateMatrixWorld();
      const y = (1 - ALICE.clone().project(camera).y) / 2;
      // Looking higher moves the vortices down the frame.
      if (y < want) lo = mid; else hi = mid;
    }
    // A resize clears the canvas: draw the current frame again (a still frame needs it).
    redraw();
  };
  const ro = new ResizeObserver(resize);
  ro.observe(canvas);

  let running = !still, visible = true, raf = 0, last = performance.now(), clock = 0;
  const show = (phase: Phase, storyIndex: number) => {
    if (host.dataset.phase !== phase) host.dataset.phase = phase;
    if (host.dataset.story !== String(storyIndex)) host.dataset.story = String(storyIndex);
  };
  let drawn = 0;
  // An example the visitor chose (before or after loading): it loops alone.
  let pinned: number | null = chosen === null ? null : Math.max(0, Math.min(STORIES.length - 1, chosen));
  const draw = (seconds: number) => {
    drawn = seconds;
    const n = Math.floor(seconds / LOOP);
    const storyIndex = pinned ?? n % STORIES.length;
    const phase = frame(seconds - n * LOOP, STORIES[storyIndex]);
    uniforms.time.value = seconds;
    renderer.render(scene, camera);
    show(phase, storyIndex);
  };
  const tick = (now: number) => {
    raf = 0;
    if (!running || !visible || document.hidden) return;
    // A frame's timestamp can precede the moment the loop resumed: never step back.
    clock += Math.max(0, Math.min(0.1, (now - last) / 1000));
    last = now;
    draw(clock);
    raf = requestAnimationFrame(tick);
  };
  const resume = () => { if (running && visible && !document.hidden && !raf) { last = performance.now(); raf = requestAnimationFrame(tick); } };

  // The still frame of each example: its answer on the way back.
  const STILL = [6.4, 7.6];
  redraw = () => draw(drawn);
  resize();
  if (still) draw(STILL[pinned ?? 0]);
  else draw(0);
  host.dataset.ready = 'true';
  const io = new IntersectionObserver(([e]) => { visible = e.isIntersecting; resume(); });
  io.observe(canvas);
  const onVisibility = () => resume();
  document.addEventListener('visibilitychange', onVisibility);
  resume();

  return {
    // The visitor's choice: that example alone, from its beginning (or its still frame).
    setStory(i: number) {
      pinned = Math.max(0, Math.min(STORIES.length - 1, i));
      if (still) { draw(STILL[pinned]); return; }
      clock = 0;
      draw(clock);
    },
    setPaused(paused: boolean) {
      running = !still && !paused;
      if (!running && raf) { cancelAnimationFrame(raf); raf = 0; }
      resume();
    },
    stop() {
      running = false;
      if (raf) cancelAnimationFrame(raf);
      io.disconnect(); ro.disconnect();
      document.removeEventListener('visibilitychange', onVisibility);
      geometry.dispose(); cometGeo.dispose(); material.dispose(); renderer.dispose();
    },
  };
}
