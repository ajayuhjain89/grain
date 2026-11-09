# Grain: UI Design Plan

- **Date:** 2026-10-30
- **Applies to:** the SwiftUI app (spec section 2.3)
- **Mockup:** [`docs/mockups/grain-disk-map.html`](../mockups/grain-disk-map.html)

## 1. Design principles

1. **The map is the interface.** One picture answers "what's using my disk". Everything else (details, actions, lists) appears only when you ask for it.
2. **Calm by default, loud only for meaning.** Neutral warm surfaces; colour belongs to categories alone. No badges, counters or alerts on the main screen unless something needs you.
3. **Zoom, don't navigate.** Moving deeper is a continuous zoom of the block you clicked, never a page change. You always know where you are and how you got there.
4. **Numbers are typography.** Sizes are the hero content, so they're set large, tabular and tightly tracked, like a well-designed instrument (Flighty, iStat Menus, Things).
5. **Native first.** Liquid Glass sidebar and toolbar, SF Pro, SF Symbols, system accent colour, standard keyboard shortcuts. It should feel like an Apple app that happens to be third-party.

## 2. Reference points

| App | What we take from it |
|---|---|
| DaisyDisk | Exploring feels pleasant; "collect, then delete" safety model |
| Things 3 | Generous whitespace, restrained colour, silky motion |
| Flighty (ADA winner) | Dense data shown with big, confident numbers and calm colour |
| Raycast | Keyboard-first, instant response, ⌘K everywhere |
| Apple's own Tahoe apps | Floating glass sidebar, toolbar controls on glass, concentric corners |
| Motrix 2 | Near-colourless neutral base with colour only in data; content on an inset, raised sheet inside a tinted window; quiet glass toolbar; slow ambient motion that respects Reduce Motion |

These are references for *principles*, not things to copy. Grain's own choices:
- **Inset sheet:** the sidebar sits directly on the window's translucent, wallpaper-tinted material. The canvas and inspector live on one raised sheet (8pt inset, 14pt radius) with no hairline borders; depth comes from tone, not lines.
- **Warm neutrals** instead of pure greys, so the soft category tints feel at home.
- **SF Pro**, not a web font. Numbers use SF Pro Display semibold with tabular figures.
- **Signature motion is about meaning:** the map *grows in* as data arrives, rather than decorative background animation.

## 3. Screen sizes and window

Default "looks like" resolutions we design for (points):

| Display | Points | Default Grain window |
|---|---|---|
| MacBook Air 13" | ~1470 × 956 | 1280 × 800 |
| MacBook Pro 14" | 1512 × 982 | 1320 × 840 |
| MacBook Air 15" / MacBook Pro 16" | 1710 × 1107 / 1728 × 1117 | 1440 × 920 |
| Studio Display / 27" | 2560 × 1440 | 1600 × 1000 |

- **Minimum window:** 960 × 620.
- **Default:** about 85 % of the screen width, centred, remembered per display.
- **Breakpoints (window width):**
  - **< 1100:** inspector slides over the canvas as a panel instead of taking a column.
  - **1100–1500:** sidebar + canvas + inspector, as in the mockup.
  - **> 1500:** wider inspector (340), the file gallery adds columns, the map gets bigger labels.
- **Full-screen:** the sidebar auto-hides; the map uses the whole screen.

## 4. Window anatomy (at 1280 × 800)

```
┌─ window: translucent warm material ────────────────────────────────────────┐
│ ● ● ●       ╭─ raised sheet (inset 8pt, radius 14) ───────────────────────╮ │
│             │ ‹  Macintosh HD › Videos   [Kind|Owner|Age]        ⌕   ▤  │ │ toolbar 52pt
│ Sidebar     │                                         │                 │ │
│ 228pt,      │            Map canvas                   │  Inspector      │ │
│ on window   │            padding 16pt                 │  300pt          │ │
│ material    │            gutters 6pt                  │                 │ │
│             ╰─────────────────────────────────────────────────────────────╯ │
└────────────────────────────────────────────────────────────────────────────┘
```

**Sidebar (places and jobs, never categories)**
- **Disks:** one card per volume (name, capacity ring, "316 GB free"). The selected disk is highlighted.
- **Reclaim:** For you (with the reclaimable total), Duplicates, Junk.
- **Insight:** Timeline.
- **History.**
- **Footer:** scan status, e.g. "Live · updated just now".

**Toolbar (on glass)**
- **Left:** back/forward, then the breadcrumb. Each crumb can be clicked; the last one is bold.
- **Centre:** lens segmented control: Kind · Owner · Age. Only shown at the disk level.
- **Right:** search (⌘F), inspector toggle (⌥⌘I).

**Canvas:** the map (sections 5–6), or the file gallery at the deepest level (section 7).

**Inspector:** follows the pointer when hovering, and locks to a block on single-click (section 8).

## 5. The map

- **Layout:** squarified treemap, sorted by size, with Free space always placed last (bottom-right) as a hatched, outlined block so it never steals focus.
- **Gutters:** 6pt. **Block corner radius:** 12pt; the canvas has a 16pt radius so corners stay concentric.
- **Labels by block area (pt²):**

| Tier | Area | Shows |
|---|---|---|
| XL | > 60,000 | Name 15 semibold · size 34–48 display semibold · % 13 |
| L | > 18,000 | Name 13 semibold · size 24 · % 12 |
| M | > 6,000 | Name 12 · size 16 |
| S (wide) | width > 110, height > 22 | One line: "Archives  31 GB" |
| XS | smaller | No label; details in the inspector and tooltip |

