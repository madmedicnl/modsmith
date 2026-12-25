<p align="center">
  <img src="assets/modsmith-logo-256.png" alt="ModSmith logo" width="160">
</p>

# ModSmith

**Linux-native mod manager and integrated BodySlide / Outfit Studio replacement for Fallout 4**, with Cyberpunk 2077 mod/collection support and Starfield deploy/launch/plugin load-order support. Built in Rust, Wayland-native, Steam Deck-friendly, and fully scriptable through a headless JSON CLI.

> **Beta / pre-release:** core mod management, the Fallout 4 Studio and Material Swap flows are usable, but some features are still under in-game verification and some compatibility limits remain (see [Status & limits](#status--limits)).

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
[![Platform: Linux x86_64](https://img.shields.io/badge/platform-Linux%20x86__64-lightgrey)](#install)

## Screenshots

![ModSmith Mods & Profiles with a live Fallout 4 profile](docs/screenshots/01-mods.png)
*Mods & Profiles — enable, order and deploy a full mod list.*

![ModSmith Studio with Fallout 4 BodySlide sliders and live 3D preview](docs/screenshots/02-studio.png)
*Studio — BodySlide-compatible sliders with live textured 3D preview.*

![ModSmith Material Swap workspace with material library and live preview](docs/screenshots/03-materials.png)
*Material Swap — readable target workspace with 62 px material rows, enlarged swatches and live preview.*

![ModSmith Studio Edit mode with shape list and mesh tools](docs/screenshots/04-studio-edit.png)
*Studio Edit mode — shape list, vertex tools and mesh editing.*

![ModSmith MenuMaker with custom workshop menu and textured 3D item preview](docs/screenshots/05-menumaker.png)
*MenuMaker — custom Fallout 4 workshop menus with a textured 3D front-view item preview.*

![ModSmith Bethesda INI Editor with game files and key/value entries](docs/screenshots/06-ini-editor.png)
*Bethesda INI Editor — safe key/value editing with encoding/line-ending preservation, backups and starter presets.*

![ModSmith Merge mod assets dialog with ordered source mods](docs/screenshots/07-asset-merge.png)
*Merge assets — combine loose files and extracted FO4 BA2 contents from multiple mods into a new PATCHES mod.*

![ModSmith Records & Conflicts workspace with provider chains and conflicts](docs/screenshots/08-records-conflicts.png)
*Records & Conflicts — xEdit-style plugin/record browser, provider chains, overrides and cleaning tools.*

![ModSmith Starfield profile limited to mod management](docs/screenshots/09-starfield-mods.png)
*Starfield profiles — mod management and collections only (227 mods from the Mashup collection installed in the local profile).*

![ModSmith Collections dialog with the Starfield Mashup collection installed](docs/screenshots/10-starfield-collections.png)
*Nexus Collections — installed Starfield collection metadata, warnings, downloads and collection tools.*

![ModSmith Material Swap target chooser asking which Studio outfit or Fallout 4 mod to work on](docs/screenshots/11-materials-chooser.png)
*Materials target chooser — no preloaded model; pick the Studio outfit or Fallout 4 mod you want to work on.*

![ModSmith first-run game prerequisites dialog showing F4SE, REDmod and SFSE status](docs/screenshots/12-prerequisites.png)
*First run — ModSmith checks F4SE, REDmod (Steam DLC) and SFSE status, with install guidance and links to the launch-options helper.*

## Install on Linux (beta)

### Recommended: one-command installer

On x86_64 Linux (Linux Mint/Ubuntu/Fedora/Arch derivatives, Steam Deck desktop mode), run:

```sh
curl -fsSL https://raw.githubusercontent.com/madmedicnl/modsmith/master/install.sh | bash
```

The installer does not need root. It downloads the latest beta AppImage to `~/.local/share/ModSmith/`, verifies its SHA-256 checksum, and creates:

- `~/.local/bin/modsmith-gui` — GUI starter. Add **this file** in Steam via **Steam → Games → Add a Non-Steam Game... → Browse**.
- `~/.local/bin/modsmith-steam` — alias for the same starter.
- `~/.local/bin/modsmith` — headless CLI wrapper (`modsmith --help`).
- `~/.local/share/applications/modsmith.desktop` — app menu entry and `nxm://` browser-link handler.

The starter automatically falls back to `APPIMAGE_EXTRACT_AND_RUN=1` when `libfuse2` is missing. To install a specific release or customize paths:

```sh
MODSMITH_VERSION=1.6.6-beta bash install.sh
MODSMITH_INSTALL_DIR="$HOME/Applications" MODSMITH_BIN_DIR="$HOME/.local/bin" bash install.sh
```

If `~/.local/bin` is not in your `PATH`, the installer prints the line to add to `~/.profile`. Log out and back in once after installation so the app menu and `nxm://` handler are refreshed. A desktop menu entry alone is enough for normal GUI use; the starter file is only needed for Steam's "Add a Non-Steam Game" dialog.

### Manual AppImage download

Grab the latest **x86_64 AppImage** from [GitHub Releases](https://github.com/madmedicnl/modsmith/releases/latest).

```sh
chmod +x ModSmith-1.6.6-beta-x86_64.AppImage
./ModSmith-1.6.6-beta-x86_64.AppImage
```

- Launch the full **Mods / Studio / Materials / Records / MenuMaker** GUI by default (Starfield profiles show Mods + Collections only). **No `--dir` or `--set` is required**; those are optional and only open a BodySlide Studio project immediately.
- Run the headless CLI from the same AppImage: `./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json games detect` (or `--cli --help`).
- If your desktop has no FUSE 2 runtime (`libfuse2`), run with `APPIMAGE_EXTRACT_AND_RUN=1 ./ModSmith-1.6.6-beta-x86_64.AppImage` (or use `--appimage-extract-and-run`). The starter created by `install.sh` checks this automatically.
- The AppImage bundles the non-glibc runtime libraries used by the binaries and is built on Debian 12 bookworm (glibc 2.36). A Vulkan-capable driver is required for the Studio and Materials 3D previews.
- Linux file pickers hide dot-folders such as `.steam` by default: press **Ctrl+H** to show hidden files, or press **Ctrl+L** and type a path directly (for example `~/.local/share/Steam/steamapps/common/Fallout 4`). Steam installations normally live under `~/.local/share/Steam` or `~/.steam/steam`; Proton prefixes live under `steamapps/compatdata/377160/pfx/drive_c/...`.

## Feature overview

### Mod management (Fallout 4 + Cyberpunk 2077 + Starfield)

- **Import & install:** `.zip`, `.7z` and `.rar` mods, FOMOD installers (automatic defaults, reconfigure later via GUI/CLI with recorded choices), loose/mixed Data layout detection and archive-root chooser, Nexus `nxm://` handling and downloads, including Linux desktop `x-scheme-handler/nxm` registration for one-click browser links.
- **Profiles & deployment:** multiple per-game profiles, enable/disable mods, category and free load order, drag-and-drop ordering, game-aware categories (Fallout 4 category sequence; Cyberpunk 2077 keeps Nexus labels verbatim without reordering).
- **Physical deploy/purge:** hardlink (or cross-device copy) deployment of the effective last-mod-wins order, conflict checks, backups and restore, stale-file cleanup, and safe parking of DLLs from disabled mods so they can never stay active.
- **Bethesda plugin load order:** generated `Plugins.txt` for Fallout 4 and Starfield (Starfield writes `AppData/Local/Starfield/Plugins.txt`), `UserDownloadedContent.txt` and Creation Club handling for Fallout 4, pluginRules (`after`/`req`/`requires`/groups), collection/imported order preservation, and optional **LOOT masterlist/userlist sorting** for Fallout 4 plugins (groups, `after`/`req`, plugin master dependencies, incompatibilities; toggled in Settings or `plugins sync --loot`, with userlist overrides and stable user order as final tie-breaker).
- **Precombines Baker integration & precombine audit:** detect an installed Precombines Baker (Nexus Fallout 4 mod 111987: runtime DLL, Offline Baker and INI), show its cache path and deployment state, warn about known conflicts, and read/write its configuration (`modsmith precombines status|config` and **File → Settings → Precombines Baker** dialog; settings show effective plugin INI + MCM override, writes keep a backup). Run `RuntimeBakerOffline.exe` through Proton after a current deploy (`modsmith precombines offline [--dry-run] [--yes] [--wait]`). The independent read-only audit (`modsmith precombines audit`) scans active Fallout 4 plugin GRUP/CELL/REFR contexts and reports effective non-ITM reference changes, additions and deletions per plugin and cell that can invalidate precombines. See MANUAL 7x. No external code or assets are bundled or reused. A read-only `precombines probe` command (step 3a research) parses `XCRI`/`RVIS`, expected `_OC.NIF`/`_Physics.NIF`/`.UVD` assets and documents the format and Broadway Diner / Red Rocket / Sanctuary test baseline in `docs/precombines/FALLOUT4_PRECOMBINES_FORMAT.md`. A read-only `precombines plan` command (step 3b start) builds a base-cell eligibility/model plan and compares it with shipped XCRI pairs; findings and test baseline are in the same document. The planner also classifies eligible refs into optional safe-scrap categories (`--scrap-opt-in debris,foliage,props,vehicles,structures,workshop_objects` or `all-except-terrain`; terrain/unknown protected) and reports leave-uncombined counts; classification only, no scrap recipes or generated precombines yet. The Precombines Baker GUI dialog has six persisted `[Safe scrap]` ON/off category rows (Save settings); terrain/unknown are always protected. A first own offline builder is available: `modsmith precombines build --profile fallout4 --cell <cell>... --name <mod> [--dry-run] [--enable-in <profile>]` (also **Build inline precombine test mod (6 test cells)** in the Precombines Baker dialog) overlays active profile CELL/REFR/model winners and writes standard `BSTriShape` `_OC.NIF` overrides into a new `PATCHES` mod; cells whose winning CELL disables precombines are skipped. No collision/previs/XCRI regeneration or scrap opt-in yet. **Choose one precombine system:** ModSmith's internal precombine builder and the Precombines Baker runtime are mutually exclusive. The internal builder refuses while RuntimeBaker is enabled (`bEnabled=1`), enabling Precombines Baker (`precombines config set enabled true`) is refused while internal precombine mods are enabled, and `precombines status` warns if both are active. Use either Precombines Baker or ModSmith's internal precombines, never both on the same profile. See `docs/precombines/FALLOUT4_PRECOMBINES_FORMAT.md`.
- **Settlements workspace & scoped precombine/previs patch (Fallout 4):** new **Settlements** workspace and `modsmith settlements list|audit|discover|patch`. The scanner reads active plugins (including mod-added settlements) for workshop workbenches, map markers, locations and resolved settlement cells, then an audit report shows global/mod precombine INI settings, per-plugin CELL overrides that remove `VISI`/`RVIS`/`PCMB`/`XPRI`/`XCRI`, risk levels (dense urban cells flagged) and settlement impact. `settlements patch --settlement <name>` builds a stored `PATCHES` mod (enabled last with `--enable`): every resolved cell of the selected settlement (main cell plus extension cells from `CELL.XLCN`/`REFR.XLKR`, including All Settlements Extended build areas) is stripped for full scrapping, while non-selected cells affected by e.g. Scrap Everything are restored to their earlier precombine/previs fields while keeping later lighting/CELL edits. `settlements discover <name>` writes a console `.bat` using `ObjectReference.AddToMap` for one settlement marker. The GUI lists settlements and audit warnings, offers **Discover + fast travel**, **Discover only** and **Create scoped patch**; Deploy + Sync Plugins is still explicit. See MANUAL 7y. Optional: Scrap Everything/Wastelander's Janitor Cart add recipes/automation but are not required for ModSmith's scoping feature. Dynamic settlement frameworks such as Conquest are not statically listed: initially disabled template workbenches are skipped by the helper and not treated as live settlements. See `docs/SETTLEMENTS_WORKFLOW_TEST_PLAN.md` for the tester checklist.
- **NXM links, downloads and manual archive import:** `nxm://` mod links open the Nexus dialog and start immediately; the dialog and status bar now show live phases and byte/percent progress plus a progress bar while resolving, downloading, verifying and installing. **Add Mod** accepts a typed archive path or a **Browse...** button / Tab using the system file picker (zenity/kdialog/yad); cancelling keeps the current value.
- **Optional settlement helper mod (MCM/F4SE):** choose whether to install **ModSmith Settlement Tools** from the Settlements workspace (`H` or the helper button; CLI `modsmith settlements helper status|install|disable`). The helper is never installed automatically. When installed, ModSmith generates an MCM menu listing settlement map markers from the active profile. Each settlement has one compact live-state dropdown (`Undiscovered`, `Discovered only`, `Discovered + fast travel`, `Fast travel off (keep discovered)`): the attached start-game-enabled helper quest refreshes live marker states on load, when the pause menu or MCM opens, and every 2 seconds via a lightweight timer (so markers discovered in normal play update automatically), and selecting an option calls `ObjectReference.AddToMap`/`EnableFastTravel` and refreshes the row via `MCM.RefreshMenu`. `Undiscovered` cannot be restored. The generated helper plugin (with status quest/VMAD), two compiled Papyrus PEX files and `MCM/Config/ModSmithSettlementTools/config.json` are packaged as a normal `PATCHES` mod; Deploy + Sync Plugins is still required. Without the helper, the console `.bat` discovery actions continue to work.
- **First-run prerequisite check:** the first GUI start opens a one-time **Before you mod: game prerequisites** dialog that checks **F4SE** (Fallout 4 game root; official download at <https://f4se.silverlock.org/>), **REDmod** (Cyberpunk 2077 free Steam DLC; checks `tools/redmod/bin/redMod.exe` and `metadata.json`) and **SFSE** (Starfield game root; Nexus Mods Starfield mod 106). It shows OK/MISSING/NOT DETECTED with installed path or install hint, and is always available again from **Settings → Game prerequisites** or headless via `modsmith games prerequisites [--json]`. It never installs the tools for you and never blocks mod installation.
- **Steam launch options helper (Linux/Steam Deck):** exact Linux launch-option presets for Fallout 4 (F4SE + WinHTTP preloader), Cyberpunk 2077 (CET/redscript/REDmod DLL overrides + `TZ=UTC`) and Starfield (SFSE). **Settings → Steam launch options** applies the preset for the selected profile's game, or use `modsmith games launch-options [<game>] [--apply|--reset] [--steam-root <path>]`; it refuses while Steam is running, backs up `localconfig.vdf.modsmith.bak` and writes atomically. Exact strings and manual Steam setup are in MANUAL section 1.
- **Records & Conflicts (xEdit-style):** workspace and `plugins conflicts|records|clean|clean-masters|override|new-record` CLI index active Fallout 4 plugins in effective load order, resolve canonical FormIDs across masters/ESL/ESL overrides, list multi-provider records with winning plugin/detail subrecords, flag identical-to-master (`ITM`) overrides, search/filter and inspect plugin chains; click or `[`/`]` selects the editable source provider, `B` browses every record of a selected mod plugin (single-mod edits without needing a conflict), and **CREATE OVERRIDE (O)** opens xEdit-style side-by-side provider columns (master as reference, or a chosen source mod when the master is base game; `R` cycles reference) with safe text/hex or decoded flag/enum field editing, field copy-from-reference/delete on the override copy, add-subrecord prompt (`A`; large fields >65535 bytes use `XXXX` overflow automatically), new-record creation (`N`, allocated FormID + HEDR next-object-ID) and copy-reference-value (`C`) plus undo/redo (`Ctrl+Z`/`Ctrl+Y`), plus a browser/search for all records per mod plugin. **Ctrl+N** creates persistent active empty `.esp`/`.esl` base plugins in `PATCHES` (multiple targets saved across restarts and re-attachable by filename; `F6` cycles them) so `O` can append/replace multiple records in them (press `T` in the dialog to save to a new mod instead; master-list differences are reconciled by appending missing masters, remapping record-header and known FormID fields, and verifying by full byte-offset rescan; unknown embedded layouts are refused); `Space` marks conflicts, `M` clears marks and pressing **`P` twice** batch-appends the selected provider plugin's records for marked conflicts (or all filtered if none marked) into that base (ITM skipped, incompatible masters itemized in `state/batch_append_last.json`); **Clean ITM/UDR (C)** works on the selected provider/filtered plugin or the browsed mod plugin (also when there are no conflict rows), reports deleted NAVM records (`navm:N`) and shows an explicit warning confirmation before deleting them (`Y`/Enter delete+clean, `S` clean without NAVM, `Esc`/`N` cancel; CLI `--delete-deleted-navmeshes --yes`), **Shift+C** cleans provably-unused masters (including non-trailing when verified; falls back to safe trailing-only otherwise), and cleaning writes a plugin copy with identical-to-master records removed, empty groups pruned and deleted references undeleted + initially disabled, without touching source plugins.
- **MenuMaker (Fallout 4 workshop menus):** a **MenuMaker** tab catalogs every workshop menu item (COBJ recipes for workshop workbenches / menu filters) from the active profile, shows a searchable list with a **textured 3D front-view preview** of the selected item (diffuse textures from BGSM/BGEM materials or NIF texture paths, resolved from loose files and BA2 archives), and lets you build one or more **custom Fallout 4 workshop menus** from them. `Space`/`Enter` or **Add/Remove** places an item in the selected menu; `N` creates a new menu, `[`/`]` switches menus, `D` deletes with confirmation, `Ctrl+F`/`/` searches, `F5` rescans. Menus and items persist in `<store>/state/menumaker.json`; a generated `ModSmith_MenuMaker.esp` store mod (category `OVERWRITE`, optionally enabled last) adds top-level recipe-filter keyword menu tiles with ARTO preview icons and duplicated COBJ recipes without modifying source mods. Removing a source mod automatically prunes its menu items and rebuilds the plugin so no orphan items remain (inactive/disabled source mods are kept in state but omitted from the plugin until re-enabled). CLI parity: `menumaker items|menus|create|add|remove|delete|check|rebuild|preview`. Never tested in Fallout 4 itself yet; deploy + `plugins sync` required to see generated menus in-game.
- **MenuRepair (Fallout 4 workshop menu lists):** GUI action **MenuRepair...** on the Mods toolbar (Fallout 4 profiles only): open the popup, choose **Main** (only `WorkshopMenuMain`) or **Full** (all broken `WorkshopMenu*` lists), then click **APPLY**; nothing changes until Apply is pressed, and the generated override is enabled last so you still click Deploy and Sync Plugins (or Play) separately. There is also the CLI `modsmith menurepair check|apply` that compares every vanilla `WorkshopMenu*` FLST with all active plugin providers in load order. It reports missing vanilla entries, additions lost by a later override and duplicate entries, treats complete menu replacements (e.g. USO Integrated) as deliberate and leaves them intact, and `apply` generates a merged `ModSmith_MenuRepair.esp` override mod in category `OVERWRITE` (enabled last in the profile; `--dry-run` previews without writing). State lives in `<store>/state/menu_repair.json`; pass `--menu <key|editor id|name>` to target a single menu. After `apply`, run deploy + plugins sync (or `play`) to make the patch active.
- **Bethesda INI editor:** **File → Game INI Editor... (Bethesda)** safely edits the game INIs of Fallout 4, Skyrim SE/AE, Skyrim LE/VR, Fallout 3, Fallout: New Vegas, Oblivion and Morrowind in the GUI (Starfield profiles stay limited to mods/collections; Starfield collection INI tweaks still apply automatically and generic CLI `ini` commands remain available), auto-detected via configured/Steam Proton prefixes or `~/Documents/My Games`, with a custom folder option per game. It preserves encoding (UTF-8/BOM/UTF-16 LE/BE), line endings, comments and untouched lines, backs up to `*.modsmith.bak` and writes atomically. Controls: `Tab` focus, `↑`/`↓` select, `Enter`/`E` edit the selected key, `A` add `Section:Key=Value`, `Delete` remove (confirm), `R` restore backup (confirm), `D` set a custom INI folder, `C` clear it, `F5` reload, `Esc` close. Headless CLI parity: `modsmith ini games|show|set|remove|restore|set-dir`. Built-in starter presets (`P` in the editor or `modsmith ini presets` / `ini apply-preset`): modding-ready loose-file setup (Fallout 4/Starfield) and Performance/Balanced/Quality shadow+grass presets (Fallout 4, Skyrim SE/LE), always previewed, confirmed and backed up once per file. The full BethINI tweak database is not included yet.
- **Moderate your game library:** choose which supported games ModSmith manages, add manual install paths, or let it auto-detect Steam installs. Manage everything from **Settings → Games** or the profile right-click menu; also available via `modsmith games add|enable|disable`.
- **Nexus Collections:** collection install/preview, `modRules`, `pluginRules`, file-based load orders, collection `tools` (explicitly runnable from GUI/CLI, never auto-executed), and per-collection INI tweaks.
- **Cyberpunk 2077 extras:** `archive/pc/mod/modlist.txt`, REDmod `V2077/modlist.txt`, automatic `redMod.exe deploy` through Proton (with load-order cache reset and purge cleanup), CP2077 INI tweaks, Nexus category labels, and modded launch (`-modded`).
- **Migrate your setup:** import complete MO2 and Vortex profiles, including direct reading of Vortex's live `state.v2` database (the DuckDB `level_pivot`/LevelDB store), import/export a standalone ModSmith profile archive (handy for Steam Deck), or import a **Wabbajack `.wabbajack` modlist** (Cyberpunk 2077, Fallout 4 and Starfield) from the GUI **Import...** by giving its `.wabbajack` path, or via `modsmith profiles import-wabbajack <file>`. Wabbajack import converts the selected MO2 profile/load order and settings, reuses cached Nexus archives, applies inline files and octodiff patches, and downloads missing Nexus archives with the configured Nexus API key. **Automatic archive download requires a Nexus Premium API key**; non-Nexus archives are not supported and abort a full import.

### Integrated BodySlide / Outfit Studio (Fallout 4)

- **Native Rust/wgpu Studio:** reads BodySlide `.osp`/`.xml` slider sets, `.osd` shape data, presets and `.tri` files directly — no Outfit Studio, Wine, or Windows dependency for editing/building.
- **Sliders & preview:** slider list with live 3D preview, presets (including mod/game preset XML import and save), GenWeights big/small variants, zaps, texture loading from loose files and BA2 archives, camera orbit/pan/zoom and optional mannequin body with automatic game/body preset selection.
- **Edit & weight tools:** sculpt tools (select, move, inflate, deflate, smooth, lasso, brush, flatten, pinch, vertex delete), conform/project tools, and interactive weight painting with heatmap plus CLI weight copy/paint.
- **Nexus mod actions in the Mods context menu:** for mods with a Nexus ID, right-click offers **Update from Nexus** (check the latest MAIN Nexus file, download it with progress and replace the installed store mod) and **Reinstall (full reinstall)** (confirmation; for FOMOD mods choose **Enter/K = keep old FOMOD choices** or **R = re-run the FOMOD installer**; re-extracts the installed Nexus archive from scratch, using the cached source archive when valid or redownloading). Both preserve the mod ID, display name, category, profile membership and FOMOD choices where possible; run Deploy + Sync Plugins afterwards. Existing **Check Nexus update** and **Open Nexus page** remain available.
- **Merge mod assets:** GUI: in Mods right-click any mod → **Merge assets...** to multi-select source mods in override order (Space toggles selection, numbered `[1]`/`[2]`), filter/edit the new mod name, optionally enable it last in the selected FO4 profile, and run the merge in the background with a detailed result/warnings dialog. CLI: `modsmith mods merge-assets --name "Merged Assets" --mod <id-or-title> [--mod ...] [--profile <profile>] [--enable] [--dry-run]`. Both combine loose scripts/facegen/meshes/textures and extract FO4 BA2 contents into loose Data assets in a new `PATCHES` store mod, skipping plugin files and preserving source order (later mod wins); source mods stay untouched.
- **Build mods:** **Build Mod** and **Batch Build** generate NIF + TRI (+ `_0` small-weight sibling) outputs, optional first-person NIF (automatically morphed from the preset or copied), optional textures bundled, ready-to-deploy store mods, and optional craftable clothing plugin (`ARMO`/`ARMA`/`COBJ`/`KYWD` at the chemistry station). Batch Build defaults to one winner per conflicting output (`first`) and refuses to package/enable a filtered or excluded subset, so outfits cannot silently be skipped; `--allow-partial` is only for deliberate debugging subsets.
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
./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json games detect

# Mod management example (Fallout 4)
./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json games add fo4 --path "$HOME/.local/share/Steam/steamapps/common/Fallout 4"
./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json mods add /path/to/mod.zip --name "My Mod"
./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json profiles create main --game fo4
./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json profiles enable main <mod-id>
./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json deploy --profile main
./ModSmith-1.6.6-beta-x86_64.AppImage --cli --json play --profile main
```

For GUI usage and every command/flag, see the [manual](docs/MANUAL.md). The live data store defaults to `~/.local/share/modsmith`; configuration and the optional Nexus API key live under `~/.config/modsmith`.

## Moving your mods to a Steam Deck with ModSmith

ModSmith can transfer a complete Fallout 4 profile from your PC to a Steam Deck without reinstalling mods one by one.

1. **(Optional) Coming from Vortex, MO2 or Wabbajack:** import your existing profile into ModSmith first. Open **ModSmith → Mods → Import...** and enter:
   - MO2: `mo2:</path/to/MO2-instance>::<MO2-profile>` (profile name can be omitted for `Default`)
   - Vortex: `vortex:</path/to/Vortex/user-data>::<Vortex-profile>` (close Vortex first for a consistent `state.v2` snapshot; a `state.json` export also works)
   - Wabbajack: `/path/to/list.wabbajack` (or `wabbajack:/path/to/list.wabbajack`); missing Nexus archives download automatically with a Nexus Premium API key, cached archives are reused

   CLI alternatives:

   ```sh
   modsmith profiles import-mo2 /path/to/MO2-instance --mo2-profile Default --name fallout4
   modsmith profiles import-vortex /path/to/Vortex/userData --vortex-profile Default --name fallout4
   modsmith profiles import-wabbajack /path/to/list.wabbajack --name fallout4
   ```

   Review the imported profile and load order, then continue below.
2. On your PC, open **ModSmith → Mods**, select your Fallout 4 profile and click **Export...**. ModSmith creates a single self-contained `<profile>-modsmith.zip` containing all enabled mods, load order, categories, Nexus references, FOMOD choices and collection metadata.
3. Copy that `.zip` to the Steam Deck (USB drive, SD card or network).
4. On the Deck, switch to **Desktop Mode**, make the ModSmith AppImage executable and run it. If FUSE/AppImage support is unavailable, start it with `APPIMAGE_EXTRACT_AND_RUN=1 ./ModSmith-1.6.6-beta-x86_64.AppImage`.
5. In ModSmith → **Mods**, click **Import...**, choose the zip and confirm. Select the imported profile and check the Fallout 4 install path in **Settings** if needed.
6. Click **Deploy** and then **Sync Plugins** (Fallout 4). Launch Fallout 4 through Steam.

CLI equivalent for the transfer:

```sh
# On the PC
modsmith profiles export fallout4 --out fallout4-modsmith.zip

# On the Steam Deck
modsmith profiles import fallout4-modsmith.zip --name fallout4
modsmith deploy --profile fallout4
modsmith plugins sync --profile fallout4
```

**Note:** The archive contains the installed mod files and chosen options, not the original download archives or FOMOD source files. Keep those if you want to reconfigure FOMOD options on the Deck. Game and Proton prefix paths are configured per machine. MO2/Vortex imports are tested locally with isolated stores and dry-runs; a full large-scale MO2/Vortex import on a clean Steam Deck has not yet been performed in practice.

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
- **Starfield:** the GUI deliberately exposes only mod management and collections for Starfield profiles (Mods tab + Collections dialog; Studio/Materials/Records/MenuMaker and the standalone Game INI Editor are hidden/unavailable). Detection, game-path management, profile deploy/purge, Steam launch/`play`, collection INI tweaks (`Documents/My Games/Starfield`) and plugin load-order sync (`AppData/Local/Starfield/Plugins.txt`) are supported. Mods using loose-file archive invalidation can apply the Starfield `modding-ready` INI preset via the CLI (`modsmith ini apply-preset --game starfield --preset modding-ready`) or use a collection that ships INI tweaks, and mods requiring SFSE/other loaders need to be launched through those loaders; this is separate from `play`'s default Steam launch.
- **Convert to Body:** CBBE-derived sets only; Fusion Girl/Atomic Girl are not supported. Separate BodySlide maps for 3BBB/TWB need the CBBE `ShapeData/CBBE` dependency (present when both mods are deployed into the same `Data/Tools/BodySlide` tree).
- **Vortex import:** direct `state.v2` import, profile/mod/order/INI migration are implemented; Vortex dependency/conflict rules and collection-installer entries are skipped with warnings.
- **Wabbajack import:** `.wabbajack` parsing, MO2 profile/load-order/settings import, Nexus archive caching/download, inline files and octodiff patches are implemented in core, CLI and the GUI (background job). Only Nexus archives are supported (non-Nexus archives abort a full import); automatic archive downloads require a Nexus Premium API key. The inline import path is unit-tested; importing a complete large real-world Wabbajack list has not yet been verified end-to-end in practice.
- **Material Swap dynamic plugins:** validated structurally and by isolated-store installs; in-game verification of the generated Workbench/ARMO override records and 3BBB/TWB bodies is still recommended.
- **AppImage runtime:** the AppImage uses glibc 2.36 as its floor; older distributions may need to run from source or a newer runtime. FUSE 2 is required unless using `APPIMAGE_EXTRACT_AND_RUN=1`.

## Documentation

- [Manual](docs/MANUAL.md) — full GUI/CLI workflows, features and limitations.
- [PLAN.md](PLAN.md) — design decisions, implementation history and backlog.
- [AGENTS.md](AGENTS.md) — engineering rules and agent/CLI contract.
- [assets/README.md](assets/README.md) — logo and icon assets.

## License

ModSmith is free software: you can redistribute it and/or modify it under the terms of the **GNU General Public License v3.0 or later** (GPL-3.0-or-later). See [LICENSE](LICENSE). Third-party components retain their own licenses; see `vendor/nifly/LICENSE` and `crates/studio/assets/fonts/OFL.txt`.
