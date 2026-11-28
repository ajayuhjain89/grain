// The "Try it" window: a working copy of Grain's window, running on the example Mac from the top of the
// page (494 GB, 104 GB free, System Data 108 GB). The disk map zooms, the three lenses regroup the same
// files, the inspector explains each item, and Move to Trash frees the space, with Undo. It is a copy of
// the layout, not the app: nothing here reads or touches the visitor's files.

const TOTAL = 494;

// Every file group on the example Mac, in GB. type: the Type lens block it sits in; app and age: where the
// App and Age lenses put it; k: what Grain says about it (safe, comes back, review first, macOS handles
// it, or personal), and the inspector's lines.
const L = [
  // System Data, 108 GB
  ["xdd", "Xcode build data", 27, "System Data", "Xcode", "This month", "safe", "Build files Xcode makes while compiling: DerivedData and old archives.", "Xcode rebuilds what it needs the next time you build.", "Yes, as you build", "Sure"],
  ["dkd", "Docker's virtual disk", 21, "System Data", "Docker", "This week", "review", "One big file holding every container image and volume.", "Old images can be cleared from inside Docker. Deleting the file removes every container.", "Yes, as you pull images", "Sure what it is"],
  ["tms", "Time Machine snapshots", 14, "System Data", "macOS", "This week", "macos", "Local copies macOS keeps between backups.", "macOS removes them on its own when space runs low.", "Yes, between backups", "Sure"],
  ["sim", "iOS simulators", 9.4, "System Data", "Xcode", "A year or more", "safe", "Three simulator runtimes for iOS versions you haven't opened in a year.", "Xcode downloads one again if you ever need it.", "Only if you ask for it", "Sure"],
  ["mms", "Mail and Messages", 12, "System Data", "Mail", "A year or more", "personal", "Your mail, messages and their attachments.", "They'd be gone from this Mac. Grain never ticks these for you.", "No", "Personal"],
  ["slk", "Slack's cache", 2.6, "System Data", "Slack", "This week", "comes", "Files Slack keeps so it opens faster.", "Slack opens a little slower once, then makes them again.", "Yes, within days", "Sure"],
  ["log", "Logs and diagnostics", 4, "System Data", "macOS", "This year", "safe", "Old crash reports and system logs.", "Nothing you'd notice. New logs start as things happen.", "Slowly", "Sure"],
  ["sys", "Other system files", 18, "System Data", "macOS", "This year", "macos", "Swap, sleep image and other files macOS manages itself.", "macOS needs these. Grain explains them and leaves them alone.", "Yes", "Sure"],
  // Photos, 64 GB
  ["phl", "Photos Library", 58, "Photos", "Photos", "A year or more", "personal", "Your photo library, with its originals and edits.", "Your photos would be gone. Grain never ticks these for you.", "No", "Personal"],
  ["scr", "Screenshots", 4, "Photos", "Your files", "This month", "personal", "Screenshots saved to your Desktop.", "They'd be gone. You choose, Grain only points them out.", "No", "Personal"],
  ["pex", "Photo exports", 2, "Photos", "Photos", "This year", "personal", "Copies you exported from Photos.", "The originals stay in your library.", "No", "Personal"],
  // Apps, 60 GB
  ["axc", "Xcode", 12, "Apps", "Xcode", "This year", "app", "Apple's developer tools.", "You'd reinstall it from the App Store to build apps again.", "If you reinstall it", "Sure"],
  ["aad", "Adobe Creative Cloud", 14, "Apps", "Adobe", "A year or more", "app", "Photoshop, Premiere and friends. Not opened in over a year.", "Uninstall from Creative Cloud to remove its extras too.", "If you reinstall it", "Sure"],
  ["ast", "Steam games", 15, "Apps", "Steam", "A year or more", "app", "Four games, last played over a year ago.", "Steam can download them again; saves usually live in the cloud.", "If you reinstall them", "Fairly sure"],
  ["afc", "Final Cut Pro", 6, "Apps", "Final Cut Pro", "This year", "app", "Apple's video editor.", "You'd reinstall it from the App Store.", "If you reinstall it", "Sure"],
  ["aof", "Microsoft Office", 5, "Apps", "Office", "This year", "app", "Word, Excel and PowerPoint.", "You'd reinstall it to open Office files.", "If you reinstall it", "Sure"],
  ["ach", "Chrome", 1.4, "Apps", "Chrome", "This week", "app", "Google Chrome.", "Your bookmarks sync back if you sign in again.", "If you reinstall it", "Sure"],
  ["adk", "Docker", 2, "Apps", "Docker", "This week", "app", "Docker Desktop itself. Its disk lives in System Data.", "Uninstall from Docker's menu to remove its disk too.", "If you reinstall it", "Sure"],
  ["aot", "Other apps", 4.6, "Apps", "Other apps", "This year", "app", "Thirty-one smaller apps.", "Each one is listed in the app.", "If you reinstall them", "Sure"],
  // Developer, 45 GB
  ["nod", "node_modules folders", 14, "Developer", "Node.js", "A year or more", "safe", "Packages in 23 projects, most untouched for a year.", "Run npm install in a project to get them back.", "Yes, when you install", "Sure"],
  ["prj", "Your projects", 18, "Developer", "Your code", "This week", "personal", "Your code and its history.", "Your work would be gone. Grain never ticks these for you.", "No", "Personal"],
  ["brw", "Homebrew", 6, "Developer", "Homebrew", "This year", "review", "Command-line tools, plus old versions Homebrew kept.", "brew cleanup clears the old versions safely.", "Partly", "Sure what it is"],
  ["pyv", "Python environments", 4, "Developer", "Python", "A year or more", "safe", "Virtual environments in old projects.", "Recreate one from its requirements file if you need it.", "Yes, when you install", "Sure"],
  ["rst", "Rust target folders", 3, "Developer", "Rust", "This month", "safe", "Build output from cargo.", "cargo rebuilds it next time.", "Yes, as you build", "Sure"],
  // Videos, 31 GB
  ["tky", "Tokyo trip export.mov", 18, "Videos", "Your files", "A year or more", "personal", "One video file, exported from Final Cut.", "It'd be gone. Grain points out big files; you decide.", "No", "Personal"],
  ["rec", "Screen recordings", 7, "Videos", "Your files", "This year", "personal", "Recordings saved to your Desktop.", "They'd be gone. You decide.", "No", "Personal"],
  ["dlv", "Downloaded videos", 6, "Videos", "Your files", "A year or more", "personal", "Videos in Downloads, not opened in a year.", "They'd be gone. You decide.", "No", "Personal"],
  // the rest
  ["mac", "macOS", 26, "macOS", "macOS", "This year", "macos", "The system itself, on its own sealed volume.", "Nothing can remove it, and Grain never tries.", "Always", "Sure"],
  ["wrk", "Work", 12, "Documents", "Your files", "This week", "personal", "Your documents.", "Never ticked for you.", "No", "Personal"],
  ["scn", "Scans", 4, "Documents", "Your files", "This year", "personal", "Scanned PDFs.", "Never ticked for you.", "No", "Personal"],
  ["zip", "Old backup.zip", 6, "Documents", "Your files", "A year or more", "review", "A zip from 2023, and Time Machine already has a copy.", "Grain checks it's in a backup before it suggests anything.", "No", "Fairly sure"],
  ["mus", "Music library", 14, "Music", "Music", "A year or more", "personal", "Your music files.", "Never ticked for you.", "No", "Personal"],
  ["cch", "Chrome's cache", 6.6, "Caches", "Chrome", "This week", "comes", "Pages and images Chrome keeps to load faster.", "Pages load a little slower at first.", "Yes, within days", "Sure"],
  ["csp", "Spotify's cache", 2.5, "Caches", "Spotify", "This week", "comes", "Songs Spotify keeps for offline play.", "Spotify downloads them again as you listen.", "Yes, as you listen", "Sure"],
  ["cot", "Other app caches", 1.9, "Caches", "Other apps", "This month", "comes", "Caches from 40 apps.", "Each app makes its own again.", "Yes", "Sure"],
  ["oth", "Other files", 9, "Other", "Your files", "This year", "personal", "Everything too small to group.", "Each file is listed in the app.", "No", "Personal"],
].map(([id, n, v, type, app, age, k, what, gone, back, sure]) => ({ id, n, v, type, app, age, k, what, gone, back, sure }));

