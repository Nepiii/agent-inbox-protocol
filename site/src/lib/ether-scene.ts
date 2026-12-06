// The home page's mark, as a real object: two rings linked like a chain, one per owner's agent.
// The larger one carries, inside it, a second ring with a single opening (its owner's rules)
// around a warm core (what its owner knows). On load the rings are drawn, once, in about three
// seconds; then the piece rests. It never moves on its own again: it only leans toward the
// pointer and turns a little as the page scrolls. Reduced motion: the finished piece, still.
// The host's data-phase is 'intro' while it is drawn and 'rest' after.
import {
  Color, DirectionalLight, Group, HemisphereLight, Mesh, MeshStandardMaterial, PerspectiveCamera, Scene,
  SphereGeometry, TorusGeometry, WebGLRenderer,
} from 'three';

const TAU = Math.PI * 2;
const INTRO = 3; // seconds
const clamp01 = (x: number) => Math.min(1, Math.max(0, x));
const smooth = (x: number) => { const c = clamp01(x); return c * c * (3 - 2 * c); };
const span = (t: number, from: number, to: number) => clamp01((t - from) / (to - from));

export interface EtherScene { stop(): void }

export function mountEtherScene(host: HTMLElement, canvas: HTMLCanvasElement): EtherScene | null {
  let renderer: WebGLRenderer;
  try {
    renderer = new WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: 'low-power' });
  } catch {
    return null;
  }
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  host.dataset.motion = still ? 'reduced' : 'full';
  renderer.setClearColor(0x000000, 0);

  const scene = new Scene();
  const camera = new PerspectiveCamera(30, 2, 0.1, 100);
  scene.add(new HemisphereLight(new Color('#dfe7ff'), new Color('#1739b8'), 1.25));
  const key = new DirectionalLight(new Color('#fff1d6'), 2.6);
  key.position.set(3, 5, 6);
  const rim = new DirectionalLight(new Color('#9db4ff'), 1.8);
  rim.position.set(-5, 2, -4);
  scene.add(key, rim);

  // lean: follows the pointer and the scroll. piece: the mark itself, in its resting pose.
  const lean = new Group(), piece = new Group();
  scene.add(lean);
  lean.add(piece);
  piece.position.x = -0.65;

  const ivory = new MeshStandardMaterial({ color: new Color('#f6efe0'), roughness: 0.36, metalness: 0.12 });
  const ember = new MeshStandardMaterial({ color: new Color('#ffd7a1'), emissive: new Color('#ffab3d'), emissiveIntensity: 1.1, roughness: 0.5 });

  // Each ring is redrawn as an arc while the intro plays, like a line being inked.
  const R_OUTER = 2.0, R_DIAL = 1.42, R_SMALL = 1.3, GAP = 0.62;
  const rings = [
    { mesh: new Mesh(new TorusGeometry(R_OUTER, 0.11, 20, 128), ivory), radius: R_OUTER, tube: 0.11, full: TAU, from: 0.0, to: 1.5 },
    { mesh: new Mesh(new TorusGeometry(R_SMALL, 0.09, 20, 96), ivory), radius: R_SMALL, tube: 0.09, full: TAU, from: 0.5, to: 2.0 },
  ];
  const [outer, small] = rings.map(r => r.mesh);
  // The rules: a dashed ring inside the large one, as in the flat mark, with one wider opening
  // that faces the small ring: the one way in.
  const DASHES = 7, PAD = 0.15, dash = (TAU - GAP - (DASHES - 1) * PAD) / DASHES;
  const dial = new Group();
  for (let i = 0; i < DASHES; i++) {
    const mesh = new Mesh(new TorusGeometry(R_DIAL, 0.06, 16, 24, dash), ivory);
    mesh.rotation.z = GAP / 2 + i * (dash + PAD);
    dial.add(mesh);
    rings.push({ mesh, radius: R_DIAL, tube: 0.06, full: dash, from: 1.2 + i * 0.14, to: 1.7 + i * 0.14 });
  }
  // The small ring passes through the large one: its plane is turned, its centre on the other's rim.
  small.position.x = R_OUTER;
  small.rotation.x = Math.PI / 2 - 0.45;
  outer.rotation.z = Math.PI / 2;
  const core = new Mesh(new SphereGeometry(0.2, 32, 20), ember);
  piece.add(outer, small, dial, core);

  const arcs = (t: number) => {
    for (const r of rings) {
      const k = smooth(span(t, r.from, r.to));
      r.mesh.visible = k > 0.002;
      if (!r.mesh.visible) continue;
      r.mesh.geometry.dispose();
      r.mesh.geometry = new TorusGeometry(r.radius, r.tube, r.tube > 0.06 ? 20 : 16, Math.max(6, Math.round(20 * r.full * k)), r.full * k);
    }
  };
  const pose = (t: number) => {
    const k = smooth(span(t, 0, INTRO));
    // The piece turns into its resting pose while it is drawn.
    piece.rotation.set(-0.42 + 0.5 * (1 - k), 0.5 - 1.5 * (1 - k), -0.12);
    const lit = smooth(span(t, 2.1, INTRO));
    core.scale.setScalar(0.001 + lit);
    ember.emissiveIntensity = 1.1 * lit;
  };

  // Lean: eased toward the pointer (mouse only) and the scroll position.
  let leanX = 0, leanY = 0, pointerX = 0, pointerY = 0, scrollTurn = 0;
  let raf = 0, last = 0, clock = still ? INTRO : 0, visible = true, stopped = false;
  const settled = () => clock >= INTRO && Math.abs(pointerY + scrollTurn - leanY) < 0.0005 && Math.abs(pointerX - leanX) < 0.0005;
  const draw = () => {
    if (clock < INTRO) arcs(clock);
    pose(clock);
    lean.rotation.set(leanX, leanY, 0);
    renderer.render(scene, camera);
    const phase = clock < INTRO ? 'intro' : 'rest';
    if (host.dataset.phase !== phase) host.dataset.phase = phase;
  };
  const tick = (now: number) => {
    raf = 0;
    if (stopped || !visible || document.hidden) return;
    const dt = Math.max(0, Math.min(0.05, (now - last) / 1000));
    last = now;
    if (clock < INTRO) { clock = Math.min(INTRO, clock + dt); if (clock >= INTRO) arcs(INTRO); }
    const ease = 1 - Math.exp(-dt * 4);
    leanX += (pointerX - leanX) * ease;
    leanY += (pointerY + scrollTurn - leanY) * ease;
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
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    // Far enough for the whole piece, leaning included, in both directions.
    const tan = Math.tan((camera.fov * Math.PI) / 360);
    camera.position.set(0, 0, Math.max(2.35 / tan, 3.2 / (tan * camera.aspect)));
    camera.lookAt(0, 0, 0);
    camera.updateProjectionMatrix();
    draw(); // a resize clears the canvas
  };

  const onPointer = (e: PointerEvent) => {
    if (e.pointerType !== 'mouse') return;
    const box = host.getBoundingClientRect();
    pointerY = ((e.clientX - box.left) / box.width - 0.5) * 0.7;
    pointerX = ((e.clientY - box.top) / box.height - 0.5) * 0.4;
    wake();
  };
  const onLeave = () => { pointerX = 0; pointerY = 0; wake(); };
  const onScroll = () => {
    const box = host.getBoundingClientRect();
    scrollTurn = clamp01(-box.top / Math.max(1, box.height)) * 0.9;
    wake();
  };
  if (!still) {
    host.addEventListener('pointermove', onPointer, { passive: true });
    host.addEventListener('pointerleave', onLeave, { passive: true });
    addEventListener('scroll', onScroll, { passive: true });
  }

  if (still) arcs(INTRO);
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
      host.removeEventListener('pointerleave', onLeave);
      removeEventListener('scroll', onScroll);
      for (const r of rings) r.mesh.geometry.dispose();
      core.geometry.dispose(); ivory.dispose(); ember.dispose(); renderer.dispose();
    },
  };
}
