# Duplicates and your category rules (stage 3c)

- **Date:** 2026-11-15
- **Status:** Approved approach; builder check done (2026-11-15), awaiting user approval of this document
- **Builds on:** the product spec [`2026-10-30-grain-storage-manager-design.md`](2026-10-30-grain-storage-manager-design.md) (`dupes`, `classify`, `safety`, the three numbers, no double counting), the 3a spec [`2026-11-09-m3a-system-reclaim-design.md`](2026-11-09-m3a-system-reclaim-design.md) (Free up space screens, Move to Trash with Undo, history, the confirm sheet, distinct-file totals) and the 3b spec [`2026-11-13-smart-suggestions-design.md`](2026-11-13-smart-suggestions-design.md) (sensitive and personal files, which leaves exact duplicates to 3c). The mockup [`docs/mockups/grain-disk-map.html`](../../mockups/grain-disk-map.html) already has the Duplicates screen, its inspector and the Settings › Scanning "Check duplicates for files over" row; follow its look. Where this document and the product spec differ, this document wins.

3c has two independent parts, built in this order: **Part A: Duplicates**, **Part B: Settings › Categories ("your rules")**.

## 1. Intent

**Duplicates.** Extra copies of the same file are pure waste: removing them loses nothing, as long as one copy stays. Grain should find them on the internal disk without being asked, show where every copy lives, pick a sensible copy to keep, and let the user remove the rest in one step, safely and with Undo. Folders copied whole (a project duplicated "just in case", a photo export copied twice) count too, and so do look-alike project folders (`blog` / `blog-project`, `lattice` / `lattice-project` / `lattice-p112-verify`), which aren't identical but are usually one project kept twice.

**Your category rules.** The user wants everything well categorised, with "Other" staying tiny. Built-in rules can never know every Mac (a `~/Work/Renders` folder, a `.blend` file, a course folder). So the user can say "this folder / this extension / names containing this → that category", see what the rule would move before saving it, and see what is still in Other, so it can be sorted in a click.

## 2. Goals, non-goals, anti-goals

**Goals**
- Find exact duplicate files and folders on the internal disk in the background after each scan, so Duplicates is usually ready when opened.
- Keep the copy a person would keep by default (its "home", §A3), let them change it per group or for all groups, and remove the others with Move to Trash and Undo.
- Duplicates joins the distinct-file totals: a file that is a duplicate, a junk finding and a suggestion counts once in every combined total.
- User category rules that apply without a rescan, with a live preview, and a "What's still in Other" list that turns a row into a rule.

**Non-goals (this stage)**
- Near-duplicates (similar photos, bursts, re-encoded videos). Later, with relevance.
- External disks and cross-disk duplicates (milestone 5).
- Brand-new top-level categories with their own colour, reordering the built-in categories, and Finder-tag rules (§B1).
- Copies inside the Photos library, Messages, Mail or app data (`~/Library`).

**Anti-goals (failure even if it works)**
- Removing the last copy of anything, ever, including when a "kept" copy changed or vanished after the check.
- Calling two different files duplicates (names or sizes alone never decide).
- Acting inside a package, a project's dependencies or build output, `.git`, `~/Library` or any protected path.
- Counting APFS clones or hard links as space freed when it isn't.
- A sensitive or personal copy (3b) being removed without the user ticking it themselves.
- A user category rule that changes what is safe to delete, what Junk or Suggestions find, or how System Data is mapped. Rules change only where bytes are *shown*.
- Background hashing that makes the Mac feel slow.

## 3. Constraints

- Offline; Rust core decides, Swift shows (product spec architecture, 3a/3b pattern).
- Move to Trash only, with Undo and a history entry; Grain never empties the Trash. The 10 GB confirm sheet (Settings › Cleanup) applies.
- Before acting: re-stat every target **and its group's kept copy** (inode, size, mtime); skip and report any change (§A5).
- Three numbers, never mixed: Duplicates totals are *reclaimable* (private bytes).
- Performance: the scan of 2.66M nodes takes ~25 s; duplicate checking must not slow the scan or the UI (§A2, §9).
- Rust: `source ~/.cargo/env` first in every shell. No Xcode; SwiftPM + `app/build.sh`.

## 4. Approaches

| | Approach | Trade-off |
|---|---|---|
| **1 (chosen)** | **Background after each scan, in the Rust core.** Candidates come from the index; hashing runs at low priority with a bounded reader pool and a persistent hash cache, so later runs only hash changed files. The screen fills in as groups are confirmed. | Some disk reading the user didn't ask for (low priority, throttled). The screen is usually ready on first open. |
| 2 | Same engine, but only when the user opens Duplicates. | No disk work if never opened; the first visit waits, possibly minutes on a big disk. |
| 3 | Match by name and size only. | Fast but unsafe: different files would be called duplicates. Dropped. |

