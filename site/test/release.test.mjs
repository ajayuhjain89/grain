import { test } from "node:test";
import assert from "node:assert/strict";
import { pickDmg, versionFrom, formatStars, releaseState, FALLBACK } from "../release.mjs";

test("pickDmg prefers the universal .dmg", () => {
  const a = [
    { name: "Grain-0.1.0-arm64.dmg", browser_download_url: "a" },
    { name: "Grain-0.1.0-universal.dmg", browser_download_url: "u" },
  ];
  assert.equal(pickDmg(a).browser_download_url, "u");
});

test("pickDmg falls back to the first .dmg", () => {
  const a = [
    { name: "notes.txt", browser_download_url: "x" },
    { name: "Grain.dmg", browser_download_url: "g" },
  ];
  assert.equal(pickDmg(a).browser_download_url, "g");
});

test("pickDmg returns null with nothing to pick", () => {
  assert.equal(pickDmg([]), null);
  assert.equal(pickDmg(undefined), null);
  assert.equal(pickDmg([{ name: "notes.txt", browser_download_url: "x" }]), null);
});

test("versionFrom drops a leading v", () => {
  assert.equal(versionFrom("v0.1.0"), "0.1.0");
  assert.equal(versionFrom("0.2.0"), "0.2.0");
});

test("formatStars groups thousands and hides non-numbers", () => {
  assert.equal(formatStars(1204), "1,204");
  assert.equal(formatStars(0), "0");
  assert.equal(formatStars(NaN), "");
  assert.equal(formatStars(undefined), "");
});

test("releaseState with no release says get notified", () => {
  assert.deepEqual(releaseState(null), {
    released: false,
    url: "https://github.com/ajayuhjain89/grain",
    label: "Get notified at launch",
    note: "first release is on its way. watch the repo to hear about it",
  });
});

test("releaseState with a .dmg links to it", () => {
  const url = "https://github.com/ajayuhjain89/grain/releases/download/v0.1.0/Grain-0.1.0-universal.dmg";
  assert.deepEqual(
    releaseState({ tag_name: "v0.1.0", assets: [{ name: "Grain-0.1.0-universal.dmg", browser_download_url: url }] }),
    {
      released: true,
      url,
      label: "Download Grain 0.1.0",
      note: "not signed by Apple yet. macOS asks you to confirm once, we'll show you how",
    },
  );
});

test("releaseState without a .dmg is not released", () => {
  assert.equal(releaseState({ tag_name: "v0.1.0", assets: [] }).released, false);
});

test("releaseState ignores a download link that is not on the repo", () => {
  const r = releaseState({ tag_name: "v0.1.0", assets: [{ name: "Grain.dmg", browser_download_url: "javascript:alert(1)" }] });
  assert.equal(r.released, false);
});

test("the fallback still downloads, from the repo's always-latest release link", () => {
  assert.equal(FALLBACK.released, true);
  assert.equal(FALLBACK.url, "https://github.com/ajayuhjain89/grain/releases/latest");
  assert.equal(FALLBACK.label, "Download Grain");
});
