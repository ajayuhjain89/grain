// The feedback function, run with a fake fetch and fake req/res: nothing reaches GitHub.
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const handler = require("../api/feedback.js");
const { recent } = handler._test;

let calls;
let ghAnswer;
globalThis.fetch = async (url, opts) => {
  calls.push({ url, opts, body: JSON.parse(opts.body) });
  return ghAnswer();
};

beforeEach(() => {
  calls = [];
  ghAnswer = () => ({ ok: true, status: 201, json: async () => ({ html_url: "https://github.com/ajayuhjain89/grain/issues/42" }) });
  recent.clear();
  process.env.GITHUB_FEEDBACK_TOKEN = "test-token";
});

function good(extra = {}) {
  return { thoughts: "The disk map is lovely, thank you.", where: "The disk map", mac: "macOS 15.4, MacBook Air M2", website: "", t: 9000, ...extra };
}

async function post(body, { method = "POST", ip = "1.2.3.4" } = {}) {
  const req = { method, headers: { "x-forwarded-for": ip + ", 10.0.0.1" }, body };
  const res = {
    statusCode: 0, headers: {}, data: null,
    setHeader(k, v) { this.headers[k.toLowerCase()] = v; },
    end(s) { this.data = s ? JSON.parse(s) : null; },
  };
  await handler(req, res);
  return res;
}

test("GET answers 405", async () => {
  const res = await post(undefined, { method: "GET" });
  assert.equal(res.statusCode, 405);
  assert.equal(res.headers.allow, "POST");
});

test("good feedback becomes an issue and returns its URL", async () => {
  const res = await post(good());
  assert.equal(res.statusCode, 200);
  assert.deepEqual(res.data, { ok: true, url: "https://github.com/ajayuhjain89/grain/issues/42" });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://api.github.com/repos/ajayuhjain89/grain/issues");
  assert.equal(calls[0].opts.headers.Authorization, "Bearer test-token");
  assert.equal(calls[0].body.title, "Feedback: The disk map is lovely, thank you.");
  assert.deepEqual(calls[0].body.labels, ["feedback", "from website"]);
  assert.match(calls[0].body.body, /### Where was this\?\n\nThe disk map\n/);
  assert.match(calls[0].body.body, /MacBook Air M2/);
});

test("a JSON string body is accepted too", async () => {
  const res = await post(JSON.stringify(good()));
  assert.equal(res.statusCode, 200);
});

test("long feedback gets a 60 character title", async () => {
  await post(good({ thoughts: "a".repeat(100) }));
  assert.equal(calls[0].body.title, "Feedback: " + "a".repeat(60) + "...");
});

test("validation", async () => {
  const cases = [
    [{ thoughts: "too short" }, /at least 10/],
    [{ thoughts: "x".repeat(4001) }, /4,000/],
    [{ where: "My kitchen" }, /where/],
    [{ where: undefined }, /where/],
    [{ mac: "m".repeat(81) }, /80/],
    [{ thoughts: "see https://a.io https://b.io https://c.io and www.d.io" }, /3 links/],
  ];
  for (const [extra, msg] of cases) {
    const res = await post(good(extra));
    assert.equal(res.statusCode, 400, JSON.stringify(extra));
    assert.match(res.data.error, msg);
  }
  const bad = await post("{not json");
  assert.equal(bad.statusCode, 400);
  assert.equal(calls.length, 0);
});

test("3 links and no Mac is fine", async () => {
  const res = await post(good({ thoughts: "see https://a.io https://b.io https://c.io", mac: undefined }));
  assert.equal(res.statusCode, 200);
  assert.match(calls[0].body.body, /### Your Mac \(optional\)\n\n_No response_/);
});

test("the honeypot and a too-fast form look like success but post nothing", async () => {
  for (const extra of [{ website: "http://spam.example" }, { t: 1200 }, { t: "9000" }, { website: undefined }]) {
    const res = await post(good(extra));
    assert.equal(res.statusCode, 200);
    assert.deepEqual(res.data, { ok: true });
  }
  assert.equal(calls.length, 0);
});

test("mentions can't ping anyone", async () => {
  await post(good({ thoughts: "@octocat look, and email me at me@example.com", mac: "@ghost Mac" }));
  const { title, body } = calls[0].body;
  assert.ok(!/@[A-Za-z]/.test(title), title);
  assert.ok(!/@[A-Za-z]/.test(body), body);
  assert.match(body, /@​octocat look/);
  assert.match(body, /@​ghost Mac/);
});

test("Your Mac stays on one line", async () => {
  await post(good({ mac: "M2\n### Injected" }));
  assert.match(calls[0].body.body, /M2 ### Injected/);
});

test("rate limit: 5 an hour per address", async () => {
  for (let i = 0; i < 5; i++) assert.equal((await post(good())).statusCode, 200);
  const sixth = await post(good());
  assert.equal(sixth.statusCode, 429);
  assert.equal((await post(good(), { ip: "5.6.7.8" })).statusCode, 200);
  assert.equal(calls.length, 6);
});

test("no token: 503 so the page can fall back", async () => {
  delete process.env.GITHUB_FEEDBACK_TOKEN;
  const res = await post(good());
  assert.equal(res.statusCode, 503);
  assert.equal(calls.length, 0);
});

test("GitHub refusing or unreachable: 503", async () => {
  ghAnswer = () => ({ ok: false, status: 401, json: async () => ({}) });
  assert.equal((await post(good())).statusCode, 503);
  ghAnswer = () => { throw new Error("offline"); };
  assert.equal((await post(good(), { ip: "9.9.9.9" })).statusCode, 503);
});
