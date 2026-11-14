# Smart suggestions (stage 3b)

- **Date:** 2026-11-13
- **Status:** Ready for user approval (self-review, builder check and both user questions done)
- **Builds on:** the product spec [`2026-10-30-grain-storage-manager-design.md`](2026-10-30-grain-storage-manager-design.md) (its `relevance` module and "Files to review", until now milestone 5 — in 3b these live inside Suggestions, §11) and the 3a spec [`2026-11-09-m3a-system-reclaim-design.md`](2026-11-09-m3a-system-reclaim-design.md) (Suggestions, evidence, confidence, Keep / Not now, the detail view). Where this document and the product spec differ on relevance, this document wins.

## 1. Intent

Grain's 3a Suggestions come from fixed rule packs: caches, build output, installers, VMs, models. They are the same for every Mac. The user wants Suggestions that are **useful to anyone**: Grain should learn how *this* person uses the files and data on *this* Mac, and suggest what they have stopped needing, such as screenshots they never go back to, downloads they never opened, or AI images they made once. Screenshots and AI images are one example of this, not the feature.

At the same time, **anything sensitive or personal must never be suggested**: documents, photos, data files, any kind of file that holds identity, financial, medical, legal, education or work records, credentials or private messages. A CV, a result or a passport scan in a cleanup list is a failure even if it is "technically unused".

## 2. Goals, non-goals, anti-goals

**Goals**
- Suggest the user's own files they have stopped using, judged from **their own usage**: when they last opened each file, how often, and how long they usually keep going back to that kind of file in that folder.
- **Adapt** in two ways: from usage history from the first scan, with nothing to set up, and from the user's decisions (Keep, Not now, trash, Put back) over time.
- **Protect sensitive and personal files** of every kind, judged from what is inside the file, not only from its name. When unsure, protect.
- Every smart suggestion explains itself in plain words, with its evidence and confidence, using the 3a detail view.
- Work on every Mac Grain supports (macOS 15+), fully offline.

**Non-goals (this stage)**
- Duplicates and near-duplicate bursts (3c).
- Shrinking or converting files (milestone 6).
- Organize actions such as Tidy Downloads or Offload (milestone 5).
- External disks.
- An on-device language model (Foundation Models). It may come later as a second opinion on borderline sensitivity (§4, approach B).

**Anti-goals (failure even if it works)**
- A sensitive or personal file appears in any suggestion, any "Clean" action or any total of things to free.
- A file is suggested only because it is old.
- A missing signal (Spotlight off, a file Spotlight never saw opened) is read as "unused".
- Suggestions the user can't understand ("score 0.83").
- Any of the user's file contents, names or patterns leave the Mac, or extracted text is stored on disk.
- Grain feels like it is "watching" the user: no surprise prompts, no background notifications about personal files.

## 3. Constraints

- Offline; no network at all (product principle).
- **Age alone is never a reason** (product spec §2.1). "Past its usual window" counts only when built from usage signals (§6.2). A file with no usage data at all is never suggested by this stage.
- Smart suggestions are always `review`, `comes_back = no`, never part of "Clean N safe items", and each file is ticked separately.
- Move to Trash only, with Undo; Grain never empties the Trash.
- No double counting: smart findings join the distinct-file totals (3a §3.7).
- Swift does what needs Apple frameworks (Spotlight queries, Vision, ImageIO, PDFKit). Rust combines signals and decides (product spec architecture). Existing patterns: `usage` already reads Spotlight through one small allowed-unsafe module.
- Excluded paths: the Photos library (product spec §8), other users' folders, `~/Library`, hidden folders, system volumes, iCloud placeholders that aren't downloaded (dataless files), anything protected or managed, **whole code projects** (any folder classify marks as a project: a git repo or a project marker), and **notes vaults** (a folder holding `.obsidian`, `.logseq` or similar). Editors and note apps don't record use in Spotlight, so their files would wrongly read as "never opened".
- **One rule per byte with 3a:** a file that a 3a rule already matches is not also a smart candidate; the 3a rule owns it (3a §3.3). Changes to 3a packs are in §6.7.
- **iCloud Drive:** for a file in an iCloud-synced folder (Desktop & Documents, iCloud Drive), the consequence line says "Moving it to the Trash removes it from your other devices too".
- Performance: Grain's scan of 2.66M nodes takes ~25 s; smart scoring over cached features must stay within the `suggestions()` budget (§9).

