# Rule packs

Each `*.toml` file here is one built-in pack, embedded into Grain at build time. User packs with the same format go in `~/Library/Application Support/Grain/rules/*.toml`. A file names its pack once at the top (`pack = "Xcode"`) and lists rules as `[[rule]]` tables. A rule or file that fails a check is skipped and listed in Settings › Cleanup with its file, line and reason; built-in rules always load, and a broken built-in pack fails `make test`.

```toml
pack = "Xcode"

[[rule]]
id = "xcode.derived_data"
title = "Xcode DerivedData"
safety = "safe"
explanation = "Build products and indexes Xcode makes for each project."
consequence = "The next build of each project takes longer while Xcode rebuilds them."
comes_back = "automatically"
evidence = ["rule"]
stays = "Xcode, your projects and their source code"
action = "trash"
match = { path_glob = "~/Library/Developer/Xcode/DerivedData/*" }
```

## Fields

**`pack`** (top level, required): the pack's name as the app shows it. Every rule in the file belongs to this pack. No other top-level keys are allowed.

**`id`** (required): a unique id such as `xcode.derived_data`, used for turning the rule off and in suggestion ids. When two rules share an id, the first one loaded wins: built-in packs load before user packs, so a user rule can never replace a built-in one, and the duplicate is reported.

**`title`** (required): the short name shown in Suggestions and Junk files.

**`safety`** (required): `"safe"` or `"review"`. `safe` means the content comes back by itself with no loss; anything that costs effort, bandwidth or time to get back is `review`. A `safe` rule must have `comes_back = "automatically"` and may not use `older_than_days` or `unused_days`: age never makes anything safe, and this is checked when the pack loads.

**`explanation`** (required): one sentence on what the matched content is.

**`consequence`** (required): one sentence on what happens if it is removed.

**`comes_back`** (required): `"automatically"` (regenerated with no loss), `{ by_command = "npm install" }` (comes back when the user runs that command), or `"no"` (gone for good).

**`evidence`** (required, at least one): the signals the rule reads, from `"rule"` (the match itself), `"spotlight"` (last-used date), `"git"` (project activity), `"tool"` (an external tool such as `docker` or `xcrun`) and `"mtime"` (modification time). Every signal except `mtime` counts as reliable; confidence comes from how many reliable signals agree.

**`stays`** (required on built-in rules, optional on user rules): one sentence on what the rule never touches, shown in the detail and the confirmation so a title is never read as removing the tool itself: "Homebrew and the packages you installed with it" for the Homebrew download cache. Titles name what is removed ("Homebrew download cache"), never only the tool. `tests/rule_packs.rs` fails when a built-in rule has none; when given, it must be a non-empty string.

**`action`** (required): `"trash"` (move to the Trash, with Undo) or `{ command = "xcrun", args = ["simctl", "delete", "unavailable"] }` (run that tool with those arguments, passed as an array and never through a shell). Grain lists a command rule's items by asking its tool (`docker image ls`, `docker system df`, `xcrun simctl list`, 10 s at most); it can do that only for the built-in command rules, so a user command rule is listed in Settings › Cleanup as skipped.

**`match`** (required on trash rules, at least one matcher; a command rule may leave it out, since its items come from its tool): a table of matchers; the rule matches a node when all of them match. Unknown matchers are an error.

