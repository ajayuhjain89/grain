// Grain website: scroll position on load, the settling-grains hero, the hand-drawn boxes,
// the release-aware download buttons, and the star count.
import { releaseState, formatStars, FALLBACK } from "./release.mjs";
import { startDemo } from "./demo.js";

/* ---------- the grains ---------- */

// The example Mac: a 494 GB disk, 390 GB used. x, y, w, h (0..1), name, size, wash colour.
const BL = [
  [0, 0, .2803, .4333, "Apps", "60 GB", "#7690B3"],
  [.2803, 0, .2102, .4333, "Developer", "45 GB", "#B07C86"],
  [.4905, 0, .299, .4333, "Photos", "64 GB", "#7FA391"],
  [0, .4333, .36, .5667, "System Data", "108 GB", "#B5A78D"],
  [.36, .4333, .17, .3315, "Videos", "31 GB", "#C08C6A"],
  [.36, .7648, .17, .2352, "Documents", "22 GB", "#8DA77A"],
  [.53, .4333, .13, .421, "macOS", "26 GB", "#A39E92"],
  [.53, .8543, .13, .1457, "Other", "9 GB", "#B7AF9F"],
  [.66, .4333, .1295, .3173, "Music", "14 GB", "#A88FB0"],
  [.66, .7506, .1295, .2494, "Caches", "11 GB", "#C7A46E"],
  [.7895, 0, .2105, 1, "free", "104 GB", ""],
];
const LAB_W = 70, LAB_H = 44; // a block shows its label only at this size or larger
// The play, in ms on one clock: the pencil draws the blocks (0 to 600), grains pour in block by
// block, biggest first, and each block's wash and label bloom as it fills (300 to about 1900),
// then the pen notes write themselves in (1900 to 2570). Nothing runs after END.
const POUR = 300, POUR_STEP = 85, END = 2600, OVER = 1.4; // OVER: px a grain sinks past its spot before settling

const $ = (id) => document.getElementById(id);
const clamp01 = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);
const prog = (t, a, d) => clamp01((t - a) / d);
const out3 = (k) => 1 - (1 - k) * (1 - k) * (1 - k);
const sine = (k) => .5 - .5 * Math.cos(Math.PI * k);
// A line through points P, the way a pencil draws it: every 9 px or so the point drifts a little off the
// straight line, smoothly (two slow waves plus a touch of noise), like the old displacement filter did.
// Returns the path and its length, for the dash animation.
function pencil(P, rnd) {
  let d = "", len = 0, px = 0, py = 0;
  const n = (v) => v.toFixed(1);
  for (let i = 0; i + 1 < P.length; i++) {
    const [x0, y0] = P[i], [x1, y1] = P[i + 1], L = Math.hypot(x1 - x0, y1 - y0) || 1;
    const nx = -(y1 - y0) / L, ny = (x1 - x0) / L, steps = Math.max(2, Math.round(L / 9));
    const f1 = L / (40 + rnd() * 30), f2 = L / (14 + rnd() * 8), a1 = rnd() * 6.3, a2 = rnd() * 6.3;
    for (let s = i ? 1 : 0; s <= steps; s++) {
      const u = s / steps, edge = Math.min(1, u * 6, (1 - u) * 6); // the ends stay on their corners
      const off = edge * (.9 * Math.sin(a1 + u * f1) + .35 * Math.sin(a2 + u * f2) + (rnd() - .5) * .35);
      const x = x0 + (x1 - x0) * u + nx * off, y = y0 + (y1 - y0) * u + ny * off;
      if (d) len += Math.hypot(x - px, y - py);
      d += (d ? "L" : "M") + n(x) + " " + n(y);
      px = x;
      py = y;
    }
  }
  return { d, len };
}
let raf = 0, lastW = 0, animating = false, placeNotes = null;

function tone(h, a) {
  const n = parseInt(h.slice(1), 16), c = (v) => Math.max(0, Math.min(255, v | 0));
  return `rgb(${c((n >> 16) + a)},${c(((n >> 8) & 255) + a)},${c((n & 255) + a)})`;
}

// A round grain, drawn once per colour and stamped with drawImage after that.
function dot(c, dpr) {
  const s = Math.ceil(6 * dpr), cv = document.createElement("canvas");
  cv.width = cv.height = s;
  const x = cv.getContext("2d");
  x.fillStyle = c;
  x.beginPath();
  x.arc(s / 2, s / 2, s / 2, 0, Math.PI * 2);
  x.fill();
  return cv;
}

