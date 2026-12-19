# Puhdater — design

Date: 2026-12-19
Status: approved 2026-12-19, built

## Intent

Peter (GitHub: `H4ck3rPr0G4m3r`) ships several Windows apps through GitHub
Releases: BettrFTHR, Boarder, MacroForge, Motwi, and soon Resona. Today a user
who wants the newest version has to find the repo, open Releases, pick the
right `.exe`, and run it. Puhdater replaces that with one app: open it, see
which of Peter's apps you have and which have updates, click once.

It is for **anyone who has any of Peter's apps**, not just Peter. It doubles
as a small, quiet showcase of everything else he has made, with an Install
button next to each app.

## Goals

- One click to update an installed app; one click to install a new one; an
  "Update all" when more than one update is waiting.
- Picks up new apps automatically. When a repo gets its first Windows
  installer release (e.g. Resona), every Puhdater user sees it the next time
  they open the app, with no Puhdater update required.
- Polished UI, consistent with the quality of Peter's other Tauri apps.
- Light and fast: small download, opens in well under a second, results on
  screen within a couple of seconds on a normal connection.
- No login, no account, no API key.
- Puhdater updates itself through its own list.

## Non-goals

- Running in the background, starting with Windows, tray icon, scheduled
  checks, toast notifications. Users open it when they want it.
- Building apps from source. Repos without a Windows installer in their latest
  release don't appear.
