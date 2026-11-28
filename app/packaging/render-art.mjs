#!/usr/bin/env node
// Renders the packaging art from its sources: the app icon (icon.svg -> AppIcon.icns) and the disk image
// background (dmg-background.html -> dmg-background.tiff, 1x and 2x in one file). The outputs are
// committed, so building the app needs none of this; run it only after changing a source.
//
//   node app/packaging/render-art.mjs
//
// Same approach as video/render.mjs: a local static server (so the site's fonts load), Brave headless
// over the Chrome DevTools Protocol, and screenshots with a transparent background. No npm dependencies.
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, relative } from "node:path";
import { fileURLToPath } from "node:url";
import net from "node:net";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, "..", "..");
const BRAVE = process.env.BRAVE || "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function freePort() {
  return new Promise((res, rej) => {
    const s = net.createServer();
    s.listen(0, "127.0.0.1", () => { const p = s.address().port; s.close(() => res(p)); });
    s.on("error", rej);
  });
}
async function waitFor(fn, what, tries = 200) {
  for (let i = 0; i < tries; i++) {
    try { const v = await fn(); if (v) return v; } catch { /* not up yet */ }
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${what}`);
}

const procs = [];
const temps = [];
function cleanup() {
  procs.forEach((p) => { try { p.kill("SIGKILL"); } catch { /* gone */ } });
  temps.forEach((d) => { try { rmSync(d, { recursive: true, force: true }); } catch { /* fine */ } });
}
process.on("exit", cleanup);

async function main() {
  const httpPort = await freePort(), cdpPort = await freePort();
  procs.push(spawn("python3", ["-m", "http.server", String(httpPort), "--bind", "127.0.0.1"], { cwd: ROOT, stdio: "ignore" }));
  const profile = mkdtempSync(join(tmpdir(), "grain-art-"));
  temps.push(profile);
  procs.push(spawn(BRAVE, [
    "--headless=new", `--remote-debugging-port=${cdpPort}`, `--user-data-dir=${profile}`, "--hide-scrollbars",
    "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--font-render-hinting=none", "about:blank",
  ], { stdio: "ignore" }));

  const base = `http://127.0.0.1:${httpPort}/`;
  await waitFor(() => fetch(base).then((r) => r.ok), "the static server");
  const target = await waitFor(async () => (await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json()).find((t) => t.type === "page"), "Brave");

  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  let id = 0;
  const pending = new Map(), listeners = [];
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id && pending.has(m.id)) { const p = pending.get(m.id); pending.delete(m.id); m.error ? p.rej(new Error(m.error.message)) : p.res(m.result); }
    else if (m.method) listeners.forEach((l) => l(m));
  };
  const send = (method, params = {}) => new Promise((res, rej) => { const i = ++id; pending.set(i, { res, rej }); ws.send(JSON.stringify({ id: i, method, params })); });
  const once = (method) => new Promise((res) => { const l = (m) => { if (m.method === method) { listeners.splice(listeners.indexOf(l), 1); res(); } }; listeners.push(l); });
  await send("Page.enable");
  await send("Runtime.enable");
  await send("Emulation.setDefaultBackgroundColorOverride", { color: { r: 0, g: 0, b: 0, a: 0 } });

  async function shoot(file, w, h, scale, out) {
    await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: scale, mobile: false });
    const loaded = once("Page.loadEventFired");
    await send("Page.navigate", { url: base + relative(ROOT, join(HERE, file)) });
    await loaded;
    await send("Runtime.evaluate", { expression: "document.fonts.ready.then(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))", awaitPromise: true });
    const { data } = await send("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: w, height: h, scale: 1 } });
    writeFileSync(out, Buffer.from(data, "base64"));
  }

  // The icon: one 1024 px master, scaled down by sips into every size an .iconset holds.
  const work = mkdtempSync(join(tmpdir(), "grain-icon-"));
  temps.push(work);
  const master = join(work, "master.png");
  await shoot("icon.svg", 1024, 1024, 1, master);
  const set = join(work, "AppIcon.iconset");
  mkdirSync(set);
  for (const pt of [16, 32, 128, 256, 512]) {
    for (const k of [1, 2]) {
      const px = pt * k, name = `icon_${pt}x${pt}${k === 2 ? "@2x" : ""}.png`;
      execFileSync("sips", ["-z", String(px), String(px), master, "--out", join(set, name)], { stdio: "ignore" });
    }
  }
  mkdirSync(join(HERE, "..", "Resources"), { recursive: true });
  const icns = join(HERE, "..", "Resources", "AppIcon.icns");
  execFileSync("iconutil", ["-c", "icns", set, "-o", icns]);
  execFileSync("sips", ["-z", "512", "512", master, "--out", join(HERE, "icon-preview.png")], { stdio: "ignore" });
  console.log(`wrote ${relative(ROOT, icns)}`);

  // The disk image background: the window is 660 x 420 points; one TIFF holds the 1x and 2x pictures.
  const bg1 = join(work, "bg.png"), bg2 = join(work, "bg@2x.png");
  await shoot("dmg-background.html", 660, 420, 1, bg1);
  await shoot("dmg-background.html", 660, 420, 2, bg2);
  const tiff = join(HERE, "dmg-background.tiff");
  execFileSync("tiffutil", ["-cathidpicheck", bg1, bg2, "-out", tiff], { stdio: "ignore" });
  console.log(`wrote ${relative(ROOT, tiff)}`);
}

main().then(() => { cleanup(); process.exit(0); }, (e) => { console.error(e); cleanup(); process.exit(1); });
