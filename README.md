# ModSmith

**A native Linux mod manager, BodySlide/Outfit Studio replacement and modding toolkit for Fallout 4 — plus mod management for Cyberpunk 2077 and Starfield.** Built in Rust, ships as an AppImage, and includes a JSON CLI for headless automation.

Full operation, key bindings, workflows and limitations are documented in the **[ModSmith Manual](docs/MANUAL.md)**.

## What ModSmith can do

### Mod management
- **Fallout 4, Cyberpunk 2077 and Starfield:** install `.zip`/`.7z`/`.rar` mods, step-by-step FOMOD installer wizard with option descriptions, profiles, categories, load order, hardlink/copy deployment, purge, backups and DLL parking. Compact single-row toolbar with a **More...** menu, a **Tools** menu for Materials/Records/MenuMaker/Settlements/Item Sorter/MenuRepair, global minimum 12 px UI text, and search boxes with a clickable `[x]` clear button.
- **Native Item Sorter (Fallout 4):** build your own Fallout 4 item sorter ESP and own FallUI TagConfiguration/Categories XML from the active load order, with built-in heuristics and custom keyword rules; no FIS or Complex Sorter needed. Only FallUI Inventory + Icon Library are required for display/icons. Accessible under **Tools → Item Sorter...** and `modsmith itemsort build` (use `--keep-fis` to keep an existing FIS config). Rebuilds reuse the existing sorter mod and resolve localized string tables.
- **Fallout 4 plugin load order:** generates `Plugins.txt`/`UserDownloadedContent.txt`, supports plugin rules and optional LOOT sorting.
- **Nexus Mods:** downloads with progress, `nxm://` links, collections, Update from Nexus and full Reinstall (with FOMOD choice), API key/usage display, and a configurable downloads folder preference (e.g. on a backup drive).
- **FOMOD wizard:** option images from `<image path="...">` in ModuleConfig.xml (JPG/PNG/BMP/GIF) are shown in the Option Details panel.
- **Migration:** import MO2, Vortex and Wabbajack profiles; export/import standalone ModSmith profiles.
- **Bethesda INI editor** and game prerequisite checks (F4SE, REDmod, SFSE) with Steam launch-options helper.

### Fallout 4 modding tools
- **Studio:** native BodySlide slider editing with live textured 3D preview, presets, outfit editing, conforming, weight painting, mashups, CBBE conversion, mod building and complete batch builds.
- **Materials:** material swapping, texture bundling and dynamic workbench-skin/ARMO plugin generation.
- **Records & Conflicts:** xEdit-style plugin/record browser, conflict inspection, record overrides/creation and ITM/UDR cleaning.
- **MenuMaker / MenuRepair:** custom workshop menus and repair of broken workshop menu lists.
- **Precombines & Settlements:** precombine audit, optional Precombines Baker integration, settlement discovery, scoped precombine/previs patches and an optional in-game MCM helper mod.
- **Merge assets:** combine loose files and extracted FO4 BA2 contents into a new PATCHES mod.

## Install on Linux

Supported on **x86_64 Linux** (including Steam Deck Desktop Mode). Root is not required.

```sh
curl -fsSL https://raw.githubusercontent.com/madmedicnl/modsmith/master/install.sh | bash
```

The installer downloads the latest AppImage into `~/.local/share/ModSmith/`, verifies its SHA-256 checksum, and creates the `modsmith` CLI wrapper, GUI starter for Steam, desktop entry and `nxm://` handler.

Manual AppImage launch:

```sh
chmod +x ModSmith-2.1.6-x86_64.AppImage
./ModSmith-2.1.6-x86_64.AppImage
```

No `--dir` or `--set` arguments are needed. If FUSE 2 is unavailable, run with `APPIMAGE_EXTRACT_AND_RUN=1`. For manual installation, troubleshooting, paths and game setup, see the [Manual](docs/MANUAL.md).

## PC → Steam Deck: port a profile

Move an existing ModSmith setup from a PC to a Steam Deck with a profile archive:

1. **On the PC**, export the profile from **Mods → Export...**, or via CLI:
   ```sh
   modsmith profiles export fallout4 --out /path/fallout4-modsmith.zip
   ```
2. **Transfer** `fallout4-modsmith.zip` to the Deck (USB drive, SMB/network share, `scp`, etc.).
3. **On the Steam Deck**, start ModSmith in Desktop Mode and import from **Mods → Import...**, or via CLI:
   ```sh
   modsmith profiles import /path/fallout4-modsmith.zip --name fallout4
   ```
4. In ModSmith check the game location under **Settings**, then run **Deploy** and **Sync Plugins** (CLI: `modsmith deploy --profile fallout4` and `modsmith plugins sync --profile fallout4`).

The profile archive includes enabled mods, exact load order, FOMOD metadata, collection state and INI tweaks. Game install paths, Proton prefix paths, downloads and FOMOD `raw/` sources are not included. Later FOMOD reconfiguration on the Deck needs the source archive again. Full details are in the [Manual, section 7q](docs/MANUAL.md#7q-standalone-modsmith-profile-archive-exportimport-for-steam-deck).

## Links

- [Manual](docs/MANUAL.md)
- [Releases](https://github.com/madmedicnl/modsmith/releases)
- [Nexus Mods page](https://www.nexusmods.com/fallout4/mods/4943507470469)
- License: GPL-3.0-or-later