- Labels sit 16pt from the top-left. The size number is the hero: SF Pro Display, tabular figures, tracking −2 %.
- **Hover:** the block brightens 4 % and shows a ↗ glyph; the inspector updates.
- **Click:** zoom into the block. **Double-click on a leaf** (an item with no smaller groups inside): open the file gallery.
- **Keyboard:** arrow keys move between blocks, Return zooms in, Esc or ⌘[ goes back, Space opens Quick Look on a file.

## 6. Colour

- **Surfaces:** warm neutrals. Light canvas `#FBFAF7`, window `#FFFFFF`. Dark canvas `#191917`, window `#21201E`.
- **Category tints:** one soft tint per category with equal lightness, and labels in the darkest shade of the same hue (contrast ≥ 4.5:1).

| Category | Light fill / ink | Dark fill / ink |
|---|---|---|
| Videos | `#F5C4B3` / `#4A1B0C` | `#712B13` / `#FAECE7` |
| Developer | `#F4C0D1` / `#4B1528` | `#72243E` / `#FBEAF0` |
| Photos | `#9FE1CB` / `#04342C` | `#085041` / `#E1F5EE` |
| Apps | `#B5D4F4` / `#042C53` | `#0C447C` / `#E6F1FB` |
| Projects | `#FAC775` / `#412402` | `#633806` / `#FAEEDA` |
| Archives | `#CECBF6` / `#26215C` | `#3C3489` / `#EEEDFE` |
| Documents | `#C0DD97` / `#173404` | `#27500A` / `#EAF3DE` |
| System | `#D3D1C7` / `#2C2C2A` | `#444441` / `#F1EFE8` |
| Other | `#F1EFE8` / `#2C2C2A` | `#2C2C2A` / `#F1EFE8` |

- **Children** of a category step through three tones of that same hue, so a zoomed view still reads as "inside Videos".
- **Age lens:** a single amber ramp; darker means untouched longer.
- **System accent colour** (the user's choice in macOS) is used only for selection, focus and the primary button.

## 7. File gallery (deepest level)

- **Header:** the total in 40pt display type, "N items in Screen recordings", and on the right a quiet "Sort: Size ⌄" and "Group: none ⌄".
- **Grid:** adaptive columns, minimum 168pt wide. Each card has a 4:3 Quick Look thumbnail (real video frame or photo; an SF Symbol on a tint for other files), the name, then "1.8 GB · opened 14 months ago".
- **Hover:** Quick Look and Reveal buttons appear on the thumbnail.
- **Selection:** click toggles a card, ⇧/⌘-click selects ranges, and dragging draws a selection rectangle.
- **Selection bar:** a glass capsule rises from the bottom: "3 selected · frees 12.4 GB" plus a Move to Trash button. It never appears without a selection.
- **Protected items** (macOS, inside Photos libraries) show a lock and a one-line reason instead of a checkbox.

## 8. Inspector

- **When nothing is hovered:** the disk summary.
  - Capacity ring and used/free.
  - "Reclaimable 84 GB", linking to For you.
  - "Grew this week +6.1 GB".
- **When a block is hovered or selected:**
  - Name, kind icon, and size in 36pt.
  - "Frees X if removed" (clone-aware, may be smaller than the size).
  - A mini stacked bar of what's inside, with the top three items labelled.
  - The 5 largest items, with thumbnails.
  - Last opened: a tiny six-bucket age histogram.
  - Actions: Open (zoom), Reveal in Finder, Add to selection.

## 9. Motion system

Motion explains *what changed and where it went*. Nothing moves just to decorate.

**Tokens**

| Token | Value | Used for |
|---|---|---|
| `snap` | 120 ms ease-out | Hover, press, toggles |
| `move` | spring, response 0.38 s, damping 0.88 | Rects changing size or position (re-layout, sort, filter) |
| `zoom` | spring, response 0.46 s, damping 0.86 | Entering and leaving a level |
| `reveal` | 260 ms ease-out, 24 ms stagger, max 12 items | Children appearing after a zoom |
| `scan` | continuous, layout refresh every 150 ms, each refresh animated with `move` | Live scan |

**1. Scanning: "settling grains"** (the signature moment)
- **Start:** the canvas shows the disk's outline as one empty rounded block, and a large counter (files, GB) sits in its centre.
- **As results arrive:** category blocks *grow out of* the outline in place. Every 150 ms the layout is recalculated, and every block springs to its new rect, so nothing jumps.
- **While a category is still being scanned:** a soft light band sweeps across its block every 1.6 s. Once that category is finished, the sweep stops, and the block does a 2% scale "settle" and its number locks in.
- **Labels:** sizes count up smoothly (interpolated, tabular, so the digits don't wobble).
- **Toolbar:** a 2pt progress line under the toolbar, plus a muted path ticker showing the folder currently being read (throttled to 10 per second, truncated in the middle).
- **On finish:** the counter fades into the normal header, Free space draws in last, and the inspector slides in.
- **Interruptible:** the user can click any block at any time, even mid-scan, and zoom into the partial data.

**2. Zoom in**
- The clicked block lifts (shadow up, scale 1.01, 80 ms), then grows to fill the canvas (`zoom`).
- Its label slides to the breadcrumb position and becomes the new last crumb.
- Children are laid out inside the final rect and fade and scale in from 0.96 (`reveal`).
- Sibling blocks fade out quickly (120 ms) and drift slightly away from the clicked block.

**3. Zoom out (back, Esc, breadcrumb)**
- The exact reverse: the canvas shrinks back into the block's original rect, and siblings fade back in. Spatial memory is kept: the block comes back to exactly where it was.

**4. Search "fly-to"**
- Picking a result zooms through each level in turn, at 220 ms per level, ending on the item with a 2-pulse highlight ring.

**5. Re-layout (lens change, filter, sort, live update)**
- **Lens change:** blocks shared between lenses morph to their new rect; the others crossfade.
- **Filter in map view:** items that don't match dim to 18% opacity *in place*. They're never removed, so the map doesn't reshuffle and the user keeps their bearings.
- **Sort or filter in a list or gallery:** rows and cards move to their new positions (FLIP, `move`); removed items fade out over 120 ms.

**6. Selection and cleanup**
- **Selecting:** the card's check pops (scale 0.6 → 1, `snap`), and the selection capsule rises 14pt with a fade.
- **Move to Trash:** the selected items shrink toward the capsule and the total counts down. Then the map re-lays out with `move`, and the freed space flows into the Free block.

**Reduce Motion:** every spatial animation becomes a 150 ms crossfade. Sweeps and count-ups are turned off, and numbers update instantly.

## 10. States

- **First launch:** a centred illustration of the empty map outline, a "Scan Macintosh HD" button, and a short note on Full Disk Access with an "Open Settings" button. Grain detects when access is granted and starts automatically.
- **Scanning:** the live-growing map; the toolbar shows a thin progress line under the breadcrumb.
- **Partial access:** a quiet banner above the map: "Some folders couldn't be read. Grant Full Disk Access".
- **Empty drive:** the whole map is the Free block, with "Nothing here yet" inside.
- **Error:** inline text inside the affected block's inspector, never a modal.

## 11. Accessibility

- Every block is an accessibility element: "Videos, 148 gigabytes, 15 percent of disk, button".
- Full keyboard navigation (section 5); visible focus ring in the system accent colour.
- Contrast ≥ 4.5:1 for all labels in both appearances; Increase Contrast adds 1pt outlines to blocks.
- Colour is never the only signal: every block has a text label or is reachable through the inspector.
- Dynamic Type isn't system-wide on macOS, but labels respect the user's text size preference where SwiftUI exposes it.

## 12. Iconography and brand

- SF Symbols only, in the hierarchical rendering mode.
- **App icon idea:** a squircle containing a small treemap of rounded tiles in the warm category tints, with one tile slightly raised. It reads as "your disk, organised".

## 13. Information architecture

```
Grain
├── Disk (one per volume)          map / list of the whole disk, 3 lenses
│   └── Category → Group → Subgroup → … → Files (gallery or list)
├── Reclaim
│   ├── For you                    ranked suggestions
│   ├── Duplicates                 groups of identical files and folders
│   └── Junk                       rule-based findings by safety level
├── Insight
│   ├── Timeline                   used space over time, what grew
│   └── History                    every cleanup, with Put Back
├── Search (⌘K, from anywhere)
├── Settings (⌘,)
└── Menu bar item
```

Every level of a disk is the same screen type: **a container**. It shows its children as a map or a list, has the same toolbar controls, and the same inspector. A leaf container (one with no smaller groups inside) shows files instead.

## 14. Category taxonomy

Classification happens in the Rust core (spec 2.1 `classify`). Every node knows its size, item count, last-opened date, safety level, and how much removing it would actually free. Levels below are the defaults; the user can add custom categories (section 19).

| Category | Groups (level 2) | Subgroups (level 3+) |
|---|---|---|
| **Videos** | Final Cut libraries · Screen recordings · Camera footage · Movies and TV · Downloaded video · iMovie · Other video | Each Final Cut library splits into Media, Render files, Proxy, Optimized media. Screen recordings and footage group by year, then month. |
| **Photos and images** | Photos Library · RAW files · Screenshots · Design files · Wallpapers · Other images | Photos Library is one protected unit, with a read-only breakdown (originals, previews, caches). Screenshots group by year. Design files split by app (Photoshop, Sketch, Affinity, Figma exports). |
| **Audio** | Music library · Logic and GarageBand · Sound libraries · Podcasts · Voice memos · Other audio | Logic splits into Projects and Content packs. |
| **Developer** | Docker · Xcode · Simulators · Android · Package managers · Toolchains · AI models · Editors and tools | **Docker:** Images, Volumes, Build cache, Containers. **Xcode:** DerivedData (per project), Archives, Device support (per iOS version), Previews, Documentation. **Simulators:** Runtimes, Devices (per device, with "unavailable" flagged). **Android:** SDK, Emulators, Gradle. **Package managers:** npm, pnpm, Yarn, Bun, Cargo, pip/uv, Go modules, Homebrew, CocoaPods, Maven. **Toolchains:** rustup, Node versions (nvm, fnm), Python versions (pyenv, uv), JDKs. **AI models:** Ollama, LM Studio, Hugging Face cache (per model). **Editors:** VS Code extensions, JetBrains caches. |
| **Projects** | One group per project, grouped by language | Each project splits into Source, Dependencies (node_modules, .venv, Pods), Build output (target, dist, build, DerivedData) and Git history (.git). |
| **Apps** | Per app: its *true size* | Each app splits into Bundle, Support data, Caches, Containers, Preferences. There are virtual groups for "Not opened in 90 days" and "iPhone and iPad apps". |
| **Documents** | PDFs · Office and iWork · Ebooks · Scans · Text and notes | Grouped by year modified. |
| **Archives and installers** | Disk images · Installers · Compressed archives · macOS installers · Firmware (.ipsw) | Each has a virtual group: "Already installed" for installers of apps you have, "Already extracted" for archives sitting next to their extracted folder. |
| **Cloud** | iCloud Drive · Dropbox · Google Drive · OneDrive | Each splits into "Downloaded" (actually on disk) and "Cloud only" (shown as outlines that take no area). |
| **Messages and mail** | Mail attachments · Messages attachments · WhatsApp · Telegram · Slack | Grouped by year. Conversation names are never shown in the map. |
| **Backups** | iPhone and iPad backups (one per device) · Local Time Machine snapshots | |
| **Caches** | Browser caches (Safari, Chrome, Arc, Firefox) · App caches (per app) · System caches | |
| **System** | macOS (protected) · Swap and sleep image · Logs · Updates | |
| **Other** | Unclassified, grouped by top-level folder | |

**Virtual groups** are smart groups computed from metadata rather than folders: "Not opened in a year", "Already installed", "Cloud only", "Unavailable simulators". They appear alongside the folder-based groups, marked with a ✦ glyph, and never double-count space in the map; they show as outlines over the blocks they refer to.

## 15. Controls at every level

The toolbar always offers the same three controls. What they contain depends on the view, so a control is never present without a job.

| Control | Map view | List view | File gallery |
|---|---|---|---|
| **View** (⌘1 / ⌘2) | Map ▸ List | Map ▸ List | Grid ▸ List |
| **Arrange** | *Colour by:* Kind, Age, Safety | *Sort by:* Size, Name, Last opened, Items, Reclaimable (click again to reverse) | *Sort by:* as list; *Group by:* None, Type, Year, Folder |
| **Filter** | Items that don't match dim in place | Items that don't match are hidden | Items that don't match are hidden |

- **Map view has no sort.** Area *is* size, so sorting would be meaningless. The Arrange control becomes "Colour by" instead.
- **Filter popover:**
  - Size at least (Any, 100 MB, 1 GB, 10 GB)
  - Last opened (Any, Over 3 months, Over 1 year, Over 2 years)
  - Type chips (based on the current level)
  - Safety (Safe, Review, Protected)
  - Toggles: "Hide protected" and "Include cloud-only"
- **Active filters** show as a count badge on the filter button and as removable chips under the toolbar. ⌥⌘F clears them all.
- **Remembered per level type:** the choices are saved for each kind of level, so the Screenshots gallery always opens sorted by Last opened once you've chosen that.

## 16. Search

- **Open with** ⌘K from anywhere, or ⌘F to scope the search to the current level.
- **Instant:** results update on every keystroke, in under 16 ms for 5M files, using a prefix and trigram index built in Rust during the scan.
- **Query tokens** (also offered as tappable suggestions):
  - Sizes and dates: `>1gb`, `<100mb`, `older:1y`, `opened:6m`
  - Scope: `kind:video`, `in:Downloads`, `app:Docker`, `ext:dmg`, `dupes`
- **Results**, grouped as Categories, Folders, Files, Actions (e.g. "Clean Xcode DerivedData"). Each row has an icon, the name, a muted path, and the size on the right.
- **Keyboard:** ↑↓ to move, Return flies to the item (section 9.4), ⌘Return reveals it in Finder, ⌘⌫ adds it to the selection.
- **Empty query:** shows recent searches and the three largest items not opened in a year.

## 17. List view

- **Columns:** a coloured kind square, Name, a size bar (proportional to the largest row), Size, Items, Last opened, Reclaimable.
- Columns can be resized, reordered and hidden. Rows are 32pt; a zebra stripe is off by default.
- **Disclosure triangles** expand groups in place (an outline view), so you can go deep without leaving the level.
- **Keyboard:** Space opens Quick Look for files; → expands, ← collapses, Return zooms into the item.

## 18. Reclaim and Insight screens

- **For you:** a vertical stack of suggestion cards, ranked by space freed vs risk. Each card has a category icon, a one-line reason ("Docker images not used in 4 months"), the actual space freed, a safety badge, and "Review" / "Clean". The header shows the total and "Clean all safe items".
- **Duplicates:** groups on the left (size, copies, where they live), files on the right with a keep strategy menu (Newest, Oldest, In folder…). Within each group, the copy that's kept is marked "Keeps", and the copies to be removed are marked with a check.
- **Junk:** rules grouped by safety level (Safe, Review, Risky). Each rule expands to show its findings and the reason Grain considers it junk.
- **Timeline:** a line chart of used space over time (up to 1 year), with a range selector. Below it, the "What grew" list with +/- bars per item.
- **History:** cleanups grouped by day, with Put Back on each item and a running total of space freed since installing.

## 19. Settings (⌘,)

A standard macOS settings window with a toolbar of tabs, each with an SF Symbol.

| Tab | Contents |
|---|---|
| **General** | Launch at login · Show in menu bar · Default disk · Size units (decimal GB like Finder, or binary GiB) · Open at (Overview / Last place) |
| **Scanning** | What to scan (whole disk / selected folders) · External drives (ask / always / never) · Network drives (off) · Keep up to date in the background (FSEvents) · Excluded folders (list with + and −) · Duplicate check minimum size |
| **Cleanup** | Always move to Trash (permanent deletion isn't offered) · Confirm when cleaning more than (10 GB) · Protected folders (list; system paths shown locked) · Rule packs (toggle per pack, showing each rule's safety level) |
| **Categories** | Built-in categories (reorder; colour shown, not editable) · Custom categories: name, colour, and rules (folder is, file extension is, Finder tag is, name contains), with a live preview of how much they'd match |
| **Appearance** | Theme (System / Light / Dark) · Map style (Treemap / Sunburst) · Label density (Comfortable / Compact) · Show free space in map · Animations (Full / Reduced / Follow system) |
| **Notifications** | Alert when free space drops below (10%) · Weekly summary · Notify when a scan finds over (20 GB) of new reclaimable space |
| **Privacy** | A clear statement that Grain works fully offline, with no network access and no analytics · Clear Grain's caches and snapshots |
| **Advanced** | Install the `grain` command-line tool · Show logs · Rebuild index · Reset all settings |

## 20. Menu bar item

- **Icon:** a tiny fill gauge.
- **Popover (320pt wide):**
  - Disk ring and free space
  - "Grew this week"
  - Top 3 suggestions, each with a Clean button
  - "Open Grain"
- **Low space:** the icon gains a small amber dot. No badges or numbers in the menu bar itself.

## 21. Engineering for speed (frontend)

| Budget | Target |
|---|---|
| Hover response | < 8 ms (120 Hz ProMotion frame) |
| Zoom transition start | < 16 ms after click |
| Search keystroke to results | < 16 ms for 5M files |
| Re-layout during scan | < 4 ms per update for 2,000 blocks |
| Memory for the UI layer | < 150 MB on top of the core index |

How we hit them:
- **Layout runs in Rust.** Squarified treemap layout is computed by the core for the visible level, plus one level deeper prefetched, so a zoom never waits.
- **Swift receives only render data:** a flat array of `(id, rect, colour index, label tier)`.
- **One `Canvas` draw for the map,** not one SwiftUI view per block. Hit-testing uses a simple spatial grid; only the hovered and selected blocks get real views (for focus, accessibility and tooltips).
- **Interpolation:** during zoom and re-layout, rects are interpolated in a `TimelineView` at display refresh rate; springs are evaluated on the GPU-friendly path (no layout passes per frame).
- **Lists and galleries are virtualised** (`LazyVGrid`, `Table`). Thumbnails come from QuickLook (`QLThumbnailGenerator`) on a background queue, cached by `(inode, mtime)`, with a tint placeholder shown first.
- **Search index:** built during the scan; queries run on a background actor and stale queries are cancelled on each keystroke.
- **Data flow:** the core pushes diffs (added, removed, resized node ids), never whole trees; the UI animates only what changed.

## 22. Whole-disk accounting

"Whole disk" means the whole APFS container, not just your home folder. Every byte is placed somewhere, and the total always matches the disk.

**Sources, read by the Rust core**
- **The container and its volumes:**
  - Macintosh HD (sealed system, read-only)
  - Macintosh HD – Data
  - Preboot (including Cryptexes)
  - Recovery
  - VM (swap and sleep image)
  - Update
  - Grain reads each volume's "capacity in use" from the APFS volume attributes, the same numbers `diskutil apfs list` shows.
- **Local snapshots** (Time Machine and software update), with their sizes via `tmutil` and APFS snapshot attributes.
- **Purgeable space:** the difference between "available for important usage" and plain available capacity.
- **A file walk of the Data volume** (spec 2.1), including hidden folders: `/private/var/folders`, `/.Spotlight-V100`, `/.fseventsd`, and `/System/Library/AssetsV2` for Apple Intelligence, speech and staged updates.
- **Other user accounts:** their size is measured with the admin helper; without it, they're shown as "Other accounts" with the size macOS reports.
- **Unattributed:** volume "in use" minus everything the walk found, which is usually APFS metadata. It's shown as its own small category, so totals always add up.

**How it appears**
- **Categories:** two of the top-level categories are about the system itself.
  - **macOS** is the sealed system, Preboot, Recovery and Cryptexes. It's protected.
  - **System internals** covers snapshots, sleep image, swap, Apple Intelligence models, staged updates, the Spotlight index, logs, APFS metadata, speech assets and FSEvents.
- **Inspector summary:** "Every byte accounted for · 1.2 GB unattributed", plus a "How macOS Storage would label it" block (macOS / System Data / your files and apps), so the numbers can be compared with System Settings.

## 23. System Data, explained (Insight › System Data)

macOS lumps everything that isn't a document, app or photo into "System Data". Grain opens that bucket.

- **Header:** the total macOS calls System Data, the number of items, and a stacked bar by safety group.
- **Groups**, each row with an icon, name, a one-line explanation, the real path in monospace, its size and an action:
  - **Shrinks on its own** (`managed`): local snapshots, sleep image, swap, Apple Intelligence models, staged updates, Spotlight index, APFS metadata, speech assets, FSEvents. **Action:** Details (what it is and how macOS frees it).
  - **Safe to clear:** caches, logs, package manager caches, unavailable simulators. **Action:** Move to Trash.
  - **Worth reviewing:** temporary files, Docker, AI models, toolchains. **Action:** Show (flies to it in the map).
  - **Needs an administrator:** other accounts, /Library caches. **Action:** Unlock (installs the admin helper).
- **Inspector:**
  - Why System Data is big.
  - The full APFS container (each volume, snapshots, purgeable space, free).
  - What grew this month.
- **Notifications:** an optional alert when System Data grows over 10 GB in a week.

**Safety levels are now four:** `safe`, `review`, `managed` (macOS frees it itself; Grain only explains it), and `protected`. Filters can hide managed and protected items together.

## 24. For you, defined

For you is a personal cleanup list, rebuilt after every scan. The screen explains itself in its header and inspector.

- **Sources:**
  - **Rebuildable:** build output, caches, downloads apps re-create.
  - **Unused:** not opened in months.
  - **Leftovers:** data from apps, devices and macOS versions you no longer have.
- **Ranking:** space freed, weighted 1.6× when the item is safe.
- **Each card:** reason, safety badge, actual space, a zoom button (fly to it in the map) and one action: **Move to Trash** for safe items, **Review** for the rest.
- **"Clean N safe items"** in the header. After cleaning, the cards slide away and a toast offers Undo.
- **What's left out:** For you never lists protected or managed items, and never empties the Trash. The Trash card only opens it in Finder.

## 25. Organize (Organize › Tidy and offload)

These tools get space back without deleting anything. Each one shows a preview first:

| Tool | What it does |
|---|---|
| Tidy Downloads | Removes installers for apps you already have; files the rest into folders by type and month |
| Offload to another disk | Moves videos and RAW photos you haven't opened in a year to a connected drive, leaving aliases behind |
| Make iCloud files cloud-only | Evicts downloaded iCloud Drive files you haven't touched in 6 months. They stay in iCloud and download again when opened |
| Compress idle projects | Applies transparent APFS compression to projects idle for a year. Files open normally |
| File away screenshots | Moves Desktop screenshots into Pictures › Screenshots › year |
| Uninstall unused apps | Removes apps not opened in 90 days together with their support data and caches |

## 26. Map layout rules (fixes from the design audit)

- **Free space is a reserved strip** on the right edge, with a width proportional to free space (at least 112pt). It's never placed by the treemap, so it can't squeeze small blocks into slivers. During a scan the strip *is* the unscanned area, so the disk visibly fills from left to right.
- **Every block must fit a label.** A block needs at least 90 × 56pt and an aspect ratio of at most 3.6:1.
  1. Small items (beyond the largest three) that would fall under about 7,000pt² are merged into one "N more" block, which zooms like any other.
  2. Any small item that's left gets a minimum display size. Its label still shows its real size.
  3. Grain computes both a squarified layout and a balanced binary-split layout, scores each for readability, and keeps the better one. It then enlarges any block that still fails and lays out again, up to 8 times.
- **Age groups group by category inside.** Inside "Over 2 years" you see Videos, Documents and so on, never a mix of loose files.
- **Names out of context get a subtitle:** a block named "2026" inside a smart group also shows "Screen recordings".
- **Titles** can wrap to two lines. The hover ↗ sits in the bottom-right corner so it never covers a title. Numbers never wrap.
- **Only Free space is hatched.** Unattributed space is a solid neutral tint with its name.
- **Locks show only on protected items themselves,** not on categories that merely contain them (Photos has no lock; macOS does).
- **Sidebar status:** there is no separate status line. The disk row's ring fills during a scan, its subtitle reads "Scanning · 42%" and then "103 GB free", and the Rescan button's tooltip gives the last scan time.

## 27. Sidebar, scan motion and system screens (revision 3)

**Sidebar**
- **Disk cards** at the top: name and icon, a 5pt capacity bar in category colours, and "104 GB free of 994 GB". The selected disk is a raised card. External disks show an "External" tag.
- **Sections:**
  - **Reclaim:** For you, Duplicates, Junk, Tidy and offload.
  - **System:** macOS, System Data.
  - **Insight:** Timeline, History.
- **Rows:** 28pt tall, with sizes right-aligned in tabular figures. The icon of the selected row turns the accent colour.
- **Forecast card** above the footer: "Full in about 4 months · at +6.1 GB a week, mostly Docker images". It appears after a scan.
- **Footer:** only Rescan (whose tooltip gives the last scan time and file count) and Settings. No status dot or status text.

**Scan motion (nothing blinks or pulses)**
- **Map:** blocks grow and settle as before. While a block's category is still being read, a 3pt line along its bottom edge fills in its own ink colour. Once done, the line disappears and the block settles.
- **Inspector:** a 200pt ring made of one arc per category, each sized by its share of the disk and filling in the category's colour. The centre shows GB read "of 994 GB". Below it: the file count, the current path (truncated from the left so the folder name stays visible), and the category list with percent or final size. Categories not started yet are dimmed.
- **Toolbar:** a 1.5pt neutral progress line, not accent-coloured.
- **Sidebar:** the disk card's capacity bar fills by category, and its subtitle reads "Scanning · 42%".

**macOS and System Data screens** work like home, with a few deliberate differences. System Settings shows both as one number with no way in. Grain makes them explorable.

| | Home (disk) | System Data | macOS |
|---|---|---|---|
| Root | Whole disk, three lenses | The 22 items macOS lumps into System Data | Sealed system volume, Preboot, Recovery |
| Default colour | Kind | Safety (what you can do) | Monochrome grays |
| Bar under toolbar | none | Legend chips that also filter: Shrinks on its own · Safe to clear · Worth reviewing · Needs an administrator | "Sealed and read-only · macOS Tahoe 26.1 · verified at every start", plus a link to System Data |
| Free strip | yes | no | no |
| Inspector at root | Disk summary | Totals, why it's big, the whole APFS container | Version and build, what each part is, "Can it get smaller?" |
| List view | Standard table | Rich rows with an explanation, path and action for each item | Standard table |
| Actions | Trash, Organize | Trash for safe items, Show, Details, Unlock (admin helper) | None. Read-only, Reveal in Finder only |

- Each screen remembers its own place. Leaving macOS at "Sealed system volume" and coming back returns there.
- Clicking a screen's sidebar row again zooms back to its root.
- System items hide the "Last opened" histogram, since it means nothing for them.
- **Naming:** the owner lens calls macOS plus system internals "macOS and system", so it never clashes with the macOS category.

**Right-click menu** on any block or row: Open, Show as list, Reveal in Finder, Copy path, Exclude from scans, then Move to Trash. For protected or managed items, the last entry instead reads "Protected" or "Managed by macOS" and is greyed out. Each action confirms with a toast.

**Matching System Settings:** in the real app, Grain's macOS and System Data totals are reconciled against the numbers System Settings shows during milestone 1. Any difference is shown explicitly ("System Settings says 104 GB; Grain found 103.2 GB plus 0.8 GB unattributed") rather than hidden.

## 28. Polish rules: colour, dark mode, text (revision 4)

**Theme**
- Appearance › Theme (System / Light / Dark) sets the theme explicitly; System follows macOS.
- Colours are tokens, with one set per theme. Nothing is hard-coded per screen.

**Colour**
- **Dark-mode category colours** are the dark stops of each colour scale with saturation reduced by 22% and lightness raised slightly, so blocks read as calm, rich tints rather than heavy wine and rust.
- **Label ink is chosen by measured brightness:** dark ink on light fills and light ink on dark fills, so every block label meets 4.5:1 contrast. This was checked automatically in both themes.
- **Age scale:** light `#FAEEDA → #FAC775 → #EF9F27 → #9A5E0D → #633806`; dark `#3A3631 → #633806 → #854F0B → #C98522 → #EF9F27`.
- **Safety colours** stay consistent across the map, legend, tags and Settings. "Worth reviewing" is `#F6DDB0` in light and `#7A5A1F` in dark.
- **Muted text** (`--ink3`) is `#6A6862` in light and `#94918A` in dark. Both are readable at 11pt; the old light value was only 2.9:1. (App, M2 fix batch 2: darkened from the mockup's `#7F7C75` / `#8F8C85`, which measured 4.16:1 on the light sheet and 4.23:1 on the dark popover, so muted text meets the spec's 4.5:1 on the sheet, popovers and the sidebar.)
- **Lists** use one consistent mid-tone per category. Alternating tones are only for neighbouring map blocks.
- **Gallery thumbnails** sit on the category's lightest tint (a quiet surface); real QuickLook thumbnails replace them in the app.
- **One primary button per view.** On For you that's "Clean N safe items"; card actions are secondary.

**Text**
- **No truncation inside blocks:** titles wrap to two lines, or three in narrow blocks (padding tightens to 14pt below 150pt wide). Numbers never wrap.
- **The hover arrow** appears only on large blocks, in the bottom-right corner, and never overlaps text. This is checked against the actual glyph positions.
- **Inspector:** titles, location paths and list rows wrap instead of using "…". A row's context (its parent folder) sits on a second, muted line.
- **Aligned columns:** repeating rows (For you cards, System Data rows, tables) use fixed-width columns for badge, size and action, so values line up regardless of button text.
- **Gallery file names** get two lines.

**Automated checks (run on every mockup change, and to be ported to UI tests in the app)**
- **Clipped text:** any element whose text overflows its box.
- **Block label contrast:** must be at least 4.5:1.
- **Arrow overlap:** the hover arrow against the label's glyphs.
- **Coverage:** in the latest run, 344 views plus 302 file views across both themes, with zero issues and zero script errors.

## 29. Breathing room and natural naming (revision 5)

**Naming.** Sidebar sections use plain language:

| Section | Items |
|---|---|
| Storage | Macintosh HD, Archive SSD |
| Free up space | Suggestions (formerly For you), Duplicates, Junk files, Organize |
| Your Mac | macOS, System Data |
| Over time | Growth, Cleanup history |

- **Lens labels:** Type · App · Age.
- **Colour menu:** "Colour: Type".
- **Inspector headings:** What's inside · Biggest items · Last used · How System Settings sees it.

**Spacing**

| Element | Before | After |
|---|---|---|
| Sidebar rows | 28pt | 30pt |
| Space above section headings | 14pt | 20pt |
| Toolbar height | 52pt | 56pt |
| Map margins | 16pt | 20pt |
| Gap between blocks | 6pt | 8pt |
| Inspector padding | 22pt | 26pt |
| Space between inspector sections | 22pt | 30pt |
| Page side padding | 34pt | 44pt |
| Cards and rows | 14–16pt padding | 18–20pt padding |
| Hero numbers | 40pt | 36pt, tighter tracking |

**Less on screen**
- Mid-size blocks show only their name and size; the percentage appears only on the largest blocks.
- The inspector shows at most 4 "What's inside" rows and 3–4 biggest items.
- The disk summary no longer repeats "Biggest space users", which is what the App lens is for.

**Screens completed.** These replace the placeholders:
- **Duplicates:** groups with Keep / Remove rows; keep the newest, the oldest or the shortest path, or click a row to override. The inspector explains the 3-step match.
- **Junk files:** rules grouped by safety, with checkboxes and a running total.
- **Growth:** a year, 6-month or 3-month chart with a "disk full" line, a "What changed" diverging list, and a forecast in the inspector.
- **Cleanup history:** cleanups by day with Put back, and space freed per month.

**Fixes**
- The inspector never shows empty. Every screen now has inspector content, and if a screen ever had none, the panel and its toggle would hide automatically.
- Switching themes forces a full restyle. A browser glitch had left the History text in dark-mode ink while the page was light; this has been verified across repeated switches on 7 screens.
- Latest audit: 552 views across both themes, with zero clipped text, low-contrast labels, arrow overlaps or empty inspectors, and zero script errors.

## 30. Final pass: every control works, plus three features (revision 6)

**Fixed: every button now does something**
- **Reveal in Finder** in the inspector and Quick Look shows a confirmation.
- **Bulk actions:**
  - "Move N copies to Trash" (Duplicates) and "Move N GB to Trash" (Junk files) animate the items away, update the sidebar totals, and offer Undo.
  - When everything is cleaned, each screen shows a designed empty state ("No duplicates left", "No junk left").
- **System Data › Unlock** opens Settings › Advanced at the administrator helper.
- **Settings:**
  - Add folder and the − buttons edit the excluded-folders list, with Undo.
  - Install, Rebuild, Clear, Reset and New category confirm, and the button turns into its new state ("Installed", "Rebuilding…", "Cleared").
- **Undo:** every "Moved to Trash" toast offers Undo, which actually restores the item and confirms "Put back where it was". Informational toasts have no button.
- **Toasts** now sit above Settings and other overlays.
- **Breadcrumbs** tell apart items with the same name: "Xcode / Xcode · Developer".

**New: Archive SSD (unscanned drive)**
- Clicking an external drive that hasn't been scanned shows "Archive SSD hasn't been scanned", explains that Grain only scans external drives on request, and offers "Scan Archive SSD".
- During the scan, a neutral ring fills.
- **The result:**
  - A capacity bar and the main categories.
  - A cross-disk insight: "18 GB is also on Macintosh HD", which links to Duplicates.
- **Inspector:** capacity, format, connection and last scanned, plus "Open Organize" (offload here) and Eject.

**New: Quick Look**
- **Opening it:** press Space, or double-click a file.
- **The panel:**
  - A large preview (videos show a play button) with name, path, size and last opened.
  - Buttons: Open, Reveal in Finder, Move to Trash.
- **Keys:** ← → browse the files in the folder; Esc or Space closes.

**New: keyboard navigation in the map**
- Arrow keys move a focus ring through the blocks in reading order, and the inspector follows.
- Return zooms in, and Esc goes back.
- Together with ⌘K, ⌘1/⌘2 and ⌘,, the whole app works without a mouse.

**Verification:** an interaction sweep found zero buttons without an action on every screen and in every Settings tab. These flows were each run end to end:
- clean and Undo on Duplicates and Junk files
- the Archive SSD scan
- Quick Look open, browse and close
- map keyboard focus and Return
- all shortcuts

There were no script errors.
- **Render audit after this pass:** 771 views across light, dark and light again (the second switch catches stale theme colours). Zero clipped text, low-contrast labels, arrow overlaps, empty inspectors, stale theme colours or script errors.

**Recommended for the real app (not in the mockup)**
- **Menu bar popover:** free space, a weekly "what grew", and one-click "Clean safe items".
- **Notifications:** an optional low-space alert, and a weekly summary when something big changes.
- **Shortcuts / App Intents:** "How much space is free", "Clean safe junk", "Scan disk", for automations and Siri.
- **Scheduled cleanup:** run safe rules weekly, with a summary afterwards (off by default).
- **Folder actions:** right-click a folder in Finder › "Analyze with Grain" opens it zoomed in.

## 31. Shrink files, Files to review, Time Machine, Live activity (revision 7)

**Files to review** (Free up space). Suggestions are based on *relevance to you*, not on age: an old screenshot you renamed or keep opening stays, and yesterday's loading-screen screenshot doesn't.
- **Two views:** All files · Screenshots.
- **Signals that a file matters (at any age):**
  - renamed, tagged, or moved into a folder you made
  - opened again after it was created, or shared
  - looks like a receipt, ticket, ID, contract, note or diagram (on-device text recognition and image classification with Apple's Vision framework)
  - the only copy
- **Signals that it may not:**
  - never opened again after it was taken or downloaded
  - a near-duplicate (a burst of similar screenshots; the last of each burst is kept)
  - short-lived content: one-time codes, error dialogs, loading screens, directions, delivered parcels
  - already sent in Messages or Mail, or saved on another disk, in iCloud or extracted
  - a newer version sits next to it ("final v2", "copy", "(1)")
  - large and never opened again
- **Groups:**
  - **All files:** Downloaded, never opened · Older versions · Already saved somewhere else · Large and never revisited.
  - **Screenshots:** Only useful for a moment · Near-duplicates · Already sent · Never looked at again (only after a few weeks).
  - **Both views end with "Probably important to you":** files Grain protects and never suggests.
- **Each file shows why** it was suggested. Click to deselect; "Keep these" protects a whole group.
- **Learning** (on device, can be turned off): what you keep or delete adjusts how much each signal counts.
- **Privacy:** nothing is uploaded, and Grain never deletes without you. Everything goes to the Trash with Undo.

**Shrink files** (Organize). Two kinds of method, always labelled:

| Content | Method | Kind | Typical saving |
|---|---|---|---|
| Screen recordings and videos | HEVC (hardware encoder) | visually lossless | 50–70% |
| Screenshots and JPEG photos | HEIC | visually lossless | 40–60% |
| Idle folders and projects | Transparent APFS compression | lossless | 20–50% |
| PDFs and scans | Lossless PDF restructuring | lossless | 10–30% |
| Disk images | Compressed disk image | lossless | 20–40% |
| Uncompressed audio (WAV/AIFF) | Apple Lossless | lossless | 40–60% |
| PNG images | Lossless PNG optimization | lossless | 10–30% |

- **"Lossless only"** hides the visually lossless rows.
- **Compare** shows the original and the result side by side.
- **Originals** of re-encoded media go to the Trash, so it's undoable.
- **Always skipped:** the Photos library, RAW files, apps, iCloud-only files and files that are open.
- **Scheduling:** runs in the background while the Mac is plugged in and idle. Metadata, dates and tags are kept.

**Keep caches out of Time Machine** (Organize)
- Lists rebuildable data Time Machine copies on every backup: Docker, build output and dependencies, DerivedData, simulators and package caches are on by default; local AI models are off by default.
- Excluding uses the standard Time Machine exclusion. Rows can be toggled back on.
- Explains what macOS already skips (caches, Trash, the Spotlight index, swap).

**Live activity** (Over time)
- Folders being written to right now, with a 10-minute total, a sparkline and a rate per folder, refreshed every 1.5 s.
- No blinking; only numbers and sparklines change. Folders growing unusually fast get a "growing fast" tag.
- Click a row to fly to it in the map.
- **Alert:** an optional alert when a folder grows over 5 GB in 10 minutes, with a list of recent alerts. It's built on the FSEvents stream Grain already uses.

**Verification:** all four screens were checked in both themes (27 views) with zero clipped text and no empty inspectors. Every action and Undo was exercised, with no script errors.

## 32. Right panel, notifications and confirmation (revision 8)

**Right panel: data first, never a help page**
- Every screen's panel opens with that screen's numbers as charts:
  - **Donut** with the total in the centre: Suggestions (safe vs review), Duplicates (by kind), Junk files (selected vs not), Files to review (suggested vs protected), Organize (by tool), System Data (by safety level).
  - **Ranked horizontal bars** with labels and values: biggest wins, largest groups, rules, reasons, tools, who's writing, sources.
  - **Before / after bars:** Shrink files (now vs after), Time Machine (backup now vs with the selection), duplicate groups (all copies vs keeping one).
  - **Column charts** for anything over time: Cleanup history by month, System Data over 6 months, Live activity per minute.
  - **Sparkline:** Live activity, total writes.
- **Hover shows detail**, as on the map. Hovering a suggestion, duplicate group, junk rule, file tile, shrink row, Time Machine row, live folder or history item shows its own chart and details:
  - what's included
  - the copies and which one is kept
  - where it is
  - the relevance signals as strength bars
  - before/after
  - per-minute writes

  Each also ends with a "What happens" box. Leaving the list returns to the screen's summary.
- **Explanations** live in one collapsed "How it works" disclosure at the bottom of the panel. Main pages no longer carry explanatory paragraphs under their headline.
- **Chart colours:** safety uses stronger chart tints (safe `#5DCAA5`, review `#EF9F27`, managed `#85B7EB`, protected `#B4B2A9`; darker equivalents in dark mode). The map keeps its soft block tints.

**Notification (after any action)**
- A glass card at the bottom centre of the content area, containing:
  - an icon chosen by action (trash, shrink, Time Machine, protect, exclude, reveal, copy, check)
  - a title, plus a detail line (the part after "·", e.g. the size)
  - **Undo**, in the accent colour
  - a close button
  - a 2pt countdown line
- **Timing:** it lasts 5 s for undoable actions and 2.6 s for informational ones, and hovering pauses the countdown. Undo restores the item and confirms "Put back where it was".

**Confirmation for big deletions**
- Any move to Trash of 10 GB or more (Settings › Cleanup › "Confirm when cleaning more than 10 GB") first shows a centred sheet:
  - a trash icon
  - "Move 121 GB to the Trash?"
  - what's included
  - "You can put everything back from Cleanup history."
  - Cancel and Move to Trash buttons, with Move to Trash focused
- Smaller actions go straight through with the Undo notification. The sheet applies to every delete path: Suggestions, Junk files, Files to review, Duplicates, the file gallery, Quick Look, the right-click menu and System Data.

## 33. Pending design after the 2026-11-08 spec amendments (revision 9, to design before milestones 3 and 4)

The spec was amended on 2026-11-08 (explainable suggestions, evidence-based safety, accounting rules, Storage Health). The behaviour is settled there; these screens still need their visual design, done at the start of the milestone that builds them and checked in the mockup like every earlier revision:

- **Suggestion detail** (milestone 3): what opens when a suggestion row is clicked (e.g. "Docker images and build cache"): the exact folders and files with sizes and last used ("unknown" when not reliably known), why it's suggested (evidence with sources, confidence), what happens if it's removed, whether and how it comes back (automatically / by a shown command / no), tick boxes per item, and per-item Keep / Not now. The plan total follows the ticked items.
- **Confidence and evidence on rows** (milestone 3): how high / medium / low confidence shows next to the safe / review tag without crowding the row.
- **Three numbers** (milestone 3): how size on disk, reclaimable and purgeable are told apart wherever a reclaim total appears (Suggestions header, donut centre, confirmation sheet, System Data). Purgeable is never part of "you could free".
- **Safety correction in the mockup** (milestone 3): "Dependencies and build output in idle projects" is marked `safe` on age in the mockup. Under the amended spec, build output stays `safe` (rebuilt on the next build) but dependencies become `review` (may be needed offline); split the row or mark it review.
- **Live activity** (milestone 4): extends §31 with a timeline of writes by owning app and by folder, the fastest-growing folders, and background writers writing unusually much. Attribution is by folder ("Docker's data"), and the UI says so.
- **Storage Health** (milestone 4): a new screen under Over time (likely the first item, above Growth): a calm overall status ("Storage is behaving normally" / "2 things look unusual"), explained findings with evidence and a suggested action, each dismissable, and the forecast. Decide whether "Full in about 4 months" in the sidebar card links here.

## 34. Suggestions, three numbers and the safety correction (revision 10, 2026-11-09)

Designs §33's milestone 3 items. Chosen in the visual companion; the screens are kept in [`docs/mockups/m3a/`](../mockups/m3a/) and folded into the main mockup during milestone 3a. Behaviour is in the 3a spec ([`2026-11-09-m3a-system-reclaim-design.md`](../superpowers/specs/2026-11-09-m3a-system-reclaim-design.md)).

- **Confidence and evidence on rows** (`confidence-on-rows.html`, option C): under the reason, one evidence line in ink3 11 pt (strongest evidence in ink2 500 · its source, e.g. "Last opened 12 April · Spotlight"). Beside the safety tag, three 5 pt confidence dots (3 / 2 / 1 filled at 0.9 opacity, the rest at 0.25); hover gives "High confidence: 3 signals agree". Rows grow by about 14 pt.
- **Three numbers** (`three-numbers.html`, option A): one headline number, always reclaimable ("You could free 58 GB"). On-disk shows beside it in ink3 12 pt only when it differs ("of 61 GB on disk · 3 GB is shared with other files"). Purgeable never sits beside it: it gets its own grey pill with a dashed-circle icon ("Also 4.0 GB purgeable · macOS frees it by itself"). The confirmation sheet shows "Frees" (bold), "Size on disk" and the shared line when they differ. Donut centres show reclaimable labelled "frees"; a row's size is what it frees, with on-disk in its hover text.
- **Suggestion detail** (`suggestion-detail.html`, option A): opens in place like a zoom, with a breadcrumb back to Suggestions. The main area holds a title, safety tag, confidence dots and wording ("Fairly sure · 2 of 3 signals"), then a table: tick box, item and path (mono), Last used ("unknown" in ink3 when not reliable), Frees, Keep · Not now links. The footer reads "N of M ticked", "Frees X GB" (bold) and the action ("Move to Trash" or "Run <tool> command…"). The inspector holds "Why Grain suggests this": Evidence (✓ reliable, ? missing, source right-aligned in ink3), "If you remove it", "Comes back" (with the command in a mono box when there is one), and the Rule with a link to Settings › Cleanup.
- **Safety correction:** "Dependencies and build output in idle projects" becomes two rows: "Build output in idle projects" (safe) and "Dependencies in idle projects" (review, "Downloaded again with npm install"). Unavailable simulators move to review (their data doesn't come back).
- **System Data "Needs an administrator":** the Unlock button is shown disabled with "Comes with the admin helper" until milestone 4.
