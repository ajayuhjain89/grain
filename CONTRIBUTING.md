# Contributing to Grain

Thanks for wanting to help. Grain looks after people's disks, so it touches their files. The bar is high for anything that removes data, and gentle for everything else.

## Ways to help

- **Report a bug.** Use the [bug report form](https://github.com/ajayuhjain89/grain/issues/new?template=bug_report.yml). Include your macOS version, your Mac (Apple Silicon or Intel), what you did and what you expected.
- **Suggest a feature.** Use the [feature request form](https://github.com/ajayuhjain89/grain/issues/new?template=feature_request.yml), and say what you were trying to do, not only the feature you have in mind.
- **Improve a cleanup rule.** Grain's junk rules are plain TOML in [`rules/`](rules/). A missing app, a wrong path or a safer explanation are great first contributions.
- **Fix something.** Issues labelled `good first issue` are a good place to start.

For security problems, don't open an issue: see [SECURITY.md](SECURITY.md).

## Setting up

You need macOS 15 or later, the Command Line Tools and Rust. Xcode isn't needed.

```bash
xcode-select --install
rustup target add aarch64-apple-darwin x86_64-apple-darwin
git clone https://github.com/ajayuhjain89/grain.git
cd grain
make doctor        # checks everything and picks a macOS SDK
make app           # builds build.noindex/Grain.app
```

For development, create a stable self-signed code-signing identity named **"Grain Development"**. Otherwise you'll have to grant Full Disk Access again after every build. The README's *Code signing* section explains how.

## How the code is laid out

| Folder | What lives there |
|---|---|
| `core/` | The Rust engine: scanning, the index, accounting, classification, layout, rules, duplicates, relevance, live updates, history and Storage Health |
| `ffi/` | The UniFFI bridge that exposes the engine to Swift |
| `cli/` | The `grain` command-line tool |
| `app/` | The SwiftUI app (`Sources/Grain`) and its tests (`Tests/GrainTests`) |
| `rules/` | Cleanup rules, one TOML file per family |
| `docs/` | Design documents, plans, mockups and measured results |

The rule of thumb: anything that touches many files or needs speed goes in Rust. Anything that needs Apple's frameworks (the interface, Trash, Quick Look, Vision, FSEvents, notifications) goes in Swift.

## Before you open a pull request

Run these and make sure they pass:

```bash
make lint             # cargo fmt --check, clippy -D warnings, FFI lint
make test             # every Rust and Swift test, then the performance budgets
scripts/app-lint.sh   # checks on the Swift sources
```

If you changed anything people see, also run the UI audit. It opens a real window for a few minutes, so leave the Mac alone while it runs:

```bash
scripts/ui-audit.sh   # must end with "audit-done … 0 issues"
```

## Screenshots

The README's screenshots come from a made-up 494 GB Mac (demo mode, DEBUG builds only), rendered offscreen in light and dark. Nothing from your own disk ends up in them. To regenerate them after changing the interface:

```bash
make ffi
GRAIN_SCREENSHOTS=$PWD/docs/images scripts/swift-test.sh --package-path app --filter ScreenshotTests
```

## Ground rules

These keep Grain trustworthy. Pull requests that break them won't be merged.

1. **Never delete outright.** Removing anything goes through the Trash, so Finder's *Put Back* works, and is recorded in the cleanup history.
2. **No network.** No telemetry, analytics, update checks, crash reporters or remote rules. Not even optional ones.
3. **Don't read file contents unless a feature needs them.** Only the duplicate check and on-device relevance read contents. Watching and scanning never do.
4. **Personal files are never pre-selected.** Suggestions never tick anything sensitive or personal for removal.
5. **Explain every suggestion.** A rule or suggestion says what it is, what removing it does, whether it comes back, and how sure Grain is. Nothing is marked safe on age alone.
6. **No new `unsafe` Rust** without a very good reason, written down in the PR.

## Adding or changing a cleanup rule

Each rule in `rules/*.toml` has an `id`, a `title`, a `match` (a path glob), a `safety` (`safe` or `review`), an `explanation`, a `consequence` (what removing it does), `comes_back` (whether it comes back), `evidence` and `stays` (what removing it leaves alone). Rules within a pack are matched by specificity, so read the comment at the top of a file before adding to it. Every rule needs a fixture test in `core`. Copy a neighbouring rule's test. If you're unsure whether something is safe, mark it `review`. A cautious rule can be relaxed later; a wrong `safe` costs someone their data.

## Style

- **Rust:** `cargo fmt`, and `clippy` with no warnings. Small functions, errors through `GrainError`, no panics on user data.
- **Swift:** Swift 6, strict concurrency. Views stay thin, and logic lives in models you can test with Swift Testing.
- **Words people see:** sentence case, plain and short. Say what something is and what happens next. No exclamation marks, no jargon.
- **Commits:** the short `type(scope): what changed` style used in the history, for example `fix(live): …` or `feat(app): …`.

## Code of conduct

Everyone taking part is expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