// animate: true plays the map in once; false draws the settled map straight away.
function run(animate) {
  const sh = $("sheet"), cv = $("cv"), sk = $("sk"), skw = $("skw"), labs = $("labs"), p1 = $("pen1"), p2 = $("pen2");
  if (!sh || !cv || !sk || !skw || !cv.getContext) return;
  const ctx = cv.getContext("2d");
  cancelAnimationFrame(raf);
  animating = false;
  labs.innerHTML = "";
  p1.className = p2.className = "pen";
  p1.innerHTML = p2.innerHTML = "";
  p1.style.clipPath = p2.style.clipPath = "";

  const W = sh.clientWidth, H = sh.clientHeight;
  if (!W || !H) return;
  lastW = W;
  const dpr = Math.min(2, window.devicePixelRatio || 1);
  cv.width = Math.round(W * dpr);
  cv.height = Math.round(H * dpr);
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  sk.setAttribute("viewBox", `0 0 ${W} ${H}`);

  const still = !animate || matchMedia("(prefers-reduced-motion: reduce)").matches;
  sh.classList.toggle("still", still);
  sh.classList.toggle("anim", !still);
  // seeded, so the map is the same on every visit and the last frame is exactly the settled map
  const rnd = seeded(7);
  const R = BL.map((b) => ({ x: b[0] * W, y: b[1] * H, w: b[2] * W, h: b[3] * H, n: b[4], s: b[5], c: b[6] }));
  const by = (n) => R.find((r) => r.n === n);
  const used = R.filter((r) => r.c);
  // pour order: the biggest block first
  [...used].sort((a, b) => b.w * b.h - a.w * a.h).forEach((r, i) => (r.rank = i));
  const draws = []; // strokes drawn on like a pencil: {el, a (start), d (length in ms), len (px)}

  // sketched outlines, each drawn twice, slightly off, like a pencil going over a line. The wobble is baked
  // into the points (seeded), so no SVG filter is redrawn while the dash offset animates
  const outl = [];
  let svg = `<g id="lines" fill="none" stroke="#3B362F" stroke-linecap="round" stroke-linejoin="round">`;
  R.forEach((r) => {
    if (!r.c) svg += '<g id="freeo">';
    for (let k = 0; k < 2; k++) {
      const o = k ? 1.2 : 0, j = () => (rnd() - .5) * 2.2;
      const x = r.x + 3 + o, y = r.y + 3 + o, w = r.w - 6, h = r.h - 6;
      const P = [[x + j(), y + j()], [x + w + j(), y + j()], [x + w + j(), y + h + j()], [x + j(), y + h + j()]];
      const { d, len } = pencil([...P, P[0]], rnd);
      if (r.c) outl.push({ a: r.rank * 28 + k * 70, d: k ? 260 : 330, len: len + 2 });
      svg += `<path d="${d}" stroke-width="${k ? 0.7 : 1.3}" opacity="${k ? .45 : .8}" ${r.c ? "" : 'stroke-dasharray="7 6"'}/>`;
    }
    if (!r.c) svg += "</g>";
  });
  svg += "</g>";
  // free space: loose pencil hatching. Each line is cut to the clip box (plus a margin), so it can be drawn on quickly
  const f = by("free"), hat = [];
  const cx0 = f.x + 2, cx1 = f.x + f.w - 2, cy0 = f.y + 2, cy1 = f.y + f.h - 2;
  svg += `<clipPath id="fc"><rect x="${f.x + 8}" y="${f.y + 8}" width="${Math.max(0, f.w - 16)}" height="${Math.max(0, f.h - 16)}"/></clipPath><g id="hatch" clip-path="url(#fc)" stroke="#9A9080" stroke-width=".9" opacity=".7">`;
  for (let k = -f.h; k < f.w + f.h; k += 12) {
    // the line runs from (f.x + k, f.y) down and left at 45 degrees: points (f.x + k - s, f.y + s)
    const s0 = Math.max(0, cy0 - f.y, f.x + k - cx1), s1 = Math.min(f.h, cy1 - f.y, f.x + k - cx0);
    if (s1 <= s0) continue;
    const { d, len } = pencil([[f.x + k - s0, f.y + s0], [f.x + k - s1, f.y + s1]], rnd);
    hat.push(len + 2);
    svg += `<path d="${d}"/>`;
  }
  svg += "</g>";
  sk.innerHTML = svg;
  sk.querySelectorAll("#lines > path").forEach((el, i) => draws.push({ el, ...outl[i] }));
  sk.querySelectorAll("#hatch path").forEach((el, i, all) =>
    draws.push({ el, a: 400 + 150 * (i / Math.max(1, all.length - 1)), d: 130, len: hat[i] }));
  const freeo = $("freeo");

  // watercolour washes: one small window per block, so a block's wash is revealed from the bottom up by
  // sliding the window (transforms only), while the painted wash inside it stays put and is never repainted
  let wh = "";
  used.forEach((r) => {
    const j = () => (rnd() - .5) * 5;
    const bx = Math.floor(r.x - 12), byy = Math.floor(r.y - 30), bw = Math.ceil(r.w + 24), bh = Math.ceil(r.h + 42);
    r.win = bh;
    wh += `<div class="wb" style="left:${bx}px;top:${byy}px;width:${bw}px;height:${bh}px"><svg width="${bw}" height="${bh}" viewBox="${bx} ${byy} ${bw} ${bh}"><rect x="${r.x + 7 + j()}" y="${r.y + 7 + j()}" width="${Math.max(0, r.w - 14)}" height="${Math.max(0, r.h - 14)}" rx="4" fill="${r.c}" opacity=".78" filter="url(#wash)"/><rect x="${r.x + 8 + j()}" y="${r.y + 8 + j()}" width="${Math.max(0, r.w - 16)}" height="${Math.max(0, r.h - 16)}" rx="4" fill="none" stroke="${tone(r.c, -30)}" stroke-width="2.4" opacity=".35" filter="url(#wash)"/></svg></div>`;
  });
  skw.innerHTML = wh;
  const wins = [...skw.children].map((el) => ({ el, svg: el.firstElementChild }));

  // grains: four tones per block, each a pre-drawn dot. A block's grains fall from just above it and
  // pile up from the bottom: the lowest spots are poured first.
  const A = used.reduce((s, r) => s + r.w * r.h, 0), maxA = Math.max(...used.map((r) => r.w * r.h));
  const N = Math.round(Math.min(2200, (W * H) / 120)), TONES = [-22, -8, 6, 20];
  used.forEach((r) => {
    const n = Math.round((N * r.w * r.h) / A), pts = [];
    for (let i = 0; i < n; i++)
      pts.push({ tx: r.x + 9 + rnd() * Math.max(0, r.w - 18), ty: r.y + 9 + rnd() * Math.max(0, r.h - 18) });
    pts.sort((a, b) => b.ty - a.ty);
    const s0 = POUR + r.rank * POUR_STEP, dur = 300 + 450 * Math.sqrt((r.w * r.h) / maxA);
    r.g = TONES.map((tn) => ({ spr: dot(tone(r.c, tn), dpr), p: [] }));
    r.la = Infinity;
    r.lb = 0;
    r.first = Infinity;
    pts.forEach((p, i) => {
      p.sp = Math.max(POUR, s0 + dur * (i / Math.max(1, n - 1)) + (rnd() - .5) * 50);
      p.sy = r.y - 8 - rnd() * 26;
      p.sx = p.tx + (rnd() - .5) * 8;
      p.f = 220 + Math.min(p.ty - p.sy, 320) * .6;
      p.s = (1.1 + rnd() * 1.3) * 1.15;
      r.first = Math.min(r.first, p.sp);
      r.la = Math.min(r.la, p.sp + p.f);
      r.lb = Math.max(r.lb, p.sp + p.f);
      r.g[i % TONES.length].p.push(p);
    });
    if (!n) r.la = r.lb = r.first = s0;
  });

  // labels: each fades in as its block blooms, its size counting up from 0
  const labels = [];
  R.forEach((r) => {
    if (r.w < LAB_W || r.h < LAB_H) return;
    const d = document.createElement("div");
    d.className = "lab";
    d.style.left = r.x + 6 + "px";
    d.style.top = r.y + 5 + "px";
    d.innerHTML = r.c ? `${r.n}<b>${r.s}</b>` : `<b style="color:#686256">${r.s}</b><span class="fr">free</span>`;
    labs.appendChild(d);
    // on a narrow screen a block can be too slim for its label: try the small type, then the size alone
    const fits = () => d.offsetWidth <= r.w - 8;
    if (!fits()) d.classList.add("tight");
    if (!fits() && r.c) d.innerHTML = `<b>${r.s}</b>`;
    if (!fits()) { d.remove(); return; }
    const m = r.s.match(/^(\d+)(.*)$/);
    labels.push({ el: d, b: d.querySelector("b"), v: +m[1], unit: m[2], txt: r.s, a: r.c ? r.la + (r.lb - r.la) * .4 : 1650, op: -1 });
  });

  // pen note 1: under System Data, arrow pointing up into it
  const sd = by("System Data");
  p1.style.left = sd.x + 18 + "px";
  p1.style.top = sd.y + sd.h + 18 + "px";
  p1.innerHTML = '<svg width="40" height="36" viewBox="0 0 40 36" style="left:-4px;top:-38px" fill="none" stroke="#8A5A2B" stroke-width="1.9" stroke-linecap="round" aria-hidden="true"><path d="M10 34 C 12 22, 16 12, 22 4"/><path d="M14 8 L22 3 L26 12"/></svg>the mystery 108 GB, opened up';
  // pen note 2: above Photos, arrow curling down into it
  const ph = by("Photos");
  p2.innerHTML = 'Grain never touches this one<svg width="30" height="30" viewBox="0 0 30 30" style="right:-24px;top:16px" fill="none" stroke="#8A5A2B" stroke-width="1.9" stroke-linecap="round" aria-hidden="true"><path d="M4 4 C 14 6, 20 12, 22 24"/><path d="M15 19 L22 26 L27 17"/></svg>';
  placeNotes = () => (p2.style.left = Math.max(-10, ph.x + ph.w * .45 - 22 - p2.offsetWidth) + "px");
  placeNotes();
  p2.style.top = ph.y - 38 + "px";
  // the notes write in left to right; their arrows draw on
  const pens = [{ el: p1, a: 1900, d: 380 }, { el: p2, a: 2060, d: 380 }];
  [[p1, 1900, 200, 2080, 110], [p2, 2330, 170, 2470, 100]].forEach(([p, a0, d0, a1, d1]) =>
    p.querySelectorAll("path").forEach((el, i) => {
      let len = 40;
      try { len = el.getTotalLength() + 2; } catch { /* not rendered: the default will do */ }
      draws.push({ el, a: i ? a1 : a0, d: i ? d1 : d0, len });
    }));

  // the canvas at time t
  function grains(t) {
    ctx.clearRect(0, 0, W, H);
    for (const r of used) {
      if (t < r.first) continue;
      const span = r.lb - r.la;
      // grains fade to a light texture as the wash covers them, and shrink from pouring size to resting size
      const fd = sine(prog(t, r.la + span * .45, span * .55 + 350)), big = 1.4 - .4 * fd;
      ctx.globalAlpha = .9 - .54 * fd;
      for (const g of r.g) {
        for (const p of g.p) {
          const u = (t - p.sp) / p.f;
          if (u <= 0) continue;
          let x = p.tx, y = p.ty, s = p.s * big;
          if (u < .85) {
            // falls, gathering speed, to a hair past its spot...
            const k = u / .85, e = .35 * k + .65 * k * k;
            x = p.sx + (p.tx - p.sx) * e;
            y = p.sy + (p.ty + OVER - p.sy) * e;
            if (u < .12) s *= .35 + .65 * (u / .12);
          } else if (u < 1) y = p.ty + OVER * (1 - out3((u - .85) / .15)); // ...then settles back onto it
          ctx.drawImage(g.spr, x - s / 2, y - s / 2, s, s);
        }
      }
    }
    ctx.globalAlpha = 1;
  }

  // everything else at time t: only stroke dash offsets, transforms, opacity and clips change
  function scene(t) {
    for (const s of draws) {
      const k = sine(prog(t, s.a, s.d));
      if (k === s.k) continue;
      s.k = k;
      s.el.style.strokeDashoffset = (s.len + 1) * (1 - k) + "px";
    }
    freeo.style.opacity = sine(prog(t, 380, 220));
    used.forEach((r, i) => {
      // the wash's top edge follows the top of the pile
      const k = prog(t, r.la, Math.max(1, r.lb - r.la)), w = wins[i], off = (1 - k) * r.win;
      if (k === w.k) return;
      w.k = k;
      w.el.style.opacity = clamp01(k * 3);
      w.el.style.transform = `translateY(${off}px)`;
      w.svg.style.transform = `translateY(${-off}px)`;
    });
    for (const l of labels) {
      const op = out3(prog(t, l.a, 320)), txt = Math.round(out3(prog(t, l.a, 520)) * l.v) + l.unit;
      if (op !== l.op) l.el.style.opacity = l.op = op;
      if (txt !== l.b.textContent) l.b.textContent = txt;
    }
    for (const p of pens) {
      const k = sine(prog(t, p.a, p.d));
      if (k === p.k) continue;
      p.k = k;
      p.el.style.clipPath = `inset(-50px calc(${(1 - k) * 100}% + ${(1 - k) * 88 - 44}px) -24px -44px)`;
    }
  }

  // the settled map; nothing runs after this
  function finish() {
    cancelAnimationFrame(raf);
    grains(Infinity);
    draws.forEach((s) => (s.el.style.strokeDasharray = s.el.style.strokeDashoffset = ""));
    freeo.style.opacity = "";
    wins.forEach((w) => (w.el.style.transform = w.el.style.opacity = w.svg.style.transform = ""));
    labels.forEach((l) => {
      l.b.textContent = l.txt;
      l.el.classList.add("on");
      l.el.style.opacity = "";
    });
    pens.forEach((p) => {
      p.el.classList.add("on");
      p.el.style.clipPath = "";
    });
    animating = false;
    sh.classList.remove("anim");
  }

  if (still) return finish();
  draws.forEach((s) => (s.el.style.strokeDasharray = `${s.len}px ${s.len + 10}px`));
  pens.forEach((p) => p.el.classList.add("on"));
  // the first painted frame is t = 0: the blank sheet, ready for the pencil
  grains(0);
  scene(0);
  animating = true;
  let t0 = -1;
  raf = requestAnimationFrame(function frame(now) {
    if (t0 < 0) t0 = now;
    const t = now - t0;
    if (t >= END) return finish();
    grains(t);
    scene(t);
    raf = requestAnimationFrame(frame);
  });
}