The user picked **1** (2026-11-15). For categories there was one sensible shape (§B1); the user approved its scope in the same conversation.

---

## Part A: Duplicates

### A1. What is checked

- **In scope:** files at or above the minimum size (default **1 MB**, Settings › Scanning › "Check duplicates for files over": 1 MB / 10 MB / 100 MB) in the **user's areas**: the home folder, `/Users/Shared`, and `/Applications` (whole `.app` copies only, §A4). Everything else the scan covers (`/opt/homebrew`, `/usr/local`, `/Library`, `/private`, …) is out: those copies belong to tools and the system (builder check, my call).
- **Protected copies** inside the user's areas are hashed but only ever join a group as its keeper; they are never targets (builder check, my call).
- **Excluded:** managed nodes; anything inside a package (app bundles, `.photoslibrary`, other bundles); `~/Library`; hidden folders (name starts with `.`); other users' folders; a project's dependency, build output and git parts (classify's project parts; source files of a project *are* in scope); dataless iCloud files (not downloaded); the Trash; user exclusions (Settings › Scanning); zero-byte files.
- **Hard links** (same device + inode) are one file, never a duplicate pair.
- **APFS clones** whose content matches are a *clone group*, shown separately (§A4): removing a clone frees only its private bytes.

### A2. How it runs (Rust, new module `core::dupes`)

- **Pipeline** (product spec): group by exact size → partial BLAKE3 of the first and last 16 KiB → full BLAKE3 for files still colliding. Sizes come from the index (no extra walk).
- **When:** after a scan finishes and after FSEvents updates settle (debounced; a re-run checks only groups touched by changed nodes). A new scan cancels a running check.
- **Low impact:** at most 4 concurrent reads, low I/O priority (`setiopolicy_np` throttle or equivalent), lowest thread QoS, cancellable between files. Partial hashes first for every candidate, so most groups settle quickly.
- **Hash cache:** one file in Grain's support folder, mode 0600, keyed by `(device, inode, size, mtime)`, holding partial and full hashes only (no names, no paths). Entries for files no longer in the index are dropped when it is saved.
- **Progress:** "Checking for duplicates… 40 %" on the Duplicates sidebar row and screen; groups appear as they are confirmed. Results are kept in memory with the index and refreshed when nodes change.
- **Unreadable files** (permission, vanished, I/O error) are skipped and counted ("Couldn't read 3 files").

### A3. Groups and which copy is kept

- **A group** = two or more distinct files with identical content. It shows its size per copy, the number of copies, where they live and what removing the extras frees.
- **Default keeper ("Recommended"):** the copy in its most "home" place, in this order:
  1. a protected location (it can't be removed anyway, so it is always the keeper);
  2. a folder the user filed it in (3b's "filed" signal: a folder the user created), or project source;
  3. Documents, Pictures, Movies, Music, iCloud Drive;
  4. Desktop;
  5. Downloads, temporary folders, the screenshot folder.
  Ties: the oldest (by birth time: the original), then the shortest path.
- **Strategy menu** (per group, and "for all groups" in the header): Recommended · Newest · Oldest · Shortest path. Clicking a row makes that copy the keeper for its group (the per-group override; remembered across runs while the group's files are unchanged).
- **Reading copies first (user's choice, 2026-11-15):** 3b judges sensitivity only for files in its own scope, which leaves out projects and packages, so many duplicate copies start `Unknown`. The engine asks the app to run 3b's existing content reader (text, PDFKit, Vision) on every confirmed duplicate copy whose sensitivity is `Unknown`, through the same request/answer calls 3b uses (`needs_content` / `put_content`, extended to take duplicate copies), at the same low priority. Results go in 3b's feature store. **Until every copy in a group has been read, the group shows unticked** with "Checking whether these are personal…".
- **Ticks:** every non-kept copy is ticked by default once read, **except** when any copy in the group is sensitive or personal per 3b (`sensitive` or `maybe`), or couldn't be read: such a group shows all copies unticked with the line "Holds personal files — tick the copies you want to remove". The keeper can never be ticked; enforced in the engine, not only in the UI (§A5).
- **Keep / Not now** per group: Keep hides the group for good; Not now for 30 days. Stored in its own `duplicates` section of `overrides.json`, keyed by the group's sorted member list of (path, inode); it does **not** reuse per-item overrides, so keeping a group never hides its files from Suggestions or Junk. A new copy joining, or a member changing, makes it a new group that shows again. The remembered keeper override uses the same key (builder check, my call).
- **The Duplicates total** (sidebar, and its share of combined totals) = reclaimable bytes of every non-kept copy in file and folder groups, ticked by default or not, plus clone groups' private bytes. Similar projects are not counted (they aren't copies). Combined totals still count each distinct file once (builder check, my call).

### A4. Folders, look-alike projects, clones

- **Duplicate folders:** two folders whose full contents are identical: same relative paths and every file's content equal, counting **everything** inside, including `.git`, dependencies, build output, hidden files and files below the minimum size. Nothing excluded in §A1 is skipped here, so a copy with unpushed commits is never called a duplicate. To keep this cheap, folders are first matched on (total bytes, file count, sorted relative names) and only colliding pairs are hashed. Project folders can be duplicate folders when they pass this test; otherwise they may be similar projects (builder check, my call). Fingerprint = hash over the sorted (relative path, size, content hash) list. Only folders ≥ the minimum size, with ≥ 2 files, and not nested inside a folder that is already a duplicate (report the outermost pair only; its files don't also appear as file groups). Packages are compared only as whole items here (two copies of the same `.app`), never inside.
- **Similar projects** (a group kind, not a duplicate): sibling project folders (same parent) where one name is the other plus a suffix after `-`, `_`, ` ` or `.` (`blog` / `blog-project`), **and** they share a git root commit or a git remote, or ≥ 80 % of their source files are identical. Shown with each folder's size, last commit (or last modified) date and a "newer" marker; **never ticked**, `review`, removal is the whole folder. The engine reads git from `.git` files as in 3a (no git process).
- **Clone groups:** files with matching content where some are APFS clones of each other. Shown collapsed at the end of the screen, with the honest number ("frees 12 MB of 2.1 GB: clones share their space"). Never ticked by default.

### A5. Acting

- "Move N copies to Trash · Frees X" (X = reclaimable of exactly what is ticked, distinct files).
- The engine's plan for a duplicates action checks, per group: the keeper is not in the targets; the keeper still exists with the same inode, size and mtime; each target is unchanged since it was hashed. Any failure skips that group's targets and reports why ("The copy Grain was keeping changed — checked again"). A group whose every copy is targeted is refused outright.
- Trashed items go to history with Put back, like 3a. After acting, the affected groups re-check.

### A6. What the user sees

- **Sidebar:** Free up space › **Duplicates** (between Suggestions and Junk files) with its reclaimable total, or a spinner while checking.
- **Screen** (mockup `drawDupes`): groups on the left (name or icon, size × copies, where they live), copies on the right with "Keeps" on the keeper and checkboxes on the rest; the strategy menu in the header; footer with "N of M ticked · Frees X" and the action. Sections: Files, Folders, Similar projects, Clones.
- **Inspector:** a donut of reclaimable bytes by category (rings, not bars), "Largest groups", and "How duplicates are found" (the three steps; one copy always kept; clones explained).
- **Empty state:** "No duplicates left — Grain checks again after every scan." While the first check runs: placeholder rows, as on Suggestions.
- **Combined totals:** the Free up space total and any combined figure count each file once across Suggestions, Junk files and Duplicates.
- **CLI:** `grain dupes [--json]` (runs the same check synchronously on the latest snapshot).

---

## Part B: Settings › Categories ("your rules")

### B1. Scope

In: user rules that move bytes into one of the existing categories, with an optional sub-group; a live preview; "What's still in Other". Out (decided 2026-11-15): new top-level categories with their own colours (they would touch the palette's contrast work, the snapshot format and every screen), reordering built-in categories (the sidebar already orders by size), Finder-tag rules (they need an extended-attribute read per file).

### B2. Rules

- **A rule:** *Folder is* `<path>` (the folder and everything in it) · *Extension is* `<ext, ext…>` · *Name contains* `<text>` (case-insensitive) → **target category**, optional **sub-group name** (e.g. `~/Work/Renders` → Videos › Renders).
- **What a rule covers:** a rule that matches a folder covers everything inside it (a *Name contains* "Course" folder moves all its files); *Extension is* matching a package (`.logicx`, `.fcpbundle`) moves the package whole (builder check, my call).
- **Targets:** every category except macOS, System internals, Other accounts and Unattributed.
- **Can't be moved:** nodes whose built-in category is macOS, System internals, Other accounts or Unattributed, and protected nodes. Inside packages and projects only a *Folder is* rule on the package or project itself (or above it) applies, moving it whole.
- **Order:** user rules are checked before built-in rules. Among user rules the most specific wins: *Folder is* (the deepest folder first) → *Name contains* → *Extension is*; then the order in the list (drag to reorder).
- **Storage:** `category-rules.json` in Grain's support folder (versioned, mode 0600). A broken file is set aside and reported, like `overrides.json` in 3a.

### B3. Only where bytes are shown

User rules change the category and group a node is **shown** in (map, list, sidebar bars, inspector rings, search's category hits, Duplicates' donut). Every decision keeps using the **built-in** classification: safety levels, Junk rules, Suggestions and smart suggestions (3b reads category in `relevance`), System Data and the System Settings mapping (`accounting`). The builder chooses how (for example, a display overlay array beside `Node.category`, or keeping the built-in category in a side array); a test proves a rule moving a cache folder into Documents changes no safety level, junk finding, suggestion or System Data total.

### B4. Applying

- Saving, editing or deleting a rule reclassifies in memory (no rescan), rebuilds the affected caches and rollups, and bumps the stamp the UI already watches, so open screens reload. Target: under 1 s at 2.66M nodes on this Mac.
- The snapshot records a hash of the user rules beside `RULES_VERSION`; a snapshot made with different rules is re-overlaid on load.
- **User sub-groups:** group ids come from a reserved range after the built-in ones, mapped to the user's names; at most 64 user sub-groups.

### B5. What the user sees (Settings › Categories, a new fifth tab)

- **Your rules:** list of rules (kind, value, → category colour dot + name › sub-group, bytes it currently moves), + / − and drag to reorder. Adding or editing shows a **live preview** under the form: "Moves 12.4 GB · 3,210 files — 11.9 GB from Other, 0.5 GB from Documents", updated within ~200 ms of typing.
- **What's still in Other:** Other's share of used space ("Other: 2.1 % · 18 GB"), then the 20 biggest folders and the top extensions in Other, each with "Put in…" (a category menu) that creates the matching rule.
- **Built-in categories:** the 17 with their colours, shown read-only for reference.

---

## 7. Engine and app shape (proposal; the plan refines it)

- `core::dupes` (pipeline, cache, groups, keeper, plan checks); `core::classify::user_rules` (rules, overlay, preview, Other report).
- FFI: start/observe the duplicate check (a listener like the scan's), `duplicates()` page, `set_keeper`, `set_strategy`, group Keep/Not now (existing override calls), duplicates in `totals`/plan; `category_rules()`, `set_category_rules()`, `preview_rule()`, `other_report()`.
- App: `Reclaim/Duplicates*` views and model; `Settings/CategoriesSettingsView`; sidebar row; Settings › Scanning minimum-size row.

## 8. Errors

- Hash cache unreadable or wrong version → discarded and rebuilt (files are re-hashed).
- `category-rules.json` unreadable → set aside as `.broken`, built-in classification only, a notice in Settings › Categories.
- A plan check failure (§A5) → that group skipped with its reason; others proceed.

## 9. Testing and acceptance

- **Fixture tests (Rust):** identical files across folders; same size different content; same first/last 16 KiB but different middle; hard links (not a pair); APFS clones (clone group, honest frees); files inside packages, `~/Library`, `node_modules`, `.git`, hidden folders and dataless files (never found); duplicate folders (outermost only, files not repeated); similar projects (git root commit / remote / 80 % rule; never ticked); keeper order and ties; sensitive copy → group unticked.
- **Safety tests:** the keeper can never be a target; changed keeper or target → skipped; whole-group target refused; a file that is a duplicate, a junk finding and a smart suggestion counts once in combined totals (extends the 3a test).
- **Category tests:** each rule kind and the specificity order; unmovable categories and protected nodes stay; inside packages and projects; preview equals the applied result; rules change no safety, junk, suggestion or System Data result; snapshot reload with changed rules.
- **On this Mac:** first full duplicate check time and a re-run with a warm cache (report both; the re-run must be seconds, not minutes); UI stays responsive during the check (existing perf budgets hold); a real duplicate group checked end to end (tick, trash, Put back) with the user's OK; Other's share before and after one rule; reclassify time at full size.
- **GUI checks** through accessibility as in 3a/3b (rows carry identifiers), with the user's OK to use the screen.

## 10. Left to the builder

- Exact I/O-priority call, thread counts beyond the 4-reader cap, debounce times.
- Hash cache file format and compaction.
- How the display overlay is stored (§B3), as long as the decisions provably use built-in classification.
- Row layout details within the mockup's look; icons.