- **`path_glob`**: a glob on the full path, with `~` for the home folder, e.g. `"~/Library/Caches/*"`, or a list of globs, any one of which may match (`["~/Library/Caches/ms-playwright", "~/.cache/puppeteer"]`). Start each glob from a literal folder (`~/…`, `/Library/…`) or end it in a literal name or `*.ext`: a glob with neither, such as `/**/foo*`, is checked on every node of the disk and costs seconds per pass.
- **`dir_name`**: a name or list of names the node must have, e.g. `["node_modules", ".venv"]`.
- **`file_ext`**: an extension or list of extensions without the dot, e.g. `["dmg", "pkg"]`.
- **`inside_project`** (`true`): the node is inside a project folder (one with a marker such as `package.json` or `Cargo.toml`).
- **`older_than_days`** (days above 0): not modified for that many days. Not allowed on a `safe` rule.
- **`unused_days`** (days above 0): makes the rule an **app rule**: it lists each installed app (a bundle in an Applications folder) not opened, by Spotlight's last-used date, for that many days, with every data folder the App lens gives it, one finding per app. An app Spotlight has no date for is listed with "unknown" evidence, which is never more than low confidence. It can't be combined with other matchers, and it isn't allowed on a `safe` rule.
- **`project_untouched_days`** (days above 0): the enclosing project's git was untouched for that many days. It picks which projects to look in, not which files are safe, so it is allowed on a `safe` rule whose content comes back automatically.
- **`app_not_installed`** (`true`): the content belongs to an app that is no longer installed: a direct child of an app data folder (`~/Library/Containers`, `Preferences`, `Application Support`…) named by a bundle id (`com.example.app`, after a team id or `group.` prefix) that is neither an installed app's id or name nor of an installed app's vendor (`us.zoom.*` while zoom.us is installed). Plain names (`Caches`, `iCloud`), dotfiles, macOS's and Apple's own data (`com.apple.*`, `systemgroup.*`, `is.workflow.*`) and names with a sign-in word (`auth`, `token`…) never match: when unsure, Grain doesn't offer it.
- **`in_downloads`** (`true`): the node is in the Downloads folder.
- **`not_macos`** (`true`): the node's name isn't macOS's or an Apple app's own: no `com.apple.*`, no framework cache (`CloudKit`, `PassKit`), no daemon's or agent's folder (`cloudd`, `familycircled`, `icloudmailagent`). Their owners always run, so these are left out entirely.
- **`project_part`** (`"dependencies"` or `"build_output"`): the folder classify gives that part of a project, a folder named in its lists directly in a project root (`node_modules`, `.venv`, `Pods`, `vendor`; `target`, `build`, `dist`, `.next`…), so `src/build` in a project never matches. A project root is a folder with a marker (`.git`, `package.json`, `Cargo.toml`, `Podfile`, `*.xcodeproj`…).
- **`smart`** (built-in packs only): a smart suggestion group, one of `"screenshots"`, `"downloads_unopened"`, `"ai_images"`, `"videos_unwatched"` or `"installers_used"` (`smart.toml`). Grain picks the files in code, from the user's own usage: files past their usual window (Spotlight's used dates against how long this person keeps going back to that kind of file in that folder), read on the Mac and judged not sensitive or personal, never because of age alone. A smart rule must be `safety = "review"`, `comes_back = "no"` and `action = "trash"`, `smart` must be its only matcher, and a user pack that uses it is reported and skipped. Rule evaluation never matches it, and a file a 3a rule already matches is never also a smart item.
- **`toolchain_not_default`** (`"nvm"`, `"rustup"` or `"pyenv"`): a version folder of that tool (`~/.nvm/versions/node/*`, `~/.rustup/toolchains/*`, `~/.pyenv/versions/*`) that isn't the tool's default, read from `~/.nvm/alias/default`, `~/.rustup/settings.toml` or `~/.pyenv/version`. When the default can't be read, nothing matches.

When two rules match the same node, or one matches a folder and another something inside it, the more specific rule takes its node: the one with more literal components (no `*`, `?`, `[` or `{`) in the `path_glob` that matched (each glob of a list counts on its own; a rule without one counts 0). Ties go to the rule loaded first, and between rules of equal specificity the outermost match wins. The broader rule keeps the rest of its folder.

Built-in packs load in the order `rules::builtin` lists them: every specific pack before `caches.toml` (`~/Library/Caches/*` ties with `~/Library/Caches/*.ShipIt` at 3), and `dev-tools.toml` (whose `~/.cache/*` is the broad rule there) after the AI model and package manager packs; `smart.toml` comes last. User packs load after all of them.

The flag matchers take only `true`; leave them out otherwise.