function startGrains() {
  const sh = $("sheet");
  if (!sh) return;
  // the pen note's width depends on its font, and so does whether each label fits its block
  if (document.fonts) document.fonts.ready.then(() => { if (!animating) run(false); else if (placeNotes) placeNotes(); });
  // Decided once, at load: play only if a good part (40%) of the map is on screen now, so it never plays
  // to a sliver below the fold. Scrolling never starts it later.
  const r = sh.getBoundingClientRect();
  const seen = Math.min(r.bottom, innerHeight) - Math.max(r.top, 0);
  const onScreen = r.width > 0 && r.height > 0 && seen >= r.height * .4;
  run(onScreen && !document.hidden);
  // a hidden tab doesn't keep a half-played animation: it jumps to the settled map
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && animating) run(false);
  });
  // a change of the sheet's width (a resize, or the web fonts swapping in and moving the columns) redraws
  // the settled map; it never replays
  let rt = 0;
  const later = () => {
    clearTimeout(rt);
    rt = setTimeout(() => {
      if (sh.clientWidth !== lastW) run(false);
    }, 200);
  };
  if ("ResizeObserver" in window) new ResizeObserver(later).observe(sh);
  else addEventListener("resize", later);
}

/* ---------- scroll position on load ---------- */

// A refresh starts at the top (or at the #anchor in the URL), never wherever the last visit left off.
let userMoved = false;
function toStart() {
  if (userMoved) return;
  let id = "";
  try {
    id = decodeURIComponent(location.hash.slice(1));
  } catch { /* a mangled #hash: start at the top */ }
  const el = id && document.getElementById(id);
  if (el) el.scrollIntoView();
  else scrollTo(0, 0);
}
function fixScroll() {
  if ("scrollRestoration" in history) history.scrollRestoration = "manual";
  ["wheel", "touchstart", "keydown", "pointerdown"].forEach((t) =>
    addEventListener(t, () => (userMoved = true), { once: true, passive: true }));
  // Back and Forward (when the page isn't kept whole in the back-forward cache) return to where the
  // visitor left off; only a fresh load or a refresh starts at the top. Manual restoration is stored with
  // the history entry, so the position is kept here by hand.
  addEventListener("pagehide", () => {
    try { sessionStorage.setItem("grain-y:" + location.pathname, String(Math.round(scrollY))); } catch { /* storage blocked */ }
  });
  const nav = performance.getEntriesByType && performance.getEntriesByType("navigation")[0];
  let back = NaN;
  try { back = nav && nav.type === "back_forward" ? parseInt(sessionStorage.getItem("grain-y:" + location.pathname), 10) : NaN; } catch { /* storage blocked */ }
  if (back >= 0) {
    const go = () => !userMoved && scrollTo(0, back);
    go();
    addEventListener("load", go, { once: true });
    return;
  }
  toStart();
  // fonts and images can shift the layout before load; settle on the same place again
  addEventListener("load", toStart, { once: true });
}

