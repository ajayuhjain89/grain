# Milestone 4 — Live: Design

- **Date:** 2026-11-26
- **Branch:** `m4-live`, cut from `main` at 44d710a (which already includes `suggestions-refined`). The finished branch merges into `main`.
- **Parent spec:** `docs/superpowers/specs/2026-10-30-grain-storage-manager-design.md` §2.1 (`activity`, `health`, History), §7 milestone 4. UI plan: `docs/design/2026-10-30-grain-ui-design-plan.md` §18 Timeline, §19 Settings, §20 Menu bar, §31 Live activity, §32 right panel, §33 Storage Health.

## 1. Intent

Until now Grain is a snapshot: you scan, you look, you clean, and the picture goes stale. Milestone 4 makes Grain watch the disk.
The map stays current without rescans, Grain remembers how the disk changed over time, and it tells you, calmly and with
evidence, when something unusual happens ("Docker grew 15 GB since Tuesday; it usually grows about 1 GB a week") and when the
disk will fill. The user asked for everything in the milestone as planned, plus the obvious features in between, **without the
admin helper**.

**Success:** a new file appears in the map within seconds without a rescan; a fast-growing folder raises an alert that names its
owning app; Storage Health explains a simulated sudden jump (a fixture app writing 15 GB) against its baseline; all of it checked
on this Mac.

## 2. Goals, non-goals, anti-goals

**Goals**
1. Live updates from the FSEvents stream, including catching up at launch on what changed while Grain was closed.
2. A local history of the disk (daily per-folder and per-owner sizes, free space, minute-level write rates).
3. Growth screen (used space over time, "What grew").
4. Live activity screen (writes by app and by folder, fastest-growing folders, background writers) and fast-growth alerts.
5. Storage Health screen (baselines, explained findings, dismissable) — the milestone's headline.
6. The forecast ("Full in about N months"), on Health and in the sidebar.
7. Menu bar extra; Grain keeps running in the menu bar when its window closes; optional launch at login.
8. Notifications (macOS user notifications) for alerts, low space, important Health findings, an optional weekly summary.
9. Obvious features in between: "Since you last opened Grain" on Growth, Settings for all of the above (General, Scanning,
   new Notifications tab, Health thresholds), recent-alerts list, CLI commands to inspect history and health, a "Live" status in
   the toolbar/sidebar (watching / catching up / paused / needs a rescan).

**Non-goals**
- The admin helper (`SMAppService` daemon), and with it deleting local snapshots, `/Library` caches and other accounts. Those
  stay "Needs an administrator" as today.
- Per-process write attribution (Endpoint Security, `fs_usage`). Attribution is by folder and owner, and the UI says so.
- A separate background agent process (approach B, rejected).
- Watching external or network disks (milestone 5 brings external disks).
- App Intents, Shortcuts, scheduled cleanups (milestone 6).
- Backfilling history from before milestone 4 is installed. History starts on first launch of this version.

**Anti-goals** (a failure even if it technically works)
- Nagging: repeated or noisy alerts, notifications for normal behaviour, a badge or number in the menu bar.
- Alarmism or false findings: a finding that's wrong, or that claims a baseline Grain doesn't have yet.
- Measurable battery or CPU cost at idle (parent spec §5: "not measurable in Activity Monitor at idle").
- A map that jitters: blocks re-laying out every second while something writes.
- Breaking the existing trust rules: nothing in Live ever removes anything on its own; every action still goes through the
  existing confirmation, Trash, Undo and Cleanup history.
- Anything leaving the Mac. All history is local.

## 3. Constraints

- Rust core + SwiftUI app, SwiftPM and build script, no Xcode; signed with the self-signed "Grain Development" certificate,
  ad-hoc as fallback. `SMAppService.mainApp` (launch at login) and `UNUserNotificationCenter` work for a self-signed app bundle;
  if notifications are refused for an ad-hoc build, the in-app alert list still works and the UI says notifications are off.
- Split as in 3b: **Swift collects** (the FSEvents stream, frontmost app, notifications, menu bar), **Rust decides** (index
  updates, history, activity, baselines, findings, forecast). All logic that can be tested without a GUI lives in Rust.
- The index is an arena; `detach`, `replace_children` and `attach_children` already exist and never move nodes. Removed nodes
  stay in the arena until the next compaction.