## 4. Approaches

| | Approach | Trade-off |
|---|---|---|
| **A (chosen)** | **Signals + learning in Grain's engine.** Swift gathers usage (one bulk Spotlight query), metadata and Vision results in the background, cached per file; Rust builds per-user baselines, judges sensitivity from features, and keeps local learned weights. | Most work. Fast over hundreds of thousands of files, deterministic, testable, explainable, runs on macOS 15+. |
| B | Apple's on-device foundation model reads each file and decides "sensitive?" / "still useful?". | Better on vague cases, but too slow for every file, non-deterministic, hard to explain, and only on Macs with Apple Intelligence. Kept as a possible later second opinion for borderline sensitivity. |
| C | Add usage matchers (`file_unused_days`, `sensitive`) to rule packs. | Quickest, but nothing adapts: fixed cut-offs, which is what the user doesn't want. Dropped. |

The user picked **A**.

## 5. Where it fits

- **3a** finishes as planned (rule packs, Suggestions, detail view, Junk files, System Data).
- **3b (this spec): Smart suggestions.** Not a new feature or screen: it makes the 3a Suggestions smarter. Smart groups are ordinary Suggestions rows, and the protected "Probably important to you" list is a quiet line at the end of Suggestions (§6.5, §11). Screenshots and AI images become smart groups here, not a fixed pack.
- **3c:** Duplicates and Settings › Categories (previously "3b").
- **Milestone 5** keeps Organize, `backup` / Time Machine exclusions and external disks; its relevance work moves here.

## 6. Design

### 6.1 Signals (Swift, `Relevance/` in the app; cached)

Collected for **user files** in scope (§3): the home folder minus `~/Library`, hidden folders, project dependency and build folders (3a already knows them), and the exclusions.

