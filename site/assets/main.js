// OpenPotato site motion: WebGL sound ribbons (three r170), GSAP 3.12.5 + ScrollTrigger, Lenis 1.1.0.
// Everything here is progressive: the page is complete without it.
import * as THREE from './vendor/three.module.min.js';

const root = document.documentElement;
const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
const mobile = matchMedia('(max-width: 900px)').matches;
const { gsap, ScrollTrigger, Lenis } = window;
window.__motion = true;

const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v));
// Frame-rate independent damping (k = per-60fps-frame factor).
const damp = (cur, target, k, dt) => cur + (target - cur) * (1 - Math.pow(1 - k, dt * 60));

/* ---------- shared fake "signal": drives meters and ribbons so they move together ---------- */
const BASE = [0.78, 0.62, 0.5, 0.7, 0.36, 0.55, 0.18, 0.08];
const signal = (t, i) =>
  BASE[i] * (0.72 + 0.18 * Math.sin(t * 1.7 + i * 1.3) + 0.12 * Math.sin(t * 4.3 + i * 2.1) + 0.08 * Math.sin(t * 9.7 + i * 0.7));

/* ---------- WebGL hero ---------- */
function createRibbons(canvas) {
  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: 'high-performance' });
  } catch {
    return null; // no WebGL: the canvas keeps its CSS gradient
  }
  renderer.setPixelRatio(Math.min(devicePixelRatio, mobile ? 1.5 : 2));
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.outputColorSpace = THREE.SRGBColorSpace;

  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(38, 1, 0.1, 50);
  camera.position.set(0, 0, 10);

  const RIBBONS = mobile ? 14 : 28;
  const SEGS = mobile ? 140 : 260;
  const pos = new Float32Array(RIBBONS * (SEGS + 1) * 2 * 3);
  const idx = [];
  let p = 0;
  for (let r = 0; r < RIBBONS; r++) {
    const rib = RIBBONS === 1 ? 0.5 : r / (RIBBONS - 1);
    for (let s = 0; s <= SEGS; s++) {
      const x = (s / SEGS) * 2 - 1;
      for (const side of [-1, 1]) { pos[p++] = x; pos[p++] = side; pos[p++] = rib; }
      if (s < SEGS) {
        const a = (r * (SEGS + 1) + s) * 2;
        idx.push(a, a + 1, a + 2, a + 1, a + 3, a + 2);
      }
    }
  }
  const geo = new THREE.BufferGeometry();
  geo.setAttribute('position', new THREE.BufferAttribute(pos, 3));
  geo.setIndex(idx);

  const uniforms = {
    uTime: { value: 0 },
    uLevel: { value: 0.5 },
    uSpread: { value: 0 },
    uPointer: { value: new THREE.Vector2(0, 0) },
    uPointerAmt: { value: 0 },
    uLight: { value: 0 },
    uAccent: { value: new THREE.Color('#3fbfae') },
    uHot: { value: new THREE.Color('#e8b04a') },
  };

  const mat = new THREE.ShaderMaterial({
    uniforms,
    transparent: true,
    depthWrite: false,
    side: THREE.DoubleSide,
    blending: THREE.AdditiveBlending,
    toneMapped: false,
    vertexShader: /* glsl */ `
      precision mediump float;
      uniform float uTime, uLevel, uSpread, uPointerAmt;
      uniform vec2 uPointer;
      varying float vSide, vRib, vX, vAmp;
      float wave(float x, float r, float t) {
        return sin(x * 0.55 + t * 0.7 + r * 5.0) * 0.6
             + sin(x * 1.3 - t * 1.1 + r * 11.0) * 0.28
             + sin(x * 3.1 + t * 1.9 + r * 3.0) * 0.1;
      }
      void main() {
        float x = position.x * 10.0;
        float r = position.z;
        float t = uTime;
        float env = 0.25 + 0.75 * smoothstep(10.0, 1.5, abs(x + 1.5));
        float amp = (0.3 + uLevel * 0.7) * (0.7 + 0.3 * sin(r * 9.0 + t * 0.35));
        float w = wave(x, r, t);
        float pd = x - uPointer.x;
        float bump = exp(-pd * pd * 0.25) * uPointerAmt * sin(pd * 2.2 - t * 5.0) * 0.55;
        float y = w * amp * env + bump + (r - 0.5) * (0.9 + uSpread * 5.0);
        float thick = mix(0.018, 0.07, fract(r * 7.13));
        y += position.y * thick * 3.0;
        vSide = position.y; vRib = r; vX = position.x; vAmp = abs(w) * amp * env;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(x, y, (r - 0.5) * -4.0, 1.0);
      }`,
    fragmentShader: /* glsl */ `
      precision mediump float;
      uniform vec3 uAccent, uHot;
      uniform float uLight;
      varying float vSide, vRib, vX, vAmp;
      void main() {
        float d = vSide;
        float core = exp(-d * d * 14.0);
        float glow = exp(-d * d * 2.0) * 0.07;
        float ends = 1.0 - smoothstep(0.7, 1.0, abs(vX));
        float depth = 0.45 + 0.55 * (1.0 - abs(vRib - 0.5) * 1.6);
        vec3 col = mix(uAccent, vec3(0.75, 1.0, 0.95), core * 0.5);
        col = mix(col, uHot, smoothstep(0.75, 1.15, vAmp) * 0.8);
        float a = (core * 0.55 + glow) * ends * depth;
        if (uLight > 0.5) { gl_FragColor = vec4(col * 0.8, a * 0.6); }
        else { gl_FragColor = vec4(col * a, a); }
      }`,
  });

  const mesh = new THREE.Mesh(geo, mat);
  mesh.frustumCulled = false;
  mesh.rotation.z = 0.14;
  scene.add(mesh);

  const light = matchMedia('(prefers-color-scheme: light)');
  const applyTheme = () => {
    const l = light.matches;
    uniforms.uLight.value = l ? 1 : 0;
    uniforms.uAccent.value.set(l ? '#0e7c6e' : '#3fbfae');
    uniforms.uHot.value.set(l ? '#b7791f' : '#e8b04a');
    mat.blending = l ? THREE.NormalBlending : THREE.AdditiveBlending;
    mat.needsUpdate = true;
  };
  applyTheme();
  light.addEventListener('change', applyTheme);

  const resize = () => {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    if (!w || !h) return;
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    // keep the band lower on wide screens so it runs under the headline, not through it
    mesh.position.y = w > 900 ? -1.75 : -2.1;
  };
  new ResizeObserver(resize).observe(canvas);
  resize();

  const state = { scroll: 0, px: 0, py: 0, tx: 0, ty: 0, amt: 0, tAmt: 0 };
  let frames = 0, slow = 0;
  const render = (time, dt) => {
    // adaptive quality: if the first ~2 s average under 35 fps, drop to 1x pixel ratio
    if (frames < 120 && ++frames > 20) {
      slow += dt;
      if (frames === 120 && slow / 100 > 1 / 35 && renderer.getPixelRatio() > 1) { renderer.setPixelRatio(1); resize(); }
    }
    state.px = damp(state.px, state.tx, 0.06, dt);
    state.py = damp(state.py, state.ty, 0.06, dt);
    state.amt = damp(state.amt, state.tAmt, 0.04, dt);
    uniforms.uTime.value = time;
    let lvl = 0;
    for (let i = 0; i < 4; i++) lvl += signal(time, i);
    uniforms.uLevel.value = lvl / 4;
    uniforms.uPointer.value.set(state.px * 9, state.py * 3);
    uniforms.uPointerAmt.value = state.amt;
    uniforms.uSpread.value = state.scroll;
    camera.position.x = state.px * 0.6;
    camera.position.y = -state.py * 0.35 + state.scroll * 1.2;
    camera.rotation.x = -state.scroll * 0.35;
    camera.lookAt(0, state.scroll * -0.5, 0);
    renderer.render(scene, camera);
  };

  return {
    state, render, resize,
    dispose() { geo.dispose(); mat.dispose(); renderer.dispose(); light.removeEventListener('change', applyTheme); },
  };
}

