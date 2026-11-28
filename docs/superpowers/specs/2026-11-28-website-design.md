# Grain website: design

Status: the user approved the layout in the browser mockup (`page-a-full-v2.html`, direction A, "hand-made") on 2026-11-28.

## Intent

A one-page site for Grain whose design comes from the product itself, the way the user's two references do: [TwinDesk](https://twin-desk.vercel.app/) is a sketchbook because it's about everyday devices getting along, and [Ardia](https://ardia.dev/) is a calm painted field because it's a browser that stays out of your way.

Grain's idea is "your Mac's disk, explained": chaos becoming clear. The site's signature artwork is the app's own scan animation, where grains of sand settle into a map of the disk, drawn by hand.

Visitors should feel **calm, trustworthy, and like they finally understand what's on their Mac** (the user's words).

## Goals

1. Build interest before and at launch.
2. Earn GitHub stars.
3. Send people to download the `.dmg` from GitHub Releases.

## Non-goals

- Email collection, accounts or analytics. "Tell me at launch" means GitHub's *Watch › Custom › Releases*.
- A blog, docs site or changelog page. Those link to the repo.
- More than one page, and a localised version.

## Anti-goals: what would make this a failure even if it works

- **It looks AI-generated.** The user rejected two rounds for this. Banned outright:
  - a dot before a label
  - ticked feature lists
  - pill buttons with soft glows
  - a star "pill" in the nav
  - a big serif headline with one word in coloured italics
  - Caveat as the handwriting font
  - three-part "rhythm" copy
  - em dashes
  - every section having the same shape
- **It tracks visitors.** No third-party requests except the GitHub API call for the star count and release. No Google Fonts, no analytics.
- **It overpromises.** The unsigned `.dmg` is explained honestly next to the button, never hidden.

## Constraints

