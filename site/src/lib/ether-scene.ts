// The home page's scene: the project's mark, drawn in light and set in motion. Two agents are
// two instruments of fine rings on the horizon, each with a small gyroscope at its heart (what
// its owner knows). Bob's has one more ring, a dial with a single opening: his rules. A sealed
// letter carries Alice's question along the thread and stops at the dial, outside. The dial
// turns; only when its opening lines up does anything inside light up, and a warm letter
// carries the answer back. When Bob must approve the reply, the answer waits inside the closed
// dial until his approval rings out. The host's data-phase follows the timeline (ask, check,
// held, reply, done) and data-story the example shown, so the cards in the page can tell the
// same story in words. Reduced motion: one still frame. Offscreen or in a hidden tab: paused.
import {
  AddEquation, BufferAttribute, BufferGeometry, CustomBlending, Group, Mesh, OneFactor, OneMinusSrcAlphaFactor,
  PerspectiveCamera, PlaneGeometry, Points, QuadraticBezierCurve3, Scene, ShaderMaterial, Vector3, WebGLRenderer,
} from 'three';

export type Phase = 'rest' | 'ask' | 'check' | 'held' | 'reply' | 'done';
interface Story { held: boolean }
// The two examples of the quickstart: a fact question the rules allow, and a billing question
// that waits for Bob to approve the exact reply.
const STORIES: Story[] = [{ held: false }, { held: true }];

const LOOP = 11; // seconds per story
const ALICE = new Vector3(-5.0, 0, 0.8);
const BOB = new Vector3(4.9, 0, -0.4);
const DIAL = 1.75;                       // radius of Bob's dial
const GATE = new Vector3(BOB.x - DIAL, 0, BOB.z); // where the thread meets the dial
const TAU = Math.PI * 2;
const REST = Math.PI + 2.2;              // the dial's opening at rest: turned away from the thread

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
const span = (t: number, from: number, to: number) => clamp01((t - from) / (to - from));
// Colours are written to the canvas as they are (sRGB, like the CSS around it).
const rgb = (hex: string) => new Vector3(
  parseInt(hex.slice(1, 3), 16) / 255, parseInt(hex.slice(3, 5), 16) / 255, parseInt(hex.slice(5, 7), 16) / 255);
const CREAM = rgb('#f6efe0'), MINT = rgb('#7df0bd'), AMBER = rgb('#ffb347');

// A ring is one flat square whose shader draws a circle of constant width in pixels, so the
// lines stay as fine as ink at any size and from any angle. Options: dashes, an opening,
// tick marks inside (the dial), a filled disc, a halo.
const ringVertex = /* glsl */ `
  varying vec2 vP;
  void main() {
    vP = position.xy * 1.3;
    gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  }
`;
const ringFragment = /* glsl */ `
  uniform vec3 tint;
  uniform float opacity, width, dashes, fill, rot, gapHalf, ticks, tickLen, disc, glow, pixelRatio;
  varying vec2 vP;
  const float PI = 3.14159265, TAU = 6.2831853;
  void main() {
    float r = length(vP);
    float fw = max(fwidth(r), 1e-5) * pixelRatio; // one CSS pixel, in the ring's own units
    float px = (r - 1.0) / fw;                 // distance to the circle, in CSS pixels
    float line = disc > 0.5 ? 1.0 - smoothstep(-0.5, 0.5, px)
                            : 1.0 - smoothstep(width * 0.5 - 0.5, width * 0.5 + 0.5, abs(px));
    float a = atan(vP.y, vP.x) - rot;
    float apx = fw / max(r, 1e-3);             // radians per pixel
    if (dashes > 0.5) {
      float k = dashes / TAU, u = fract(a * k), e = apx * k;
      line *= smoothstep(0.0, e, u) * (1.0 - smoothstep(fill, fill + e, u));
    }
    if (ticks > 0.5) {
      float k = ticks / TAU, u = abs(fract(a * k + 0.5) - 0.5) / (apx * k);
      float tick = (1.0 - smoothstep(0.4, 1.4, u)) * smoothstep(1.0 - tickLen - fw, 1.0 - tickLen, r)
                 * (1.0 - smoothstep(-0.5, 0.5, px));
      line = max(line, tick * 0.8);
    }
    float open = 1.0;
    if (gapHalf > 0.0) {
      float da = abs(mod(a + PI, TAU) - PI);    // the opening is at the ring's own angle 0
      open = smoothstep(gapHalf, gapHalf + apx * 1.5, da);
    }
    float halo = glow * exp(-px * px / 90.0);
    float al = line * open * opacity;
    // Premultiplied: the line covers the sky, the halo only adds light to it.
    gl_FragColor = vec4(tint * (al + halo * open * opacity), al);
  }
`;