/* ---------- hand-drawn boxes ---------- */

// A small seeded random, so each box keeps the same wobble every time it's drawn.
function seeded(n) {
  let s = (n * 2654435761) >>> 0 || 1;
  return () => ((s = (s * 1664525 + 1013904223) >>> 0) / 4294967296);
}

// A rounded rectangle drawn like a pencil would: sides bow a little, corners don't quite meet.
function wobblyRect(w, h, r, rnd, a) {
  const j = () => (rnd() - .5) * a, n = (v) => v.toFixed(1);
  const x0 = .7, y0 = .7, x1 = w - .7, y1 = h - .7;
  return `M${n(x0 + r + j())} ${n(y0 + j())}` +
    `Q${n(w / 2 + j())} ${n(y0 + j() * 1.6)} ${n(x1 - r + j())} ${n(y0 + j())}` +
    `Q${n(x1 + j() * .5)} ${n(y0 + j() * .5)} ${n(x1 + j())} ${n(y0 + r + j())}` +
    `Q${n(x1 + j() * 1.6)} ${n(h / 2 + j())} ${n(x1 + j())} ${n(y1 - r + j())}` +
    `Q${n(x1 + j() * .5)} ${n(y1 + j() * .5)} ${n(x1 - r + j())} ${n(y1 + j())}` +
    `Q${n(w / 2 + j())} ${n(y1 + j() * 1.6)} ${n(x0 + r + j())} ${n(y1 + j())}` +
    `Q${n(x0 + j() * .5)} ${n(y1 + j() * .5)} ${n(x0 + j())} ${n(y1 - r + j())}` +
    `Q${n(x0 + j() * 1.6)} ${n(h / 2 + j())} ${n(x0 + j())} ${n(y0 + r + j())}` +
    `Q${n(x0 + j() * .5)} ${n(y0 + j() * .5)} ${n(x0 + r + 3 + j())} ${n(y0 + j())}`;
}

