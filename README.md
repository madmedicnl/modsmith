<p align="center">
  <img src="assets/modsmith-logo-256.png" alt="ModSmith logo" width="160">
</p>

# ModSmith

**Linux-native mod manager and integrated BodySlide / Outfit Studio replacement for Fallout 4**, with Cyberpunk 2077 mod/collection support and Starfield detection. Built in Rust, Wayland-native, Steam Deck-friendly, and fully scriptable through a headless JSON CLI.

> **Beta / pre-release:** core mod management, the Fallout 4 Studio and Material Swap flows are usable, but some features are still under in-game verification and some compatibility limits remain (see [Status & limits](#status--limits)).

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
[![Platform: Linux x86_64](https://img.shields.io/badge/platform-Linux%20x86__64-lightgrey)](#install)

## Screenshots

![ModSmith Mods & Profiles with a live Fallout 4 profile](docs/screenshots/01-mods.png)
*Mods & Profiles — enable, order and deploy a full mod list.*

![ModSmith Studio with Fallout 4 BodySlide sliders and live 3D preview](docs/screenshots/02-studio.png)
*Studio — BodySlide-compatible sliders with live textured 3D preview.*

![ModSmith Material Swap workspace with material library and live preview](docs/screenshots/03-materials.png)
*Material Swap — assign materials to outfit slots and preview them live.*

![ModSmith Studio Edit mode with shape list and mesh tools](docs/screenshots/04-studio-edit.png)
*Studio Edit mode — shape list, vertex tools and mesh editing.*

## Download (beta AppImage)

Grab the latest **x86_64 AppImage** from [GitHub Releases](https://github.com/madmedicnl/modsmith/releases/tag/v0.1.0-beta.1).

```sh
chmod +x ModSmith-0.1.0-beta.1-x86_64.AppImage
./ModSmith-0.1.0-beta.1-x86_64.AppImage
```

- Launch the full **Mods / Studio / Materials** GUI by default.
- Run the headless CLI from the same AppImage: `./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json games detect` (or `--cli --help`).
- If your desktop has no FUSE 2 runtime installed, run with `APPIMAGE_EXTRACT_AND_RUN=1 ./ModSmith-0.1.0-beta.1-x86_64.AppImage` (or use `--appimage-extract-and-run`).
- The AppImage bundles the non-glibc runtime libraries used by the binaries and is built on Debian 12 bookworm (glibc 2.36). A Vulkan-capable driver is required for the Studio and Materials 3D previews.

## Feature overview

### Mod management (Fallout 4 + Cyberpunk 2077)

- **Import & install:** `.zip`, `.7z` and `.rar` mods, FOMOD installers (automatic defaults, reconfigure later via GUI/CLI with recorded choices), loose/mixed Data layout detection and archive-root chooser, Nexus `nxm://` handling and downloads.
- **Profiles & deployment:** multiple per-game profiles, enable/disable mods, category and free load order, drag-and-drop ordering, game-aware categories (Fallout 4 category sequence; Cyberpunk 2077 keeps Nexus labels verbatim without reordering).
- **Physical deploy/purge:** hardlink (or cross-device copy) deployment of the effective last-mod-wins order, conflict checks, backups and restore, stale-file cleanup, and safe parking of DLLs from disabled mods so they can never stay active.
- **Bethesda plugin load order:** generated `Plugins.txt` / `UserDownloadedContent.txt`, Creation Club handling, pluginRules (`after`/`req`/`requires`/groups), collection/imported order preservation.
- **Moderate your game library:** choose which supported games ModSmith manages, add manual install paths, or let it auto-detect Steam installs. Manage everything from **Settings → Games** or the profile right-click menu; also available via `modsmith games add|enable|disable`.
- **Nexus Collections:** collection install/preview, `modRules`, `pluginRules`, file-based load orders, collection `tools` (explicitly runnable from GUI/CLI, never auto-executed), and per-collection INI tweaks.
- **Cyberpunk 2077 extras:** `archive/pc/mod/modlist.txt`, REDmod `V2077/modlist.txt`, automatic `redMod.exe deploy` through Proton (with load-order cache reset and purge cleanup), CP2077 INI tweaks, Nexus category labels, and modded launch (`-modded`).
- **Migrate your setup:** import complete MO2 and Vortex profiles, including direct reading of Vortex's live `state.v2` database (the DuckDB `level_pivot`/LevelDB store), or import/export a standalone ModSmith profile archive (handy for Steam Deck).

### Integrated BodySlide / Outfit Studio (Fallout 4)

- **Native Rust/wgpu Studio:** reads BodySlide `.osp`/`.xml` slider sets, `.osd` shape data, presets and `.tri` files directly — no Outfit Studio, Wine, or Windows dependency for editing/building.
- **Sliders & preview:** slider list with live 3D preview, presets (including mod/game preset XML import and save), GenWeights big/small variants, zaps, texture loading from loose files and BA2 archives, camera orbit/pan/zoom and optional mannequin body with automatic game/body preset selection.
- **Edit & weight tools:** sculpt tools (select, move, inflate, deflate, smooth, lasso, brush, flatten, pinch, vertex delete), conform/project tools, and interactive weight painting with heatmap plus CLI weight copy/paint.
- **Build mods:** **Build Mod** and **Batch Build** generate NIF + TRI (+ `_0` small-weight sibling) outputs, optional first-person NIF (automatically morphed from the preset or copied), optional textures bundled, ready-to-deploy store mods, and optional craftable clothing plugin (`ARMO`/`ARMA`/`COBJ`/`KYWD` at the chemistry station).
- **Mashups & conversion:** combine shapes from multiple BodySlide sets into a standalone project; convert a body preset from `CBBE Body` to **CBBE Body Physics**, **CBBE 3BBB Body** or **TWB 3BBB Body** — with slider aliasing, invert conversion, missing-OSD warnings and optional outfit conforming.
- **Headless control:** every Studio operation is available through `modsmith studio ...` with `--json`, including morph, build, batch, mashup, convert, conform, presets, weights and plugins.

### Material Swap (Fallout 4)

- **Materials workspace:** browse `.bgsm`/`.bgem` libraries and textures, inspect NIF materials, assign replacements to outfit/weapon slots, and see a **live 3D preview** with diffuse, normal and specular maps (including BC7 DDS decoding).
- **Static swap:** write swapped NIFs (automatically including same-folder sibling variants such as `_1st.nif` and `1stPerson*.nif` when they share the original materials), bundle the chosen material and referenced textures into a store mod.
- **Dynamic Workbench skin:** generate an `MSWP` + `OMOD` plugin and workbench recipe for a **new craftable item** (with automatic sibling first-person model detection, explicit overrides, and texture bundling) or override an **existing ARMO** directly without adding a new item.
- **CLI parity:** `modsmith studio materials scan|inspect|apply` supports static and `--workbench` flows, asset/texture bundling, existing-armor overrides, dry-run and JSON reports.

### Convert to Body (Fallout 4)

- Dedicated GUI dialog and `modsmith studio convert` CLI for moving slider values between CBBE-derived body sets.
- Exact/case-insensitive/normalized slider matching, manual `--map Source=Target` aliases, invert handling, GenWeights big/small preservation, meaningful skipped-source warnings, target defaults report and missing OSD-data warnings.
- Real-world verified against **CBBE Body**, **CBBE Body Physics**, **CBBE 3BBB Body** and **TWB 3BBB Body**; can write NIF/TRI or install the converted body as a profile mod with textures.
- Fusion Girl / Atomic Girl use a different topology and are intentionally not supported (the tool warns instead of producing broken data).

### Automation & platform

- **Headless by design:** `modsmith --json <command>` gives stable JSON envelopes and exit codes for agents/scripts; destructive commands support `--dry-run` and `--yes`.
- **Native Linux / Wayland:** Rust + wgpu + winit; works on X11 too. Steam/Proton integration for deployment, plugins/INI prefixes, REDmod and launches.
- **Open source:** GPL-3.0-or-later. `nifly` is vendored via git submodule under its own license; the bundled font is under the SIL OFL.

## Quick start

```sh
# Put the AppImage somewhere convenient and make a CLI symlink/wrapper if desired:
./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json games detect

# Mod management example (Fallout 4)
./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json games add fo4 --path "$HOME/.local/share/Steam/steamapps/common/Fallout 4"
./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json mods add /path/to/mod.zip --name "My Mod"
./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json profiles create main --game fo4
./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json profiles enable main <mod-id>
./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json deploy --profile main
./ModSmith-0.1.0-beta.1-x86_64.AppImage --cli --json play --profile main
```

For GUI usage and every command/flag, see the [manual](docs/MANUAL.md). The live data store defaults to `~/.local/share/modsmith`; configuration and the optional Nexus API key live under `~/.config/modsmith`.

## Build from source

Requirements: Linux x86_64, Rust (edition 2024, current stable toolchain), C/C++ compiler, and the vendored `nifly` submodule.

```sh
git clone --recurse-submodules https://github.com/madmedicnl/modsmith.git
cd modsmith
cargo build --release -p modsmith -p modsmith-studio --bins
# binaries: target/release/modsmith, target/release/studio-gui, target/release/nifview
```

Tests and lint checks:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
```

AppImage packaging files are in [`packaging/`](packaging/). The release AppImage is built in a Debian 12 bookworm container to keep the glibc floor at 2.36; see `packaging/build-appimage.sh`.

## Status & limits

- **Beta:** Fallout 4 mod/Studio/Material Swap workflows are feature-rich and covered by automated tests and local dry-runs; several features still need final in-game verification on a clean game install.
- **Starfield:** detection and game-path management only; deploying Starfield mods and Starfield INI tweaks are not implemented yet.
- **Convert to Body:** CBBE-derived sets only; Fusion Girl/Atomic Girl are not supported. Separate BodySlide maps for 3BBB/TWB need the CBBE `ShapeData/CBBE` dependency (present when both mods are deployed into the same `Data/Tools/BodySlide` tree).
- **Vortex import:** direct `state.v2` import, profile/mod/order/INI migration are implemented; Vortex dependency/conflict rules and collection-installer entries are skipped with warnings.
- **Material Swap dynamic plugins:** validated structurally and by isolated-store installs; in-game verification of the generated Workbench/ARMO override records and 3BBB/TWB bodies is still recommended.
- **AppImage runtime:** the AppImage uses glibc 2.36 as its floor; older distributions may need to run from source or a newer runtime. FUSE 2 is required unless using `APPIMAGE_EXTRACT_AND_RUN=1`.

## Documentation

- [Manual](docs/MANUAL.md) — full GUI/CLI workflows, features and limitations (Dutch).
- [PLAN.md](PLAN.md) — design decisions, implementation history and backlog (Dutch).
- [AGENTS.md](AGENTS.md) — engineering rules and agent/CLI contract (Dutch).
- [assets/README.md](assets/README.md) — logo and icon assets.

## License

ModSmith is free software: you can redistribute it and/or modify it under the terms of the **GNU General Public License v3.0 or later** (GPL-3.0-or-later). See [LICENSE](LICENSE). Third-party components retain their own licenses; see `vendor/nifly/LICENSE` and `crates/studio/assets/fonts/OFL.txt`.