// Round points: the dust of the sky, the glow at each agent's heart, the dots of the thread.
const pointVertex = /* glsl */ `
  attribute vec4 look;    // size in px, brightness, warmth, kind (0 dust, 1 Alice's heart, 2 Bob's, 3 thread)
  attribute float along;  // thread dots: 0 at Alice, 1 at the dial
  uniform float time, pixelRatio, heartA, heartB, head, dir, trail, trailWarm;
  varying float vBright, vWarm, vCrisp;
  void main() {
    vec3 p = position;
    float bright = look.y, size = look.x;
    vWarm = look.z; vCrisp = 0.0;
    if (look.w < 0.5) {
      p.y += sin(time * 0.17 + position.x * 0.7) * 0.2;
      bright *= 0.6 + 0.4 * sin(time * (0.6 + look.z) + position.z * 3.0);
    } else if (look.w < 1.5) { bright *= heartA; }
    else if (look.w < 2.5) { bright *= heartB; }
    else {
      // The thread glows where the letter has just passed.
      float behind = (head - along) * dir;
      float lit = behind >= 0.0 ? exp(-behind * 6.0) * trail : 0.0;
      bright += lit * 0.7; size *= 1.0 + lit * 0.9; vWarm = trailWarm * lit; vCrisp = 1.0;
    }
    gl_Position = projectionMatrix * modelViewMatrix * vec4(p, 1.0);
    gl_PointSize = size * pixelRatio;
    vBright = bright;
  }
`;
const pointFragment = /* glsl */ `
  uniform vec3 cool, warm;
  varying float vBright, vWarm, vCrisp;
  void main() {
    float d = length(gl_PointCoord - 0.5);
    float soft = exp(-d * d * 18.0);
    float a = mix(soft, 1.0 - smoothstep(0.3, 0.5, d), vCrisp);
    if (a < 0.02) discard;
    float k = clamp(vBright * a, 0.0, 1.0);
    // Dust and hearts only add light; thread dots are drawn over the sky.
    gl_FragColor = vec4(mix(cool, warm, vWarm) * k, k * vCrisp);
  }
`;