| Signal | Source |
|---|---|
| Last used, use count, **used dates** (the per-day history) | Spotlight `kMDItemLastUsedDate`, `kMDItemUseCount`, `kMDItemUsedDates` through one bulk `MDQuery` over the scope (not one call per file) |
| Date added, download source | `kMDItemDateAdded`, `kMDItemWhereFroms` |
| Spotlight off (fallback, 2026-11-14) | last opened: the file's `com.apple.lastuseddate#PS`; date added: its birth time (or its arrival in the folder, if later); no use count, no used dates (see below) |
| Kind | `kMDItemContentTypeTree`, plus `kMDItemIsScreenCapture` for screenshots and screen recordings |
| User intent | `kMDItemUserTags`; renamed from its default name (default patterns: `Screenshot …`, `Screen Recording …`, `IMG_####`, `ChatGPT Image …`, `DALL·E …`, `Gemini_Generated_Image_…`, the download URL's file name); **filed**: placed in a folder the user created. Not filing: the standard folders and their roots, the screenshot folder (from `com.apple.screencapture location`, `~/Documents` on this Mac), and the browsers' download folders, since files land there by themselves |
| AI-generated image | name patterns above, and image metadata from ImageIO: IPTC `DigitalSourceType` = `trainedAlgorithmicMedia` and C2PA manifests when present |
| Camera media | EXIF make/model for photos; QuickTime make/model for videos (taken by a camera or phone) |
| Text for sensitivity | Grain reads the text itself so it can check numbers: PDFKit for PDFs; `NSAttributedString` for `.rtf`, `.doc`, `.docx`, `.odt`; the first 1 MB of plain text, `.csv`, `.json`, `.md`; Vision text recognition for images and scanned PDFs. For formats Grain can't read (`.pages`, `.numbers`, `.key`, `.xlsx`…), Spotlight term predicates (`kMDItemTextContent`) give term hits only |
| Image content | Vision: document segmentation (is this a photo of a document or card?), face detection, text recognition, image classification |
| Archive contents | the file list of `.zip` archives (names only, read from the zip directory); other archive formats are unreadable |

- **Two passes, and only candidates are read.** Pass 1, for every file in scope: the Spotlight bulk query and cheap metadata (seconds). Rust builds baselines and picks **candidates**, files past their window (§6.2). Pass 2, **only for candidates**: text, archive listing and Vision, newest-first, at utility QoS, paused while on battery below 20 % and while a scan runs. Files that aren't candidates are never read, which keeps Vision work to a few thousand files, not every image on the Mac. Results stream in, and suggestions update as they arrive.
- **Feature store:** Rust owns it. Swift extracts and hands batches over FFI, and Rust persists them in one versioned file in Grain's support folder, keyed by `(dev, inode, mtime, size)`. It holds **features only** (dates, counts, flags, categories, pattern hits), never extracted text, and has file mode 0600. A changed file is re-read; a deleted file is dropped.
- **Spotlight off or the folder not indexed:** Suggestions says so in a quiet note, and how to turn Spotlight on. When the bulk query fails or finds nothing (indexing off), pass 1 **falls back** to what each in-scope file carries itself, without the index (user decision, 2026-11-14): its **last-opened date** (`com.apple.lastuseddate#PS`, the attribute Launch Services writes when a file is opened and Spotlight imports as `kMDItemLastUsedDate`) and its **creation (birth) time as date added** (the later of birth and the date it was added to its folder, so a file moved in counts from its arrival); the download source, screenshot flag and Finder tags from their `com.apple.metadata:` attributes; the kind from the extension. There is **no use count and no per-day history**. Records are marked as fallback and go through the same ingest. A file with neither date is unknown, never a candidate (anti-goal 3). Not `MDItemCopyAttribute`: with indexing off it reports a never-opened file's creation date as its last use (measured on this Mac). Folders Spotlight leaves out while it is on still get no usage.

### 6.2 Baselines: "your usual window" (Rust, `relevance::baseline`)

- Files are grouped by **kind group** (screenshots, screen recordings, AI images, camera photos, other images, videos, PDFs and documents, spreadsheets, presentations, archives, installers, audio, other) and by **folder** (the file's top-level folder under home, plus its own parent when that has enough files).
- From the user's own files with used dates, Grain learns each group's **reuse window**: how long after being added a file of that group is typically still being opened (the 90th percentile of "last use − date added" among files that were reopened at least once).
- A file is **past its window** when it hasn't been used for `max(2 × window, 14 days)` and is older than that since it was added.
- **Never opened** since it was added counts as past its window once `max(2 × window, 14 days)` has passed, but only with **proof that use is recorded there**. Proof: in the same folder and kind group, at least 5 other files have a used date later than this file's date-added. macOS can't say when indexing was on, so this proxy stands in for it (user decision, 2026-11-13). Without proof, a never-opened file is not a candidate.
- **Too little history** (fewer than 20 reopened files in a group; folder level falls back to kind level, then to all files): a conservative default window of 180 days, and confidence drops one level. **Exception (user decision D1, 2026-11-14):** a never-opened file with its 5-file proof from the **same kind and folder** stays **medium** on the 180-day window; without that proof it is not a candidate.
- **Kind groups that don't record use (user decision D1, 2026-11-14).** A kind group is suggested only once **at least 5 real opens of that kind are recorded** in scope (5 files with a recorded open; a last-opened stamp written when the file arrived is not an open). This replaces the earlier "10 % of the kind's files have a used date", which shut out exactly the people the feature is for (those who rarely reopen screenshots or AI images). Still usage-based: never age alone.
- **Confidence** (3a's three levels): **high** = used dates present, a baseline from 20+ files, and content read and judged not sensitive; **medium** = a fallback window, or never opened with proof; **low** = anything weaker, and **low is never suggested** by this stage.
- **Last-opened fallback (Spotlight off, §6.1):** the same rules, windows and proof, learned from the last-opened dates; but such evidence is **at most medium** (no per-day history), a last-opened date on a fallback window drops it to **low** (never suggested), the never-opened rule still needs its 5-file proof (and with it stays medium, D1), and dates before 2001, in the future, or a use before the file was added are missing as above. The detail shows "times opened" as unknown, and the evidence source is "Last-opened date".
- Reasons quote the baseline. A row's reason describes its whole group, never one file (final review I4): "You usually stop opening screenshots in Documents after 6 days. These 14 haven't been opened in that time." Each item's own words ("This one is 4 months old and was never reopened.") are in the detail.

### 6.3 Sensitivity (Rust decides from Swift features, `relevance::sensitive`)

**The rule:** a file judged `sensitive` or `maybe` is **protected**. It is never in Suggestions, Junk files, a Clean action or any reclaim total. It appears only in **"Probably important to you"** (the quiet line at the end of Suggestions), with the reason ("Looks like an identity document · text recognised on the Mac").

**Categories:** identity; financial (cards, bank, tax, invoices, payslips); medical; legal and contracts; education and work (CVs, results, transcripts, offer letters, certificates); credentials and secrets; private communication (chat and mail exports); personal photos.

**Signals and how they combine:**
- **Validated numbers** in the text: card numbers that pass Luhn, IBANs that pass mod-97, and national IDs with a check digit (e.g. India Aadhaar, Verhoeff), from a locale table. One validated hit → `sensitive`. **Format-only IDs** with no check digit (e.g. US SSN, UK NI, India PAN) count only next to a matching term ("SSN", "PAN", "income tax") → `sensitive`; a format match alone → `maybe`.
- **Validated numbers count only as whole, standalone numbers** (final review I1): a card, Aadhaar or IBAN grouped as it is written, with one separator, not part of a longer run, a decimal, a time, a date or a phone number, and not in a table of numbers.
- **Term lists** per category, **all shipped languages always** (starting with English and Hindi, in Latin and Devanagari script), since documents aren't always in the Mac's language. Matched as whole words. Terms from two or more categories, or one strong term (e.g. "passport number", "account statement", "curriculum vitae") → `sensitive`; one weak term → `maybe`. Words common in study material are left out or need their context ("identity", "signed", "token", "pin", "mnemonic"); "resume" and "CV" count only as a title or in the file name.
- **Long documents (user decision D2, 2026-11-14).** In a text of more than about 2,000 words, a **weak term counts only in a cluster** (another, different weak term of its category within 30 words) or in the file name, and a **strong term counts only in the title area** (the first 300 words) **or when repeated** (3 times or more). Validated numbers, format-only IDs beside their term, short documents, images and file names keep the strict rules above, so IDs, cards, statements, payslips and letters stay protected. This is the one change that loosens protection; the user chose it so long study material with a stray term can be suggested.
- **The label** is the category with the most evidence (most strong terms, then a validated number's, then a format-only ID's beside its term), never a fixed order: an income tax return beside a PAN is financial. When no category is clear (weak terms of two categories), the label is "Looks like it holds personal details".
- **Vision:** a **photo** (a camera photo, or a JPEG or HEIC image) of a document or card → `maybe`, labelled by its recognised text or else generically; with a validated number or strong term in its recognised text → `sensitive`. On a rendered PDF page, a screenshot or a slide, "a document" says nothing and only the text counts (final review I3). **An image with a person's face** → `maybe` (personal), unless it's a screenshot or an AI-generated image.
- **Scanned PDF pages** (final review C1): a PDF page with under 200 characters of text is read with Vision, up to 6 pages per file; a scanned page left unread makes the file `unknown` unless what was read protects it.
- **Archives:** a `.zip` whose file list contains sensitive names or data-file types → `sensitive`; an archive that can't be listed, or that holds documents, pictures or text-like files Grain didn't open → `unknown`. Only what the names say is kept, never the names (final review I9).
- **Data files by type and name:** private keys and certificates (`.pem`, `.key`, `.p12`, `.pfx`, `id_*`), password vaults and exports (`.kdbx`, `.1pux`, `.agilekeychain`, CSVs with `password` and `username` columns), wallet files, `.env` and config files with secret-looking keys, database and backup exports, chat exports → `sensitive`.
- **Personal media:** camera photos and camera videos (make/model in their metadata) are `maybe` by default, so smart suggestions never offer personal photos or videos. So are photos, videos and voice notes saved from messaging apps, which strip that metadata (WhatsApp, Signal and Telegram names, and Telegram's download folder; final review I6). Voice recordings (`.m4a` from Voice Memos or with no music tags) are `maybe` too. Exact duplicates are 3c's business.
- **User intent** (tagged, renamed, filed, or reopened 3+ times) → never suggested by this stage, whatever else is true. It is shown in "Probably important to you" only when also `maybe` or `sensitive`.
- **Unknown** (unreadable format, no text yet, no Vision result yet, archive not listable) → **not suggested**, for every kind. A Spotlight term check that finds nothing is not enough to call a document "not sensitive" when Grain couldn't read it. Absence of evidence never makes a file "not sensitive".
- **What can be suggested:** a candidate whose content was read and judged `no`. In practice: screenshots and screen recordings with no sensitive text, AI images, readable downloads with no sensitive content, music and other media without personal metadata, and listable archives with clean contents.
- **User override:** "Not sensitive" on a protected file moves it out of protection for that file (path + inode, stored with the other overrides). It is never applied to a folder or to similar files automatically.

### 6.4 Learning from decisions (Rust, `relevance::learn`)

- **Score** for each candidate that passed §6.2 and §6.3 = `base × multiplier`.
  - `base` comes from the evidence: past-window ratio (capped at 4), never opened (×1.2), size (log scale), and a default name (×1.1).
  - `multiplier` is learned per **(kind group, folder)** and starts at 1.0. These are Grain's own starting values; no labelled tuning is needed first.
- **Decisions move the multiplier:** trash ×1.1, Keep ×0.8, Not now ×0.94, Put back ×0.7 (it was a mistake). It stays between 0.25 and 2.0, and drifts 10 % a month back toward 1.0, so old choices fade.
- **Filtering:** a (kind group, folder) whose multiplier is below 0.5 is hidden; about three Keeps do that. It comes back if the multiplier drifts above 0.5 or the user trashes from that group elsewhere (Junk files, the map). Ranking among smart suggestions uses the score; against 3a rows, the 3a ranking rule applies (reclaimable bytes).
- Learning only **reorders and filters** candidates. It can't make anything `safe`, can't suggest a protected file, and can't suggest a file with no usage signals.
- Stored locally with the overrides; **Settings › Cleanup** gets "Learn from my choices" (on by default) and "Reset what Grain learned".

### 6.5 What the user sees

- **Suggestions:** smart groups appear as rows next to the 3a packs, for example "Screenshots you don't go back to", "Downloads you never opened", "AI images you made once", "Videos you haven't watched in a year", "Installers you already used". (The last two replace 3a packs; see §6.7.) Each row uses the 3a row (evidence line, confidence dots, `review` tag, size). A group appears only with at least one item and is ranked like any review suggestion.
- **Detail view (3a):** per file: name, path, last opened (or "never opened"), times opened, frees, Keep · Not now, and a Quick Look preview. The inspector's "Why Grain suggests this" quotes the baseline and evidence; "Stays" says "Anything you renamed, tagged, filed or keep opening, and anything that looks personal".
- **No new sidebar item or screen** (user, 2026-11-14): smart suggestions are part of Suggestions. Two extras live inside it:
  - **"Probably important to you"**: a quiet line at the end of the Suggestions list ("312 files kept out because they look personal ›", like 3a's admin-only note), which opens its own detail page in place, the way a suggestion row does.
  - **"How Grain decides"**: folded into the inspector's existing "How suggestions work" panel (your usual window, what counts as personal, learning from your choices; one short paragraph each).
  - "Probably important to you" lists only **candidates that were protected**: files Grain would otherwise have suggested. That keeps it bounded (camera photos that aren't candidates never enter it).
  - It's grouped by category with counts. Each category shows its first 50 files, and more page in on demand. Each file has its reason and "Not sensitive".
- No notifications or prompts about personal files.

### 6.7 Changes to 3a packs

The anti-goals apply to every suggestion, so 3a's packs follow them too:

- **`downloads.videos`** (age only) is removed; the smart group "Videos you haven't watched in a year" replaces it.
- **`installers.old`** (age only) becomes usage-based: an installer in Downloads that has been opened (it was used), or that was never opened with proof (§6.2). It shows as "Installers you already used". It stays `review`, `comes_back = no`.
- **Packs holding personal data are removed** (user's decision, 2026-11-13): `ios.device_backups` (iPhone/iPad backups) and `assistants.histories` (Claude / Codex / Gemini chat logs). Their folders become **protected** in `safety.rs` (`~/Library/Application Support/MobileSync/Backup`, `~/.claude/projects`, `~/.codex/sessions`, `~/.gemini/tmp`), so they're never offered anywhere: not in Suggestions, not in Junk files, not from the map's Move to Trash. This lands in 3a as a small follow-up task, not here.
- **The anti-goal property test covers 3a findings as well:** any 3a item that is a readable user file in scope goes through §6.3. A protected one is dropped from its finding and listed in "Probably important to you".

### 6.6 Privacy

- Nothing leaves the Mac. Extracted text is used in memory and dropped; the cache holds only features.
- The reasons shown name the category ("Looks like a bank statement"), never the matched number.
- The cache and learned weights are deleted with Grain's support folder, and "Reset what Grain learned" clears weights.

## 7. Engine and app shape (proposal; the plan refines it)

- **Swift:** `RelevanceCollector` (Spotlight bulk query, ImageIO, PDFKit, Vision, cache) feeding features to the engine through new FFI calls (`set_relevance_features(batch)`, streamed).
- **Rust:** `relevance` with `baseline`, `sensitive`, `learn`, and a `smart` producer that emits 3a-shaped `Finding`s and `Evidence`, so `suggest`, `totals`, overrides and the detail view work unchanged.
- **FFI:** `protected_files()` (the "Probably important to you" list), `mark_not_sensitive(key)`, `reset_learning()`, `set_learning(on)`; suggestions and detail gain the smart groups automatically.

## 8. Errors

| Case | Behaviour |
|---|---|
| Spotlight off / folder not indexed | Indexing off: the last-opened fallback (§6.1), suggestions at most medium; a quiet note in Suggestions explains how to turn Spotlight on. A folder left out while Spotlight is on: no smart suggestions there |
| Vision not finished | Documents and images not yet judged aren't suggested; a progress line says "Still reading N images" |
| Cache unreadable | Moved aside, rebuilt in the background; a one-time notice |
| File changed since judged | Re-read before it is shown; Move to Trash re-verifies (3a) |
| On battery below 20 % | Vision pauses; Spotlight-based suggestions still work |

## 9. Testing and acceptance

- **Anti-goal property test:** over a fixture home with synthetic sensitive files (fake IDs with valid checksums, card numbers, CVs, statements, `.env`, keys, a document photo, a camera photo with EXIF), **no** sensitive or `maybe` file ever appears in suggestions, Junk files or any total, whatever its usage and whatever the learned weights.
- **Age never suggests:** files with no usage signals never appear.
- **Baselines:** table tests for windows, fallbacks and the confidence drop.
- **Sensitivity:** validators (Luhn, mod-97, Verhoeff), term matching (whole words, languages), data-file types, Vision-result combinations, "Not sensitive" override.
- **Learning:** bounded weights; a run of Keeps removes a group from suggestions; Put back lowers it more than Keep; reset restores the start.
- **Privacy:** the cache file contains no extracted text (grep test on a fixture with a known phrase).
- **Perf:** with features cached, smart scoring adds ≤ 100 ms to `suggestions()` on the real snapshot; the first Spotlight bulk query over this Mac's home finishes within 30 s; Vision runs at utility QoS without slowing the map.
- **Real-disk acceptance (with the user's OK):** on this Mac, screenshots in `~/Documents` and AI images (about 2 GB on 2026-11-13) appear as smart groups with baseline reasons; a CV, a result and an ID scan, if present, appear only in "Probably important to you". This Mac has Spotlight indexing off on the Data volume, so the acceptance runs on the **last-opened fallback** (§6.1): the groups appear at medium confidence, never high, and the Spotlight note shows.
- **Fallback:** unit tests with injected sources (no real Spotlight); engine tests for the medium cap, the fallback-window drop and the proof; a read-only real-disk test (`GRAIN_REAL_DISK=1`) that the fallback finds last-opened dates in `~/Downloads`, and that a fallback pass over this Mac's scope (about 9.1k files) finishes in well under 30 s.

## 10. Open with the user

1. **Packs holding personal data:** decided 2026-11-13, **protect completely** (§6.7).
2. **Never-opened files:** decided 2026-11-13, **use the proof** (§6.2: at least 5 other files in the same folder and kind group opened after this one arrived).

## 11. Calls made in review (2026-11-13)

Only candidates are read in pass 2; whole projects and notes vaults are excluded; screenshot and download folders aren't "filing"; Grain reads text itself for PDF, Word-type and plain formats; unreadable means not suggested; faces, camera videos and voice recordings are personal; all term languages always; format-only IDs need a term; kind groups that don't record use are skipped; low confidence is never suggested; the learning numbers; Rust owns the feature store; "Probably important" is bounded and paged; iCloud consequence line; 3a's age-only packs replaced.

- **2026-11-14 (user): last-opened fallback when Spotlight indexing is off.** This Mac has indexing disabled on the Data volume, so the bulk query finds nothing. Rather than no smart suggestions, pass 1 reads each in-scope file's own last-opened date and its creation time as date added (§6.1); no use counts or per-day history, so confidence is capped at medium (§6.2); the never-opened proof still applies; acceptance on this Mac uses the fallback (§9).
- **2026-11-14 (user, D1): looser usage rules.** A kind group counts once at least 5 real opens of that kind are recorded (replacing the 10 % rule), and a never-opened file with its 5-file proof from the same kind and folder stays medium ("Fairly sure") on the 180-day default window (§6.2). Still usage-based, never age alone.
- **2026-11-14 (user, D2): smarter keywords in long documents.** In documents over about 2,000 words, weak terms count only in clusters or in the file name, and strong terms only in the title area or when repeated. Validated numbers, short documents, images and file names keep the strict rules (§6.3).
- **2026-11-14 (user): no "Files to review" screen.** Smart suggestions build on Suggestions; they are not a separate feature. The protected list is a quiet line at the end of Suggestions that opens in place; "How Grain decides" joins "How suggestions work". The plan's Task 12 changed to match.

## 12. Left to the builder

- The Vision request set and how its outputs map to "photo of a document".
- The exact term lists and locale ID table, starting from §6.3.
- The cache format and batching sizes.
- How folder grouping picks levels when folders are sparse.
- Quick Look integration details in the detail view.