// colours from the app's own Type lens, and a warm-to-cool ramp for age
const COL = {
  "System Data": "#D9D2C6", Photos: "#A6E0CB", Apps: "#B9D4F1", Developer: "#F3BCD2", Videos: "#F4C4B2",
  macOS: "#E2DED7", Documents: "#BEDB98", Music: "#F5C6CD", Caches: "#EEDDC4", Other: "#E6E2DB",
  "A year or more": "#F1B98A", "This year": "#F3D79B", "This month": "#CFE3A6", "This week": "#A9DCC4",
};
const APP_COL = ["#B9D4F1", "#A6E0CB", "#F3BCD2", "#F4C4B2", "#F3D79B", "#C9C2EE", "#BEDB98", "#EEDDC4", "#BDE0F2", "#F5C6CD"];
const TAG = {
  safe: ["Safe to clean", "safe"], comes: ["Comes back", "comes"], review: ["Review first", "rev"],
  macos: ["macOS handles this", "keep"], personal: ["Yours", "keep"], app: ["An app", "keep"],
};
const CAN_TRASH = new Set(["safe", "comes"]);
// inside a block, each item is coloured by what Grain says about it
const KCOL = { safe: "#C9E4BF", comes: "#C6DAF1", review: "#F2DBB0", macos: "#DEDAD3", personal: "#E6DDF0", app: "#D6E4F3" };