- Static files only: `site/index.html`, `site/styles.css`, `site/main.js`, `site/fonts/`, `site/img/`. No framework, bundler or npm.
- Hosting: **Vercel** (the user's choice), as a static project with its root directory set to `site/`, no framework preset and no build command. The user connects the repo to Vercel. A `site/vercel.json` sets clean caching headers and nothing else.
- Works in current Safari, Chrome and Firefox, from 360 px wide to 1920 px and up.
- Honours `prefers-reduced-motion`: show the settled map with no falling grains.
- Accessible: real text, sensible headings, alt text on the art, keyboard-usable questions and links, contrast of at least 4.5:1 for body text.
- Fast: under about 300 KB before fonts. The canvas animation stops once the grains have settled.
- Copy: sentence case, plain words, hyphens or commas instead of em dashes, and the specific voice from the mockup.

## Approaches considered

| | Approach | Trade-off |
|---|---|---|
| **Picked** | Plain static HTML, CSS and JS in `site/`, hosted on Vercel | Faithful to the approved mockup, with no dependencies and nothing to keep updated. Some repetition in the markup, which is fine for one page. |
| | Astro static site | Nicer components and image handling, but it adds Node, a build step and dependencies for one page. |
| | Next.js on Vercel | Same host, but overkill for one static page, and its defaults pull toward the template look the user rejected. |

## Design (as approved in the mockup)

### Visual language

- **Paper:** `#F1EBDF` with a faint fibre texture (SVG noise, multiply).
- **Colours:** ink `#1F1C18`; soft text `#5D564B`; faint `#9A9080`; pen notes `#8A5A2B`; one warm accent `#C7853F`, used only for the marker underline and the Storage Health bar. Watercolour washes for the categories: Photos `#7FA391`, Apps `#7690B3`, Developer `#B07C86`, System Data `#B5A78D`, Videos `#C08C6A`, Documents `#8DA77A`, macOS `#A39E92`, Music `#A88FB0`, Caches `#C7A46E`, Other `#B7AF9F`.
- **Type, self-hosted (all SIL OFL):**
  - Bricolage Grotesque (700 and 800) for the headline, headings, wordmark, buttons and nav
  - Newsreader (400, 500, italic) for body text
  - Nanum Pen Script for pen notes
- **Hand-made marks:** an SVG displacement filter (`#wob`) makes outlines wobble like pencil, and a watercolour filter (`#wash`) does the block fills. Arrows and notes are drawn as SVG paths. Cards have small offset paper shadows (`5px 6px 0`), never blurred glows.
- **Buttons:** one dark rectangular button with a 5 px radius and a small italic second line. The secondary action is an underlined text link.

### Sections, in order

1. **Header:** the wordmark "Grain" with a pen-drawn full stop; on the right, *How it works*, *GitHub* and *Download* as underlined words.
2. **Hero:**
   - "Your Mac's disk, explained." with a marker underline under "explained."
   - Lede: "System Settings calls 108 GB of your Mac "System Data" and leaves it at that. Grain opens it up, tells you what each thing is, and only ever moves things to the Trash, so you can always put them back."
   - The download button, "or star it on GitHub · {count}", and the pen note "not signed by Apple yet. two clicks to open it, we'll show you how" (linking to the steps).
   - Right: the canvas animation, where about 3,000 grains fall and settle into the pencil-sketched treemap. Then the watercolour washes, labels and pen notes fade in: "27 GB of this rebuilds itself" and "the mystery 38 GB, opened up".
3. **The problem:** "Your Mac is full. System Settings shrugs." over a hand-drawn System Settings storage bar, with the pen note "108 GB of ... what, exactly?".
4. **Inside System Data:** the heading stays in place on the left ("Every piece, named and explained." plus a short paragraph); on the right, a field-guide list of five items, each with a name, size, explanation and underlined label. Margin note: "the easy win".
5. **The promise:** a taped paper letter, "Grain never deletes anything.", signed "- Grain", with a sketched bin and a "put back" arrow.
6. **Over time:** the sketched Storage Health card (Docker +15 GB against a dashed usual-week line), next to "It notices when something's off." and the menu bar gauge note.
7. **Measured:** "Fast enough to forget it's there." with four numbers in a ruled row (24 s, 36 ms, 1.8%, 0), small print on how they were measured, and the pen aside "yes, the 8 GB one".
8. **Getting Grain** (`#download`): the honest unsigned note, the button, "or build it yourself", and four pen-numbered steps (drag to Applications; Privacy & Security › Open Anyway; Full Disk Access; build from source).
9. **Fair questions:** five native `<details>` items.
10. **End:** "Find out what's really on your Mac." with the button, the star link, the note "it takes about 25 seconds", and the footer (MIT licence; GitHub, Changelog, Security, Contributing).

### Behaviour

- **Download button:**
  - On load, `main.js` asks the GitHub API for the latest release (`/repos/ajayuhjain89/grain/releases/latest`). If a `.dmg` asset exists, the button links to it and shows the version ("Download Grain 0.1.0").
  - If there is no release, or the request fails, the button says "Get notified at launch". It links to the repo, and the note explains *Watch › Custom › Releases*.
  - The page never shows a broken download.
- **Star count:** from `/repos/ajayuhjain89/grain` (`stargazers_count`), formatted like "1,204". It's hidden if the request fails. No other network requests.
- **Animation:** starts when fonts are ready and the hero is in view, takes about 3 s to settle, then the canvas stops redrawing. It re-runs on resize, with debouncing. With reduced motion, it draws the final state at once.
- **Small screens (under 900 px):** the hero stacks, with the text first and the art below. The field-guide heading stops staying in place. The number row becomes 2 by 2. Margin notes move inline or hide.

## What's left to the builder

- Exact breakpoints and how the art scales at each width.
- The `<meta>` tags: description, Open Graph image, favicon (the small gauge mark, drawn as SVG).
- `vercel.json` details, and committing the font files (WOFF2, with the OFL licence).
- How the sketched bin, arrows and gauge are drawn, in the mockup's style.
- Calls made by me, not the user:
  - plain static over a framework
  - self-hosted fonts
  - "Get notified at launch" as the no-release state

  Vercel is the user's choice.

## Decisions from the builder check

1. **Copy is the approved text, with the figures made consistent.**
   - The four measured numbers are real and come from the repo: 24 s to map 2.3 million files, 36 ms for 1,000 folders, 1.8 % average CPU in the menu bar, and 0 network connections. Use "1.8%" everywhere ("about 2%" in the Over time note becomes "about 1.8%"). "about 25 seconds" in the end note stays: it matches the README and is a fair rounding of 24 s.
   - "Grain never talks to the internet" is true of the app. The site's own requests are a separate thing.
2. **One example Mac throughout** (my call). Every disk figure on the page describes the same made-up 494 GB Mac:
   - **Used 390 GB, free 104 GB.** Photos 64, Apps 60, Developer 45, **System Data 108**, Videos 31, macOS 26, Documents 22, Music 14, Caches 11, Other 9 (all GB).
   - **The hero treemap uses these sizes.** System Data is now the biggest block, and its pen note says "the mystery 108 GB, opened up".
   - **The second hero note moves to Photos:** "Grain never touches this one". This is true: the Photos library is protected.
   - **The lede says "108 GB", and the problem section's settings bar uses the same split.** Its header reads "390 GB of 494 GB used".
   - **The field-guide items all live inside System Data:** Xcode build data 27 GB, Docker's virtual disk 21 GB, Time Machine snapshots 14 GB, iOS simulators 9.4 GB and Slack's cache 2.6 GB. Together that's 74 of the 108 GB.
   - **A small faint caption under the hero art** says: "an example Mac".
3. **Images:**
   - The Open Graph image (1200×630) is a JPEG of the settled hero art (`site/img/og.jpg`, under 300 KB). The controller makes it after the build by rendering the page and capturing that region. The builder leaves a `site/img/og.jpg` slot and the meta tags.
   - The favicon is an SVG of the small gauge mark.
   - `docs/images/*` (the README screenshots) aren't used on the site.
4. **Links:**
   - The repo is public.
   - *How it works* goes to `#inside` (the System Data section). *Download* goes to `#download`. *GitHub* goes to `https://github.com/ajayuhjain89/grain`.
   - The footer links go to the repo's files on `main`: `CHANGELOG.md`, `SECURITY.md` and `CONTRIBUTING.md`.
5. **Small screens** (my call, the same art scaled):
   - Under 900 px, the hero stacks. The art keeps its proportions at full width, and a label shows only if its block is at least 70 px by 44 px.
   - The hero pen notes and the field-guide margin note hide under 700 px. The "example Mac" caption stays.
6. **No-release state.** Every download control switches together: the nav *Download*, the hero button, the Getting Grain button and the end button.
   - **Before the first release:**
     - the buttons read "Get notified at launch" and link to the repo
     - the pen note under the hero button reads "first release is on its way. watch the repo to hear about it"
     - Getting Grain opens with: "The first release is on its way. To hear about it, open the repo and choose Watch › Custom › Releases. Until then, you can build it yourself."
     - steps 1 to 3 appear under a faint "When it's out" label, and step 4 (build it yourself) shows normally
   - **After a release:** the release copy shown in the mockup.
7. **The release asset:**
   - Use the first asset whose name ends in `.dmg`, preferring one whose name contains `universal`.
   - The version comes from `tag_name` with any leading `v` removed. The button reads "Download Grain 0.1.0".
   - "macOS 15 and up, Apple Silicon or Intel" is hard-coded.
8. **Fonts:**
   - Download WOFF2 files from upstream (the Google Fonts CSS2 API or the projects' own repos). Use the Latin subset and static weights: Bricolage Grotesque 700 and 800, Newsreader 400, 400 italic and 500, Nanum Pen Script 400.
   - Commit them to `site/fonts/` with `OFL.txt`. Fetching them is the build's only network use.