- The snapshot already stores the FSEvents id from just before its scan (`core/src/index/fsevents.rs`, `store::save_snapshot`).
- A saved snapshot's root `st_dev` is re-read on load (a956a03); live updates must keep doing that.
- Memory target stays ≈ 500 MB at 5M nodes + search index; history adds at most a few MB in memory.
- Sensitive and personal files: Live never reads file contents. It records folder sizes and names only, and the Growth/
  activity lists show folders, not individual personal files, below the "Probably important to you" protection (protected
  folders are shown by their folder, never their file names).
- Grain's own writes (snapshot saves, history, logs under its Application Support and caches) are excluded from activity and
  growth so Grain never reports itself.

## 4. Approaches (the user picked A)

- **A. Grain watches while it's running and stays in the menu bar (picked).** The app runs an FSEvents stream and hands changed
  folders to the engine about once a second; the engine re-reads only those folders. Closing the window leaves Grain in the menu
  bar; launch at login is optional. History, activity, health and the forecast come from one process. On launch it replays
  events since the snapshot's id. One process, no special signing.
- **B. A separate always-on background watcher** writing history for the app to read. Catches changes even after quitting,
  but a second program to install and keep in sync, with the admin helper's signing problems. Rejected: the menu bar covers it.
- **C. No live stream; catch up at launch and on a timer.** Simpler, but new files would not appear "within seconds" and alerts
  would come late. Rejected: misses the point of Live.

## 5. Design

### 5.1 Live updates (core `live` module; Swift `FSEventWatcher`)

- **Stream:** Swift creates one `FSEventStream` on the scanned volume root, folder-level events (no per-file flag), latency
  1 s, `kFSEventStreamCreateFlagWatchRoot`, `NoDefer` off, on a utility-QoS dispatch queue. It batches event paths and flags
  and passes them to Rust (`apply_changes(events, last_event_id)`).
- **Applying:** for each changed folder Rust lists its entries (one `getattrlistbulk` pass, as the scanner does), adds new
  entries, detaches gone ones and updates changed sizes and dates; a new subfolder is scanned in full with the existing walker
  and attached. `MustScanSubDirs` or a dropped-events flag rescans that folder's subtree with `replace_children`. Paths are
  coalesced (a parent covers its children) and folders outside the index or in excluded folders are ignored. Classification,
  owners, safety and the search index are updated for touched nodes only.
- **Size deltas** from each application feed the activity module (§5.3). Folder-level events carry no byte counts, so "writes"
  in Grain means **net growth of a folder**, and the UI says "grew", not "wrote".
- **UI refresh:** the app is notified at most once per 1.5 s with a change stamp (like `suggestions_stamp`). The map, list,
  sidebar numbers and reclaim pages reload from the stamp. The map re-lays out only when a visible block's size changed by more
  than ~1 % or a block appeared/disappeared, with the existing FLIP motion; otherwise numbers update in place. Suggestions,
  Junk and Duplicates recompute lazily when their page is visible or opened.
- **Catch-up at launch:** after loading the snapshot, Grain starts the stream with `sinceWhen` = the snapshot's id and applies
  the replayed history before switching to live. Sidebar status shows "Catching up…". If the journal can't cover the gap
  (`HistoryDone` without coverage, `EventIdsWrapped`, `RootChanged`, the volume was renumbered or replaced), Grain says
  "Changes while Grain was closed couldn't be read. Scan again for an exact picture." and offers Scan again (it never starts a
  full scan by itself).
- **Saving:** the snapshot is re-saved with the latest applied event id at most every 10 minutes when something changed, on
  quit, and before sleep. A save writes only live nodes and never changes the in-memory arena, so it can't disturb what's on
  screen (selection, open detail, zoom path, sheets keep their `NodeRef`s). *(Builder-check call.)*
- **Compaction** of the in-memory arena (dropping removed nodes, which bumps the index generation) happens only when nothing
  holds refs: at load, and while Grain runs with no window open (menu bar only). That bounds arena growth for a Grain that
  stays running for weeks without ever resetting what the user is looking at.
- **States** (shown as a small line in the sidebar under the disk card, and in the menu bar popover): Watching · Catching up ·
  Paused (setting off, or on battery under 10 % — builder may refine) · Needs a rescan.
- **Setting:** Settings › Scanning › "Keep up to date in the background" (on by default). Off → no stream; Grain behaves as in
  milestone 3.
- **Sleep/wake:** the stream survives sleep; on wake Grain checks the event id continuity and treats a gap like catch-up.
- **Targets:** a new file at a visible level is on screen ≤ 3 s after it's written; a burst of 1,000 changed folders is applied
  in < 200 ms of engine time; idle CPU not measurable.

### 5.2 History (core `history` module)

