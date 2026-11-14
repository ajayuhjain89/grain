# Milestone 3a results — System reclaim

Branch `m3-system-reclaim`, from `main` at 9775573 to cceaad4 (2026-11-14). All judgement calls are in [m3a-rulings.md](m3a-rulings.md).

## What 3a adds

- **Engine:** cleanup rules in packs, where a specific rule beats a broad one. It reads usage signals: Spotlight last-used dates and git activity. Suggestions are explained and ranked with a confidence, and Keep / Not now persist in `overrides.json`. Command rules (Docker, simctl) show the exact command, ask to confirm, can be stopped, and are logged to history.
- **Three numbers:** "You could free", the amount on disk with the part shared with other files, and the purgeable space macOS frees by itself. Purgeable space is never added to "You could free".
- **Screens:** Suggestions with an explainable detail view, Junk files, System Data, macOS, Settings › Cleanup, and command runs in Cleanup history.

## Suites

- `make lint && make test` exit 0 at cceaad4. That covers all Rust suites, 245 Swift tests run in parallel, 60 window renders, the UI audit and 11 perf tests.
- `scripts/ui-audit.sh` gave 690 views and 0 issues at d1b4141. States added after that are covered by `UIAuditTests`.
- `suggestions()` takes at most 274 ms (251 to 274 ms) on this Mac's snapshot of 2.82M nodes, against a 300 ms budget.

## Real disk (this Mac, read-only CLI, snapshot from 2026-11-08)

| | Before the fix pass | After |
|---|---|---|
| You could free | 50 GB | 45 GB |
| Claude | "Not opened in 570 months", Sure, 15 GB. Its 1980 build stamp was read as a last-used date. | `vm_bundles` is its own 12 GB row; the app row is gone because Claude is running |
| Running and menu-bar apps (Rectangle, Amphetamine, Spotify) | offered as unused | not offered |
| App caches | 5.1 GB, including macOS's own daemon caches | 4.0 GB, none of macOS's own caches |
| Leftovers of deleted apps | 1,140 items, including `.GlobalPreferences`, `loginwindow`, Find My and installed apps' group containers | 115 items (370 MB), all from apps that aren't installed |

Rules that find things on this Mac: the npm, pnpm, pip, uv, Cargo and Homebrew download caches, browser test binaries, Downloaded AI models (`~/.cache`), old Node versions (nvm, 417 MB), build output and dependencies in idle projects, old installers and videos in Downloads, and Slim GarageBand (its sound library needs an administrator). The Docker and simulator rules report why they're skipped: Docker isn't running and `simctl` is missing. Homebrew itself and `Docker.raw` never appear.

## Screen check (2026-11-13, driven through accessibility)

- **Suggestions:** real rows, each with an evidence line, confidence dots and a safety label. The header and the donut are shown.
- **Detail view:** App caches, unticked down to 1 of 277 items, freeing 8 KB. Move to Trash showed the confirm sheet; the file left `~/Library/Caches` and appeared in Cleanup history. Put back restored it, with the toast "Put back where it was".
- **System Data:** 85 GB, the same as the sidebar. Each of its 22 items has an explanation, a path and an action.
- **Not tried by hand:** Keep then un-keep, VoiceOver, Stop with the real Docker or `xcrun`, and the donut's look after the fix pass. Tests cover these.
- **Found during the check and fixed:**
  - Sidebar rows had no accessibility name and did nothing when pressed.
  - Pressing a row through accessibility opened its Move to Trash sheet.
  - ⌘⌫ did nothing in the detail view.
  - Tick boxes had no names, and there was no tick-all.
  - The Evidence column broke words in the middle.

## Final review

An opus reviewer found 2 Critical, 10 Important and 14 Minor issues. Both Critical issues, all 10 Important ones and most Minor ones were fixed in two passes: fb74a58..2674a99 (core and FFI) and 2674a99..cceaad4 (app).

## Open findings

- **Minor review items:** M10, M11, M12 and M14. M14: the CLI's total still includes bytes that need an administrator.
- **Junk rule tick boxes:** no "some ticked" state.
- **Reloads on app launch:** Suggestions reloads on every app launch or quit, with no debounce.
- **History Put back:** the accessibility fix for older entries isn't proven by a test.
- **Docker freed bytes:** they use Docker's own image sizes, which may overstate what the disk gets back.
- **Speed margin:** about 26 ms under the budget.
- **Slowing window suite:** the window render suite slows as it runs. One toast test was made robust, but the cause wasn't found.