// The letters: a paper envelope with its flap and seal, always facing the visitor.
const letterVertex = /* glsl */ `
  attribute vec4 look;    // size in px, opacity, warmth, tilt
  uniform float pixelRatio;
  varying float vSize, vOpacity, vWarm, vTilt;
  void main() {
    gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
    vSize = look.x * pixelRatio; vOpacity = look.y; vWarm = look.z; vTilt = look.w;
    gl_PointSize = vSize;
  }
`;
const letterFragment = /* glsl */ `
  uniform vec3 cool, warm, ink;
  varying float vSize, vOpacity, vWarm, vTilt;
  float segment(vec2 p, vec2 a, vec2 b) {
    vec2 pa = p - a, ba = b - a;
    return length(pa - ba * clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0));
  }
  void main() {
    if (vOpacity < 0.01) discard;
    vec2 p = (gl_PointCoord - 0.5) * 2.0; p.y = -p.y;
    float c = cos(vTilt), s = sin(vTilt);
    p = vec2(c * p.x - s * p.y, s * p.x + c * p.y);
    vec2 hs = vec2(0.6, 0.4), q = abs(p) - hs;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - 0.05;
    float aa = 2.0 / vSize;
    float body = 1.0 - smoothstep(-aa, aa, d);
    vec2 fold = vec2(0.0, -0.04);
    float flap = min(segment(p, vec2(-hs.x, hs.y), fold), segment(p, vec2(hs.x, hs.y), fold));
    float lines = max(1.0 - smoothstep(aa * 0.5, aa * 1.5, flap), 1.0 - smoothstep(aa * 0.8, aa * 2.0, abs(d + aa * 1.2)));
    float seal = 1.0 - smoothstep(0.12 - aa, 0.12 + aa, length(p - fold));
    vec3 paper = mix(cool, warm, vWarm);
    vec3 col = mix(paper, ink, max(lines * 0.7, seal));
    float halo = exp(-max(d, 0.0) * max(d, 0.0) * 22.0) * 0.4 * (1.0 - body);
    gl_FragColor = vec4((col * body + paper * halo) * vOpacity, body * vOpacity);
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
  const world = new Group(); // everything, so the pointer can tilt it a little
  scene.add(world);
  const camera = new PerspectiveCamera(36, 2, 0.1, 100);
  camera.position.set(0, 10.5, 15.5);

  const blend = {
    transparent: true, depthWrite: false, depthTest: false, blending: CustomBlending, blendEquation: AddEquation,
    blendSrc: OneFactor, blendDst: OneMinusSrcAlphaFactor, blendSrcAlpha: OneFactor, blendDstAlpha: OneMinusSrcAlphaFactor,
    premultipliedAlpha: true,
  } as const;
  const disposables: { dispose(): void }[] = [];

  const pixelRatio = { value: 1 }; // shared by every material: sizes are in CSS pixels

  // Rings.
  const square = new PlaneGeometry(2, 2);
  disposables.push(square);
  interface RingOptions {
    opacity?: number; width?: number; dashes?: number; fill?: number; gapHalf?: number; ticks?: number;
    tickLen?: number; disc?: boolean; glow?: number; flat?: boolean;
  }
  const ring = (parent: Group, radius: number, o: RingOptions = {}) => {
    const uniforms = {
      tint: { value: CREAM.clone() }, opacity: { value: o.opacity ?? 1 }, width: { value: (o.width ?? 1.5) * (small ? 0.8 : 1) },
      dashes: { value: o.dashes ?? 0 }, fill: { value: o.fill ?? 0.5 }, rot: { value: 0 }, gapHalf: { value: o.gapHalf ?? 0 },
      ticks: { value: o.ticks ?? 0 }, tickLen: { value: o.tickLen ?? 0.1 }, disc: { value: o.disc ? 1 : 0 }, glow: { value: o.glow ?? 0 }, pixelRatio,
    };
    const material = new ShaderMaterial({ uniforms, vertexShader: ringVertex, fragmentShader: ringFragment, ...blend });
    disposables.push(material);
    const mesh = new Mesh(square, material);
    mesh.scale.setScalar(radius * 1.3);
    if (o.flat !== false) mesh.rotation.x = -Math.PI / 2; // lying on the horizon
    mesh.frustumCulled = false;
    parent.add(mesh);
    return { mesh, uniforms };
  };
  const agent = (at: Vector3) => { const g = new Group(); g.position.copy(at); world.add(g); return g; };
  const alice = agent(ALICE), bob = agent(BOB);

  const aliceOuter = ring(alice, 1.9, { dashes: 30, fill: 0.55, opacity: 0.8 });
  ring(alice, 1.05, { opacity: 0.6, width: 1.3 });
  const aliceGyro = [ring(alice, 0.62, { flat: false, opacity: 0.9, width: 1.5 }), ring(alice, 0.5, { flat: false, opacity: 0.7, width: 1.3 })];
  ring(alice, 0.13, { disc: true });

  const bobOuter = ring(bob, 2.9, { dashes: 5, fill: 0.92, opacity: 0.6, width: 1.3 });
  const dial = ring(bob, DIAL, { width: 2.6, ticks: small ? 32 : 48, tickLen: 0.11, gapHalf: 0.26, glow: 0.22 });
  const pulse = ring(bob, DIAL, { width: 2, opacity: 0 });
  const bobGyro = [ring(bob, 0.95, { flat: false, opacity: 0.9, width: 1.5 }), ring(bob, 0.78, { flat: false, opacity: 0.7, width: 1.3 })];
  ring(bob, 0.17, { disc: true });

  // Points: dust, the two hearts, the thread.
  const thread = new QuadraticBezierCurve3(
    new Vector3(ALICE.x + 1.05, 0, ALICE.z),
    new Vector3((ALICE.x + GATE.x) / 2, 2.1, (ALICE.z + GATE.z) / 2),
    GATE.clone());
  const pos: number[] = [], look: number[] = [], along: number[] = [];
  const dust = small ? 220 : 480;
  for (let i = 0; i < dust; i++) {
    pos.push((rand() - 0.5) * 36, rand() * 10 - 1, (rand() - 0.5) * 16 - 2);
    look.push(1.6 + rand() * 2.6, 0.12 + rand() * 0.36, rand() < 0.12 ? 0.6 : 0, 0); along.push(0);
  }
  pos.push(ALICE.x, ALICE.y, ALICE.z); look.push(small ? 90 : 150, 0.5, 0, 1); along.push(0);
  pos.push(BOB.x, BOB.y, BOB.z); look.push(small ? 110 : 190, 0.5, 0.25, 2); along.push(0);
  const DOTS = small ? 44 : 72;
  const at = new Vector3();
  for (let i = 0; i <= DOTS; i++) {
    thread.getPoint(i / DOTS, at);
    pos.push(at.x, at.y, at.z); look.push(small ? 2.6 : 3.2, 0.42, 0, 3); along.push(i / DOTS);
  }
  const pointGeo = new BufferGeometry();
  pointGeo.setAttribute('position', new BufferAttribute(new Float32Array(pos), 3));
  pointGeo.setAttribute('look', new BufferAttribute(new Float32Array(look), 4));
  pointGeo.setAttribute('along', new BufferAttribute(new Float32Array(along), 1));
  const pointUniforms = {
    time: { value: 0 }, pixelRatio, heartA: { value: 1 }, heartB: { value: 1 },
    head: { value: 0 }, dir: { value: 1 }, trail: { value: 0 }, trailWarm: { value: 0 },
    cool: { value: CREAM }, warm: { value: AMBER },
  };
  const pointMat = new ShaderMaterial({ uniforms: pointUniforms, vertexShader: pointVertex, fragmentShader: pointFragment, ...blend });
  const points = new Points(pointGeo, pointMat);
  points.frustumCulled = false;
  points.renderOrder = -1;
  world.add(points);

  // The two letters: the question (0) and the answer (1).
  const letterPos = new Float32Array(6), letterLook = new Float32Array(8);
  const letterGeo = new BufferGeometry();
  letterGeo.setAttribute('position', new BufferAttribute(letterPos, 3));
  letterGeo.setAttribute('look', new BufferAttribute(letterLook, 4));
  const letterUniforms = { pixelRatio, cool: { value: rgb('#fffaf0') }, warm: { value: rgb('#ffd9a8') }, ink: { value: rgb('#0a1d66') } };
  const letterMat = new ShaderMaterial({ uniforms: letterUniforms, vertexShader: letterVertex, fragmentShader: letterFragment, ...blend });
  const letters = new Points(letterGeo, letterMat);
  letters.frustumCulled = false;
  letters.renderOrder = 2;
  world.add(letters);
  disposables.push(pointGeo, pointMat, letterGeo, letterMat);
  const LETTER = small ? 32 : 44;
  const placeLetter = (i: number, p: Vector3, opacity: number, warmth: number, tilt: number) => {
    letterPos.set([p.x, p.y + 0.12, p.z], i * 3);
    letterLook.set([LETTER, clamp01(opacity), warmth, tilt], i * 4);
  };
  const tmp = new Vector3();
  // The answer's way out: from Bob's heart to the dial's opening, then back along the thread.
  const WAIT = new Vector3().lerpVectors(BOB, GATE, 0.62); // held: drafted, still inside the dial
  const wayBack = (s: number, out: Vector3) => {
    if (s < 0.2) return out.lerpVectors(WAIT, GATE, smooth(s / 0.2));
    return thread.getPoint(1 - smooth((s - 0.2) / 0.8), out);
  };

  // One story at time t: where the letters are, what the dial does, and the phase in words.
  const frame = (t: number, story: Story) => {
    const askEnd = 3.4, checkEnd = story.held ? 6.2 : 4.8, replyEnd = checkEnd + 2.6;
    const P = pointUniforms;
    let phase: Phase = 'rest';
    let opening = REST, verdict = 0, hold = 0, wave = 0, heartA = 0.55, heartB = 0.5;
    P.trail.value = 0;
    placeLetter(0, thread.getPoint(0, tmp), 0, 0, 0);
    placeLetter(1, WAIT, 0, 1, 0);

    if (t < 0.6) {
      phase = 'rest';
    } else if (t < askEnd) {
      phase = 'ask';
      const s = smooth(span(t, 0.6, askEnd));
      placeLetter(0, thread.getPoint(s, tmp), span(t, 0.6, 1.0), 0, Math.sin(t * 2.2) * 0.12);
      P.head.value = s; P.dir.value = 1; P.trail.value = 1; P.trailWarm.value = 0;
      heartA = 0.55 + 0.45 * smooth(span(t, 0.6, 1.0)) * (1 - smooth(span(t, 1.0, 2.2)));
    } else if (t < checkEnd) {
      // The question waits at the dial, outside, while the rules decide.
      if (!story.held) {
        phase = 'check';
        const c = span(t, askEnd, checkEnd);
        opening = REST + (TAU - 2.2) * smooth(c);
        verdict = smooth((c - 0.7) / 0.3);
        wave = span(t, checkEnd - 0.35, checkEnd + 0.9);
        placeLetter(0, GATE, 1 - smooth((c - 0.75) / 0.25), 0, 0);
        placeLetter(1, WAIT, smooth((c - 0.8) / 0.2), 1, 0);
        heartB = 0.5 + 0.5 * verdict;
      } else {
        phase = t > askEnd + 1 ? 'held' : 'check';
        // The rules allow a draft and hold it: the dial turns, but not to its opening.
        const turn = smooth(span(t, askEnd, askEnd + 1.1));
        const approve = smooth(span(t, 5.3, checkEnd));
        opening = REST + 0.9 * turn + (TAU - 2.2 - 0.9) * approve;
        hold = turn * (1 - approve);
        verdict = approve;
        wave = span(t, 5.3, 6.6);
        placeLetter(0, GATE, 1 - smooth(span(t, askEnd + 0.5, askEnd + 1.2)), 0, 0);
        const drafted = smooth(span(t, askEnd + 0.8, askEnd + 1.6));
        placeLetter(1, tmp.lerpVectors(BOB, WAIT, drafted), drafted, 1, Math.sin(t * 3.0) * 0.08 * hold);
        heartB = 0.5 + 0.3 * drafted + 0.15 * Math.sin(t * 4) * hold;
      }
    } else if (t < replyEnd) {
      phase = 'reply';
      const s = span(t, checkEnd, replyEnd);
      opening = REST + TAU - 2.2; verdict = 1;
      wave = story.held ? span(t, 5.3, 6.6) : span(t, checkEnd - 0.35, checkEnd + 0.9);
      placeLetter(1, wayBack(s, tmp), 1, 1, Math.sin(t * 2.2) * 0.12);
      P.head.value = s < 0.2 ? 1.2 : 1 - smooth((s - 0.2) / 0.8); P.dir.value = -1; P.trail.value = span(s, 0.15, 0.3); P.trailWarm.value = 1;
      heartB = 1 - 0.5 * s;
    } else {
      phase = 'done';
      // The answer has arrived; the dial turns away again.
      const settle = smooth(span(t, replyEnd, replyEnd + 1.2));
      opening = REST + TAU - 2.2 + 2.2 * settle; verdict = 1 - settle;
      placeLetter(1, thread.getPoint(0, tmp), 1 - span(t, replyEnd, replyEnd + 0.5), 1, 0);
      heartA = 0.55 + 0.45 * smooth(span(t, replyEnd, replyEnd + 0.4)) * (1 - smooth(span(t, replyEnd + 0.4, replyEnd + 1.6)));
    }

    dial.uniforms.rot.value = opening;
    dial.uniforms.tint.value.copy(CREAM).lerp(AMBER, hold).lerp(MINT, verdict);
    dial.uniforms.glow.value = 0.22 + 0.5 * Math.max(verdict, hold * (0.7 + 0.3 * Math.sin(t * 4)));
    // The verdict rings out from the dial once.
    const out = wave > 0 && wave < 1 ? wave : 0;
    pulse.mesh.scale.setScalar((DIAL + 1.9 * smooth(out)) * 1.3);
    pulse.uniforms.opacity.value = out ? 0.7 * (1 - out) * Math.min(1, out * 8) : 0;
    pulse.uniforms.tint.value.copy(MINT);
    P.heartA.value = heartA; P.heartB.value = heartB;
    letterGeo.attributes.position.needsUpdate = true;
    letterGeo.attributes.look.needsUpdate = true;
    return phase;
  };

  // What turns on its own, whatever the story does.
  const ambient = (time: number) => {
    aliceOuter.uniforms.rot.value = time * 0.07;
    bobOuter.uniforms.rot.value = -time * 0.04;
    aliceGyro[0].mesh.rotation.set(time * 0.5, time * 0.31, 0);
    aliceGyro[1].mesh.rotation.set(1.2 - time * 0.37, 0.6 + time * 0.23, 0);
    bobGyro[0].mesh.rotation.set(0.4 + time * 0.36, time * 0.22, 0);
    bobGyro[1].mesh.rotation.set(1.5 - time * 0.27, 0.9 + time * 0.3, 0);
  };

  let redraw = () => {};
  const stage = host.querySelector('.stage');
  const resize = () => {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    if (!w || !h) return;
    renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 2));
    pixelRatio.value = renderer.getPixelRatio();
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    // Step back until both instruments (x from -6.9 to 7.8) fit the frame's width and Bob's
    // rings fit the page's stage band (.stage) in height, at the same viewing angle.
    const band = stage?.getBoundingClientRect();
    const box = canvas.getBoundingClientRect();
    const tan = Math.tan((camera.fov * Math.PI) / 360);
    const reach = Math.hypot(10.5, 15.5) / 15.5; // distance to the scene, per unit of camera z
    const forWidth = 7.2 / (tan * camera.aspect);
    const forHeight = band && band.height ? (2.9 * box.height) / (band.height * 2 * tan * reach) : 0;
    camera.position.z = Math.min(40, Math.max(15.5, forWidth, forHeight));
    camera.position.y = 10.5 * camera.position.z / 15.5;
    camera.updateProjectionMatrix();
    // Aim so the instruments sit in the middle of the stage band, wherever the copy above it
    // ends: find the look-at height that projects them there.
    const want = band && box.height ? (band.top + band.height * 0.52 - box.top) / box.height : 0.7;
    let lo = -8, hi = 12;
    for (let i = 0; i < 24; i++) {
      const mid = (lo + hi) / 2;
      camera.lookAt(0, mid, 0);
      camera.updateMatrixWorld();
      const y = (1 - tmp.set(0, 0, 0).project(camera).y) / 2;
      // Looking higher moves the scene down the frame.
      if (y < want) lo = mid; else hi = mid;
    }
    // A resize clears the canvas: draw the current frame again (a still frame needs it).
    redraw();
  };
  // The stage band moves when the cards below it change height (another example, a narrower
  // window): follow it, so the scene never drifts behind the text.
  const ro = new ResizeObserver(resize);
  ro.observe(canvas);
  if (stage) ro.observe(stage);

  let running = !still, visible = true, raf = 0, last = performance.now(), clock = 0;
  const show = (phase: Phase, storyIndex: number) => {
    if (host.dataset.phase !== phase) host.dataset.phase = phase;
    if (host.dataset.story !== String(storyIndex)) host.dataset.story = String(storyIndex);
  };
  let drawn = 0;
  // An example the visitor chose (before or after loading): it loops alone.
  let pinned: number | null = chosen === null ? null : Math.max(0, Math.min(STORIES.length - 1, chosen));
  // The pointer tilts the whole scene a little; eased, and only while it plays.
  let tiltX = 0, tiltY = 0, wantX = 0, wantY = 0;
  const draw = (seconds: number) => {
    drawn = seconds;
    const n = Math.floor(seconds / LOOP);
    const storyIndex = pinned ?? n % STORIES.length;
    const phase = frame(seconds - n * LOOP, STORIES[storyIndex]);
    ambient(seconds);
    pointUniforms.time.value = seconds;
    world.rotation.set(tiltX, tiltY, 0);
    renderer.render(scene, camera);
    show(phase, storyIndex);
  };
  const tick = (now: number) => {
    raf = 0;
    if (!running || !visible || document.hidden) return;
    // A frame's timestamp can precede the moment the loop resumed: never step back.
    const dt = Math.max(0, Math.min(0.1, (now - last) / 1000));
    clock += dt;
    last = now;
    const ease = 1 - Math.exp(-dt * 3);
    tiltX += (wantX - tiltX) * ease; tiltY += (wantY - tiltY) * ease;
    draw(clock);
    raf = requestAnimationFrame(tick);
  };
  const resume = () => { if (running && visible && !document.hidden && !raf) { last = performance.now(); raf = requestAnimationFrame(tick); } };
  const onPointer = (e: PointerEvent) => {
    if (e.pointerType !== 'mouse') return;
    const box = host.getBoundingClientRect();
    wantY = ((e.clientX - box.left) / box.width - 0.5) * 0.09;
    wantX = ((e.clientY - box.top) / box.height - 0.5) * 0.05;
  };
  const onLeave = () => { wantX = 0; wantY = 0; };
  if (!still) {
    host.addEventListener('pointermove', onPointer, { passive: true });
    host.addEventListener('pointerleave', onLeave, { passive: true });
  }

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
      host.removeEventListener('pointermove', onPointer);
      host.removeEventListener('pointerleave', onLeave);
      for (const d of disposables) d.dispose();
      renderer.dispose();
    },
  };
}
