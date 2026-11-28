// Grain website: scroll position on load, the settling-grains hero, the hand-drawn boxes,
// the release-aware download buttons, and the star count.
import { releaseState, formatStars } from "./release.mjs";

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
  [.7895, 0, .2105, 1, "free", "104 GB free", ""],
];
const LAB_W = 70, LAB_H = 44; // a block shows its label only at this size or larger
// ms. The sketch is there from the first frame; grains settle into it in about a second.
const SETTLE = 1000, FADE_START = 1000, FADE_END = 1700, STOP = 2000;

const $ = (id) => document.getElementById(id);
let raf = 0, timers = [], lastW = 0, animating = false, placeNotes = null;

function tone(h, a) {
  const n = parseInt(h.slice(1), 16), c = (v) => Math.max(0, Math.min(255, v | 0));
  return `rgb(${c((n >> 16) + a)},${c(((n >> 8) & 255) + a)},${c((n & 255) + a)})`;
}

function later(fn, ms, instant) {
  if (instant) fn();
  else timers.push(setTimeout(fn, ms));
}

// animate: true plays the grains once; false draws the settled map straight away.
function run(animate) {
  const sh = $("sheet"), cv = $("cv"), sk = $("sk"), labs = $("labs"), p1 = $("pen1"), p2 = $("pen2");
  if (!sh || !cv || !sk || !cv.getContext) return;
  const ctx = cv.getContext("2d"), skw = $("skw");
  cancelAnimationFrame(raf);
  animating = false;
  timers.forEach(clearTimeout);
  timers = [];
  labs.innerHTML = "";
  p1.className = p2.className = "pen";
  p1.innerHTML = p2.innerHTML = "";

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
  const R = BL.map((b) => ({ x: b[0] * W, y: b[1] * H, w: b[2] * W, h: b[3] * H, n: b[4], s: b[5], c: b[6] }));
  const by = (n) => R.find((r) => r.n === n);

  // sketched outlines (drawn twice, slightly off, like a pencil going over a line) + washes, hidden until the grains settle
  let wsvg = "";
  R.forEach((r) => {
    if (!r.c) return;
    const j = () => (Math.random() - .5) * 5;
    wsvg += `<rect x="${r.x + 7 + j()}" y="${r.y + 7 + j()}" width="${Math.max(0, r.w - 14)}" height="${Math.max(0, r.h - 14)}" rx="4" fill="${r.c}" opacity=".78" filter="url(#wash)"/><rect x="${r.x + 8 + j()}" y="${r.y + 8 + j()}" width="${Math.max(0, r.w - 16)}" height="${Math.max(0, r.h - 16)}" rx="4" fill="none" stroke="${tone(r.c, -30)}" stroke-width="2.4" opacity=".35" filter="url(#wash)"/>`;
  });
  let svg = `<g id="lines" fill="none" stroke="#3B362F" stroke-linecap="round" stroke-linejoin="round" filter="url(#wob)">`;
  R.forEach((r) => {
    for (let k = 0; k < 2; k++) {
      const o = k ? 1.2 : 0, j = () => (Math.random() - .5) * 2.2;
      const x = r.x + 3 + o, y = r.y + 3 + o, w = r.w - 6, h = r.h - 6;
      svg += `<path d="M${x + j()} ${y + j()} L${x + w + j()} ${y + j()} L${x + w + j()} ${y + h + j()} L${x + j()} ${y + h + j()} Z" stroke-width="${k ? 0.7 : 1.3}" opacity="${k ? .45 : .8}" ${r.c ? "" : 'stroke-dasharray="7 6"'}/>`;
    }
  });
  svg += "</g>";
  // free space: loose pencil hatching
  const f = by("free");
  svg += `<clipPath id="fc"><rect x="${f.x + 8}" y="${f.y + 8}" width="${Math.max(0, f.w - 16)}" height="${Math.max(0, f.h - 16)}"/></clipPath><g id="hatch" clip-path="url(#fc)" stroke="#9A9080" stroke-width=".9" opacity=".7"><g filter="url(#wob)">`;
  for (let k = -f.h; k < f.w + f.h; k += 12) svg += `<line x1="${f.x + k}" y1="${f.y}" x2="${f.x + k - f.h}" y2="${f.y + f.h}"/>`;
  svg += "</g></g>";
  sk.innerHTML = svg;
  skw.innerHTML = wsvg;
  skw.setAttribute("viewBox", `0 0 ${W} ${H}`);
  sk.classList.remove("on");
  skw.classList.remove("on");

  // grains: grouped into a few tones per block, so each frame is a handful of fills, not thousands
  const used = R.filter((r) => r.c), A = used.reduce((s, r) => s + r.w * r.h, 0);
  const N = Math.round(Math.min(2200, (W * H) / 120)), TONES = [-22, -8, 6, 20], groups = [];
  used.forEach((r) => {
    const n = Math.round((N * r.w * r.h) / A);
    const g = TONES.map((t) => ({ c: tone(r.c, t), p: [] }));
    for (let i = 0; i < n; i++) {
      const tx = r.x + 9 + Math.random() * Math.max(0, r.w - 18), ty = r.y + 9 + Math.random() * Math.max(0, r.h - 18);
      g[i % TONES.length].p.push({
        sx: tx + (Math.random() - .5) * W * .35, sy: -20 - Math.random() * H * .5, tx, ty,
        d: Math.random() * 260 + (ty / H) * 220, s: 1.1 + Math.random() * 1.3,
      });
    }
    groups.push(...g);
  });

  // the pencil sketch shows at once, so the art is never an empty space
  if (still) sk.classList.add("on");
  else requestAnimationFrame(() => sk.classList.add("on"));
  function reveal() {
    sk.classList.add("on");
    skw.classList.add("on");
    R.forEach((r, i) => {
      if (r.w < LAB_W || r.h < LAB_H) return;
      const d = document.createElement("div");
      d.className = "lab";
      d.style.left = r.x + 6 + "px";
      d.style.top = r.y + 5 + "px";
      d.innerHTML = r.c ? `${r.n}<b>${r.s}</b>` : `<b style="color:#8A8172">${r.s}</b>`;
      labs.appendChild(d);
      later(() => d.classList.add("on"), 150 + 40 * i, still);
    });
    // pen note 1: under System Data, arrow pointing up into it
    const sd = by("System Data");
    p1.style.left = sd.x + 18 + "px";
    p1.style.top = sd.y + sd.h + 18 + "px";
    p1.innerHTML = '<svg width="40" height="36" viewBox="0 0 40 36" style="left:-4px;top:-38px" fill="none" stroke="#8A5A2B" stroke-width="1.9" stroke-linecap="round" filter="url(#wob)" aria-hidden="true"><path d="M10 34 C 12 22, 16 12, 22 4"/><path d="M14 8 L22 3 L26 12"/></svg>the mystery 108 GB, opened up';
    // pen note 2: above Photos, arrow curling down into it
    const ph = by("Photos");
    p2.innerHTML = 'Grain never touches this one<svg width="30" height="30" viewBox="0 0 30 30" style="right:-24px;top:16px" fill="none" stroke="#8A5A2B" stroke-width="1.9" stroke-linecap="round" filter="url(#wob)" aria-hidden="true"><path d="M4 4 C 14 6, 20 12, 22 24"/><path d="M15 19 L22 26 L27 17"/></svg>';
    placeNotes = () => (p2.style.left = Math.max(-10, ph.x + ph.w * .45 - 22 - p2.offsetWidth) + "px");
    placeNotes();
    p2.style.top = ph.y - 38 + "px";
    later(() => p1.classList.add("on"), 500, still);
    later(() => p2.classList.add("on"), 800, still);
  }

  const t0 = performance.now(), D = 820, ez = (t) => 1 - Math.pow(1 - t, 4); // ease-out quart: a soft landing
  let done = false;
  function frame(now) {
    const t = still ? 1e9 : now - t0;
    ctx.clearRect(0, 0, W, H);
    const fd = Math.max(0, Math.min(1, (t - FADE_START) / (FADE_END - FADE_START)));
    ctx.globalAlpha = .9 * (1 - fd * .6);
    for (const g of groups) {
      ctx.fillStyle = g.c;
      ctx.beginPath();
      for (const p of g.p) {
        const k = t <= p.d ? 0 : Math.min(1, (t - p.d) / D);
        if (k === 0) continue;
        const e = ez(k), x = p.sx + (p.tx - p.sx) * e, y = p.sy + (p.ty - p.sy) * e;
        ctx.rect(x - p.s / 2, y - p.s / 2, p.s, p.s);
      }
      ctx.fill();
    }
    ctx.globalAlpha = 1;
    if (!done && t > SETTLE) {
      done = true;
      reveal();
    }
    if (t < STOP) raf = requestAnimationFrame(frame);
    else if (animating) {
      // settled: nothing runs from here on
      animating = false;
      timers.push(setTimeout(() => sh.classList.remove("anim"), 900));
    }
  }
  if (still) frame(t0);
  else {
    animating = true;
    raf = requestAnimationFrame(frame);
  }
}

