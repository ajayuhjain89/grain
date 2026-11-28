// The feedback form: sends what's typed to this site's own function (/api/feedback), which posts it
// as a GitHub issue. Without this script the form still works: it opens GitHub's feedback form
// filled in with what was typed.

const GH_FORM = "https://github.com/ajayuhjain89/grain/issues/new?template=feedback.yml";
const MIN = 10, MAX = 4000;

const form = document.getElementById("fb-form");
if (form) {
  const shownAt = Date.now();
  const $ = (id) => document.getElementById(id);
  const thoughts = $("fb-thoughts"), where = $("fb-where"), mac = $("fb-mac"), trap = $("fb-website");
  const count = $("fb-count"), error = $("fb-error"), sending = $("fb-sending");
  const button = form.querySelector("button[type=submit]");

  const updateCount = () => {
    const n = thoughts.value.trim().length;
    count.textContent = n < MIN ? `at least ${MIN} characters` : `${n.toLocaleString("en")} of ${MAX.toLocaleString("en")}`;
  };
  thoughts.addEventListener("input", updateCount);

  const showError = (msg, field) => {
    error.textContent = msg;
    error.hidden = false;
    if (field) {
      field.setAttribute("aria-invalid", "true");
      field.focus();
    }
  };
  const clearError = () => {
    error.hidden = true;
    [thoughts, where, mac].forEach((f) => f.removeAttribute("aria-invalid"));
  };

  // GitHub's own form, filled in from what was typed (it needs a GitHub account).
  const githubUrl = () => {
    const q = new URLSearchParams({ thoughts: thoughts.value.trim().slice(0, MAX) });
    if (where.value) q.set("where", where.value);
    if (mac.value.trim()) q.set("mac", mac.value.trim());
    return `${GH_FORM}&${q.toString()}`;
  };

  const swap = (id) => {
    form.hidden = true;
    const panel = $(id);
    panel.hidden = false;
    panel.focus();
  };

  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    clearError();
    const n = thoughts.value.trim().length;
    if (n < MIN) return showError("Please write a few words first, at least 10 characters.", thoughts);
    if (n > MAX) return showError("That's a bit long. Please keep it under 4,000 characters.", thoughts);
    if (!where.value) return showError("Please choose where this was.", where);

    button.disabled = true;
    sending.hidden = false;
    let res = null, data = null;
    try {
      const ctl = new AbortController();
      const timer = setTimeout(() => ctl.abort(), 15000);
      res = await fetch("/api/feedback", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          thoughts: thoughts.value, where: where.value, mac: mac.value.trim(),
          website: trap.value, t: Date.now() - shownAt,
        }),
        signal: ctl.signal,
      });
      clearTimeout(timer);
      data = await res.json().catch(() => null);
    } catch { /* offline, or the function isn't there: fall back below */ }
    button.disabled = false;
    sending.hidden = true;

    if (res && res.ok && data && data.ok) {
      const link = $("fb-link");
      if (data.url && data.url.startsWith("https://github.com/ajayuhjain89/grain/issues/")) link.href = data.url;
      return swap("fb-done");
    }
    if (res && (res.status === 400 || res.status === 429) && data && data.error) {
      return showError(data.error);
    }
    $("fb-gh").href = githubUrl();
    swap("fb-fail");
  });
}