const st = { view: "map", lens: "Type", zoom: null, sel: null, group: null, gone: new Set(), kept: new Set(), toast: null };
const gb = (v) => (v >= 10 ? Math.round(v) : Math.round(v * 10) / 10) + " GB";
const live = () => L.filter((x) => !st.gone.has(x.id));
const freeGB = () => TOTAL - live().reduce((a, x) => a + x.v, 0);
const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;");

// Squarified treemap (Bruls, Huizing and van Wijk): rows of blocks kept as close to square as it can.
function squarify(items, x, y, w, h) {
  const out = [], sum = items.reduce((a, b) => a + b.v, 0);
  if (!sum || w <= 0 || h <= 0) return out;
  const k = (w * h) / sum;
  let rest = items.filter((i) => i.v > 0).map((i) => ({ ...i, a: i.v * k })).sort((p, q) => q.a - p.a);
  const worst = (row, side) => {
    const s = row.reduce((a, b) => a + b.a, 0), mx = Math.max(...row.map((e) => e.a)), mn = Math.min(...row.map((e) => e.a));
    return Math.max((side * side * mx) / (s * s), (s * s) / (side * side * mn));
  };
  while (rest.length) {
    const side = Math.min(w, h);
    let row = [rest[0]], i = 1;
    while (i < rest.length && worst([...row, rest[i]], side) <= worst(row, side)) row.push(rest[i++]);
    rest = rest.slice(i);
    const s = row.reduce((a, b) => a + b.a, 0);
    if (w >= h) {
      const cw = s / h;
      let cy = y;
      row.forEach((e) => { out.push({ ...e, x, y: cy, w: cw, h: e.a / cw }); cy += e.a / cw; });
      x += cw; w -= cw;
    } else {
      const rh = s / w;
      let cx = x;
      row.forEach((e) => { out.push({ ...e, x: cx, y, w: e.a / rh, h: rh }); cx += e.a / rh; });
      y += rh; h -= rh;
    }
  }
  return out;
}

// what the map shows now: the lens's groups, or the files inside one Type block
function blocks() {
  const items = live();
  if (st.zoom) return items.filter((x) => x.type === st.zoom).map((x) => ({ id: x.id, n: x.n, v: x.v, c: KCOL[x.k], leaf: x }));
  const key = st.lens === "Type" ? "type" : st.lens === "App" ? "app" : "age";
  const g = new Map();
  items.forEach((x) => g.set(x[key], (g.get(x[key]) || 0) + x.v));
  const groups = [...g].sort((a, b) => b[1] - a[1]);
  return groups.map(([n, v], i) => {
    const kids = items.filter((x) => x[key] === n);
    return { id: st.lens + ":" + n, n, v, c: COL[n] || APP_COL[i % APP_COL.length], group: n, leaf: kids.length === 1 && st.lens !== "Type" ? kids[0] : null, drill: st.lens === "Type" && kids.length > 1 };
  });
}

/* ---------- drawing ---------- */