const canvas = document.querySelector('.hero-gl');
const gl = canvas && createRibbons(canvas);
if (gl) root.classList.add("gl-on");
addEventListener('pagehide', () => gl && gl.dispose(), { once: true });

/* ---------- meters ---------- */
const meters = [...document.querySelectorAll('.desk .meter')];
const levels = meters.map(() => ({ v: 0, pk: 0, hold: 0 }));
function updateMeters(time, dt) {
  meters.forEach((m, i) => {
    const L = levels[i];
    const target = clamp(signal(time, i));
    L.v = damp(L.v, target, target > L.v ? 0.35 : 0.08, dt); // fast attack, slow release
    if (L.v >= L.pk) { L.pk = L.v; L.hold = 0.8; }
    else if ((L.hold -= dt) < 0) L.pk = Math.max(L.v, L.pk - dt * 0.35);
    m.style.setProperty('--lv', L.v.toFixed(3));
    m.style.setProperty('--pk', L.pk.toFixed(3));
  });
}

/* ---------- reduced motion: one still frame, no smooth scroll, no scroll effects ---------- */
if (reduce || !gsap || !ScrollTrigger) {
  if (gl) { gl.render(2.0, 1 / 60); new ResizeObserver(() => gl.render(2.0, 1 / 60)).observe(canvas); }
} else {
  runMotion();
}

