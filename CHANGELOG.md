# Changelog

Notable changes to Grain are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions will follow [Semantic Versioning](https://semver.org/) once releases start.

## [Unreleased]

Grain hasn't had a release yet. This is what the `main` branch can do today.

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

[Unreleased]: https://github.com/ajayuhjain89/grain/commits/main