function drawBox(el) {
  const w = el.offsetWidth, h = el.offsetHeight;
  if (!w || !h || (el._w === w && el._h === h)) return;
  el._w = w;
  el._h = h;
  const rnd = seeded(+el.dataset.sketch || 1), r = +el.dataset.r || 10;
  const shadow = wobblyRect(w, h, r, rnd, 2), paper = wobblyRect(w, h, r, rnd, 2.4);
  const line1 = wobblyRect(w, h, r, rnd, 2.4), line2 = wobblyRect(w, h, r, rnd, 3);
  let svg = el.querySelector(":scope > svg.edge");
  if (!svg) {
    el.insertAdjacentHTML("afterbegin", '<svg class="edge" aria-hidden="true" focusable="false"></svg>');
    svg = el.firstElementChild;
  }
  svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
  svg.innerHTML = `<path d="${shadow}" transform="translate(5 6)" fill="rgba(59,54,47,.10)"/>` +
    `<path d="${paper}" fill="#FBF8F2"/>` +
    `<g fill="none" stroke="#3B362F" stroke-linecap="round"><path d="${line1}" stroke-width="1.4" opacity=".85"/>` +
    `<path d="${line2}" transform="translate(.8 .6)" stroke-width=".7" opacity=".4"/></g>`;
  el.classList.add("drawn");
}