- **What's recorded** (local, in Grain's Application Support, one file per volume):
  - **Daily samples** (one per calendar day, the last of the day wins): used and free space (from accounting), purgeable, the
    total per category, per owner (app), and per folder for the ~5,000 biggest folders (parent spec §2.1 History), plus the
    bytes Grain freed that day (from Cleanup history).
  - **Write buckets:** net growth per attribution folder (§5.3) per minute for the last 24 h, per 10 minutes for 30 days.
  - **Alerts and findings log:** every alert and finding raised, dismissed or resolved, for 1 year.
- **When:** at the end of every scan, once a day from the live index (and at launch if today has no sample), and on quit.
- **Writing:** append-only records with a versioned header, flushed about once a minute (write buckets) and at each sample, so
  the CLI can read the running app's last hour safely and a crash loses at most a minute. Old records are pruned by an atomic
  rewrite (write to a temp file, rename) at launch. *(Builder-check call.)*
- **With live updates off,** daily samples still come from scans and from the catch-up at launch; Growth, Health and the forecast
  keep working on those, and Live activity says "Live updates are off". Gaps are shown as gaps, not interpolated.
  *(Builder-check call.)*
- **Retention:** daily samples 2 years (folders beyond the top 5,000 of any day are dropped for that day); size cap ~20 MB a
  year. Format is the builder's call (a compact versioned binary or JSON lines, like the snapshot's versioning).
- **Honest start:** every screen that needs history says when recording began ("Grain started recording on 26 Nov") and what
  it can't say yet. No baseline is invented.
- **Seed:** the first sample is taken from the existing snapshot at first launch of this version, so day 0 exists.

### 5.3 Activity and alerts (core `activity` module)

- **Attribution folder:** each change rolls up to an attribution folder — the owner's data folder when the path resolves to an
  owner (same owner resolution as the App lens, bundle-id matching: "Docker's data"), otherwise the nearest folder at depth ≤ 4
  under the home folder or volume root that's in the top-folder list. Labelled "by folder" in the UI.
- **Rates:** per attribution folder: last 10 minutes, last hour, today; per-minute sparkline buckets.
- **Fast-growth alert:** a folder growing more than **5 GB in 10 minutes** (adjustable in Settings) raises an alert naming the
  owning app or folder: "Docker's data grew 6.2 GB in the last 10 minutes." At most one alert per folder per hour; a still-
  growing folder updates the same alert instead of raising new ones.
- **Background writers:** Swift samples the frontmost app and the apps with windows (NSWorkspace) once a minute and passes them
  in. An owner whose folders grow while its app isn't frontmost (or isn't running a window) is a background writer. Each
  10-minute bucket records, per owner, whether its app was in the background. The background baseline is the median hourly
  background growth over the recorded background hours of the last 30 days (at least 24 such hours, else no flag). It's flagged
  "growing unusually" when an hour's background growth is more than 3× that baseline and over 500 MB. *(Builder-check call.)*
- **Shrinks** (negative growth) are shown too ("−2.1 GB"), never as alerts.

### 5.4 Growth screen (Over time › Growth)

