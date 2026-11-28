// POST /api/feedback: turns the website's feedback form into a public GitHub issue, so people
// can share feedback without a GitHub account. No dependencies; Vercel runs it on Node.
//
// It answers 503 when it can't post (no token set, or GitHub refused), and the page then offers
// GitHub's own feedback form pre-filled with what was typed. Nothing personal is logged.

const ISSUES_URL = "https://api.github.com/repos/ajayuhjain89/grain/issues";

const PLACES = [
  "The website",
  "Installing or opening it the first time",
  "The disk map",
  "Suggestions, Junk files or Duplicates",
  "Storage Health, Growth or Live activity",
  "The menu bar",
  "Somewhere else",
];

const MIN_CHARS = 10;
const MAX_CHARS = 4000;
const MAX_MAC = 80;
const MAX_LINKS = 3;
const MIN_MS_ON_PAGE = 3000;
const RATE_LIMIT = 5;
const RATE_WINDOW_MS = 60 * 60 * 1000;

// Best effort: an instance keeps this only while it stays warm, and each instance has its own.
const recent = new Map(); // ip -> timestamps of accepted posts

function limited(ip, now) {
  const times = (recent.get(ip) || []).filter((t) => now - t < RATE_WINDOW_MS);
  if (times.length >= RATE_LIMIT) {
    recent.set(ip, times);
    return true;
  }
  times.push(now);
  recent.set(ip, times);
  if (recent.size > 5000) {
    for (const [key, list] of recent) {
      if (!list.some((t) => now - t < RATE_WINDOW_MS)) recent.delete(key);
    }
  }
  return false;
}

function clientIp(req) {
  const fwd = String((req.headers && req.headers["x-forwarded-for"]) || "");
  return fwd.split(",")[0].trim() || (req.socket && req.socket.remoteAddress) || "unknown";
}

// "@name" would notify that GitHub user; a zero-width space after the @ keeps the text readable
// without pinging anyone. "#12" stays, since linking an issue notifies no one.
function quiet(text) {
  return text.replace(/@/g, "@​");
}

function countLinks(text) {
  return (text.match(/https?:\/\/|www\./gi) || []).length;
}

// One-line fields can't start new Markdown blocks.
function oneLine(text) {
  return text.replace(/[\r\n\t]+/g, " ").trim();
}

// Returns an error message for the person, or null when the feedback can be posted.
function check(body) {
  if (!body || typeof body !== "object") return "Something went wrong sending that. Please try again.";
  const { thoughts, where, mac, website, t } = body;
  if (typeof website !== "string" || website !== "") return "spam";
  if (typeof t !== "number" || !Number.isFinite(t) || t < MIN_MS_ON_PAGE) return "spam";
  if (typeof thoughts !== "string") return "Please write a few words first.";
  const len = thoughts.trim().length;
  if (len < MIN_CHARS) return "Please write a little more, at least 10 characters.";
  if (len > MAX_CHARS) return "That's a bit long. Please keep it under 4,000 characters.";
  if (typeof where !== "string" || !PLACES.includes(where)) return "Please choose where this was.";
  if (mac !== undefined && (typeof mac !== "string" || mac.length > MAX_MAC)) {
    return "Please keep \"Your Mac\" under 80 characters.";
  }
  if (countLinks(thoughts) + countLinks(mac || "") > MAX_LINKS) return "Please include no more than 3 links.";
  return null;
}

function issueFor({ thoughts, where, mac }) {
  const text = quiet(thoughts.trim());
  const first = oneLine(text);
  const title = "Feedback: " + (first.length > 60 ? first.slice(0, 60).trimEnd() + "..." : first);
  const macLine = mac && mac.trim() ? quiet(oneLine(mac)) : "_No response_";
  const body = [
    "### What do you think?", "", text, "",
    "### Where was this?", "", where, "",
    "### Your Mac (optional)", "", macLine, "",
    "---",
    "_Sent from the feedback form on the Grain website._",
  ].join("\n");
  return { title, body, labels: ["feedback", "from website"] };
}

async function readBody(req) {
  if (req.body !== undefined) {
    if (typeof req.body === "string") return JSON.parse(req.body);
    if (Buffer.isBuffer(req.body)) return JSON.parse(req.body.toString("utf8"));
    return req.body;
  }
  let raw = "";
  for await (const chunk of req) {
    raw += chunk;
    if (raw.length > 20000) throw new Error("too large");
  }
  return JSON.parse(raw);
}

function send(res, status, data) {
  res.statusCode = status;
  res.setHeader("Content-Type", "application/json; charset=utf-8");
  res.setHeader("Cache-Control", "no-store");
  res.end(JSON.stringify(data));
}

async function handler(req, res) {
  if (req.method !== "POST") {
    res.setHeader("Allow", "POST");
    return send(res, 405, { ok: false, error: "Use POST." });
  }

  let body;
  try {
    body = await readBody(req);
  } catch {
    return send(res, 400, { ok: false, error: "Something went wrong sending that. Please try again." });
  }

  const problem = check(body);
  if (problem === "spam") {
    // Looks like a bot. Answer as if it worked, so it learns nothing.
    return send(res, 200, { ok: true });
  }
  if (problem) return send(res, 400, { ok: false, error: problem });

  if (limited(clientIp(req), Date.now())) {
    return send(res, 429, { ok: false, error: "That's a lot of feedback in one hour. Please try again later." });
  }

  const token = process.env.GITHUB_FEEDBACK_TOKEN;
  if (!token) return send(res, 503, { ok: false, error: "unavailable" });

  try {
    const gh = await fetch(ISSUES_URL, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "Content-Type": "application/json",
        "User-Agent": "grain-website-feedback",
      },
      body: JSON.stringify(issueFor(body)),
    });
    if (!gh.ok) {
      console.error("feedback: GitHub answered " + gh.status);
      return send(res, 503, { ok: false, error: "unavailable" });
    }
    const issue = await gh.json();
    return send(res, 200, { ok: true, url: issue.html_url });
  } catch {
    console.error("feedback: could not reach GitHub");
    return send(res, 503, { ok: false, error: "unavailable" });
  }
}

module.exports = handler;
module.exports._test = { check, issueFor, quiet, limited, recent, PLACES };