let root, els = {};
const ICON = {
  map: '<path d="M3 4h7v7H3zM12 4h5v4h-5zM12 10h5v7h-5zM3 13h7v4H3z"/>',
  sug: '<path d="M10 2.5l1.6 4.4 4.4 1.6-4.4 1.6L10 14.5l-1.6-4.4L4 8.5l4.4-1.6z"/><path d="M15.5 13.5l.7 1.8 1.8.7-1.8.7-.7 1.8-.7-1.8-1.8-.7 1.8-.7z"/>',
  sys: '<rect x="3" y="3.5" width="14" height="13" rx="2.5"/><path d="M6.5 7.5h7M6.5 10h7M6.5 12.5h4"/>',
  hlt: '<path d="M2.5 10.5h3.2l2-5 3.4 9 2-4h4.4"/>',
};
const icon = (k) => `<svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON[k]}</svg>`;

function build() {
  root.innerHTML = `
  <div class="gd-win" role="application" aria-label="A working copy of Grain's window, on an example Mac">
    <aside class="gd-side">
      <div class="gd-lights" aria-hidden="true"><i></i><i></i><i></i></div>
      <p class="gd-h">Storage</p>
      <button class="gd-disk" data-view="map"><span class="gd-ring" aria-hidden="true"></span><span><b>Macintosh HD</b><small data-free></small></span></button>
      <p class="gd-h">Free up space</p>
      <button class="gd-nav" data-view="sug">${icon("sug")}Suggestions<span data-sugsum></span></button>
      <p class="gd-h">Your Mac</p>
      <button class="gd-nav" data-view="sys">${icon("sys")}System Data<span data-syssum></span></button>
      <p class="gd-h">Over time</p>
      <button class="gd-nav" data-view="hlt">${icon("hlt")}Storage Health<span class="gd-badge">1</span></button>
      <button class="gd-reset" data-reset hidden>Reset the demo</button>
    </aside>
    <div class="gd-main"></div>
    <div class="gd-toast" role="status" aria-live="polite"></div>
  </div>`;
  els = { side: root.querySelector(".gd-side"), main: root.querySelector(".gd-main"), toast: root.querySelector(".gd-toast") };
  root.addEventListener("click", onClick);
  new ResizeObserver(() => st.view === "map" && layoutMap()).observe(els.main);
}

function render() {
  const free = freeGB();
  root.querySelector("[data-free]").textContent = `${gb(free)} free of ${TOTAL} GB`;
  root.querySelector(".gd-ring").style.setProperty("--used", ((TOTAL - free) / TOTAL * 100).toFixed(1));
  const sug = live().filter((x) => CAN_TRASH.has(x.k) && !st.kept.has(x.id) && x.k === "safe");
  root.querySelector("[data-sugsum]").textContent = gb(sug.reduce((a, x) => a + x.v, 0));
  root.querySelector("[data-syssum]").textContent = gb(live().filter((x) => x.type === "System Data").reduce((a, x) => a + x.v, 0));
  root.querySelectorAll("[data-view]").forEach((b) => b.classList.toggle("on", b.dataset.view === st.view));
  root.querySelector("[data-reset]").hidden = !st.gone.size && !st.kept.size;
  if (st.view === "map") renderMap();
  else if (st.view === "sug") renderSug();
  else if (st.view === "sys") renderSys();
  else renderHealth();
  renderToast();
}

function renderMap() {
  let m = els.main.querySelector(".gd-mapview");
  if (!m) {
    els.main.innerHTML = `
    <div class="gd-mapview">
      <div class="gd-bar">
        <button class="gd-back" data-back aria-label="Back to the whole disk">‹</button>
        <p class="gd-title"></p>
        <div class="gd-seg" role="radiogroup" aria-label="Lens">${["Type", "App", "Age"].map((l) => `<button role="radio" data-lens="${l}">${l}</button>`).join("")}</div>
      </div>
      <p class="gd-sub"></p>
      <div class="gd-body"><div class="gd-map"></div><div class="gd-insp"></div></div>
    </div>`;
    m = els.main.querySelector(".gd-mapview");
  }
  m.querySelector(".gd-title").textContent = st.zoom ? st.zoom : "Macintosh HD";
  m.querySelector("[data-back]").hidden = !st.zoom;
  m.querySelectorAll("[data-lens]").forEach((b) => {
    b.setAttribute("aria-checked", b.dataset.lens === st.lens);
    b.disabled = !!st.zoom;
  });
  m.querySelector(".gd-sub").innerHTML = st.zoom
    ? `${gb(live().filter((x) => x.type === st.zoom).reduce((a, x) => a + x.v, 0))} in ${esc(st.zoom)} · <button data-back class="gd-link">whole disk</button>` +
      `<span class="gd-key">${[...new Set(live().filter((x) => x.type === st.zoom).map((x) => x.k))].map((k) => `<i style="background:${KCOL[k]}"></i>${TAG[k][0]}`).join("")}</span>`
    : `Last scanned 2 hours ago · <span class="gd-watch">Watching</span>`;
  layoutMap();
  renderInsp();
}