- **Hero:** used space now and the change over the selected range ("+12 GB in 30 days"), with a range selector: Week, Month,
  3 months, Year (limited to what's recorded; longer ranges greyed until history exists).
- **Chart:** used space over time, one point per day, with markers on days Grain freed space (tooltip: "Freed 4 GB with
  Grain"). Free space as a second line, or an area under the capacity line (builder's call within the mockup).
- **What grew:** a list of the biggest changes over the range, toggled **By app** / **By folder** / **By category**, with
  +/− bars, the start and end size, and a chevron; click flies to it in the map. Shrinks are listed after growth.
- **Since you last opened Grain:** when the app opens after being closed or the window reopens after > 12 h, a one-line card at
  the top: "Since Monday: +3.2 GB, mostly Xcode (+2.1 GB)". Dismissable.
- **Inspector:** a ring of growth by category over the range (rings, not stacked bars), the biggest grower, and "Recording since".
- **Not enough history:** with less than 2 daily samples, the screen shows the since-last-scan comparison (snapshot vs now)
  and one sentence: "Grain will chart your disk as it records it."

### 5.5 Storage Health (Over time › Storage Health, the first item)

- **Baselines** (Rust): for each owner and each of the top folders, the typical weekly growth = the median of its weekly growth
  over the recorded weeks (excluding weeks with a Grain cleanup of that folder), with a spread (median absolute deviation).
  A baseline needs at least **14 days** of samples; before that, findings use absolute thresholds and say so ("No baseline yet").
- **Findings**, each with a plain title, one-sentence explanation, evidence (numbers, dates, baseline), and a suggested action:
  1. **Sudden jump:** growth over the last 24 h or 7 days greater than baseline + max(4 × spread, 2 GB) and over 5 GB (absolute
     rule without baseline: over 10 GB in a day). "Docker grew 15 GB since Tuesday, mostly images. It usually grows about
     1 GB a week." Action: open its suggestion or Junk rule if one matches, else Show in map.
  2. **Cache that keeps coming back:** a folder Grain cleaned (Cleanup history) that regrew to more than 50 % of what was
     freed within 14 days. Action: explain that the app recreates it; offer Show in map (and, in milestone 5+, Time Machine).
  3. **Build artifacts piling up:** build output and dependency folders (existing Junk/Suggestions categories) grew by more than
     10 GB in 30 days. Action: open the matching Suggestions/Junk group.
  4. **Free space falling faster than usual:** the 7-day free-space slope is more than 2× the 90-day slope and losing more than
     1 GB a day. Feeds the forecast.
  5. **Low space:** free space below 10 % (Settings). Action: open Suggestions.
  6. **Background writer:** from §5.3, summarised over the day.
- **Status:** a calm line at the top: "Storage is behaving normally" or "2 things look unusual", with the forecast beneath.
- **Dismiss:** each finding can be dismissed; it stays dismissed until its numbers get meaningfully worse (e.g. another 50 % on
  the jump). Dismissed findings are listed under "Dismissed" and can be restored. Thresholds are adjustable in Settings.
- **Resolved findings** (the folder shrank back, space recovered) move to "Recently resolved" for 7 days, then disappear.
- **Inspector:** a ring of where the last 30 days' growth went, the forecast detail, and "How Storage Health works" collapsed.
- **Evidence never overstated:** each finding names its source (recorded daily sizes, live growth, cleanup history) and its
  window; a finding without a baseline says so.

### 5.6 Forecast

- Theil–Sen slope of daily used space over the last 60 days (at least 14 days required), with the bytes freed by Grain added
  back so cleanups don't fake a falling trend, then the time until free space reaches 0 (ignoring purgeable).
- Shown as "Full in about 4 months" (rounded: days under 3 weeks, weeks under 3 months, then months; over 2 years → "Not filling
  up soon"). Negative or flat slope → "Not filling up". Under 14 days → "Forecast after 2 weeks of recording".
- **Sidebar:** the forecast card sits above the footer (parent spec §2.3) and links to Storage Health (decided here).

### 5.7 Menu bar extra and app lifecycle

- **Icon:** a tiny fill gauge (SF Symbol-style template image); an amber dot when free space is low or Health has an unusual
  finding. No numbers or badges.
- **Popover (320 pt):** disk ring and free space; Live status line; "Grew this week" with the top grower; Health status line;
  the top 3 suggestions, safe ones with a Clean button (through the existing confirmation sheet, opened in the main window),
  review ones with Review (opens Grain on the detail); Open Grain; Settings; Quit Grain.
- **Lifecycle:** with "Show in menu bar" on (default), closing the last window keeps Grain running (and watching); Dock icon is
  hidden while no window is open (`NSApp.setActivationPolicy(.accessory)`), shown again when a window opens. With it off,
  closing the window quits as today.
- **Launch at login:** Settings › General, off by default, `SMAppService.mainApp`. At login Grain starts in the menu bar
  without a window.

### 5.8 Notifications

- `UNUserNotificationCenter`. Permission is never asked at a surprising moment. On the first launch of this version, after the
  catch-up, Grain shows a one-time card on Storage Health (and a line in the menu bar popover): "Get a heads-up when space runs
  low or something grows fast" with **Turn on** (asks macOS for permission) and **Not now**. Turning on any kind in Settings also
  asks. Until permission is given, the kinds that are on by default show "Needs permission" in Settings, and alerts still land in
  the in-app list. *(Builder-check call.)* On-screen checks grant permission once through the card.
- **Kinds** (Settings › Notifications):
  - Fast-growth alert (on once permission is given).
  - Free space below 10 % (on).
  - Storage Health finds something unusual (on; only findings 1, 2, 4 and 6, at most once a day).
  - Weekly summary (off): "This week: +4 GB, mostly Photos. Full in about 5 months."
  - A scan or catch-up finds more than 20 GB of new reclaimable space (off).
- Clicking a notification opens Grain on the relevant screen (Live activity, Storage Health, Suggestions, Growth).
- Every alert is also kept in-app ("Recent alerts" on Live activity) whether or not notifications are allowed.
- Quiet rules: at most one per kind per hour (alerts) or day (health); none while a full scan is running; the system's Focus
  modes are respected by macOS.

### 5.9 Live activity screen (Over time › Live activity)

- Folders growing right now: name (owner or folder, labelled by folder), 10-minute total, a sparkline, and a rate, refreshed
  every 1.5 s without blinking (numbers and sparklines change only); "growing fast" tag on folders over the alert rate's half.
- Toggle **By app** / **By folder**; "Background" tag on background writers.
- **Timeline:** a column chart of growth per minute (last hour) or per 10 minutes (last day), stacked by the top 5 owners plus
  "Everything else". Range: Hour / Day / Week (week from 10-minute buckets).
- **Recent alerts** list (last 30 days) with time, folder, amount; click flies to the folder.
- Click a row → fly to it in the map.
- **Inspector:** a ring of today's growth by owner, total today, and "How attribution works" (by folder, not by process).
- **Quiet state:** "Nothing is growing right now." with today's total.

### 5.10 Settings changes

- **General:** Show in menu bar (on), Launch at login (off).
- **Scanning:** Keep up to date in the background (on).
- **Notifications** (new tab): the five kinds above, the fast-growth amount and window (5 GB / 10 min), the low-space level
  (10 %).
- **Storage Health thresholds:** in the Notifications tab under "Storage Health": jump sensitivity (Low / Normal / High,
  mapping to the multiplier) and the build-artifact amount. Reset to defaults.

### 5.11 Sidebar

- Over time: **Storage Health**, **Growth**, **Live activity**, Cleanup history (in that order).
- Forecast card above the footer; Live status line under the disk card.
- Health's row shows a small amber count only when there are unusual findings (no count when normal).

### 5.12 CLI

- `grain history [--days N]` prints daily samples; `grain health` prints findings with evidence and the forecast;
  `grain activity` prints the last hour's growth. They read the same history file, so checks run without the GUI.

### 5.13 FFI (sketch)

```
apply_changes(events: Vec<FsChange>, last_event_id: u64) -> ChangeSummary
live_status() -> LiveStatus
record_sample(reason)            // scan end, daily, quit
growth(range: GrowthRange, by: GrowthBy) -> Growth
live_activity(by: ActivityBy, range: ActivityRange) -> Activity
set_frontmost(apps: Vec<String>, with_windows: Vec<String>)
health() -> Health                // status, findings, forecast
dismiss_finding(id) / restore_finding(id)
recent_alerts() -> Vec<Alert>
pending_notifications() -> Vec<NotificationRequest>   // Rust decides what to notify; Swift delivers
```

## 6. Visual design

The screens (Storage Health, Growth, Live activity, the menu bar popover, the forecast card, the Notifications tab) are
designed first in an HTML mockup in the polished reclaim style (`docs/mockups/reclaim-polished.html`: hero ring, groups above
wells, real icons, rings in the inspector), light and dark, and the user approves it before those screens are built. The engine
work (§5.1–5.3, 5.5, 5.6) doesn't wait for the mockup.

## 7. Testing and checks

- **Rust:** fixture tests for `apply_changes` (create, delete, rename within and across folders, new subtree, MustScanSubDirs,
  excluded folders, Grain's own folder ignored), compaction on save, history retention and the size cap, baselines and every
  finding on synthetic history (including "no baseline yet"), the forecast (with cleanups added back), alert rate limits.
- **Done-when fixtures** (parent spec): a file written into a watched temp volume shows in the index within 3 s; a fixture
  "app" folder writing 6 GB within 10 minutes raises an alert naming its owner; 15 GB written against a 1 GB/week baseline
  produces the sudden-jump finding with that evidence.
- **Swift:** render tests for the new screens in both themes; UI audit (0 issues); app lint.
- **On this Mac** (with the user's OK, user off the Mac): a new file appears without a rescan; a ~6 GB fixture write in a
  temp folder raises the alert and a notification, then is removed; Health with the simulated jump (using a test history
  file, not the real one); the menu bar popover; closing the window keeps Grain in the menu bar; idle CPU in Activity Monitor.

## 8. Left to the builder

- History file format and exact retention mechanics within the ~20 MB/year cap.
- The exact refresh/re-layout thresholds within §5.1's bounds.
- Battery-saving pause rules beyond the setting.
- Chart details within the approved mockup.
- Task breakdown and order (suggested: live updates → history → activity/alerts → health/forecast → mockup → screens → menu
  bar/lifecycle → notifications → settings → checks).
