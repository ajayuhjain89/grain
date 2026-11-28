# Milestone 4 results: Live

Branch `m4-live` (from `main` at 44d710a). Built 2026-11-26 to 2026-11-28.
Design: `docs/superpowers/specs/2026-11-26-m4-live-design.md`.
Plan: `docs/superpowers/plans/2026-11-26-m4-live.md`.
Approved mockup: `docs/mockups/m4-live.html`.

## What 4 adds

- **Live updates.** Grain watches the disk with folder-level FSEvents while it runs.
  - Changes appear in the map, Suggestions, Junk and Duplicates without a rescan.
  - At launch it replays what changed since the saved snapshot. The sidebar shows "Catching up…", then "Watching".
  - Folders are re-listed one level at a time, so node ids stay stable. Large bursts are walked deeper.
  - The snapshot is saved at most every 10 minutes, and at sleep and quit. A `.rescan` marker keeps "Needs a rescan" across a relaunch.
- **History.** Grain keeps a local, append-only store: daily samples, per-minute and per-10-minute write buckets, and an event log.
  - Each record has a CRC, and the file is mode 0600. Nothing leaves the Mac.
  - An unreadable file is moved aside as `.bad` (up to 5 are kept) and never written over. The reset notice shows at the top of Growth.
- **Storage Health.**
  - Six checks against your own baseline: sudden jumps, caches that keep coming back, build artifacts, free space falling, low space and background writers. The baseline needs 14 days.
  - Findings have a small evidence chart and evidence rows. They can be dismissed, restored and resolved.
  - The forecast ("Full in about 4 months") comes from 60 days of history and adds back what Grain freed.
- **Growth.**
  - A chart of used space per day, with cleanup markers, over a week, a month, 3 months or a year.
  - "What grew" by app, folder or category, and "Since you last opened Grain".
- **Live activity.**
  - What is growing now, with rates, sparklines and "growing fast" and "Background" tags.
  - A timeline for the last hour, day or week, plus "Today by app".
  - Recent alerts. A fast-growth alert fires at 5 GB in 10 minutes by default.
- **Menu bar.**
  - A gauge icon that shows an amber dot when space is low or Storage Health finds something.
  - A popover with free space, this week, health, the notification card, the top suggestions, Open Grain, Settings and Quit.
  - Closing the window keeps Grain running in the menu bar. It can also launch at login.
- **Notifications.** Fast growth, low space, Storage Health, a weekly summary and new reclaimable space. Grain asks once, through a card, never at launch.
- **Settings.** General (menu bar, login), Scanning (keep up to date) and Notifications (limits, sensitivity, build threshold).
- **CLI:** `grain history`, `grain health` and `grain activity` (`--data-dir`, `--json`).

## Checks

- `make test`, `make lint`, `scripts/app-lint.sh` and `make perf` passed on f1e07ad.
  - Swift: 410 unit, 109 window render, 10 UI audit and 11 perf.
  - `apply_1000_folders_under_200_ms`: 36 ms.
- After the on-screen fixes (8879250, 156bc61, 0f665c0, 9cd8184), only the targeted tests ran: the Rust crates touched, the Swift unit and render tests, `make perf`, lint, app lint and `make app`. UIAuditTests and the full `make test` were not re-run.
- `scripts/ui-audit.sh`: 993 views, 0 issues.
  - It had stopped at "root block 5 of 5". The same failure happens at the branch base on this Mac, because two small Type blocks fold into "3 more" at 1000 pt.
  - The audit now skips block states that don't exist at that width (dc8c9a2).
- Final Opus review: 1 critical, 7 important and 6 minor findings, all fixed except minor 13 (see below) (ca47ef4). The re-review was clean. Its 3 leftover minor findings were fixed too (f1e07ad).

## On this Mac (release app, real disk, Grain's window only)

- **Catch-up:** a 3-day-old snapshot replayed in about 2 minutes, then showed "Watching".
- **New file:** a 300 MB write showed in Live activity 1.8 s after it finished. Deleting the folder showed after 2.7 s.
- **Fast-growth alert:** at 1 GB in 10 minutes, a 1.5 GB `dd` raised an alert in Recent alerts. The setting was reset to 5 GB afterwards.
- **Simulated 15 GB jump:** a temp data dir was seeded, never the real history. `grain health` and the app both show "Docker grew 16 GB…" with weekly bars, the usual-week line and the evidence.
- **Menu bar:**
  - The popover works.
  - Closing the window keeps Grain running with no Dock icon. Open Grain (by click) brings the window back.
  - Quit exits in 2 s and saves the snapshot and history.
  - The amber dot shows when Storage Health has a finding.
- **Found and fixed on screen:**
  - **F1:** the catch-up counted as growth and raised 7 false alerts.
  - **F2:** growth in a new folder was credited to the home folder, shown as the account name.
  - **F3:** the jump's "since" named the wrong day.
  - **F4:** the popover said "Grew this week −29 MB".
  - **F5:** idle CPU was 10–40 % with spikes over 100 %, from name-index and lens rebuilds on every batch.
  - **F6:** Open Grain didn't respond to AXPress.
- **After the fixes:** Open Grain works through Accessibility (AXPress). Catch-up from a recent snapshot took 15 s. Idle CPU is below.

## Idle CPU

- **Before the fixes, on this Mac** (which always has something writing to disk): 10–40 % with the window closed, with spikes over 100 %; about 60 % with the window open and the screen locked.
- **0f665c0:** with no window open, an apply doesn't warm the lens cache or rebuild the name index, and changes are applied at most once a minute. Headless: 15.7 s → 0.67 s of CPU per minute of batches.
- **9cd8184:** "viewing" means someone can see the window: not covered, screen unlocked, display awake, this user's session in front. While viewing, the name index rebuilds only when a search is used (at most every 10 s), the side panel refetches only what's on screen, and the map and list refresh at most every 5 s. Live activity stays at 1.5 s. Headless: about 35 % → 5.9 % of a core while viewing.
- **On screen after the fixes** (release app, 2.5 minutes each, sampled every 5 s):
  - window open and in front: mean **8.3 %**, max 20 %
  - window closed (menu bar only): mean **1.8 %**, max 14 %, 0.0 % most of the time
- **Trade-offs:** the map, list and side panel show live changes up to 5 s late, and search can trail by up to about 10 s while you keep typing.

## Not checked by hand

- The notification itself and the macOS permission prompt. They need the user to approve the prompt. Alerts are always kept in Recent alerts.
- Launch at login across a real login.
- Sleep and wake saves.

## Left for later

- **Final-review minor 13:** an APFS clone counts as growth, so a big clone can raise a false fast-growth alert. Fixing it needs an alert amount based on free space.
- **Parked from the tasks:**
  - Search shows new files late; it now rebuilds when a search is used.
  - A replaced volume isn't detected.
  - File › New Window is gone, because there is one main window.
  - Activity keys small apps by bundle id, while samples group them as "Other apps".
  - The CLI uses UTC.