function layoutMap() {
  const map = els.main.querySelector(".gd-map");
  if (!map) return;
  const W = map.clientWidth, H = map.clientHeight;
  if (!W || !H) return;
  const bs = blocks(), free = freeGB();
  // free space: a hatched column on the right, as wide as its share of the disk (whole-disk view only)
  const fw = st.zoom ? 0 : Math.max(46, Math.round(W * free / TOTAL));
  const placed = squarify(bs, 0, 0, W - fw - (fw ? 6 : 0), H);
  if (fw) placed.push({ id: "free", n: "Free", v: free, x: W - fw, y: 0, w: fw, h: H, free: true });
  const seen = new Set();
  let probe = map.querySelector(".gd-probe");
  if (!probe) { probe = document.createElement("div"); map.appendChild(probe); }
  placed.forEach((b) => {
    seen.add(b.id);
    let e = map.querySelector(`[data-id="${CSS.escape(b.id)}"]`);
    if (!e) {
      e = document.createElement(b.free ? "div" : "button");
      e.className = b.free ? "gd-blk gd-free" : "gd-blk";
      e.dataset.id = b.id;
      e.style.cssText = `left:${b.x + b.w / 2}px;top:${b.y + b.h / 2}px;width:0;height:0;opacity:0`;
      map.appendChild(e);
      e.offsetWidth; // start the grow from the centre
    }
    const g = 3;
    e.style.cssText = `left:${b.x + g}px;top:${b.y + g}px;width:${Math.max(0, b.w - 2 * g)}px;height:${Math.max(0, b.h - 2 * g)}px;${b.c ? `background:${b.c}` : ""}`;
    const big = b.w > 150 && b.h > 90, name = b.w > 70 && b.h > 42, size = b.w > 52 && b.h > 26;
    e.classList.toggle("big", big);
    e.classList.toggle("sel", (b.leaf && st.sel === b.leaf.id) || (!!b.group && st.group === b.group));
    // the labels are fitted on an invisible copy at the block's final size (the block itself may still be
    // growing): a slim block takes smaller type, then drops whatever still doesn't fit
    probe.className = e.className.replace(/\btight\b/, "") + " gd-probe";
    probe.style.cssText = `width:${Math.max(0, b.w - 2 * g)}px;height:${Math.max(0, b.h - 2 * g)}px`;
    probe.innerHTML = (name ? `<span class="n">${esc(b.n)}</span>` : "") + (size ? `<span class="v">${gb(b.v)}</span>` : "") + (b.free && name ? `<span class="f">available</span>` : "");
    const over = () => probe.scrollWidth > probe.clientWidth + 1 || probe.scrollHeight > probe.clientHeight + 1;
    if (probe.firstChild && over()) probe.classList.add("tight");
    [".f", ".n", ".v"].forEach((q) => { const c = probe.querySelector(q); if (c && over()) c.remove(); });
    e.classList.toggle("tight", probe.classList.contains("tight"));
    e.innerHTML = probe.innerHTML;
    if (!b.free) e.setAttribute("aria-label", `${b.n}, ${gb(b.v)}${b.drill ? ", open" : ""}`);
  });
  map.querySelectorAll(".gd-blk").forEach((e) => {
    if (!seen.has(e.dataset.id)) e.remove();
  });
  probe.className = "gd-probe";
  probe.innerHTML = "";
}

