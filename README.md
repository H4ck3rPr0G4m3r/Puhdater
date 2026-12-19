<img src="assets/icon.svg" width="64" height="64" alt="">

# Puhdater

[![Licence: NPZ-SL-1.0](https://img.shields.io/badge/licence-NPZ--SL--1.0-dc2626)](https://github.com/H4ck3rPr0G4m3r/licence/blob/v1.0/LICENSE.md)

One small app that installs and updates all of my Windows apps
(BettrFTHR, Boarder, MacroForge, Motwi and whatever comes next) with one click.

- **Portable.** Download `Puhdater.exe` from [Releases](https://github.com/H4ck3rPr0G4m3r/puhdater/releases/latest) and run it. Nothing to install.
- **Finds new apps by itself.** Any of my public repos whose latest release has a Windows installer shows up automatically.
- **Knows what you have.** It reads the same installed-programs list Windows uses, so it shows real versions.
- **Safe downloads.** Every installer is checked against the SHA-256 checksum GitHub publishes before it runs.
- **Stays out of the way.** No background process, no tray icon, no notifications. Open it when you want it.
- **Updates itself** through its own list.

Windows may show a SmartScreen warning the first time (the exe isn't code-signed yet): choose **More info → Run anyway**.

## How it decides things

| Question | Answer |
| --- | --- |
| Which repos are apps? | Public, non-fork repos of `H4ck3rPr0G4m3r` whose latest release has a `.exe`/`.msi` installer. Setup installers win over `-portable` builds. |
| What's the latest version? | The version in the installer's filename (falls back to the release tag). |
| What's installed? | `DisplayName` / `DisplayVersion` from the Windows uninstall registry keys (HKCU and HKLM). |
| How does it install? | NSIS installers run with `/P` (passive, Tauri's installers), Inno Setup with `/SILENT`, MSI with `/passive`. Anything else runs normally. |

### `catalog.json`

Optional overrides, read from this repo's default branch. Usually not needed.

```json
{
  "apps": {
    "SomeRepo": {
      "hidden": true,
      "displayName": "Some App",
      "icon": "https://raw.githubusercontent.com/H4ck3rPr0G4m3r/SomeRepo/main/icon.png",
      "blurb": "One-line description shown in Puhdater",
      "match": ["Name it registers under in Windows"]
    }
  }
}
```

## Building

Needs Rust and Node.js.

```sh
npm install
npm run dev     # run with hot reload
npm run build   # -> src-tauri/target/release/puhdater.exe
cargo test --manifest-path src-tauri/Cargo.toml
```

To check the UI without the backend, open `ui/index.html` through any static server and add `?demo=normal|offline|error|empty|messages|busy|loading`.

## Releasing

Build, rename `puhdater.exe` to `Puhdater.exe`, and attach it to a GitHub release whose tag is the version (e.g. `v0.1.1`). Bump `version` in `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json` first: Puhdater compares its own version with the latest release tag.

## Licence

Copyright © 2026 Nagy Péter Zalán (H4ck3r_pr0_g4m3r).

This project is licensed under the
[NPZ Source Licence 1.0](https://github.com/H4ck3rPr0G4m3r/licence/blob/v1.0/LICENSE.md)
([summary](https://github.com/H4ck3rPr0G4m3r/licence/blob/v1.0/SUMMARY.md)).
You may use and modify it for personal use. You may publish your own
project based on it only if you have changed it substantially and you
give credit. Commercial use requires permission. Email
nagy.peter.zalan@gmail.com.

Icons: [Phosphor Icons](https://phosphoricons.com) (MIT).