function sketchBoxes() {
  const boxes = document.querySelectorAll("[data-sketch]");
  boxes.forEach(drawBox);
  // redrawn only when a box changes size (fonts loading, a resize), never on scroll
  if ("ResizeObserver" in window) {
    const ro = new ResizeObserver((entries) => entries.forEach((e) => drawBox(e.target)));
    boxes.forEach((b) => ro.observe(b));
  }
}

/* ---------- release and stars ---------- */

// `request` makes the fetch itself, so every URL this page asks for is written out in full below.
async function getJSON(request) {
  const ctl = new AbortController();
  const timer = setTimeout(() => ctl.abort(), 4000);
  try {
    const res = await request(ctl.signal);
    if (!res.ok) return null;
    return await res.json();
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

// Swap a text node between its unreleased (markup) copy and its data-released copy.
function setCopy(el, released) {
  if (!el) return;
  if (el.dataset.unreleased === undefined) el.dataset.unreleased = el.textContent;
  el.textContent = released && el.dataset.released ? el.dataset.released : el.dataset.unreleased;
}

function applyRelease(s) {
  document.querySelectorAll("[data-download]").forEach((el) => {
    const label = el.querySelector("[data-dl-label]");
    if (!label) return; // the nav link always goes to #download
    el.href = s.url;
    label.textContent = s.label;
    setCopy(el.querySelector("[data-dl-note]"), s.released);
  });
  const pen = $("dl-pen");
  if (pen) {
    // on a phone the middle of the note goes, so it fits on two lines
    const cut = ". macOS asks you to confirm once", at = s.note.indexOf(cut);
    if (at < 0) pen.textContent = s.note;
    else {
      const wide = document.createElement("span");
      wide.className = "wide";
      wide.textContent = cut;
      pen.replaceChildren(s.note.slice(0, at), wide, s.note.slice(at + cut.length));
    }
  }
  setCopy($("get-intro"), s.released);
  document.querySelectorAll("[data-when-label]").forEach((el) => (el.hidden = s.released));
}

async function loadRelease() {
  const release = await getJSON((signal) => fetch("https://api.github.com/repos/ajayuhjain89/grain/releases/latest", { signal }));
  let state;
  try {
    // no answer at all (offline, or over GitHub's hourly limit): keep the download working
    state = release === null ? FALLBACK : releaseState(release);
  } catch {
    state = FALLBACK;
  }
  applyRelease(state);
}

const SHOW_STARS_FROM = 25;
async function loadStars() {
  const repo = await getJSON((signal) => fetch("https://api.github.com/repos/ajayuhjain89/grain", { signal }));
  const n = repo && repo.stargazers_count;
  const txt = formatStars(n);
  // a count this small reads as "abandoned" rather than "new": it stays hidden until it says something
  if (!txt || n < SHOW_STARS_FROM) return;
  // data-stars="{n} ..." writes the count into that text; an empty data-stars gets "· 1,204 stars"
  document.querySelectorAll("[data-stars]").forEach((el) => {
    el.textContent = el.dataset.stars ? el.dataset.stars.replace("{n}", txt).replace(/^1 stars/, "1 star") : "· " + txt + " stars";
    el.hidden = false;
  });
}

function photoViewer() {
  const dlg = document.querySelector("dialog.viewer");
  if (!dlg || typeof dlg.showModal !== "function") return;
  const big = dlg.querySelector("img");
  let opener = null;
  document.querySelectorAll(".ph-open").forEach((btn) => {
    btn.addEventListener("click", () => {
      const img = btn.querySelector("img");
      opener = btn;
      big.src = img.currentSrc || img.src;
      big.alt = img.alt;
      dlg.showModal();
    });
  });
  // a click on the backdrop lands on the dialog itself, not on its image or button
  dlg.addEventListener("click", (e) => {
    if (e.target === dlg) dlg.close();
  });
  dlg.addEventListener("close", () => {
    if (opener) opener.focus();
  });
}

/* ---------- inner pages: the "On this page" list follows the reader ---------- */
function followToc() {
  const links = [...document.querySelectorAll(".toc a[href^='#']")];
  if (!links.length || !("IntersectionObserver" in window)) return;
  const byId = new Map(links.map((a) => [a.getAttribute("href").slice(1), a]));
  const seen = new Set();
  const io = new IntersectionObserver((entries) => {
    entries.forEach((e) => (e.isIntersecting ? seen.add(e.target.id) : seen.delete(e.target.id)));
    const first = links.find((a) => seen.has(a.getAttribute("href").slice(1)));
    if (first) links.forEach((a) => a.classList.toggle("on", a === first));
  }, { rootMargin: "-20% 0px -60% 0px" });
  byId.forEach((_, id) => { const el = document.getElementById(id); if (el) io.observe(el); });
}

// each part starts on its own, so one failing never stops the rest
[fixScroll, photoViewer, sketchBoxes, startGrains, startDemo, followToc, loadRelease, loadStars].forEach((f) => {
  try {
    const p = f();
    if (p && p.catch) p.catch(() => {});
  } catch { /* the page still works without it */ }
});