function leafCard(x, compact) {
  const [tag, cls] = TAG[x.k];
  let act;
  if (st.gone.has(x.id)) act = `<p class="gd-done">In the Trash. <button class="gd-link" data-undo="${x.id}">Put back</button></p>`;
  else if (CAN_TRASH.has(x.k)) act = `<div class="gd-acts"><button class="gd-primary" data-trash="${x.id}">Move to Trash</button>${compact ? `<button class="gd-quiet" data-keep="${x.id}">Keep</button>` : ""}</div>`;
  else if (x.k === "review") act = `<p class="gd-why">Grain shows you where to look and lets you decide.</p>`;
  else if (x.k === "personal") act = `<p class="gd-why">Grain shows it and never selects it for you.</p>`;
  else act = `<p class="gd-why">Nothing to do here.</p>`;
  return `
    <p class="gd-it">${esc(x.n)}<span>${gb(x.v)}</span></p>
    <span class="gd-tag ${cls}">${tag}</span>
    <dl class="gd-dl">
      <div><dt>What it is</dt><dd>${esc(x.what)}</dd></div>
      <div><dt>If you remove it</dt><dd>${esc(x.gone)}</dd></div>
      <div><dt>Comes back</dt><dd>${esc(x.back)}</dd></div>
      <div><dt>How sure</dt><dd>${esc(x.sure)}</dd></div>
    </dl>
    ${act}`;
}

function renderInsp() {
  const ins = els.main.querySelector(".gd-insp");
  const x = L.find((l) => l.id === st.sel);
  if (x && !st.gone.has(x.id)) { ins.innerHTML = leafCard(x); return; }
  if (st.group && !st.zoom) {
    const key = st.lens === "App" ? "app" : "age", kids = live().filter((l) => l[key] === st.group).sort((a, b) => b.v - a.v);
    if (kids.length) {
      ins.innerHTML = `<p class="gd-ih">${esc(st.group)}</p><p class="gd-big">${gb(kids.reduce((a, l) => a + l.v, 0))}</p>
        ${kids.map((l) => `<button class="gd-row" data-pick="${l.id}">${esc(l.n)}<b>${gb(l.v)}</b></button>`).join("")}
        <p class="gd-hint">Click one to find it on the map.</p>`;
      return;
    }
  }
  if (st.zoom) {
    const kids = live().filter((l) => l.type === st.zoom);
    ins.innerHTML = `<p class="gd-ih">${esc(st.zoom)}</p><p class="gd-big">${gb(kids.reduce((a, l) => a + l.v, 0))}</p>
      <p class="gd-hint">Click a block to see what it is and what happens if it goes.</p>`;
    return;
  }
  const free = freeGB(), used = TOTAL - free;
  const sug = live().filter((l) => l.k === "safe" && !st.kept.has(l.id));
  ins.innerHTML = `<p class="gd-ih">Whole disk</p><p class="gd-big">${gb(used)}<small> used of ${TOTAL} GB</small></p>
    <p class="gd-small">${gb(free)} free</p>
    <p class="gd-ih">Free up space</p>
    <button class="gd-row" data-view="sug">Suggestions<b>${gb(sug.reduce((a, l) => a + l.v, 0))}</b></button>
    <button class="gd-row" data-view="sys">What's in System Data<b>${gb(live().filter((l) => l.type === "System Data").reduce((a, l) => a + l.v, 0))}</b></button>
    <p class="gd-hint">${st.lens === "Type" ? "Click a block to open it up." : "Click a block to see what it is."}</p>`;
}

function renderSug() {
  const items = L.filter((x) => (x.k === "safe" || x.k === "review") && x.type !== "Apps");
  const safe = items.filter((x) => x.k === "safe" && !st.gone.has(x.id) && !st.kept.has(x.id));
  els.main.innerHTML = `
  <div class="gd-page">
    <p class="gd-title">Suggestions</p>
    <p class="gd-sub">${gb(safe.reduce((a, x) => a + x.v, 0))} you could free, with reasons. Press Keep and Grain won't suggest it again.</p>
    <div class="gd-list">${items.map((x) => `<div class="gd-card${st.kept.has(x.id) ? " kept" : ""}">${st.kept.has(x.id) ? `<p class="gd-it">${esc(x.n)}<span>${gb(x.v)}</span></p><p class="gd-done">Kept. Grain won't suggest it again. <button class="gd-link" data-unkeep="${x.id}">Undo</button></p>` : leafCard(x, true)}</div>`).join("")}</div>
  </div>`;
}