function runMotion() {
  gsap.registerPlugin(ScrollTrigger);

  /* smooth scroll */
  const lenis = Lenis ? new Lenis({ lerp: 0.09, smoothWheel: true, prevent: () => false }) : null; // 1.1.0 calls options.prevent unguarded
  if (lenis) {
    lenis.on('scroll', ScrollTrigger.update);
    gsap.ticker.add((t) => lenis.raf(t * 1000));
    gsap.ticker.lagSmoothing(0);
    // in-page links (incl. skip link) go through Lenis, then move focus for keyboard users
    document.addEventListener('click', (e) => {
      const a = e.target.closest('a[href^="#"]');
      if (!a) return;
      const target = document.querySelector(a.getAttribute('href'));
      if (!target) return;
      e.preventDefault();
      lenis.scrollTo(target, { offset: a.classList.contains('skip') ? 0 : -72, duration: 1.2 });
      if (!target.hasAttribute('tabindex')) target.setAttribute('tabindex', '-1');
      target.focus({ preventScroll: true });
      history.pushState(null, '', a.getAttribute('href'));
    });
  }

  /* render loop: GL + meters only while the hero is on screen */
  let heroVisible = true;
  new IntersectionObserver(([en]) => { heroVisible = en.isIntersecting; }).observe(document.querySelector('.hero'));
  let last = performance.now() / 1000;
  gsap.ticker.add(() => {
    const now = performance.now() / 1000;
    const dt = Math.min(now - last, 0.1);
    last = now;
    if (!heroVisible || document.hidden) return;
    updateMeters(now, dt);
    if (gl) gl.render(now, dt);
  });

  if (gl) {
    addEventListener('pointermove', (e) => {
      gl.state.tx = (e.clientX / innerWidth) * 2 - 1;
      gl.state.ty = (e.clientY / innerHeight) * 2 - 1;
      gl.state.tAmt = 1;
    }, { passive: true });
    document.addEventListener('pointerleave', () => { gl.state.tAmt = 0; });
    ScrollTrigger.create({
      trigger: '.hero', start: 'top top', end: 'bottom top',
      onUpdate: (s) => { gl.state.scroll = s.progress; },
    });
  }

  /* intro: kinetic headline, then the rest */
  const intro = gsap.timeline({ defaults: { ease: 'expo.out' } });
  intro
    .to('.hero h1 .line > span', { y: 0, duration: 1.3, stagger: 0.11 })
    .fromTo('[data-intro]', { opacity: 0, y: 24 }, { opacity: 1, y: 0, duration: 1.1, stagger: 0.08 }, 0.35)
    .fromTo('.hero-shot', { opacity: 0 }, { opacity: 1, duration: 1.2 }, 0.6);

  /* hero screenshot lies back in 3D and stands up as you scroll */
  gsap.fromTo('.hero-shot',
    { rotateX: 24, scale: 0.9, y: 40 },
    { rotateX: 0, scale: 1, y: 0, ease: 'none',
      scrollTrigger: { trigger: '.tilt', start: 'top bottom', end: 'center 55%', scrub: true } });

  /* generic reveals */
  const reveal = (targets, opts = {}) =>
    ScrollTrigger.batch(targets, {
      start: 'top 88%', once: true,
      onEnter: (els) => gsap.fromTo(els, { opacity: 0, y: 36 }, { opacity: 1, y: 0, duration: 1, stagger: 0.09, ease: 'power3.out', ...opts }),
    });
  gsap.set('section h2, .lede, .col dt, .col dd, .col h3, .kit li, .steps li, .vm-copy p, .qa, .cta-end', { opacity: 0 });
  reveal('section h2, .lede, .col h3, .vm-copy p, .qa, .cta-end');
  reveal('.col dt, .col dd', { stagger: 0.06 });
  reveal('.kit li', { stagger: 0.07 });

  /* signal wire draws itself between In and Out */
  gsap.fromTo('.wire', { '--draw': 0 }, { '--draw': 1, ease: 'none',
    scrollTrigger: { trigger: '.route', start: 'top 75%', end: 'bottom 70%', scrub: true } });

  /* steps: numbers rise, connectors draw */
  gsap.set('.steps li', { '--draw': 0 });
  ScrollTrigger.create({
    trigger: '.steps', start: 'top 80%', once: true,
    onEnter: () => {
      gsap.timeline()
        .fromTo('.steps li', { opacity: 0, y: 50 }, { opacity: 1, y: 0, duration: 1, stagger: 0.18, ease: 'expo.out' })
        .to('.steps li', { '--draw': 1, duration: 0.9, stagger: 0.18, ease: 'power2.inOut' }, 0.3);
    },
  });

  /* VoiceMeeter screenshot swings in */
  gsap.fromTo('.vm-shot', { rotateY: -18, rotateX: 6, x: 60, opacity: 0.2, transformPerspective: 1400 },
    { rotateY: 0, rotateX: 0, x: 0, opacity: 1, ease: 'none',
      scrollTrigger: { trigger: '.vm', start: 'top bottom', end: 'center 60%', scrub: true } });

  /* modes: pinned 3D card swap on wide screens, simple reveal on small ones */
  const mm = gsap.matchMedia();
  mm.add('(min-width: 901px)', () => {
    const stage = document.querySelector('.stage');
    stage.classList.add('stacked');
    ScrollTrigger.refresh();
    const tl = gsap.timeline({
      defaults: { ease: 'power2.inOut' },
      scrollTrigger: { trigger: '.modes', start: 'top top', end: '+=140%', pin: true, scrub: 0.8, anticipatePin: 1 },
    });
    gsap.set('.card-adv', { opacity: 0, z: -320, rotateY: -24, xPercent: 18 });
    gsap.set('.card-easy', { rotateY: -10, rotateX: 4 });
    gsap.set('.mode-easy', { '--on': 1 });
    gsap.set('.mode-adv', { '--on': 0 });
    tl.to('.card-easy', { z: -360, rotateY: 22, xPercent: -22, opacity: 0, duration: 1 })
      .to('.card-adv', { z: 0, rotateY: -8, rotateX: 3, xPercent: 0, opacity: 1, duration: 1 }, 0.1)
      .to('.mode-easy', { '--on': 0, duration: 0.5 }, 0.2)
      .to('.mode-adv', { '--on': 1, duration: 0.5 }, 0.3)
      .to('.card-adv', { rotateY: 0, rotateX: 0, duration: 0.6 });
    return () => { stage.classList.remove('stacked'); gsap.set('.mode-p', { clearProps: '--on' }); };
  });
  mm.add('(max-width: 900px)', () => {
    gsap.set('.card, .mode-p', { opacity: 0 });
    reveal('.card, .mode-p');
  });

  /* magnetic buttons (mouse only) */
  if (matchMedia('(pointer: fine)').matches) {
    document.querySelectorAll('.btn, .top nav a.gh').forEach((el) => {
      const xTo = gsap.quickTo(el, 'x', { duration: 0.5, ease: 'power3.out' });
      const yTo = gsap.quickTo(el, 'y', { duration: 0.5, ease: 'power3.out' });
      el.addEventListener('pointermove', (e) => {
        const r = el.getBoundingClientRect();
        xTo((e.clientX - r.left - r.width / 2) * 0.28);
        yTo((e.clientY - r.top - r.height / 2) * 0.4);
      });
      el.addEventListener('pointerleave', () => { xTo(0); yTo(0); });
    });
  }

  addEventListener('load', () => ScrollTrigger.refresh());
}
