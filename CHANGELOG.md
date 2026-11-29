# Changelog

Notable changes to Grain are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [0.2.2] - 2026-11-29

A cleaner, quieter look, and fixes for things that felt broken.

### Fixed
- Quitting took 8 seconds or more, and Quit in the menu bar did nothing meanwhile. The window now closes at once and Grain is gone within about 2 seconds.
- Grain could sit at 100 to 300% CPU while something wrote lots of files, like a build. Live updates now wait longer after an expensive one.
- Storage Health said folders like Library, Documents and Downloads "keep coming back" after Grain cleaned a small file from them. It now only counts what was cleaned, and ignores amounts under 50 MB.
- The Growth chart could draw over the page, and its axis had no units.
- The "Cleaned" label on Storage Health's charts sat on the line.

### Changed
- The right panel on every page shows facts the page doesn't: what Grain checked, your average day and busiest day, how sure Grain is about its suggestions, how System Data adds up, what is still in the Trash, and more.
- One ring per page. The panel shows a thin bar and a plain list instead of a second ring.
- Plain figures beside the ring instead of pills, and quiet one-line notes instead of banners.
- Calmer icons: no sparkles, no glossy tiles. Rows without an app icon get one simple symbol.
- The sidebar no longer says "Watching" while all is well, and shows the forecast only once there is one.
- Settings explains what to do when macOS refuses Launch at login, with a button to open Login Items.

## [0.2.1] - 2026-11-28

### Changed
- Grain has an app icon: the site's ring mark on a sheet of paper. Before, macOS showed a blank placeholder.
- The disk image opens on the site's paper, with an arrow showing where to drag Grain.

## [0.2.0] - 2026-11-28

The first public release.

### The disk map
- A whole-disk scan (about 25 s for 2.3 million files), saved as a snapshot so later launches open instantly.
- Disk accounting matched against System Settings' own labels: the APFS container, its volumes, local snapshots, purgeable space and unattributed bytes.
- A zoomable treemap with Type, App and Age lenses, colour modes, filters, a list view, a file gallery, Quick Look and ⌘K search.
- An inspector for any file, folder, category or app.
- Move to Trash with Undo, and a cleanup history with Put Back.

### Free up space
- Suggestions: ranked, explained and with evidence and confidence, plus Keep and Not now. It learns what matters to you.
- Junk files from readable TOML rules, grouped by safety.
- Duplicates: identical files and folders, similar projects and APFS clones, always keeping one copy.
- The macOS and System Data screens, with an explanation and action for each item.
- Your own category rules.

### Over time
- Live updates through FSEvents: changes appear within seconds without a rescan. Grain catches up at launch on what changed while it was closed.
- A local, append-only disk history.
- Storage Health: six checks against your own baseline, with evidence charts.
- Growth, with a forecast, "What grew" and "Since you last opened Grain".
- Live activity: what's growing now, background writers, a timeline and fast-growth alerts.
- A menu bar extra with a popover, a launch-at-login option and opt-in notifications.

### Command line
- `grain` commands: `scan`, `accounting`, `categories`, `large`, `junk`, `dupes`, `suggestions`, `history`, `health`, `activity` and `bench`, each with `--json`.

[0.2.2]: https://github.com/ajayuhjain89/grain/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/ajayuhjain89/grain/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/ajayuhjain89/grain/releases/tag/v0.2.0