function renderSys() {
  const items = L.filter((x) => x.type === "System Data");
  const max = Math.max(...items.map((x) => x.v));
  els.main.innerHTML = `
  <div class="gd-page">
    <p class="gd-title">System Data</p>
    <p class="gd-sub">System Settings calls all of this "System Data". Here it is, named.</p>
    <div class="gd-sys">${items.sort((a, b) => b.v - a.v).map((x) => {
      const [tag, cls] = TAG[x.k], gone = st.gone.has(x.id);
      return `<button class="gd-srow${gone ? " gone" : ""}" data-pick="${x.id}"><span class="n">${esc(x.n)}<small>${esc(x.what)}</small></span>
        <span class="b"><i style="width:${(x.v / max * 100).toFixed(1)}%"></i></span><span class="v">${gone ? "in the Trash" : gb(x.v)}</span><span class="gd-tag ${cls}">${tag}</span></button>`;
    }).join("")}</div>
  </div>`;
}

function renderHealth() {
  const weeks = [.9, 1.2, .8, 1.1, 1, .7, 1.3, .9, 1.1, 1, 1.2, 16];
  els.main.innerHTML = `
  <div class="gd-page">
    <p class="gd-title">Storage Health</p>
    <p class="gd-sub">One thing looks unusual. Grain compares each week with how your disk usually grows.</p>
    <div class="gd-hcard">
      <p class="gd-it">Docker grew much faster than usual</p>
      <p class="gd-why">Docker grew 16 GB this week. It usually grows about 1 GB a week.</p>
      <div class="gd-bars" aria-label="Docker's growth over the last 12 weeks: about 1 GB a week, then 16 GB this week">${weeks.map((w, i) => `<i style="height:${(w / 16 * 100).toFixed(1)}%"${i === weeks.length - 1 ? ' class="hi"' : ""}></i>`).join("")}<span class="gd-usual" style="bottom:${(1 / 16 * 100).toFixed(1)}%">a usual week</span></div>
      <div class="gd-axis"><span>12 weeks ago</span><span>this week</span></div>
      <button class="gd-quiet" data-goto="dkd">Show Docker's virtual disk</button>
    </div>
  </div>`;
}

function renderToast() {
  const t = st.toast;
  els.toast.classList.toggle("on", !!t);
  if (t) els.toast.innerHTML = `${esc(t.msg)} <button class="gd-link" data-undo="${t.id}">Undo</button>`;
}

/* ---------- clicks ---------- */

let toastTimer = 0;
function toast(msg, id) {
  st.toast = { msg, id };
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { st.toast = null; renderToast(); }, 6000);
}

function onClick(e) {
  const t = e.target.closest("button");
  if (!t || !root.contains(t)) return;
  const d = t.dataset;
  if (d.view) { st.view = d.view; if (d.view === "map") { st.zoom = null; st.sel = st.group = null; } }
  else if (d.lens) { st.lens = d.lens; st.sel = st.group = null; }
  else if ("back" in d) { st.zoom = null; st.sel = st.group = null; }
  else if (d.trash) {
    const x = L.find((l) => l.id === d.trash);
    st.gone.add(x.id);
    if (st.sel === x.id) st.sel = null;
    toast(`Moved ${x.n} to the Trash. ${gb(x.v)} freed.`, x.id);
  } else if (d.undo) { st.gone.delete(d.undo); st.toast = null; }
  else if (d.keep) st.kept.add(d.keep);
  else if (d.unkeep) st.kept.delete(d.unkeep);
  else if (d.pick || d.goto) {
    const x = L.find((l) => l.id === (d.pick || d.goto));
    st.view = "map"; st.lens = "Type"; st.group = null;
    st.zoom = L.filter((l) => l.type === x.type).length > 1 ? x.type : null;
    st.sel = st.gone.has(x.id) ? null : x.id;
  } else if ("reset" in d) { st.gone.clear(); st.kept.clear(); st.toast = null; st.sel = null; }
  else if (t.classList.contains("gd-blk")) {
    const id = t.dataset.id, b = blocks().find((x) => x.id === id);
    if (!b) return;
    if (b.drill) { st.zoom = b.group; st.sel = st.group = null; }
    else { st.sel = b.leaf ? b.leaf.id : null; st.group = b.leaf ? null : b.group; }
  } else return;
  render();
}

export function startDemo() {
  root = document.getElementById("demo");
  if (!root || !("ResizeObserver" in window) || !window.CSS || !CSS.escape) return;
  build();
  render();
}