function startGrains() {
  const sh = $("sheet");
  if (!sh) return;
  // Decided once, at load: play only if the map is on screen now. Scrolling never starts it later.
  const r = sh.getBoundingClientRect();
  const onScreen = r.width > 0 && r.bottom > 0 && r.top < innerHeight;
  run(onScreen && !document.hidden);
  // a hidden tab doesn't keep a half-played animation: it jumps to the settled map
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && animating) run(false);
  });
  // resizing redraws the settled map, it never replays
  let rt = 0;
  addEventListener("resize", () => {
    clearTimeout(rt);
    rt = setTimeout(() => {
      if (sh.clientWidth !== lastW) run(false);
    }, 200);
  });
  // the pen note's width depends on its font
  if (document.fonts) document.fonts.ready.then(() => placeNotes && placeNotes());
}

/* ---------- scroll position on load ---------- */

// A refresh starts at the top (or at the #anchor in the URL), never wherever the last visit left off.
let userMoved = false;
function toStart() {
  if (userMoved) return;
  const id = decodeURIComponent(location.hash.slice(1));
  const el = id && document.getElementById(id);
  if (el) el.scrollIntoView();
  else scrollTo(0, 0);
}
function fixScroll() {
  if ("scrollRestoration" in history) history.scrollRestoration = "manual";
  ["wheel", "touchstart", "keydown", "pointerdown"].forEach((t) =>
    addEventListener(t, () => (userMoved = true), { once: true, passive: true }));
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
  if (pen) pen.textContent = s.note;
  setCopy($("get-intro"), s.released);
  document.querySelectorAll("[data-when-label]").forEach((el) => (el.hidden = s.released));
}

async function loadRelease() {
  const release = await getJSON((signal) => fetch("https://api.github.com/repos/ajayuhjain89/grain/releases/latest", { signal }));
  let state;
  try {
    state = releaseState(release);
  } catch {
    state = releaseState(null);
  }
  applyRelease(state);
}

async function loadStars() {
  const repo = await getJSON((signal) => fetch("https://api.github.com/repos/ajayuhjain89/grain", { signal }));
  const txt = formatStars(repo && repo.stargazers_count);
  if (!txt) return;
  document.querySelectorAll("[data-stars]").forEach((el) => {
    el.textContent = "· " + txt;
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

fixScroll();
photoViewer();
sketchBoxes();
startGrains();
loadRelease();
loadStars();