- Uninstalling apps (Windows' own "Apps & features" does that).
- Rollback / choosing older versions.
- Non-Windows platforms.

## Anti-goals (failure even if it "works")

- **Annoying.** No popups on launch, no nag banners, no "you haven't installed
  X yet!" prompts, no marketing tone. The catalog of not-installed apps is
  present but calm and secondary to what the user came for.
- **Heavy or slow.** A splash screen, a multi-second blank window, or a
  50 MB download defeats the point.
- **Wrong about versions.** Telling someone an update exists when it doesn't
  (or vice versa) destroys trust quickly.
- **Running something unverified.** It downloads and executes installers, so it
  must only run what it fetched from Peter's own releases, intact.

## Approaches considered

1. **Tauri 2 (Rust core + web UI)** — chosen. Same stack as BettrFTHR and
   Boarder, so tooling and release process are familiar. HTML/CSS makes the
   polish cheap. ~3–6 MB, sub-second start. Uses WebView2 (built into
   Windows 11 and up-to-date Windows 10).
2. **Pure native Rust UI (egui / Slint)** — smallest and fastest, but polish
   is far more work and egui reads as a developer tool. Rejected for the
   polish requirement.
3. **.NET (WPF / WinUI 3)** — most native look, but needs a .NET runtime or a
   60 MB+ self-contained bundle. Rejected for size; matches nothing else Peter
   builds.

Peter picked **1**.

## Decided

- **Stack:** Tauri 2. Rust backend does all network, registry, download and
  process work; the web frontend is presentation only.
- **Distribution:** a single portable `Puhdater.exe` attached to Puhdater's
  own GitHub release. No installer.
- **Self-update:** Puhdater appears in its own list and updates itself.
- **Scope of catalog:** all of Peter's apps, installed or not, each with
  Install / Update / Up to date.
- **Repo visibility:** `H4ck3rPr0G4m3r/puhdater` becomes **public** (it is
  private today). Users' copies of Puhdater fetch its releases and
  `catalog.json` anonymously, which only works on a public repo. The NPZ
  licence is added before the switch. This is an explicit exception to
  Peter's default of private repos for Windows apps.

## How it works

### 1. Discovering apps

- The owner (`H4ck3rPr0G4m3r`) is compiled in.
- On launch: `GET /users/H4ck3rPr0G4m3r/repos` (public repos only — that's all
  an anonymous user can see anyway), skip forks and archived repos, then
  `GET /repos/{owner}/{repo}/releases/latest` for each.
- A repo is an **app** if its latest non-draft, non-prerelease release has a
  Windows installer asset: `.exe` or `.msi`. Prefer an asset whose name
  contains `setup` or ends in `.msi`; skip assets containing `portable`.
  (MacroForge ships both `MacroForge_1.0.1_x64-setup.exe` and
  `MacroForge-portable.exe`; the setup one is used.)
- Puhdater's own repo is discovered the same way, except its asset is the
  portable `Puhdater.exe` (special-cased by repo name).
- Request the repo list with `per_page=100` and follow pagination.
- Anonymous GitHub API limit is 60 requests/hour per IP. Today that's 1 + 9
  requests per refresh. To stay well inside it:
  - Cache every response on disk with its `ETag`; send `If-None-Match`.
    304 responses don't count against the limit.
  - Show the cached catalog immediately on launch, then refresh in place.
  - If rate-limited or offline, keep showing the cache with a quiet
    "last checked …" note. Never an error dialog.
  - If a refresh fails partway, keep the rows that did succeed and keep the
    cached data for the rest (builder's call).
  - First launch with no cache: the window paints at once with skeleton rows
    and fills them as responses arrive. The "last checked" note only shows
    when data is stale or the refresh failed (builder's call).

### 2. Optional overrides file

A small `catalog.json` in the Puhdater repo, fetched from
`raw.githubusercontent.com` (not API-rate-limited). Everything in it is
optional; with no entry, a repo is handled purely by discovery. Per repo:

- `hidden` — keep a repo out of the list even though it has an installer.
- `displayName`, `icon` (URL), `blurb` (overrides the repo description).
- `match` — extra names to match in the Windows installed-programs list, for
  when an app's installed name differs from its repo name.

This is the escape hatch for oddities; the normal case (Resona gets an
installer) needs no edit here.

### 3. Detecting what's installed

- Read the Windows uninstall registry keys:
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall`,
  `HKLM\...\Uninstall`, and `HKLM\Software\WOW6432Node\...\Uninstall`.
- Match `DisplayName` to repo name (case-insensitive, ignoring spaces,
  punctuation and trailing version numbers), plus any `match` aliases.
- Installed version = `DisplayVersion`.
- Verified on Peter's machine (2026-12-19): BettrFTHR, Boarder and MacroForge
  all write per-user keys under HKCU with `DisplayName` exactly equal to the
  repo name, `DisplayVersion` equal to the installer-filename version
  (Boarder `0.1.3`, BettrFTHR `1.4.1`), and `DisplayIcon` pointing at the app
  exe (quoted — strip quotes). Motwi's installer is Inno Setup 6, which writes
  a standard `{AppName}_is1` key under the same roots.
- Portable copies (e.g. `MacroForge-portable.exe` run from Downloads) can't be
  detected and show as not installed. Acceptable.

### 4. Comparing versions

Peter's tags and installer filenames don't always agree (Boarder release tag
`v1.0.3` ships `Boarder_0.1.3_x64-setup.exe`; MacroForge tag `v1.0.0` ships
`MacroForge_1.0.1_x64-setup.exe`). The installer's own version matches what
lands in the registry, so:

- **Latest version** = version parsed from the installer **filename**
  (first `\d+(\.\d+)+` run); fall back to the release tag if none.
- Compare with `DisplayVersion` using semver-ish numeric comparison
  (missing parts = 0, 3- or 4-part versions both fine, a `-suffix` sorts
  before the same version without one). None of Peter's current releases use
  suffixes or 4-part versions.
- If either side can't be parsed, compare release date against the
  registry's `InstallDate` as a last resort; if still unsure, show
  "Reinstall latest" rather than claiming an update exists.

### 5. Installing / updating

1. Download the asset to `%LOCALAPPDATA%\com.h4ck3rpr0g4m3r.puhdater\downloads\` with a progress
   bar on the app's row.
2. Verify the SHA-256 against the asset's `digest` field from the GitHub API
   (GitHub provides `sha256:…` for release assets; confirmed present on
   Peter's current releases). Mismatch → delete, show a failure on that row,
   never run it. If no digest is provided, verify size only.
   Trust model (builder's call): this protects against corrupted or tampered
   downloads in transit, not against a compromised GitHub account — the same
   level of trust as a user downloading from the Releases page by hand.
   Downloads only ever come from `github.com` / `objects.githubusercontent.com`
   URLs returned by the API for repos owned by `H4ck3rPr0G4m3r`; `catalog.json`
   can't introduce download URLs, and its `icon` URLs are only ever shown as
   images.
3. If the target app is running, say so on its row and offer "Close & update";
   don't kill it silently. "Running" = a process whose image path equals the
   exe in the registry's `DisplayIcon` (or lives under `InstallLocation`).
   If neither is present, skip the check; the installers themselves detect a
   running app (Tauri NSIS prompts to close it) (builder's call).
4. Run the installer as quietly as its type allows:
   - NSIS (Tauri's default; detect via the Nullsoft marker in the exe) →
     passive mode (progress window, no prompts).
   - Inno Setup (Motwi, confirmed Inno Setup 6) → `/SILENT /SUPPRESSMSGBOXES /NORESTART`.
   - MSI → `msiexec /i … /passive`.
   - Unknown → run normally with its own UI.
   Puhdater itself runs un-elevated; an installer that needs admin raises its
   own UAC prompt.
5. Wait for exit, re-read the registry, update the row. Delete the downloaded
   installer on success. If the exit code is non-zero, or the registry version
   didn't change, show "Installer closed without updating" with a Retry
   button. No timeout: passive installers show their own progress, and
   interactive ones are in the user's hands (builder's call).
6. "Update all" runs updates one at a time (installers don't like running in
   parallel).

### 6. Self-update

Puhdater's row works like any other, but the action is: download the new
`Puhdater.exe`, verify it, rename the running exe to `Puhdater.old.exe`,
put the new one in its place, relaunch, and delete `.old` on next start.
The new exe is downloaded into the same folder as the running exe (as
`Puhdater.new.exe`), so every rename happens on one volume. If that folder
isn't writable (e.g. someone put it in Program Files), the row says
"Can't update here: move Puhdater to a folder you own" and links to the
release page. No helper process (builder's call).
Rule order for Puhdater's own asset: the repo-name special case runs before
the general "skip `portable`" rule.
If Puhdater has an update, it sits at the top of the list like any other
update, with no modal.

### 7. UI

One window, one list, three calm sections:

```
┌─────────────────────────────────────────────┐
│  Puhdater                       ⟳  checked now │
├─────────────────────────────────────────────┤
│  UPDATES (2)                   [ Update all ]  │
│  ▣ Boarder      0.1.2 → 0.1.3    [ Update ]   │
│  ▣ BettrFTHR    1.4.0 → 1.4.1    [ Update ]   │
├─────────────────────────────────────────────┤
│  INSTALLED                                     │
│  ▣ MacroForge   1.0.1            Up to date    │
├─────────────────────────────────────────────┤
│  MORE APPS                                     │
│  ▣ Motwi    AI-assisted Twitch chat mod  [Install] │
│  ▣ Resona   Real-time GPU voice changer  [Install] │
└─────────────────────────────────────────────┘
```

- Sections with nothing in them are hidden.
- Each row: icon, name, version info, one action button. Clicking the row
  expands a one-line description, release notes excerpt, and links to the
  GitHub repo / release page.
- "More apps" uses the repo description (or `blurb`). Lower visual weight than
  the first two sections, so it reads as "here's what else exists", not an ad.
- Icons: `icon` override, else look for a conventional icon file in the repo
  via raw.githubusercontent (e.g. `assets/icon.png`, `icon.png`, `src-tauri/icons/128x128.png`),
  else the icon from the installed exe, else a monogram tile.
- Visual direction follows the Design skill at build time; it must not look
  like a generic AI dashboard.

## Constraints

- Windows 10/11 x64. WebView2 assumed present (it is on Win11 and current
  Win10). The portable exe can't bootstrap WebView2; if it's missing, show a
  plain native message box linking to Microsoft's WebView2 download.
- The exe is unsigned for now, so first run triggers SmartScreen ("More info →
  Run anyway"). Code signing is out of scope.
- Puhdater must not need admin rights itself.
- Licence: Peter's NPZ Source Licence 1.0 (`LicenseRef-NPZ-SL-1.0`), added from
  the licence repo templates.

## Left to the builder

- Exact silent/passive flags per installer type, verified against Peter's real
  installers (Tauri NSIS for BettrFTHR/Boarder/MacroForge; Motwi's installer
  type is unknown until inspected).
- Frontend framework choice inside Tauri (plain TS vs. a small framework); keep
  the bundle small.
- Exact name-normalisation rules for registry matching.
- Cache format and location under `%LOCALAPPDATA%\Puhdater\`.
- The release workflow that produces `Puhdater.exe` (local build + `gh release`
  is fine to start).
