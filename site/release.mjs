// Pure release and star-count logic, shared by main.js and the Node tests.

export const REPO_URL = "https://github.com/ajayuhjain89/grain";
const DOWNLOAD_PREFIX = REPO_URL + "/releases/download/";

const NOT_RELEASED = {
  released: false,
  url: REPO_URL,
  label: "Get notified at launch",
  note: "first release is on its way. watch the repo to hear about it",
};

// The first .dmg asset, preferring a universal one.
export function pickDmg(assets) {
  if (!Array.isArray(assets)) return null;
  const dmgs = assets.filter(
    (a) => a && typeof a.name === "string" && typeof a.browser_download_url === "string" && a.name.toLowerCase().endsWith(".dmg"),
  );
  return dmgs.find((a) => a.name.toLowerCase().includes("universal")) || dmgs[0] || null;
}

export function versionFrom(tag) {
  return String(tag ?? "").trim().replace(/^v/i, "");
}

export function formatStars(n) {
  if (typeof n !== "number" || !Number.isFinite(n) || n < 0) return "";
  return Math.round(n).toLocaleString("en-US");
}

// What every download control should say, given the latest release (or null).
export function releaseState(release) {
  const dmg = release && typeof release === "object" ? pickDmg(release.assets) : null;
  const version = dmg ? versionFrom(release.tag_name) : "";
  if (!dmg || !version || !dmg.browser_download_url.startsWith(DOWNLOAD_PREFIX)) return { ...NOT_RELEASED };
  return {
    released: true,
    url: dmg.browser_download_url,
    label: "Download Grain " + version,
    note: "not signed by Apple yet. macOS asks you to confirm once, we'll show you how",
  };
}

// When GitHub's API doesn't answer (it allows 60 requests an hour per network), the buttons still
// download: this link always redirects to the newest release.
export const FALLBACK = {
  released: true,
  url: REPO_URL + "/releases/latest",
  label: "Download Grain",
  note: "not signed by Apple yet. macOS asks you to confirm once, we'll show you how",
};
