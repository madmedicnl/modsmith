# ModSmith — project plan

Mod manager and 3D studio for Linux/Steam Deck, native Wayland, without Wine or XWayland.
Working title: **ModSmith**. License: **GPL-3.0-or-later**.

## 1. Fixed decisions

| Topic | Decision |
|---|---|
| Language | Rust; C++ only as FFI layer around existing GPL libraries (`nifly`, BodySlide core) |
| UI/3D | `wgpu` + `winit` (Wayland backend), `egui` or `iced`; Vulkan on Deck, GLES fallback |
| Own design | No fork of Vortex; instead the same external formats (Nexus collections, `nxm://`, FOMOD, plugins.txt, REDmod) |
| First game | Fallout 4, then Cyberpunk 2077, then Starfield |
| BodySlide/OS scope | First FO4 body/outfit sliders + native preview; weight painting, conforming, physics and FBX later |
| Nexus | Personal API key; support both Premium flow and free flow (`nxm://` via browser) |
| Deck | Desktop Mode first; controller/Game Mode in phase 5 |
| Repo | `~/Projects/modsmith` |
| Case sensitivity | Always treat paths as case-insensitive during lookup/merge; never sibling directories that differ only in casing; known CP2077 directories exactly lowercase (see `AGENTS.md`) |
| Load order | Fixed category sequence as default deploy/load priority (see section 3a) |
| DLLs when disabling | Active DLLs are moved immediately from the game directory to `parked-dlls/<profile>/<path>.off` (never left active) |
| Control | Fully controllable headless per CLI by AI agents, without TTY prompts or GUI dialogs |

## 2. Architecture

One workspace, one binary (`modsmith`), `--studio` subcommand or separate tab in the same UI.

```
crates/
  core/      store, profiles, SQLite, downloads, Nexus API, nxm, collections, FOMOD, deploy/purge
  games/     trait Game + plugins: fo4, cp2077, starfield
  studio/    NIF via nifly FFI, slider/outfit formats, mesh editing, wgpu renderer
  ui/        mod list, collections, conflicts, slider panel, 3D viewport
  cli/       binary, arguments, headless commands
```

### Data layout

- **Store**: content-addressed by sha256, each mod is a directory in the store; never live directly in the game directory.
- **Profiles**: own mod list, load order, deploy manifest per profile.
- **Deploy**: hardlinks store → game directory (same filesystem, otherwise copy), manifest with exactly what was placed so purge does not touch anything of the user's. No overlayfs.
- **Portable**: XDG paths by default; `--portable` or `modsmith.portable` next to the binary puts everything in `./data/` and `./config/`.
- **API key**: never in the repo or logs. Loaded from `$XDG_CONFIG_HOME/modsmith/nexus_api_key` (chmod 600), keyring, or env `MODSMITH_NEXUS_KEY`.

### Game plugins

- **Fallout 4**: `Data/` deploy, `plugins.txt` + load order, INI, BA2 index, FOMOD, BodySlide projects. Next-Gen vs. downgrade runtime is a compatibility rule.
- **Cyberpunk 2077**: REDmod, `archive/pc/mod`, `r6/scripts`, detection of CET/TweakXL/ArchiveXL, REDmod load order, Steam and GOG paths, separate paths for native Linux vs. Proton.
- **Starfield**: same Bethesda core (Data, plugins.txt, BA2). `nifly` has only initial support for Starfield without mesh/morph; studio is limited there.

### Studio (BodySlide + Outfit Studio)

- UI and viewport new in Rust/wgpu; core (NIF, morphs, sliders, optionally physics) from the GPL C++ core via stable C ABI.
- Goal: Wayland-only, so `WAYLAND_DISPLAY` without `DISPLAY`/XWayland must simply display the preview.
- Output of a build becomes a generated mod in the store, not a loose file in `Data/`.

## 3. Agent interface (fixed design contract)

Every function can be operated from the command line without human intervention. The GUI is a thin layer over the same core.

- **No prompts**: never wait for stdin, TTY or mouse. Destructive actions (purge, delete, overwrite) require an explicit flag (`--yes`), not a question. `--dry-run` shows the plan without executing it.
- **Machine-readable output**: `--json` writes one JSON object to stdout (schema version, `ok`, data, errors); progress and logs go to stderr. Stable exit codes: 0 ok, 1 error, 2 invalid input, 3 not found, 4 conflict.
- **Idempotent and resumable**: every step (download, install, deploy, purge, build) can be called separately and repeated; interrupting halfway leaves a valid state or a resumable journal.
- **No first-run wizard**: config via env (`MODSMITH_NEXUS_KEY`, `MODSMITH_CONFIG_DIR`, `MODSMITH_DATA_DIR`), key file or CLI flags; paths to games via `--game-path` or config. No D-Bus/portal needed in headless mode.
- **Full coverage**: detection, downloads, `nxm://` handling, install, FOMOD choices, collections, profiles, load order, deploy/purge, save snapshots, studio builds and renders (PNG offscreen) all have a CLI command. `modsmith help --json` documents them.
- **Inspection**: `modsmith status --json` gives the full state (games, profiles, active deploy, running tasks) so an agent can plan without reading the UI.

## 3a. Default load order (fixed)

From low to high priority; on conflicts the later mod wins. Within the same category, enable order applies. Mods without a category sort at the bottom (before FOUNDATION). This order applies to deploy priority and in phase 3 also becomes the default grouping for plugins.txt; LOOT rules can later deviate per plugin.

1. UNCATEGORIZED (only mods without a category)
2. FOUNDATION
3. PATCHES & FIXES
4. FRAMEWORKS
5. UI / HUD
6. AUDIO
7. VISUALS
8. GAMEPLAY
9. WEAPONS & ARMOR
10. OUTFITS & APPEARANCE
11. WORLD CHANGES
12. PATCHES
13. OVERWRITE

Set category: `modsmith mods categorize <mod-id> "<category>"` (or `--clear`); view: `modsmith profiles order <profile>`. BodySlide output will later land by default in OUTFITS & APPEARANCE, at the end of that group so builds overwrite outfits.

## 4. Phases

### Phase 0 — Spikes
- Set up workspace + CI (build against old glibc container).
- Test existing BodySlide/OS Linux build with `GDK_BACKEND=wayland`, XWayland off; document gap.
- `nifly` + `wgpu` proof-of-concept: load and display an FO4 NIF on pure Wayland.
- Validate Nexus API key against `/v1/users/validate.json`.
- **Done when**: decisions recorded and the viewport displays a NIF without X11.

### Phase 1 — Core + Fallout 4
- Store, profiles, archive extraction (zip/7z/rar), deploy/purge with manifest.
- Steam/Proton detection and FO4 plugin.
- CLI: install, deploy, purge, list, profile.
- **Done when**: installing, deploying, and purging a mod works and FO4 sees the mod.

### Phase 2 — Nexus + collections + Cyberpunk 2077
- API client, downloads with sha256 check, `nxm://` handler, browser flow for free accounts.
- `collection.json` + rules, FOMOD installer, CP2077 plugin.
- **Done when**: a Nexus collection for CP2077 installs and runs on Linux.

### Phase 3 — Bethesda tools + Starfield
- plugins.txt/load order (libloot via FFI), INI, BA2/BSA, save snapshots, Starfield plugin.
- **Done when**: FO4/Starfield load order is correct and restoring saves works.

### Phase 4 — Studio
- NIF/OSD/TRIA, building sliders, wgpu preview; then Outfit Studio edits (conform, weight paint).
- **Done when**: load CBBE body, adjust slider, build NIF and view without XWayland.

### Phase 5 — Portable + Steam Deck
- `--portable`, AppImage/`tar.zst`, controller navigation, Game Mode test.
- **Done when**: the same bundle runs from USB on desktop and Deck.

## 5. Current status

### Phase 0 — results
- **Existing BodySlide/Outfit Studio Linux build (6.2.0 bundle)**: does not start with `DISPLAY` empty and `WAYLAND_DISPLAY` set; error message `Unable to initialize GTK+, is DISPLAY set properly?`. The current Linux build therefore relies on X11/XWayland. Own UI + wgpu viewport is needed.
- **`nifly` + wgpu spike**: `nifly` (submodule `vendor/nifly`, commit `108d7d6`) builds via `build.rs`/`cc` as C++17; `nifview` loads a Fallout 4 NIF (8 shapes, 95.503 vertices, 169.014 triangles), renders via Vulkan on the NVIDIA RTX 4060 and writes a PNG. Window mode with `DISPLAY` and `XAUTHORITY` turned off on niri/Wayland: 10 frames rendered, 0 connections to the X11 socket, clean exit.
- **Nexus API**: key validated (`nexus status`), account Premium + Supporter.

### Phase 1 — results
- Store (content-addressed, sha256), import of zip/7z and rar (via `bsdtar`), layout normalization (stripping `Data/` and wrapper directories), idempotent `mods add`.
- Profiles (JSON state, atomic writes), enable/disable mods in priority order.
- Fallout 4 detection via Steam `libraryfolders.vdf` + Proton prefix (`compatdata/377160`), plus `--game-path`/`MODSMITH_FO4_PATH` override.
- Deploy/purge with preflight conflict detection (exit 4), hardlink with copy fallback, backup of foreign files (`--force --yes`), restore on purge, protection of modified files, stale-file cleanup on disable.
- CLI per agent contract: `games detect`, `mods add|list`, `profiles create|list|enable|disable`, `deploy`, `purge`, `status`, all with `--json`, stable exit codes and `--dry-run`.
- Integration tests (core + CLI) pass; clippy clean.

### Phase 2 — results (part 1)
- Nexus client: account validation, mod files (`nexus files`), CDN download links (Premium or nxm-key), GraphQL `collectionRevision`, collection archive download.
- Downloader: streaming to `.part`, md5 verification, reuse of verified downloads, sha256 registration.
- `nxm://` parser and `nxm handle <url> [--profile P]` for mod files and collections; live tested with a CP2077 mod (md5 matched, imported and enabled).
- Collections: `collections inspect`, `collections install --profile P [--revision N] [--dry-run]`; downloads curator archive, parses `collection.json`, downloads pinned `modId`/`fileId` per mod, verifies md5, imports into the store, enables in phase order, stores manifest + `modRules`/`fbLoadOrders` in `state/collections/<profile>.json`. Dry run live tested on `iszwwe` (364 mods).
- CP2077 detection via Steam and `--game-path`; deploy/purge now works for `fo4` and `cp2077` (game root as data dir, `archive/`, `bin/`, `r6/`, `mods/` are preserved during layout normalization).
- Unit and integration tests for nxm parser, collection manifest, CP2077 deploy and path normalization.

### Phase 2 — results (part 2: FOMOD)
- **FOMOD policy (fixed)**: during automatic installation a FOMOD never fails the import. Invalid or missing choices fall back per group to the default option (SelectExactlyOne/SelectAtLeastOne: first option; SelectAny: Required/Recommended; SelectAll: everything except NotUsable). With an unparseable config, the data tree is installed without `fomod/`. Every fallback is recorded in `record.fomod` (`auto_selected`, `reason`) and reported; the notice points to `modsmith mods configure <mod-id> --fomod-choices <file.json>` for when the mod has no in-game settings menu.
- FOMOD parser (`roxmltree`) with UTF-8/UTF-16 BOM support (FOMOD Creation Tool writes UTF-16LE), steps/groups/plugins, `conditionFlags`, `conditionalFileInstalls` and `folder`/`file` mappings with traversal protection.
- `mods add --fomod-choices <file>`, `mods show <mod-id>`, `mods configure <mod-id> [--fomod-choices <file>]`; collection `choices` (Nexus format) are passed through automatically; `collections install` reports `fomod_defaulted` with hints.
- Live tested on CP2077 mod 906/9719 (UTF-16LE FOMOD, two steps): parsed correctly, defaults chosen, only `archive/pc/mod/basegame_clean.archive` in the root.
- Tests: 9 fomod unit tests + 3 integration tests (defaults, explicit choices, unparseable).

### Phase 1 — addendum: DLL deactivation
- `profiles disable <profile> <mod>` immediately parks all active DLLs of that mod in the game directory: they are moved to `<data>/parked-dlls/<profile>/<target-path>.off` and removed from the deploy manifest. Non-DLL files remain until the next deploy/purge.
- Stale cleanup on `deploy` (mod disabled/removed) and `purge` also moves DLLs to the `.off` parking location instead of leaving them or silently deleting them; reports have `parked_dlls`.
- Extension check is case-insensitive (`.dll`, `.DLL`). Bug found and fixed: an old parked `.off` was a hardlink to the same store inode as the redeployed DLL, making `rename()` a no-op; the old parking location is now removed first.
- In-game behavior under Proton not yet live tested; this was tested at file level.

### Phase 2 — still open
- Apply collection `modRules`/`fbLoadOrders` to load order and file conflicts.
- External (non-Nexus) collection sources and selecting optional mods.
- Full live collection install (364 mods) not yet run; only dry run and individual mod.

### Phase 2 — results (part 2: collections complete)
- `collections install --include-optional` includes optional mods (phase 666).
- Bundled mods from the collection archive (`bundled/<fileExpression>/`) are placed as a zip in the store; `details.type: dinput` gets deploy root `game` (install directory instead of `Data/`).
- INI Tweaks (`INI Tweaks/<name> [<Fallout4|Fallout4Custom>].ini`) are automatically merged into the prefix for FO4 (`Documents/My Games/Fallout4`) with `.modsmith.bak` backup; stored in the collection state.
- Mixed archives (F4SE: `Data/**` plus loader files in the root) get a deploy root per file: `Data/**` → data root without `Data/` prefix, loader DLL/EXE → game root, docs/`src/` skipped. Root files with `.dll/.exe/.ini/.xml/.asi/.bat/.cmd` (e.g. xSE PluginPreloader `WinHTTP.dll`) automatically go to the game root.
- `plugins sync` uses the explicit `plugins` order and `enabled` flags from the installed collection (plugins mentioned first in collection order, then the rest in category order).
- Live installed: Fallout 4 collection **is2qjo** ("Module 01 - Basics & Tools", revision 6), 37/37 mods incl. 11 optional, 0 errors, 2 bundles, 4 INI tweaks applied. FOMOD Color Map 4K received the collection choice (`4k With All Locations`).
- Live deployed: 707 files as hardlink (0 copies, 0 conflicts), incl. `f4se_loader.exe`, `f4se_1_11_240.dll`, `WinHTTP.dll`, `xSE PluginPreloader.xml` in the game root and `Data/F4SE/Plugins/*.dll`, `Data/Scripts/`, `Data/unofficial fallout 4 patch.esp`.
- Live `plugins sync`: 19 plugins written in collection order to `plugins.txt` (incl. `ArmorKeywords.esm`, `ConcealedArmor.esm`, `TransferSettlements.esp`, optional plugins).
- Linux fix: deploy resolves target path components case-insensitively (existing directory wins), so `scripts/` + `Scripts/` and `interface/` + `Interface/` merge as on Windows. Transfer Settlements diagnostic (25 scripts + 2 swfs "missing") occurred because Proton had separate `Data/scripts` and `Data/Data/../Interface` directories alongside the capitalized variants; after purge/redeploy all 26 scripts are in `Data/Scripts` and both swfs in `Data/Interface`.
- xSE PluginPreloader: collection bundle config (`OnThreadAttach`) crashed the preloader (0.3 doesn't know that mode); bundle mod disabled so the original `ImportAddressHook` config from mod 33946 is active.
- Fix plugins.txt: game writes/reads `Plugins.txt` (capital P); our sync wrote `plugins.txt` and was ignored on Linux, so the game on a new start only loaded official plugins (SKK Fast Start and all other mods inactive). `plugins sync` now uses exact `Plugins.txt`, migrates an existing lowercase file and backs up to `Plugins.txt.modsmith.bak`.
- Creation Club: Roy downloaded 42 CC items (UserDownloadedContent.txt, `Data/cc*`); left them unmanaged in ModSmith. The in-game Mod menu also restored 27 old Bethesda.net mods and rewrote `Plugins.txt` (46 stars); these remain unmanaged and are preserved on the next sync.
- Open: in-game test by Roy; ReShade installer at `Data/Tools/ReShade_Setup_6.7.1.exe` must be run manually once (F4SE launch via Steam launch option). FOMOD configuration for mods without a settings menu remains via `mods configure`.

### General rules
Recorded in `AGENTS.md`: case-insensitive operation (incl. CP2077 canonicalization), agent CLI contract, FOMOD default policy, load orders, DLL parking, deploy/manifest rules, collections, key management and test requirements.

### Phase 3 — results (part 1: plugins.txt)
- `plugins sync --profile P [--game-path] [--prefix-path] [--dry-run]` for Fallout 4: rewrites `plugins.txt` in the Proton prefix (`AppData/Local/Fallout4/plugins.txt`).
- Managed plugins (`.esp`/`.esm`/`.esl` in the Data root from the active deploy manifest) are removed and re-added with `*` in category load order (FOUNDATION → OVERWRITE, uncategorized first, within category enable order, within mod alphabetically case-insensitive). Unmanaged lines and comments remain in existing order/FLAGS; existing plugins.txt is backed up as `plugins.txt.modsmith.bak`.
- Previous managed plugins are taken from `state/plugins/<profile>.json`, so plugins from disabled mods disappear instead of remaining as unmanaged.
- Not yet: masters/LOOT rules, ESL flag detection, `Fallout4Custom.ini` loose files, Starfield.

### Phase 3 — results (part 2: CC/Bethesda content and UDC)
- CC content is its own store mod (`Creation Club Content`, 123 files / 41 active CC items) and can be toggled via `profiles enable/disable` + `deploy` + `plugins sync`. `plugins sync` writes, in addition to `Plugins.txt`, also `UserDownloadedContent.txt` (DLC preserved, CC present as long as the CC mod is deployed, remaining plugins mirrored to `Plugins.txt`), with `.modsmith.bak` backups.
- 27 Bethesda.net mods are each their own store mod, enabled in the original order; collection plugins remain before them in `Plugins.txt`.
- Duplicate `mso_sms` (Bethesda download overwrote the collection version) has been set aside in `duplicates/mso_sms-bethesda/`; the collection version (loose scripts + `mso_sms.esp`) is authoritative and redeployed.
- Runtime-modified files (such as `BetterConsole.mem`) do not block a deploy as long as the mod itself is unchanged.
- Post-install manual: `docs/MANUAL.md`.
- Tests: 5 CLI + 12 unit + 22 integration green; clippy clean.

### Phase 3 — results (part 3: second download round)
- 19 new Bethesda.net mods adopted as their own store mods and enabled in order; 4 new CC items (BFG + 3 VR workshops) added to the CC mod (now 135 files / 45 CC items). `cclub - slocum joe's.esl` is recognized as a Bethesda mod, not as CC (pattern `cc<org>f[o0]<digit>`).
- Final state fallout4 profile: 83 enabled mods, 939 deployed files, `Plugins.txt` 65 plugins, `UserDownloadedContent.txt` 6 DLC + 45 CC + 65 plugins. 40 tests green.
### Phase 4 — results (part 1: BodySlide core)
- Native Rust parsers in `modsmith-studio`: `.osd` shape data v1 (diff lists per data name), `.osp` SliderSetInfo (multiple sets, `<Shape>`, `<Slider>` with invert/zap/hidden/clamp/uv/default, `<Data>` local OSD references), SliderPresets, and SliderGroups.
- Morph engine: loads the source NIF via `nifly`, applies per-slider vertex offsets (percent 0..100, `invert` -> 1-percent, zap/uv marked), report per shape (vertices, triangles, applied sliders, max displacement, missing data).
- CLI: `modsmith --json studio slidersets --dir <BodySlide-dir>`, `studio show --dir ... --set ... [--filter]`, `studio presets`, `studio morph --dir ... --set ... [--preset] [--value Name=Percent] [--screenshot out.png] [--width/--height]` (agent contract, JSON).
- Offscreen wgpu renderer in the studio lib; works without DISPLAY/XWayland.
- Live verified with a real CBBE 2.7.2 fixture (`CBBE.osp`, `CBBEBody.nif`, `CBBEBody.osd`): 5 sets / 84-87 sliders / 19 presets parsed; preset `CBBE Curvy` + `--value Breasts=100` on `CBBE Body` -> 22.708 vertices, 26 sliders applied, max displacement 2.23, 0 missing data; preview PNG rendered without DISPLAY.
- Not yet: interactive Wayland GUI with slider panel, zap vertex deletion, UV diffs, normal recomputation, NIF/TRIA saving, outfit projects (saving `.osp`, conforming/weight paint), Outfit Studio operations.

### Phase 4 — results (part 2: MorphSession, build, and GUI)
- `MorphSession`: loads the source NIF + all required OSD data once, tracks slider values/effective percent, and quickly recomputes positions + smooth normals on each change.
- NIF saving via extended `nifly` FFI (`SetVertsForShape`, `SetNormalsForShape`, `Save`); `modsmith --json studio build --dir ... --set ... [--preset] [--value] --out out.nif` builds a morphed NIF. Live: CBBE 2.7.2 `CBBE Body` + `CBBE Curvy` -> `CBBE_Curvy_FemaleBody.nif` (996.874 bytes), reloaded with nifly: 1 shape, 22.708 vertices, 43.150 triangles.
- `studio-gui` (winit Wayland + wgpu, no XWayland): window with 3D preview, scrollable slider list (mouse drag, arrow keys, PgUp/PgDn, mouse wheel), `R` reset, `P` preset cycle, right mouse drag to rotate; custom 5x7 pixel font for labels (no GTK/egui dependency). Smoke test with `--max-frames 20` and `DISPLAY`/`XAUTHORITY` empty: exit 0, 0 X11 socket connections, Wayland only.
- Not yet: zaps/vertex deletion, UV diffs, preset saving, NIF output to game/TRIA, Outfit Studio operations (conforming/weight paint), textures/materials in preview.

### Phase 4 — results (part 3: Studio build as a mod)
- `studio build` can package the built NIF directly as a store mod (`--install-mod <name> [--profile <profile>]`): file at `Data/<OutputPath>/<OutputFile>.nif` (or `_1.nif` with GenWeights), category automatically `OUTFITS & APPEARANCE`, optionally enabled in the profile. Then just `deploy` + (for FO4) `plugins sync`.
- Live tested with CBBE Curvy: mod `39315e4fe32143e1` (1 file `Meshes/Actors/Character/CharacterAssets/FemaleBody.nif`, 996.874 bytes) installed in the test store, deployed as a hardlink to a fake FO4 install, and purgeable again.
- Not yet: zaps/vertex deletion (requires skin-partition-aware vertex deletion), UV diffs, TRIA/morph export, small-weight `_0.nif` with GenWeights, Outfit Studio operations.

### Phase 4 — results (part 4: outfits and GenWeights)
- Outfit OSPs are supported via the same SliderSet parser/morph engine (multiple shapes/targets per set). Live verified with real CBBE Automatron outfits (`19 Outfits BodySlide - Automatron`): 16 sets parsed; `CBBE Automatron - Mechanist` morphed with `--value Breasts=80` -> shape `MechanistBody:0`, 12.706 vertices, 19.201 triangles, 0 missing OSD data, 0 warnings; preview PNG rendered.
- GenWeights support: `big`/`small` defaults from `<Slider>` are read; `MorphSession` tracks separate big/small values; presets with `size="small"` populate the small variant; with `GenWeights="true"`, `studio build` writes both `<OutputFile>_1.nif` (big) and `<OutputFile>_0.nif` (small), and `--install-mod` packages both. Tested with a weighted test set: big max displacement 1.679, small 0.420, two different NIFs.
- `studio morph` (single morph/preview) uses the big variant; presets are loaded from `<dir>/SliderPresets` (for a full BodySlide folder).

### Phase 4 — results (part 5: TRIA/morph export)
- New `TriFile` parser/writer (`tri.rs`): BodySlide/RaceMenu `.tri` (`PIRT` magic), position and UV sections, 16-bit quantized offsets, round-trip tested.
- `MorphSession::tri_file()` builds, per shape, a morph per non-clamp/non-zap/non-UV slider from the OSD diffs.
- `studio build` automatically writes `<OutputFile>.tri` next to the NIF(s) (unless `PreventMorphFile="true"` in the OSP) and includes the TRI in `--install-mod` (entry `Data/<OutputPath>/<OutputFile>.tri`). `--out x.nif` writes `x.tri` (with GenWeights `OutBody_1.nif` -> `OutBody.tri`, without weight suffix).
- Live with CBBE Body + Curvy: `CurvyBody.tri` 2.543.989 bytes, shape `CBBE`, 84 morphs; install mod contains `FemaleBody.nif` + `FemaleBody.tri`.
- Not yet: UV morphs in TRI (position only), zap vertex deletion, NIF `SetTriData` dynamic/TRI path and small-weight preset selection in the GUI, Outfit Studio operations.

### Phase 4 — results (part 6: mashup)
- `studio mashup --name <name> --out-dir <dir> --part "<BodySlide-dir>::<set>::<shape1,shape2>" ...`: copies selected shapes from multiple NIFs into a new composite NIF (first NIF as base, shapes retained, remaining shapes cloned via `nifly::CloneShape`), creates unique shape/target names, merges the slider union, copies only the required OSD files under unique names, and writes a standalone project folder (`SliderSets/`, `ShapeData/<Name>/`, `SliderPresets/`). The source sets are no longer needed by Studio/BodySlide afterward.
- Live tested: `CBBE Automatron - Mechanist::MechanistBody:0` + `CBBE Automatron - Robo Armor - Arm Heavy L::ArmLF:0` -> NIF with 2 shapes (618.811 bytes), 66 sliders, 2 OSD files copied; standalone folder morphed (Breasts=75 -> MechanistBody 12.706 verts, max disp 1.609; ArmLF 1.898 verts, 0 missing) and built to NIF (618.811 bytes) + TRI (1.156.198 bytes).
- Limitation: this makes the *BodySlide/Studio set* standalone (NIF/OSD/OSP/TRI and deployable built mod). In-game item records (ESP) and textures/materials from the source mods are not copied along yet; without those assets/plugin, the garment does not exist in-game as a standalone item yet. Next step for that: asset/record bundling.

### Phase 4 — results (part 7: UV TRI, BODYTRI/dynamic, and asset bundling)
- UV morphs: OSD diffs from `uv="true"` sliders are applied to vertex UVs (NIF `Get/SetUvsForShape`, `Mesh.uvs`), and `tri_file()` writes them into the UV section of the TRI; position and UV morphs are separate per shape. (CBBE fixtures have no UV sliders; UV section round-trip is unit-tested.)
- `write_morphed_nif` writes positions, normals, and UVs, and when given a TRI path sets the `BODYTRI` string extra data on the root (`SetTriData` equivalent, FO4) plus all shapes dynamic/mutable (`SetShapeDynamic`). In the built NIF, `BODYTRI` holds the Data-relative path (without `Meshes\`).
- Asset bundling: `studio build --install-mod ... --asset-dir <dir>` reads the texture paths from the shaders of the built NIF, looks them up case-insensitively in the given folders, and copies them to `Data/<relpath>` in the mod zip; missing textures are reported (`assets.copied`/`assets.missing`). Live tested with CBBE Body: 3 textures referenced, dummy asset found and included in the mod as `Textures/actors/character/basehumanfemale/femalebody_d.dds`.
- Not yet: zaps/vertex deletion (nifly `DeleteVertsForShape` is available, but skin-partition/TRI remapping and GUI index buffers are still needed), Outfit Studio conforming/weight painting/project saving, and ESP record bundling (copying textures/materials does not yet make the mod playable standalone without plugin records).

### Phase 4 — results (part 8: zaps/vertex deletion)
- `zap="true"` sliders: OSD diffs are now also loaded for zaps; active zaps (value > 0, with `zaptoggles` flip of default values) remove the marked vertices from the morphed meshes (positions/normals/UVs + triangle remap), with `zapped_sliders` and `zapped_vertices` in the report.
- NIF build: `nifly::DeleteVertsForShape` (+ `UpdateSkinPartitions`) via new FFI `ms_nif_delete_verts`, before positions/normals/UVs are written; TRI offsets are re-indexed after vertex deletion. `zaptoggles` is written out in mashup OSPs.
- Live tested with CBBE NeverNude: `BaseFemaleBody:0` 2.809 vertices zapped by `BodyZap`/`TopZap` (13.538 remaining), `Undies` 9.427; built NIF (20.156 vertices, 34.349 triangles) reloads correctly in nifview; `studio-gui` deliberately still leaves zaps outside the fixed vertex buffer (preview shows the full mesh).
- Still open: Outfit Studio conforming/weight painting/project saving and ESP record bundling for fully standalone playable items.

### Phase 4 — results (part 9: conforming and project saving)
- OSD writer (`OsdFile::write`, round-trip tested) and OSP writer (`slider_sets_to_xml`, `write_slider_set_file`) added; existing multi-set OSPs are rewritten with all remaining sets intact.
- `conform_set`: for each outfit shape without its own data for a body position slider, the k nearest body vertices (inverse-distance weighting, max 10, nearest without diff aborts) are used to derive per-vertex offsets; optional sparse Laplacian smoothing; new slider (if absent) is cloned from the body set; results go as a new `<Name>_conform.osd` next to the existing ShapeData.
- CLI `studio conform --dir <outfit-project> --set <outfit-set> --body-set <body-set> [--body-dir <body-project>] (--out-dir <copy> | --in-place) [--max-results 10] [--smooth N]`: copies the project (SliderSets/ShapeData/SliderPresets/SliderGroups/Categories), writes the conform OSD, and rewrites the OSP.
- Live tested: CBBE Automatron - Mechanist conformed to CBBE Body: 18 missing body sliders added (including NipBGone, Nipple*, BreastsCleavage), 5.757 offset points, new OSD; 16 sets in the copied OSP remained intact; then `studio morph` on the copy with `NipBGone=100 Breasts=50` -> 2 sliders applied, max displacement 1.021, 0 missing data. Debug runtime ~4.6 s for 12.706 x 22.708 kNN (faster in release).
- Still open: weight painting (interactive brush + writing bone weights), GUI index buffer refresh for live zaps/small weights, and ESP record bundling for fully standalone playable items.

### Phase 4 — results (part 10: weight painting core)
- `nifly` FFI for FO4 `BSTriShape` weights: read bone list (`GetShapeBoneList`), read/write raw 4-slot weights per vertex via `SetShapeVertWeights` (normalized, max 4 influences).
- `weights_info` and `paint_weights` in `modsmith-studio`: selection via vertex indices/ranges or sphere (`--center x,y,z --radius r`), modes `set`/`add`/`subtract`, optional Laplacian smoothing over mesh adjacency, normalization and top-4; writes a new NIF.
- CLI: `studio weights-info --nif <file> [--shape]` and `studio weights-paint --nif <in> --out <out> --shape <shape> --bone <bone> (--vertices 0-9 | --center x,y,z --radius r) --weight W [--mode set|add|subtract] [--smooth N]`.
- Live tested on the built CBBE body: 58 bones, 22.708/22.708 vertices weighted; `LBreast_skin` (bone index 17) set on vertices 0-9 with weight 0.75; output NIF reloads in nifview (22.708 vertices, 43.150 triangles), 0 unweighted.
- Not yet: interactive weight-paint brush in `studio-gui` (core/CLI is in place), GUI live buffers for zaps/small weights, and ESP record bundling.

### Phase 4 — results (part 11: weight-paint brush in the GUI)
- `studio-gui` now has two modes (Tab): Sliders and Weights. In Weights mode, the left panel shows the bones of the selected shape; arrow keys/PgUp/PgDn or click selects the bone; `[`/`]` = brush radius, Left/Right = strength, `M` = add/subtract/set, `S` saves the weights (`--weights-out`, default `studio_painted.nif`).
- Brush works in screen space: when left-dragging in the 3D view, all vertices of the paint shape within the brush circle are selected (projection using the same MVP as the renderer) and modified via `WeightEditor::paint_indices`; vertex buffer gets a weight attribute and the shader colors the mesh red/orange based on the bone weight (heatmap). Right-dragging rotates as before.
- `WeightEditor` (in-memory weights, open/paint/save) in `modsmith-studio`; GUI starts with the source NIF and first shape (or `--paint-shape`), `--paint-bone` not needed (selection in GUI).
- Wayland smoke test (`DISPLAY`/`XAUTHORITY` empty, CBBE Body + Curvy, 20 frames): exit 0 in ~0.7 s; weight editor loads on the source NIF (no warning).
- Not yet: combined saving of morph result + painted weights in one build (painter writes the source NIF with weights; build writes the morph NIF), undo in the GUI, GUI index buffer for live zaps/small weights, and ESP record bundling.

### Phase 4 — results (part 12: typewriter font in the GUI)
- The 5x7 pixel font has been replaced by a real monospace/typewriter font: **Courier Prime Regular** (SIL OFL, embedded in `crates/studio/assets/fonts/` with `OFL.txt`).
- `font.rs` rasterizes ASCII 32-126 with `ab_glyph` into an R8Unorm atlas (32 px base, linearly filtered, white texel for rectangles); the UI pipeline now uses a texture+sampler and per-glyph UV quads, so text reads sharp and typesetter-like at any size.
- GUI text sizes: headers ~19 px, labels ~17 px, sub/footer ~14 px; monospace alignment of slider lists is preserved.
- Unit test checks rasterization, monospace advance, and whitespace glyph; Wayland smoke 20 frames exit 0.

### Phase 4 — results (part 13: weights in build + live zaps in GUI)
- `studio build --weights-nif <painted.nif>` copies bone weights (shape name + equal vertex count) into the built NIF(s), including GenWeights variants and `--install-mod`; shapes with a different vertex count (e.g. active zaps) are reported in `weights.shapes_skipped`. Live: CBBE Curvy + painted NIF -> 22.708 weights copied, NIF reloads.
- `studio-gui` now uses dynamic vertex/index buffers (capacity = unzapped base): `refresh_meshes` rewrites positions/normals/weights and indices and updates `index_count`, so zaps are removed/restored live in the preview on slider changes. `MorphSession::max_mesh_counts()` provides the buffer capacity.
- Wayland smoke `CBBE NeverNude` (zaps active) and `CBBE Body`: both 20 frames, exit 0, no error log.
- Still open: ESP record bundling for a standalone playable item, undo in the GUI, small-weight variant in the GUI, and wiring project saving into the GUI.

### Phase 4 — results (part 14: camera controls in the GUI)
- 3D preview in `studio-gui` now has orbit, pan, and zoom: left-dragging rotates (X/Y axis), right-dragging pans in Sliders mode (in Weights mode right-drag rotates and middle mouse button pans), mouse wheel in the 3D view zooms (0.25x-6x), mouse wheel on the left panel scrolls the list, `F` resets the camera (yaw/pitch/pan/zoom).
- Pan works in camera space (pan_x/pan_y) and zoom via distance (eye z = 2.6/zoom); the same MVP is used for rendering and for the screen-space weight-paint brush, so painting stays accurate after rotating/panning/zooming.
- Wayland smoke (NeverNude + Curvy, 20 frames): exit 0.

### Phase 4 — results (part 15: GenWeights variant and undo/redo in the GUI)
- `V` toggles in the GUI between big- and small-weight variant (`_1`/`_0`) for sets with `GenWeights`; slider values are then edited on the small set and presets populate both big and small values (`size="small"`), just like BodySlide. The title shows `[big]`/`[small]`.
- `Z`/`Y` = undo/redo of slider/preset changes (snapshot of big and small values, max 100 steps); `R` resets defaults and can itself also be undone.
- Wayland smoke on CBBE NeverNude and on the synthetic GenWeights test set (`weighted-bs`): both 20 frames, exit 0.

### Phase 4 — results (part 16: BA2 sources for asset bundling)
- `assets.rs` can now also pull textures from FO4 BA2 archives (`--asset-ba2 <file.ba2>`, repeatable) via the `ba2` crate (GNRL/DX10): BA2s are mapped/indexed once, keys are matched case-insensitively (with direct hash fallback), and found files are extracted to `Data/<relpath>`. `assets.copied_from_ba2` in the report shows which came from BA2.
- Loose `--asset-dir` takes precedence; missing textures are reported in `assets.missing`. Unit test creates a BA2, extracts a DDS entry, and checks the bytes.
- Not yet: ESP record bundling (plugin records/FormIDs) for a fully standalone playable item.

### Phase 4 — results (part 17: plugin inspection and carrier ESL)
- New `plugin.rs`: read-only TES4 plugin inspector (ESP/ESM/ESL) that reads flags (master/light), masters (MAST), and record counts per signature (GRUP/record recursion); live tested on `unofficial fallout 4 patch.esp` (master=true, 16 masters, 31.748 records, including ACHR/ACTI/ARMA).
- Carrier ESL writer via `esl-writer` (MIT/Apache): `studio plugin-carrier --out <name.esl> [--author] [--description]` writes a minimal Fallout 4 light master without records (57 bytes); `studio build --install-mod ... --carrier-esl <name>` includes `Data/<name>.esl` in the mod zip.
- CLI: `studio plugin-info --file <plugin>` and `studio plugin-carrier ...`.
- Not yet: real record generation (ARMO/ARMA/constructible) for a completely new mashup item; that requires plugin record serialization with FormIDs/masters and is the next building block. Carrier ESL is the first step (plugin slot/BA2 carrier).

### Phase 4 — results (part 18: plugin record inspection + clothing/setdressing requirement)
- `studio plugin-records --file <esp> --sig <ARMO|ARMA|COBJ|...> [--limit N]` dumps raw subrecords (signature, size, hex, text) from real plugins; tested on `2lm_slocums_camping4cc.esp` (ARMO with EDID/OBTN/FULL/MOD2/BOD2/RNAM/KSIZ/KWDA/MODL/...) and COBJ (EDID/YNAM/ZNAM/FVPA/CNAM/BNAM/FNAM/INTV).
- Established requirement (see `AGENTS.md`): clothing is not setdressing. Clothing mashup as a separate mod = `ARMO` + `ARMA` + `COBJ` (chemistry station, user-chosen craft name); setdressing uses `STAT`/`MISC`/`FLST` + workshop COBJ. The record generator (ARMO/ARMA/COBJ) is in part 19; without `--craft-name`, a mashup is still only an asset/mod override.

### Phase 4 — results (part 19: clothing record generator ARMO/ARMA/COBJ)
- `modsmith-studio::plugin::write_clothing_plugin` writes a complete Fallout 4 clothing plugin with master `Fallout4.esm`: `ARMA` (EDID, BOD2, RNAM HumanRace, DNAM, MOD2/MO2T + MOD3/MO3T with NIF path), `ARMO` (EDID, OBND, PTRN, FULL = user name, MOD2/MO2T, BOD2 slotmask, RNAM, KSIZ/KWDA, DESC, INRD, INDX, MODL = ARMA FormID, DATA value/weight, FNAM, APPR) and `COBJ` (EDID, FVPA ingredients, DESC, CNAM = ARMO, BNAM = `WorkbenchChemlab` `00102158` (chemistry station), FNAM = recipe category `KYWD`, INTV=1). Light ESL: own FormIDs `01000800+`, flags ESM|light; `.esp` variant without light/ESM flag.
- CLI: `studio plugin-clothing --out <file.esl|.esp> --name "<name>" --model <path-under-Meshes> [--model-female] [--component <hex>:<n>] [--value] [--weight] [--slot-mask] [--category] [--editor-id]`.
- `studio build ... --install-mod <mod> --craft-name "<name>"` generates and automatically packages the plugin in the mod (`Data/<name>.esl` or `--craft-plugin <name>.esp`), with the built NIF path (relative to `Data/Meshes`) in ARMA/ARMO; JSON report `craft` with FormIDs/station/ingredients. Tested with mashup CBBE Body + Automatron Mechanist in an isolated store: mod contains `FemaleBody.nif`, `FemaleBody.tri`, `Mijn_Outfit.esl`; plugin-info: master/light, 1× ARMA/ARMO/COBJ/KYWD; `plugin-records` shows `FULL="Mijn Outfit"`, `CNAM` to ARMO, `BNAM=00102158`, `FNAM` to its own KYWD.
- Not yet: BGSM materials, in-game craft/test by Roy; setdressing generator (STAT/MISC + workshop COBJ).

### Phase 4 — results (part 20: first-person models in clothing records)
- ARMA generator now optionally writes `MOD4`/`MO4T` (male/default first-person) and `MOD5`/`MO5T` (female first-person), with the same 20-byte `MOxT` blocks as the third-person models. Without a first-person model the record remains valid, but `ClothingPluginReport.warnings` contains an explicit warning.
- `studio plugin-clothing`: `--first-person-model <path-under-Meshes>` and optional `--first-person-female-model <path>`; female without male is rejected.
- `studio build --craft-name`: `--first-person-nif <file>` and optional `--first-person-female-nif <file>` copy the NIF(s) as `<OutputFile>_1st.nif` (and `_1st_f.nif`) to `Data/Meshes/<OutputPath>` in the mod zip and populate ARMA `MOD4`/`MOD5`; both require `--craft-name`, and a missing file produces a not-found error.
- Tested with mashup CBBE Body + Automatron Mechanist + CBBE `1stPersonFemaleBody.nif` in an isolated store: mod contains `FemaleBody.nif`, `FemaleBody.tri`, `FemaleBody_1st.nif`, and `Mijn_Outfit.esl`; ARMA record contains `MOD2/MOD3` to `FemaleBody.nif` and `MOD4/MOD5` to `FemaleBody_1st.nif`, `warnings` empty. Without first-person NIF: 1 warning.
- Not yet: automatic first-person mesh generation from BodySlide shapes (BodySlide sets usually do not provide those), separate male/female third-person variants in `studio build` (same NIF for `MOD2`/`MOD3`), BGSM materials, in-game test.

### Phase 4 — results (part 21: automatic first-person morph on preset)
- `MorphSession::base_meshes()` + `morphed_meshes_unzapped()` and `morph_first_person_nif`: transfers the preset deltas of the morphed reference shape (name match, or any shape) via inverse-distance kNN (k=4) onto the first-person source NIF; UVs/normals/weights are preserved, normals are recomputed. Live tested with CBBE Body + preset `CBBE Curvy` + `1stPersonFemaleBody.nif`: 1470 vertices morphed, max displacement 1.22; `studio build --first-person-nif` provides a `first_person` report with `morphed=true`. `--first-person-raw` copies without morph; without a match the NIF remains with a warning.
- Batch build: `studio batch` (alias `build-all`) in `studio/src/batch.rs` + CLI; preset + `--value`, `--set`, `--exclude`, `--filter`, `--out-dir` (Data-relative), and `--install-mod`/`--profile`. Detects OutputPath+OutputFile conflicts case-insensitively; policy `skip` (default: skip and report all conflicting sets), `first`, `last`, `error`. Live tested: Automatron 16 sets -> 16 NIF + 16 TRI in ~0.9 s, as a mod with 32 files; CBBE folder 5 sets share `FemaleBody.nif` -> 1 conflict group, default 0 built/5 skipped, `first` builds `CBBE Body`.
- Presets: `preset-save` (base/defaults/values/small-values, conflict without `--yes`), `preset-import`, `--preset-file` in build/batch, GUI `S` saves current values under `--preset-save-name`; preset compatibility: set mismatch warning + missing slider names ignored with warning. `load_presets_with_files` validates extra XML. Live tested: `Essie` saved from `CBBE Curvy` + override; preset with 3BA sliders on CBBE gives 2 warnings for missing sliders.
- Not yet: automatic batch first-person per outfit (batch has no per-set source NIF; `--first-person-nif` works in single build), preset mapping for renamed sliders, and in-game test of clothing/first-person.

### Phase 4 — results (part 23: live in-game test of clothing plugin)
- Live in Fallout 4 (`fallout4` profile) tested with mod `ModSmith Test Outfit` (`9cf0895dad6f398a`): mashup CBBE Body + Automatron Mechanist, preset `CBBE Curvy` with `Breasts=50`, automatically morphed first-person NIF, plugin `ModSmith_Test_Outfit.esl` (ARMO/ARMA/COBJ/KYWD) with recipe at `WorkbenchChemlab` (4× cloth).
- Roy's result: item appears in inventory, recipe is present/crafts at the chemistry station, first-person and default controls work. Only visual point of attention: slight clipping at the hips.
- Cause of clipping (test setup, not a record error): the mashup contains both the naked CBBE body shape (`CBBE`) and the Mechanist armor shape (`MechanistBody:0`) in one outfit NIF; the body under the armor moves with a different preset/weights and pokes through the armor at the hips. For real outfits: select only outer clothing/outer shapes or zap away the hidden body; the record/deploy path is hereby confirmed in-game.
- The test mod is still deployed in `fallout4`; disable/clean up via `profiles disable fallout4 9cf0895dad6f398a` + `deploy` + `plugins sync`.

### Phase 4 — results (part 24: GUI rotation fixed + textures in preview)
- Rotation order in `studio-gui` corrected: the NIF Z-up→Y-up base rotation (`Rx(-90°)`) is applied first, then `Ry(yaw)` (turntable around the vertical axis) and `Rx(pitch)` (tilt). Previously yaw/pitch came before the base conversion, causing horizontal dragging to roll around the view axis; now left-dragging behaves like a normal turntable.
- Textures in the GUI preview: new DDS decoder (`dds.rs`, DXT1/DXT3/DXT5/BC1/BC2/BC3 + uncompressed 24/32-bit), `AssetResolver` in `assets.rs` (loose folders case-insensitively + BA2 without extracting to disk), and per-shape diffuse `_d.dds` loading from the source NIF. `studio-gui` gets `--texture-dir` and `--texture-ba2` (repeatable; ancestor folders of `--dir` are included automatically). Mesh shader has UV + texture bindings per draw range; shapes without texture fall back to the old teal shading; weight heatmap keeps working. Live smoke: demo set with 2 shapes, 2 textures loaded from deployed `Data`, 20 frames exit 0 (<1 s).
- Not yet: BC7/BC5 diffuse (BC5 is normals; not needed for diffuse), normal/specular maps, alpha-cutout discard, and the phantom/mannequin body in the GUI.

### Phase 4 — results (part 25: front-view start + phantom/mannequin in GUI; body not in outfits)
- `studio-gui` now starts in front view (`DEFAULT_YAW = π`, `DEFAULT_PITCH = 0`; NIF front is +Y, after Z-up→Y-up conversion and 180° yaw the model looks straight at the camera); `F` resets to the same front view.
- Phantom/mannequin: `--mannequin-set "<body-set>" [--mannequin-dir <dir>] [--mannequin-hidden]` loads a second `MorphSession` (e.g. `CBBE Body`) as preview reference. The same preset/values are applied to both; `sync_mannequin` copies shared slider values from the outfit, body sliders that exist only in the body set keep their preset value. **B** toggles the mannequin on/off; the camera framing (`compute_model`) always includes the body so toggling does not zoom. The mannequin gets its own textures from its source NIF and has `weight=0` (not in the weight editor); the mannequin session is never exported.
- `studio mashup` excludes body sets (`FemaleBody`/`MaleBody`/1st-person bodies) from export: shapes are skipped and reported in `excluded_body_shapes` + warnings; `first_set` (OutputPath/OutputFile) comes only from the first real outfit shape. Live GUI smoke with split demo (Mechanist-only outfit + CBBE-only mannequin): 2 textures loaded, 20 frames exit 0; with `--mannequin-hidden` also exit 0.
- Not yet: adjusting mannequin body sliders separately in the GUI (now preset/shared sliders), and replacing the in-game hip-clipping test mod with an outfit-only build.

### Phase 4 — results (part 26: Studio GUI File menu + project open/save/export)
- GUI shell: top bar with clickable `File` menu and shortcuts: Open (Ctrl+O), Save Project (Ctrl+S), Save Project As (Ctrl+Shift+S), Export NIF (Ctrl+E), Save Preset, Save Preset As, Quit; path/name prompt with typing/Backspace/Enter/Esc; title shows project path + dirty marker `*`.
- Project actions: `open_project` loads another BodySlide folder/set, adopts matching slider values, reloads textures/mannequin/editor and rebuilds GPU buffers (with Device/Queue clone); Save Project writes the edited base NIF back atomically with `.nif.modsmith.bak`; Save Project As copies the project folder, writes the edits into the copy and switches to it; Export NIF writes the current morphed/edited NIF via `write_morphed_nif_from_source` (with a temporary edited source NIF, never the mannequin). `MorphSession::write_base_nif` writes positions/normals/UVs back into a NIF copy while preserving skinning/shader blocks.
- `--start-mode sliders|weights|edit` and `--start-tool select|move|inflate|smooth` for smoke tests; all three modes render in the demo (exit 0).

### Phase 4 — results (part 27: Outfit Studio Edit mode in the GUI)
- New mode `Edit` (Tab cycle Sliders → Weights → Edit): shape selection in the left panel (click or arrows), tools Select/Move/Inflate/Smooth (`1`-`4`), select-all/clear (`A`/`C`), undo/redo (`Z`/`Y`) with `EditAction` offset stack.
- Selection: dragging with the left button draws a rectangle in the viewport; vertices are projected and selected via the same MVP (red/orange highlight via the weight vertex attribute), selection box is drawn as an overlay. Move/Inflate work with dragged mouse deltas converted via the inverse model rotation and scene radius; Smooth does one Laplacian pass over the selected vertices; all changes go as base offsets to `MorphSession::add_base_offsets`, so sliders/presets keep working on top. In Edit mode zaps are off (stable indices).
- Not yet: vertex/face delete as a GUI tool, lasso/brush selection, conform button in the GUI, texture alpha cutout, and building a mod/plugin directly in the GUI (that still requires `studio build`/`batch` or the CLI).

### Phase 4 — results (part 28: Deflate tool and subtle selection highlight)
- Edit mode now has an explicit **Deflate** tool (key `4`, `--start-tool deflate`): pushes selected vertices inward along their normals; Inflate remains `3`, Smooth is now `5`. Selection highlight uses weight `0.18` instead of `0.85`, so the orange haze no longer dominates the texture/mesh. Docs/MANUAL updated.

### Phase 4 — results (part 29: selection as cyan outline instead of orange haze)
- Selection tint completely removed from the weight heatmap channel; in Edit mode the selection is now projected as a 2D overlay of cyan outlines (boundary between selected and unselected vertices, or wireframe when everything is selected, max 6000 lines) via the same MVP. As a result, texture, shape and clipping remain fully visible during Select/Move/Inflate/Deflate/Smooth; weight heatmap in Weights mode is unchanged.

### Phase 4 — results (part 30: Inflate/Deflate more responsive + +/- nudge)
- Inflate/Deflate now use the dominant drag axis (up or right = tool direction, down/left = reversed), factor increased from 0.8 to 1.8, and show live in the status line how many selected vertices are being inflated/deflated. `+`/`=` and `-`/`_` directly apply an inflate/deflate step of 2% of the scene radius to the selection (with undo). Core offset path verified with a probe: moving 100 vertices 3.0 along normals changes `morphed_meshes` by exactly 3.000 and recalculates normals.

### Phase 4 — results (part 31: finer steps + clickable Edit tools)
- Inflate/Deflate drag factor back from 1.8 to 1.0 (model pixel per screen pixel), Smooth factor 0.5 → 0.25, camera rotation 0.01 → 0.008 rad/px, undo stack capped at 120 actions. `+`/`-` nudge now uses exactly `one_pixel_step` (2·distance·tan(22.5°)/height·radius, scaling with zoom/radius) = one screen pixel per press.
- Edit mode has a clickable tool button row (`SEL MOV INF DEF SMO`) above the shape list; shape list starts at `EDIT_LIST_TOP=106`. Mouse clicks on the buttons select the tool, arrows/click select the shape.

### Phase 4 — results (part 32: Tab order, wheel nudge and configurable controls)
- Tab cycle changed to Sliders → Edit → Weights → Sliders.
- Edit mode: plain mouse wheel = nudge on the selection (`nudge_pixels_per_wheel_notch`, default 1 pixel per click; up = inflate, down = deflate), Alt+mouse wheel = zoom; panel scroll and other modes keep zoom/scroll as before.
- Settings: `File → Settings...` modal (↑↓ row, Enter rebind key, ←→ numeric value, Esc closes/saves); keybindings for 17 actions (mannequin, front view, variant, undo/redo, preset save/next/reset, edit tools, select all/clear, nudge +/-) and 4 sensitivities (wheel nudge, rotation speed, smooth strength, inflate/deflate drag scale). JSON persistence at `$XDG_CONFIG_HOME/modsmith/studio-gui.json` or `~/.config/modsmith/studio-gui.json`, override with `--settings <path>`. Serde roundtrip unit tested.

### Phase 4 — results (part 33: explicit mode indicator in Sliders)
- Sliders panel now shows `SLIDER MODE  <set>  <n>/<total>` in the top left (analogous to `EDIT ...` and `WEIGHTS ...`); window title also contains `— Sliders —`. Clearer separation of the three work modes.

### Phase 4 — results (part 34: layers panel in the GUI)
- At the top right of the 3D view is a clickable LAYERS panel: per outfit shape a `[x]` toggle (`hidden_shapes`), the mannequin (`[x] Mannequin (...)`, same state as `B`) and `[x] Textures` (flat shading when off). Hidden layers are filtered out of `mesh_data` but remain in the camera framing; status line reports the toggle. Intended for inspecting texture mapping/clipping per layer and making screenshots easily.

### Phase 4 — results (part 35: LAYERS under right mouse click + vanilla body in demo)
- LAYERS panel hidden by default; right mouse click in the viewport without drag (>4 px = camera drag) toggles the panel; top bar shows hint `RMB: layers` / `RMB: hide layers`. Clicking layer rows remains left-button; camera right drag keeps working.
- Demo mannequin replaced by vanilla `FemaleBody.nif` from `Fallout4 - Meshes.ba2` (with corresponding vanilla `femalebody_d.dds`) instead of CBBE mesh + vanilla texture, because the screenshot showed a UV/texture mismatch (CBBE shape with vanilla atlas). For real CBBE projects, the CBBE body texture must be in the texture dir.

### Phase 4 — results (part 36: clean live Fallout 4 test mod + first-person texture bundling)
- `studio build` now also bundles textures from first-person NIFs with `--asset-dir`/`--asset-ba2` (`extra_files` in the build -> same `assets_data` folder and mod zip; report `assets` merged).
- Live `fallout4` profile: new mod `ModSmith Clean Test Outfit` (`ad196e304e69f5ea`) built without body shape: `CleanTestOutfit.nif` contains only `MechanistBody:0` (CBBE shape removed), plus `CleanTestOutfit_1st.nif`, `CleanTestOutfit.tri`, `ModSmith_Clean_Outfit.esl` (ARMA/ARMO/COBJ/KYWD, recipe 4× cloth at `WorkbenchChemlab`, item name `ModSmith Clean Outfit`) and bundled femalebody/Mechanist textures. Old test mod `ModSmith Test Outfit` (`9cf0895dad6f398a`) removed from the profile; deploy (4 new hardlinks, 945 unchanged, 4 old files removed) and `plugins sync` executed; `Plugins.txt` now contains `*ModSmith_Clean_Outfit.esl`. In-game test by Roy: **all good** (inventory, recipe at chemistry station, crafting, third/first person and no hip clipping anymore).

### Phase 4 — results (part 37: vertex delete, conform button and quit confirmation)
- Core: `MorphSession::delete_vertices` removes vertices from a shape, drops the corresponding triangles, remaps all OSD slider diffs and maintains `original_indices`; `write_base_nif` applies the vertex delete via nifly (preserving skinning/partitions) and writes positions/normals/UVs; `reset_original_indices` after in-place save. Probe on demo: 12706→12699 vertices, 7 removed, NIF reloaded with 12699 verts/12699 UVs and valid weights.
- GUI Edit mode: button row extended to `SEL MOV INF DEF SMO DEL CONF`; `Del`/`Backspace` and `DEL` delete the selection (not undoable, dirty marker, weight editor off until reopening); `CONF` and File → Conform to Mannequin Body call `conform_set`, write `<set>_conform.osd`, update the OSP and reload the project.
- Quit confirmation: Settings option `confirm_on_quit` (default `on`) with its own row in the Settings panel; `Esc`, `Q`, `Ctrl+Q`, File → Quit and window close show a confirmation modal (`Enter`/`Y` quit, `Esc`/`N` cancel) with a warning on unsaved mesh edits. Turning it off in Settings closes immediately.

### Phase 4 — results (part 38: F1 Controls/Help popup instead of long footer)
- All long control lines at the bottom have been removed; footer shows only status or short hint `F1: CONTROLS / HELP  TAB: MODE  ESC: QUIT`, truncated to window width.
- `F1` and `File → Controls / Help... (F1)` open a responsive modal (`clamp` to window size) with all controls per mode (general/Sliders/Edit/Weights/File), dynamically fed by the configured keybindings and sensitivities; scroll with ↑↓/PgUp/PgDn/wheel, close with F1/Esc. Mouse/keyboard input elsewhere is blocked while the popup is open.

### Phase 4 — results (part 39: Build Mod dialog in the GUI)
- `File → Build Mod... (Ctrl+B)` opens a modal build dialog: mod name, optional craft name (plugin ARMO/ARMA/COBJ at chemistry station), optional first-person NIF path (automatically morphed with current preset), optional profile to enable, and `Bundle textures` toggle. `↑↓` field, typing edits, Enter next/toggle/build, Esc cancel.
- Build flow in the GUI reuses the core: writes edited base NIF (including vertex deletes) to temp, builds NIF/TRI (+`_1`/`_0` with GenWeights), first-person NIF, textures via `bundle_nif_textures` (incl. first-person), plugin via `write_clothing_plugin`, zips it all as `Data/...` and adds it to the store via `Store::open_default()` in category `OUTFITS & APPEARANCE`, with optional `enable_mod`. Studio crate has `modsmith-core` and `zip` as dependencies for this.
- Not yet: batch build dialog in the GUI (remains CLI `studio batch`) and profile selection as dropdown (currently text field).

### Phase 4 — results (part 40: Mods & Profiles workspace in the GUI)
- New tabs at the top: **Studio** and **Mods** (top bar tabs; `--start-workspace studio|mods`). Mods workspace uses `modsmith_core::store/loadorder/deploy/plugins`: profile list on the left, mod list on the right (enabled mods in effective load order via `sort_mod_ids`, then disabled alphabetically) with `[x]` status; click toggles enable/disable (disable + `deactivate_mod_dlls`), buttons Refresh/Deploy/Purge/Sync Plugins, purge confirmation modal, F5 refresh, wheel scroll, status line.
- `do_build_mod` and other modals switch to Studio where needed; quit confirmation and purge confirm are drawn in both workspaces. Mods smoke against the live store (read-only): exit 0.
- Not yet: installing/removing mods, collections, downloads and drag-and-drop load order in the GUI (CLI remains complete).

### Phase 4 — results (part 41: Mods before Studio, 10px mod/profile font and Ctrl +/-/0)
- Workspace tabs swapped: **Mods** comes before Studio and is the default startup (`--start-workspace mods` default, `studio` override). Mode tabs match in top bar, click areas and help.
- Mods workspace: profile and mod names default 10 px (`mods_font_px`, Settings row `Mods/profiles font size (px)`, range 7-24); row heights (`mod_row_height`/`profile_row_height`) scale dynamically with font size. `Ctrl +`/`=` and `Ctrl -`/`_` adjust by 1 px, `Ctrl+0` resets to 10 px; saved immediately in settings and status line shows the new size. Meta texts scale 2 px smaller; names are truncated to window width.

### Phase 4 — results (part 42: Ctrl+/-/0 fix in Mods + 12px default with migration)
- Bug: the Mods workspace key handler was before the Ctrl shortcuts and always returned, so Ctrl+O/S/B/E and Ctrl +/-/0 did not work in Mods. Ctrl block placed before the Mods key handler; Ctrl +/-/0 is deliberately limited to the Mods workspace (Studio font does not zoom).
- Default font size for profiles/mods increased from 10 to 12 px (meta 10 px, row height scales dynamically); Ctrl+0 resets to 12 px. Settings get `settings_version`; when loading an old config (no version) with the old 10px default, it is automatically migrated to 12 px without touching other user settings. Unit test for legacy migration added.

### Phase 4 — results (part 43: default Mods font size 14 px)
- Default `mods_font_px` increased to 14 px (meta 12 px); Ctrl+0 resets to 14 px. `settings_version` 3; old configs without a version or with the old 10/12px default are migrated to 14 px (explicit 14 px stays as is). Docs/help/tests updated.

### Phase 4 — results (part 44: collapsible/pinnable sidebars in Mods and Studio)
- Both workspaces have a pin button (`P`) at the top right of the sidebar; default `pinned = true`. Unpinned (`pinned=false`) collapses the sidebar to a `SIDEBAR_COLLAPSED_W=16px` strip; hovering over the left edge sets `peek=true` and shows the sidebar (and in Mods the mod list) fully again; mouse beyond the panel width collapses it again. Pin click toggles and resets peek; status line reports pinned/unpinned.
- Studio: panel width, viewport aspect/MVP, paint/selection hit tests, tool buttons, slider/weights/edit lists and pin hit now use dynamic `studio_sidebar_width()`; content is only drawn when expanded, otherwise a subtle border strip. Mods: dynamic `mods_sidebar_width()` for profile panel, toolbar and list positions, plus collapsed strip; pin/profile hitboxes respect expanded state. Controls/help and docs updated.

### Phase 4 — results (part 45: Mods GUI — adding mods and creating profiles)
- Mods toolbar extended with `Add Mod...` and `New Profile...` (6 buttons). `Add Mod...` opens a path prompt and calls `Store::add_archive` (existing mod reused; FOMOD defaults are reported); then `refresh_mods`. `New Profile...` parses `<name> [game]` (default fo4), calls `Store::create_profile` and selects the new profile.
- PromptAction/Prompt modal extended with InstallMod/NewProfile; error messages in `mods_status`. Not yet: removing mods, collections/downloads and order/category in the GUI.

### Phase 4 — results (part 46: Nexus API key in Settings + hourly/daily usage counter)
- Core (`nexus.rs`): `NexusUsage` + persistent `nexus_usage.json` in config dir; `record_usage_headers` reads `X-RL-Hourly/Daily-Limit/Remaining/Reset` on every v1 and GraphQL response and updates cache+busy; `write_api_key` writes to `<config>/nexus_api_key` with mode 0600 (rejects empty/whitespace/control keys), `clear_api_key` removes it; `NexusClient` timeout 15s. Unit test for header parsing. Live `nexus status` populated: hourly 2000/2000, daily 20000/20000.
- GUI: Settings row `Nexus API key` opens masked prompt (`secret`); Enter saves, validates via `validate_user` and reports name/Premium; empty Enter removes key; API key status (`set (name)`/`not set`) in Settings. Nexus usage counter at the bottom right in both Mods and Studio (`hourly r/l  daily r/l`, `not connected`, or `key set (no usage yet)`); Mods `F5` reloads from file. Controls/help and docs updated.

### Phase 4 — results (part 47: responsive Mods buttons, Nexus counter only Mods, game filter)
- Mods toolbar: `mods_button_rects()` lays out 6 buttons responsively (available width, columns 1-6, buttons 86-118px, wrapping to multiple rows); `mods_list_top()` shifts the list down; mouse hit test uses the same rects; buttons shorten labels/truncate at narrow width. Nexus usage counter only in Mods (no longer in Studio); at window width <720px the counter stacks above the status line and the status line is truncated to remaining width.
- Game filter: `infer_mod_game` classifies mods via `nexus.game` or file layout (cp2077: archive/bin/r6/red4ext/redmod/.archive; fo4: data/meshes/textures/scripts/plugins/ba2/nif/dds/dll/...); `mods_display_list` filters on game of selected profile (unknown only under fo4). `cyberpunk2077` therefore no longer shows Fallout mods; empty list shows a game-specific message.
- Fix: unused `mods_panel`/constants removed.

### Phase 4 — results (part 48: explicit game ownership per mod instead of GUI layout heuristic)
- `ModRecord` has `game: Option<String>` (fo4/cp2077/starfield), serialized in `meta.json`. `canonical_game()` normalizes aliases; `Store::set_mod_game`; `add_archive*` adopts Nexus game; `enable_mod` fills game from profile or rejects mismatches (`Invalid`); `Store::open` does a one-time backfill (`state/mod_games_v1`) via profile membership, Nexus and legacy fallback (only for old records without game; deploy_root=game counts as fo4). GUI `Add Mod...` sets game of selected profile for new mods without game; GUI filters use exclusively `record.game == profile.game` (heuristic removed from GUI). Live store: 85/86 → fo4, preloader bundle also fo4 after deploy_root fix; unit tests for canonical names and enable/wrong game.
- Docs updated: game filter based on explicit metadata.

### Phase 4 — results (part 49: Mods list with category groups, load order numbers and view toggle)
- `mods_display_rows()` replaces `mods_display_list`: enabled mods get a 1-based load order number via `loadorder::sort_mod_ids`; default `mods_group_by_category=true` shows category headers in order `UNCATEGORIZED` + `DEFAULT_CATEGORIES`, with per category enabled mods (in load order, numbered) and disabled mods (alphabetical, `--`). `View: Cat` / `View: Order` button (7th button, responsive layout) and Settings row `Mods list: group by category` switch to flat load order view (enabled numbered, `DISABLED` header for rest, category tag on right). Hash/ID column removed; `#n | [x] | name` layout. Clicks on headers ignored; on mods toggle as before. Title shows mod count + active sorting.

### Phase 4 — results (part 50: Nexus category mapping and MO2-style right click menu on mods)
- `category_from_nexus()` in loadorder (token-based mapping of Nexus collection `details.category` → load order category; prevents substring pitfalls such as Miscellaneous→cell); `ModRecord.nexus_category` stores source label; `Store::set_nexus_category`; collections install calls this for nexus and bundle mods; one-time migration `mod_categories_v2` populates existing mods from `state/collections/*.json` (live: 35 Nexus categories, including Bug Fixes→PATCHES & FIXES, Utilities→FRAMEWORKS, UI→UI / HUD, Gameplay→GAMEPLAY, Armour→WEAPONS & ARMOR, Textures→VISUALS, Player Settlement→WORLD CHANGES; Miscellaneous/Performance fix). `mods add --game` added.
- GUI: right click on a mod row opens context menu (`ModContextMenu`): mod name, Enable/Disable, Set category > submenu with 13 categories (active marked), clicking outside/Esc closes; `Store::set_category` + refresh; submenu selects category. Imported test file `~/Downloads/Improved Skin Texture 3.0-9810-3-0.zip` as `Improved Skin Texture` (id 59555d7a8b504bf8, game fo4, UNCATEGORIZED; zip contains only Data/textures, no metadata file).

### Phase 4 — results (part 51: remember last active profile)
- `Settings.last_profile: Option<String>`; on profile selection (click in profile list or `New Profile...`) the profile is saved immediately via `remember_selected_profile()`. On first `refresh_mods` after start, `last_profile` (case-insensitive) is selected; without history it falls back to the profile with the most mods (practically fallout4 instead of alphabetically first cyberpunk2077). Documentation updated.

### Phase 4 — results (part 52: collapsible category headers in Mods list)
- `App.collapsed_categories: BTreeSet<String>`; `mods_display_rows()` skips members of collapsed categories (also `DISABLED` header in load order view); headers show `[-]` expanded / `[+]` collapsed with total mod count; clicking a header toggles the category and reports it in the status line. Clicks on mod rows/context menu remain unchanged; state is retained across refresh.

### Phase 4 — results (part 53: category collapse/expand state persistent)
- `Settings.collapsed_categories: Vec<String>` (serde default) in `studio-gui.json`; `category_collapsed()`/`toggle_category_collapsed()` use this list and save immediately on click. Restart loads the same collapsed categories. Settings roundtrip test extended.

### Phase 4 — results (part 54: context menu move/remove + safe Store removal)
- Core: `Store::remove_mod` (validation, removes mod folder) and `Store::remove_profile` added. GUI context menu extended with `Move earlier in load order` / `Move later in load order` (swaps position with neighbor within the same category in the profile and reports error at edges/other category) and `Remove mod from store...` (confirmation modal; refuses if mod is still enabled in a profile or appears in a deploy manifest; then store removal + refresh). `ModsConfirm` extended with `RemoveMod(String)`.

### Phase 4 — results (part 55: delete profile via right click menu)
- `ProfileContextMenu` on the profile list (right click): `Delete profile...` → confirmation modal `ModsConfirm::DeleteProfile(name)`; `delete_profile_confirmed` refuses if deploy manifest has entries (`purge first`), calls `Store::remove_profile`, refreshes lists and updates `last_profile`/selection. Esc closes profile/mod context menu. Docs updated.

### Phase 4 — results (part 56: Play button per profile)
- Mods workspace: green **Play** button per profile row. `play_profile()` selects/remembers profile and starts a background thread that runs `deploy::deploy` (without force) + for FO4 `plugins::sync_plugins` and then launches the game via `steam -applaunch <appid>` (FO4 377160, CP2077 1091500, Starfield 1716740), fallback `~/.local/share/Steam/steam.sh` and `xdg-open steam://rungameid/<appid>`. `play_in_progress` prevents double starts (button shows `...`); `about_to_wait` polls `play_result` via Arc<Mutex<...>>, refreshes mods and sets status (`Play failed: ...` on conflict/sync error before launch). GUI remains responsive during deploy.

### Phase 4 — results (part 57: logo and application icon)
- Source logo added as `assets/modsmith-logo.png` (1254x1254 RGBA) plus scaled PNGs (512/256/128/64/32/16) and Windows `modsmith.ico`; `assets/README.md` documents the files.
- GUI: `studio-gui` embeds `modsmith-logo-128.png`, decodes it via the existing `png` crate, draws the logo 24x24 in the top bar (UI shader extended with logo texture/bindings and `kind` vertex field for RGBA quads) and sets the same image as window icon (`winit::window::Icon::from_rgba`). Workspace title x shifted to 240px; redundant em dash in Mods title replaced by ASCII hyphen (font has no U+2014).
- Core download preparation for the next GUI step: `download::list_downloads` and `download::delete_download_file` (rejects paths outside `<data>/downloads`, cleans up empty folders) with unit test.

### Phase 4 — results (part 58: Collections & Downloads dialog in Mods)
- New 8th toolbar button `Collections...` (responsive wrapping 8 buttons) opens a modal Collections & Downloads dialog (`collections_open`, also via `--open-collections` for screenshots/agents). At the top it shows the installed `CollectionState` of the selected profile (name/slug/revision/manifest modcount/age/domain); below that an input field for slug or Nexus URL (parser `collection_slug_from_input` supports `https://.../collections/<slug>`, `nxm://.../collections/...` and bare slugs), `[ ] Optional` toggle (`Tab`) and `Install` (`Enter`).
- Collection install runs in a background thread (`collections::install_collection` with Nexus client, `include_optional`, no dry-run), GUI remains responsive; `about_to_wait` polls `collections_result`, refreshes mods/collection status and reports counts + FOMOD defaults/first error. During installation, Mods mouse/key actions and Play are blocked with a status message; dialog may be closed with Esc and the final result appears in the footer.
- Downloads section shows `download::list_downloads` (size + relative path), selection per click, wheel/↑↓ scroll, `[Refresh]`, `[Import selected]` (existing `install_mod_archive` flow) and `[Delete selected...]` with confirmation modal (`ModsConfirm` style in the dialog, Enter/Y vs Esc/N) via safe `download::delete_download_file`.
- Helper tests added for slug parsing, byte format and dialog layout (large/small window); live visual screenshot with real store shows existing collection (`is2qjo` r6) and downloads list. Docs updated.

### Phase 4 — results (part 59: FOMOD Configure dialog in the GUI)
- Right click menu extended (7 rows) with `Configure FOMOD...` (dim if the mod has no parsed `fomod.config`; click gives explanation). `--open-fomod <mod-id>` opens the dialog directly for screenshots/agents.
- `FomodDialog` shows steps/groups/options from `record.fomod.config` with current selection from `record.fomod.selected` (defaults as fallback), cursor, scroll and error message. Selection semantics: SelectExactlyOne (radio), SelectAny (free toggling), SelectAtLeastOne (minimum 1), SelectAll (fixed/dim). `↑↓` cursor, `Space`/click toggles, wheel scrolls, `Enter`/Apply builds collection-format JSON (`{"type":"fomod","options":[...]}`) and calls `Store::configure_fomod`; then refresh + message `deploy profile to apply`; core fallback (`auto_selected`/reason) is reported. `Esc`/Cancel closes.
- Live visual check on existing FOMOD mod (`d7401a582442d49e`, Armor Cheat Map) shows 1 step/1 group/6 options and current selection; toggle semantics and layout covered by unit tests. Docs/help updated.

### Phase 4 — results (part 60: select mod row instead of toggle, checkbox hit and hover tooltip)
- Mod list: left mouse click on a mod row only selects (`selected_mod: Option<String>`, row highlight + accent bar, name gold; status reports selection). Only a click on the `[x]` checkbox (`mod_checkbox_hit`: x within `mods_panel+48..86`) calls `toggle_mod`; disabling still parks DLLs. Right mouse click also selects the mod; selection is cleared on profile switch and validated after `refresh_mods`.
- Hint line above the Mods buttons removed; hover tooltip appears for 2 seconds as soon as the cursor enters the mod list (`about_to_wait` tracks `mods_tooltip_hovering`/`mods_tooltip_until`, disappears on leaving and resets on re-entering, not during modals/context menus). Tooltip follows the cursor, clamped within the window, and shows select/toggle/right-click menu + Ctrl +/-/0 font.
- Branding: logo moved from next to the workspace name to the left in the top bar before `File` (20x20 at x=4, `File` at x=29, workspace title back at x=212). Docs/help and test for checkbox hit added.
### Phase 4 — results (part 61: Studio File > New (empty mannequin) + import clothing from mods)
- Added `MorphSession::empty(base_dir, name)` (no shapes/sliders, no NIF on disk); `apply_values_from_session`/sidebar/export/build/save-as/conform are safe for an empty or static outfit.
- File menu expanded: **New (empty mannequin) (Ctrl+N)** creates an empty project (`New Outfit`, `<data>/studio/new-outfit-<timestamp>`) while keeping the preview mannequin and resetting edit/state/textures; **Import Clothing... (Ctrl+I)** opens a modal dialog with all `.nif` files from the ModSmith store mods (`discover_store_nifs`), with live filter, scroll/selection, Import/Cancel, direct .nif path in the filter field, and Enter/Esc/Backspace typing. `--new-empty` and `--open-import` start empty or with the import dialog respectively (screenshots/agents).
- New core module `modsmith_studio::import`: `create_static_project` (NIF -> standalone BodySlide-format project with static shapes, empty .osp, ShapeData copy) and `append_nif_to_project` (clone shapes with `_2`-unique names, atomically replace source NIF, update `.osp`, retain existing shapes/sliders). GUI import adds source ancestors to texture search paths; first import opens the project, later imports append only in projects without sliders; for a slider project a safe message follows to use File > New. Empty/static Sliders sidebar shows clear NEW/IMPORT hints and `STATIC - no sliders; TAB: Edit`.
- CLI: `studio import-clothing --out-dir <dir> --name <name> --nif <nif> [--append]` calls the same core (headless/agent control). Live tested: import of demo outfit NIF + append of CleanTestOutfit (`_2`) -> GUI shows both shapes on the mannequin (3 preview textures loaded) without crashes; File-New/import dialog visually checked. Unit tests for import validation, filter/layout and empty safety; docs/help updated.

### Phase 4 — results (part 62: empty mannequin starts with game/body preset; no more stretched test preset)
- Cause of the "stretched apart" test body: the mannequin received the same `--preset` as the outfit, regardless of whether that preset belonged to the body set; the demo test preset (`Demo Preset`, set `Demo Armor`) therefore applied `Demo Width 40%`/`Demo Body Depth 25%` to the synthetic demo mannequin. In real CBBE (set `CBBE Body` + `CBBE Curvy`) the image was normal; visually confirmed.
- Added `choose_mannequin_preset()`: explicit `--mannequin-preset <name>` (`none`/`defaults` = raw body), otherwise compatible outfit `--preset` (same set or ≥5 shared slider names), otherwise automatically the best-matching body/game preset from the loaded presets (set match heavily weighted, preference for `CustomPreset`/`CBBE Curvy`, penalty for `(Outfit)`/`Zeroed`/`Vanilla`; minimum overlap 5). `apply_setup` uses this preset for the mannequin; log line `mannequin preset: ...`; invalid explicit preset exits 3. `Mannequin` stores preset name + big/small snapshot; File → New restores that snapshot (`restore_values`) so an empty mannequin always starts with the game/body preset. Docs/help/unit test updated (demo test preset ignored, Ess/CBBE Curvy chosen, explicit/none).

### Phase 4 — results (part 63: File → Load Preset... dialog)
- File menu expanded (14 items) with **Load Preset... (Ctrl+L)**; `--open-preset` opens the dialog directly. `PresetDialog` shows all loaded presets (`[set] name (N value(s))`, active with `*`), with live filter on name/set, `↑↓`, `Enter`/Load, `Esc`/Cancel, mouse click/wheel. At the top is the target: outfit with sliders or empty/static mannequin; compatible presets (set match or ≥5 shared slider names) are at the top and the current target preset is preselected.
- `apply_preset_index`: outfit project -> undoable reset defaults + apply preset values + `sync_mannequin`; empty/static project -> apply preset to mannequin (reset defaults, apply values, update snapshot `preset_name`/`preset_big`/`preset_small` so File → New remembers it). Status reports applied/unknown values and set difference; safe error if no mannequin/outfit. Help/docs + filter/layout unit test added.

### Phase 4 — results (part 64: Browse... button in Load Preset for preset XML import)
- `Load Preset` dialog now has three buttons `[Browse...] [Load] [Cancel]` (responsive equal width). `Browse...` closes the picker and opens the existing path prompt (`PromptAction::ImportPreset`, default `~/Downloads/`), with a hint for BodySlide preset XML.
- `import_preset_file`: validates file + `slider::parse_presets` (at least one `<Preset>`), copies to `<project>/SliderPresets/` with collision-safe name via `unique_preset_destination` (`_2`, `_3`, ...; never overwrite; a file in the same directory is not copied), reloads and merges presets (project + startup/body + current), reopens the preset picker with the first imported preset selected and scrolls to the correct row; message in dialog/status. Import errors are shown in the reopened dialog + status. `Esc` in the path prompt cancels.
- Help/docs/PLAN updated; unit tests expanded (three-button layout + `unique_preset_destination`), visual check of the dialog with Browse button.

### Phase 4 — results (part 65: --preset-file for game/mod presets; Ess loaded)
- GUI arg `--preset-file <file.xml>` (repeatable) added: reads and validates preset XML via `slider::parse_presets` (error/empty -> exit 3), merges with `merge_presets` into the loaded presets and `startup_presets` (available in Load Preset and for `--mannequin-preset`, retained after Open/New/Save Preset). `--mannequin-preset` validation now sees these presets too.
- Live checked with the game preset `Ess` from `CBBE EXPORT/Tools/BodySlide/SliderPresets/Ess.xml`: GUI started with CBBE Body + `--preset-file Ess.xml --mannequin-preset Ess --new-empty`; log `mannequin preset: Ess`, screenshot shows CBBE body with Ess shape. Unit test for merge-dedupe added; docs/help updated.

### Phase 4 — results (part 66: bugfix 3D aspect with expanded sidebar)
- Cause of "model distorted when the panel is visible": `compute_mvp` used `(window_width - sidebar_width) / height` as perspective aspect, while NDC spans the full window width and the image was only shifted right in NDC by `sidebar_width/window_width`. As a result, horizontally it was effectively divided by the remaining viewport aspect twice: with a 340px panel in a 798px window the model was ~1.74x horizontally stretched; with the sidebar collapsed (16px) it was barely noticeable.
- Fix: `camera_aspect = state.width / state.height` (full window, equal pixel scale x/y), `panel_shift_ndc = sidebar_width / width` (clamped) for the shift to the center of the right viewport. `paint_at_cursor`, selection outline and box-select use the same MVP and thus remain aligned.
- Live verified with CBBE Body + Ess and expanded sidebar: proportions correct; screenshot checked. Docs/PLAN updated; tests/clippy green; GUI PID 123356.

### Phase 4 — results (part 67: Mods drag-and-drop load order + collection Check/dry-run)
- Mods list: drag-and-drop for enabled mods within the same category. `ModDragState` starts on mouse press on a mod row (not on `[x]`), activates after >5px vertical movement, shows a green insertion line before/after the target mod and a ghost label while dragging; on release `finish_mod_drag` reorders the same-category order in `profile.mods` via `reorder_in_category` (pure helper with unit test) and saves the profile; invalid drop (different category/disabled/outside list) or `Esc` cancels with status message. `about_to_wait` tooltip is suppressed during dragging.
- Collections dialog: button row expanded to 4 (`Check (dry-run)`, `Import selected`, `Delete selected...`, `Refresh`, responsive/truncated). `Check (dry-run)` starts `start_collection_preview`: background thread calls `collections::inspect_collection` (no downloads/install) via Nexus client with the game domain of the selected profile; reports name/slug/revision, required/optional mod files and how many would be processed with Optional on/off. Error message in poll generalized to `collection task failed`.
- Help/docs updated. Backlog item noted: **Material swap for beginners** (simple GUI for material/swap changes with previews and 1-click apply, plus headless CLI equivalent) — planned after finishing Mods/Studio.

### Phase 4 — results (part 68: Nexus Download dialog in Mods)
- 9th toolbar button `Nexus...` (responsive wrapping 9 buttons) + `--open-nexus` opens a modal Nexus Download dialog. Input field accepts `nxm://...` links, Nexus mod URLs (`https://www.nexusmods.com/<domain>/mods/<id>?file_id=...`) and shorthand `domain:mod_id[:file_id]` (`parse_nexus_mod_input`, unit test).
- `Fetch`/`Tab` retrieves the file list via background thread `NexusClient::mod_files` (file-id, name, category, size); list with selection/scroll (↑↓, click, wheel). `Download`/`Enter` calls `nxm::handle_nxm` with the selected profile: direct nxm link or constructed `nxm://domain/mods/id/files/fileid`; imports into the store, links game via core and enables in the profile, reports FOMOD defaults; collection nxm links are installed as a collection. Tasks run in the background (`nexus_result` Arc/Mutex, `poll_nexus_result` in `about_to_wait`); errors/progress in dialog+status; `Esc` closes while the task continues. Without API key the dialog shows a clear warning.
- Help/docs/PLAN updated; tests/clippy green.

### Phase 4 — results (part 69: startup workspace bugfix — always Mods unless explicitly Studio)
- Cause: `new_empty_outfit()` set `workspace = Studio`, causing our start commands with `--new-empty` (and any future launcher) to always open in Studio even though `--start-workspace` defaults to `mods`. `new_empty_outfit` no longer sets the workspace; the menu action File → New and Ctrl+N set Studio themselves, while the startup flag `--new-empty` respects the chosen `--start-workspace` (default **Mods**). The empty Ess mannequin is ready in Studio as soon as you open the tab.
- Live verified: start with CBBE Body + Ess + `--new-empty` shows Mods active in the topbar (screenshot), log `mannequin preset: Ess`; `--start-workspace studio`, `--open-import`, `--open-preset` still switch to Studio. Docs/PLAN updated; tests/clippy green; GUI PID 128370.

### Phase 4 — results (part 70: clarify Mods view button — View: Load Order / View: Category)
- Confusion: the button showed the current state (`View: Cat` / `View: Order`, in a narrow window `Cat`/`Order`), making it unclear that you could switch to flat load order. The button now shows the action/destination: `View: Load Order` (with category grouping) / `View: Category` (with flat view), narrow `Load Order` / `Category`; the title above the list still shows the current sorting (`sorted by category` / `sorted by load order`). Hover tooltip mentions the View button. Docs updated with explanation that category view is also load order (categories in fixed load order, within category effective `#n` order).

### Phase 4 — results (part 71: automatic Nexus category on downloads — Mods workspace complete)
- Core: `games::nexus_game_id` (FO4 1151, CP2077 3333, Starfield 4187) + `NexusClient::mod_category(game_id, mod_id)` via GraphQL `mod(modId, gameId) { name category }`. `nxm::handle_nxm` fetches the mod category best-effort after importing a Nexus mod, saves it via `Store::set_nexus_category` (fills `nexus_category` and maps to load-order category if `category` is still empty) and never lets the download fail if this fails. GUI Nexus download message shows the category. Unit test for game-id mapping; live GraphQL query checked (CBBE mod 15 -> "Body, Face, and Hair").
- With this the Mods workspace is functionally complete: managing profiles/mods, game filter, category/load order (drag-and-drop + menu), select/toggle `[x]`, FOMOD configuration, Play/deploy/sync, collections (inspect/dry-run + install), downloads import/delete, Nexus API key/usage, Nexus Download dialog (nxm/URL) and automatic Nexus category. Next step: finish Studio (including batch-build dialog, sculpting, textures) and then the material-swap feature for beginners.

### Phase 4 — results (part 72: Mods search Ctrl+F + collection settings visible/documented)
- Mods search: `Ctrl+F` focuses a search field above the toolbar (also always visible/clickable, `Search mods (Ctrl+F)`). Live filter via `mod_search_matches` on name, id, category, nexus category and nexus file name (AND across words, case-insensitive); title shows `X match(es) of Y`, status shows match count; `Enter` selects first match and scrolls, `Backspace` clears character, `Esc` clears search and closes field; clicking the list releases the field but retains the filter; search ignores category collapse so matches are visible; empty list shows `no mods match search ...`. Help/tooltip/docs/unit test updated.
- Collection settings: GUI collection message now shows applied INI tweak files + keys (`ini_tweaks_applied`) and the collection status shows number of INI tweaks. Docs explicitly: INI Tweaks (FO4), FOMOD choices, phase order, categories, dinput root and plugin order/enabled flags are applied; `modRules`/`loadOrder`/`fbLoadOrders`/`tools`/`pluginRules`/`collectionConfig` are preserved but not yet enforced; CP2077/Starfield INI tweaks not yet applied. Noted as open point/backlog.

### Phase 4 — results (part 73: Batch Build dialog in the Studio GUI)
- File menu expanded (15 items) with **Batch Build... (Ctrl+Shift+B)**; `--open-batch` opens directly. `BatchDialog` with fields preset (empty=defaults; default args/current/mannequin preset), set filter, mod name (default `Studio Batch`), output dir, profile enable and conflict policy (`skip/first/last/error`, cycleable); `↑↓` field, type, Enter next/cycle/build, ←/→ policy, Esc cancel.
- `execute_batch_dialog` reuses `modsmith_studio::batch::batch_build` with Data-relative output; preset from `self.presets` (incl. `--preset-file`/imported presets) is passed as temporary preset XML; optional zip to store mod (`OUTFITS & APPEARANCE`) and `enable_mod` in FO4/CP2077 profile. 0 built sets gives a clear error in the dialog (conflict policy/filter hint); success closes the dialog, refreshes Mods and reports counts/conflicts/installation in the status line. Help/docs/unit test updated; live GUI screenshot checked.

### Phase 4 — results (part 74: larger dialog font + laptop/low-resolution support)
- `UiBuilder.font_scale` + `DIALOG_FONT_SCALE = 1.18`: all modal windows (ModsConfirm, Collections/Downloads, FOMOD, Nexus, Prompt, Settings, Controls/Help, Batch Build, Build Mod, Import Clothing, Load Preset, quit-confirm) draw body text ~14 px instead of ~12 px, with larger titles/values/buttons. `text_chars` closures and fixed `.take(N)` truncations were made dynamic (including Build/Batch/Prompt/Settings/Controls/confirm/Collections delete-confirm) so larger text does not run over the edges; dialog heights/widths clamp to the window size (including Build/Batch/Prompt/Settings/Controls/confirm).
- Laptop-friendly startup size: without `--window-size`, `resumed` chooses 86% of the primary monitor (logical, via `scale_factor`), clamped 640×480..1280×800; `--window-size WxH` overrides this (parser + unit test). Screenshots of Batch and Collections dialogs at 798 px width checked: larger font readable and within the window; tests/clippy green.

### Phase 4 — results (part 75: profile selection as Left/Right dropdown in Build Mod and Batch Build)
- `BuildDialog` field 3 and `BatchDialog` field 4 are now profile dropdowns: `←`/`→` cycles through `<none>` + loaded profiles (`cycle_dialog_profile`), shown as `< profile >` or `< (none) >`; profiles are loaded when opening the dialogs and on Studio start (`ensure_profiles_loaded`). Fields remain typable as well; labels/hints mention Left/Right. Help/docs/unit test updated.

### Phase 4 — results (part 76: Edit-mode lasso and brush selection + selection modifiers)
- `EditTool` expanded with `Lasso` (key 6, button LAS) and `Brush` (key 7, button BRU); toolbar now has 9 compact buttons (`SEL MOV INF DEF SMO LAS BRU DEL CONF`, 0.82 font). Lasso drags a polygon (yellow loop + closing line) and selects via `point_in_polygon` (unit test) all projected vertices in the loop; Brush drags a circle (`brush_radius`, default 40px, `[`/`]` ±5px, circle overlay) and adds/removes vertices within the radius. Box/lasso/brush support **Shift** = add and **Ctrl** = subtract (brush: Shift/Ctrl = subtract); `selection_box`, lasso and brush drag state cleanly reset on mode switch/open/new/release. `projected_mesh_points` reuses the MVP projection; `--start-tool lasso|brush` supported; help/docs updated; tests/clippy green.

### Phase 4 — results (part 77: alpha-cutout preview for textures)
- `LoadedTexture.has_alpha` (pixels with alpha < 128) + mesh shader supports cutout: `MeshVertex.textured` becomes 2.0 for cutout textures; fragment shader discards samples with `sampled.a < 0.5` when `textured > 1.5`. `App.alpha_cutout` (default off) enables this in the LAYERS popup (`[ ] Alpha cutout` after Textures; `layer_count`/`layer_click`/drawing updated) or via `--alpha-cutout`; preview only, NIF/textures remain untouched. Unit test for alpha detection; shader smoke with `--alpha-cutout` exit 0. Docs/help updated; normal/specular/BC7 are still on the list.

### Phase 4 — results (part 78: normal/specular textures + BC4/BC5 decoder)
- DDS decoder expanded with BC4 (`ATI1`/`BC4 `/DX10 80/81) and BC5 (`ATI2`/`BC5U`/`BC5 `/DX10 83/84): BC4 grayscale, BC5 two-channel with reconstructed Z as tangent-space normal; unit tests for BC4/BC5 blocks.
- Texture pipeline: `LoadedTexture` has optional `normal`/`specular` (`TexturePixels`); `load_textures_from_nif` loads `_n.dds` and `_s.dds` from the NIF via the same resolver. Mesh bind group expanded to diffuse+normal+specular textures + shared sampler (bindings 0..4); mesh shader computes a tangent/bitangent basis from `dpdx/dpdy` of world position and UV, samples the normal map and applies it to lighting; specular map adds a highlight. Fallbacks: neutral 1×1 normal / black specular; alpha cutout still works. Shader smoke with textures/`--alpha-cutout` exit 0. Docs/PLAY updated; BC7 remains open.

### Phase 4 — results (part 79: first-person per set in batch + Flatten/Pinch sculpt tools)
- Batch: `batch_build`/`studio batch`/GUI Batch Build now have an optional first-person source NIF (`--first-person-nif`, GUI field 4) and raw-copy toggle (`--first-person-raw`, GUI field 5). Per built set the source is morphed with that set's preset/values (kNN deltas via `morph_first_person_nif`) and written as `<OutputFile>_1st.nif` next to the main NIF, included in the zip/mod and reported per set in `report.items[].first_person`; a missing source is rejected before building. `--first-person-raw` copies the source unchanged with a warning. Live CLI check on CBBE Body + preset Ess: `FemaleBody.nif`, `.tri` and `FemaleBody_1st.nif` (1470 vertices morphed, max displacement 1.036) built. Unit tests for missing source and raw/precheck; GUI dialog fields/keys/labels updated.
- Sculpt tools: `EditTool::Flatten` (key 8, `FLT`) and `EditTool::Pinch` (key 9, `PIN`) added as clickable operations on the selection. Flatten projects the selection onto the average plane (centroid + average normal, factor 0.5); Pinch pulls the selection tangentially toward the center (factor 0.25, without normal component). Both use `apply_edit_offsets` (undoable), toolbar expanded to 11 compact buttons, `--start-tool flatten|pinch`, help/docs updated; smoke tests with both start tools exit 0. Tests/clippy green.

### Phase 4 — results (part 80: material swap for beginners — library, previews, GUI and CLI)
- New core module `modsmith_studio::materials`: scans `.bgsm`/`.bgem` libraries (binary BGSM/BGEM + Material Editor JSON; diffuse/normal/smooth-spec and all textures), normalizes Data paths case-insensitively, resolves material names/paths, inspects NIF materials via new nifly shim `ms_nif_get_shape_material`/`ms_nif_set_shape_material` (`BSLightingShaderProperty::rootMaterialName`), and creates 4×4 color swatches from diffuse DDS (BC1/2/3/4/5/uncompressed) with deterministic fallback (BC7/missing). `write_swapped_nif` copies the NIF and rewrites selected shapes (selector `*`, shape or material path) to the new material; `build_material_swap_zip` packages swapped NIF + material + (optional) textures in Data layout; `bundle_material_assets` copies loose assets. Unit tests for binary/JSON parsing, root scan, normalization, mesh path and fallback swatch.
- CLI: `modsmith --json studio materials scan|inspect|apply` with `--root` (repeatable; default FO4 mod store + game Data), `--filter`, `--nif`, `--replace "<selector>=<spec>"` (also without selector = all shapes), `--out` (+`--yes`), `--mesh-path`, `--install-mod`/`--profile`/`--category`, `--ba2`, `--no-bundle-textures`, `--game-path`, `--dry-run`. Live tested: inspect of CBBE FemaleBody/1stPersonFemaleBody (`template/SkinTemplate_Wet.bgsm` + 3 textures); dry and real swap of CBBE FemaleBody to `Adonis.BGSM` (NIF inspect shows new material reference); isolated-store install `Body Adonis Swap` with material + 2 textures, 3 missing textures reported. `--json` audit/help output retained.
- GUI: modal **Material Swap** dialog via Studio `File → Material Swap... (Ctrl+M)`, Mods toolbar `Materials...` (after selecting a mod) and `--open-materials` (+ `--material-root`). Target: current Studio outfit (mesh path from OSP) or main NIF of selected mod; left slots with swatch/current material/replacement, right searchable material library with live filter and swatches. Click on material = assign + live preview (diffuse/normal/specular via resolver; `rebuild_preview_textures` rebuilds GPU bind groups); `Tab`/arrows/Enter/Space/Esc, toggle `[x] Install & enable in profile`, `APPLY & INSTALL` builds zip + store mod (category from source or `OUTFITS & APPEARANCE`) and optionally enables in FO4 profile; cancel/after success restores the original preview. Dialog layout/text clamps to 640×480..1280×800; smoke with demo outfit + 384-material scan and screenshot checked; layout unit test. Help/docs updated.
- Not yet: dynamic `MSWP`/`OMOD` skin records for in-game Workbench swaps; automatic inclusion of separate `_1st.nif` variants with mods; live preview of BC7 textures. With this the backlog item for the static beginner flow is complete.

### Phase 4 — results (part 81: Material Swap to its own Materials tab + matte Studio preview)
- Material Swap was removed from the modal Studio dialog and moved to its own topbar sheet **Materials** (`Mods | Studio | Materials`). `File → Material Swap... (Ctrl+M)` and Mods toolbar `Materials...` switch to the tab; `--start-workspace materials` and `--open-materials` start there directly. The tab renders the same slots/material library full-window without overlay; slot rows now show original swatch `>` replacement swatch; `APPLY & INSTALL` remains in the tab with green success message and clears the assignments; `CLEAR`/`Esc` clear assignments. The live 3D preview/rewriting of Studio textures has been removed, so the swap tab never affects the Studio mannequin/outfit again; `material_dialog` is only workspace state now. Topbar tabs/clicks, mouse/wheel, keys (incl. Ctrl+1/2/3, Ctrl+M, Ctrl+Q), `--start-workspace materials`, tooltip guard, help and layout unit test updated.
- Studio preview gloss fixed: the mesh shader used the FO4 smooth-spec map via `max(r,g,b)` with strong highlight (0.35) and full normal map, causing CBBE skin and clothing to shine like wet plastic. Now the normal map is applied weakened (0.6×) and the specular map only gives a very subtle sheen via the red channel (clamp 0.35, power 64, factor 0.10); CBBE Body + Ess mannequin screenshot checked: matte skin without gloss. Docs/PLAN updated; tests/clippy green.

### Phase 4 — results (part 82: live 3D preview in the Materials tab)
- The Materials tab now has its own **live 3D preview** at top left: for a Studio target the current (morphed/edited) outfit shapes + visible mannequin are shown, for a Mods target the shapes from the main NIF (statically loaded via `NifFile::shape_mesh`). The preview has its own vertex/index buffers and its own texture bind groups (`preview_*` in `WindowState`), uses the existing Studio textures (`Base`) for originals or NIF textures loaded for Mods targets (`Extra`), and when assigning a material loads the BGSM/BGEM (diffuse/normal/specular) as an extra preview texture; a revision counter uploads only on change. The mesh pass renders via a viewport remap + scissor in the preview rect; the UI leaves a gap there (background around it, border around it) so the 3D image remains visible. On Studio switch the actual Studio preview/textures remain untouched; `rebuild_gpu` resets the preview bind groups. Layout: preview top left, slots below it, library on the right; live 3D preview + dual swatches, short labels, footer summary; `ensure_material_dialog_swatches` also computes swatches of chosen replacements. Headless + visually checked with Demo Armor (preview visible) and CBBE Automatron Mechanist + CBBE Body/Ess mannequin (outfit+body in preview, matte shading). Docs/help/PLAN/test updated; tests/clippy green.

### Phase 4 — results (part 83: FO4 collection rules + material-swap sibling NIFs)
- **Collections – modRules**: new `collections::apply_collection_mod_rules` applies `before`/`after` rules to `profile.mods` via stable topological sorting (only within the same category; cross-category rules give a clear warning because the fixed category order wins), detects cycles, and reports `conflicts` as a warning when both mods are present (same-mod version constraints like F4SE `<0.7.9 || >0.7.9` no longer cause a false self-conflict). References match on `fileMD5`, `logicalFilename`, `fileExpression`, name or `idHint`; non-installed targets and unsupported types are reported in `mod_rule_warnings`. `CollectionInstallReport` has `mod_rules_applied`/`mod_rule_conflicts`/`mod_rule_warnings`; new CLI `collections rules --profile P [--dry-run]` reapplies stored rules. Live dry-run on `fallout4` (is2qjo): 1 clear warning (NAC X not present), no false conflict; unit tests for topsort/cyclicity/reference matching and real profile reorder.
- **Collections – pluginRules**: `plugins sync` now parses `pluginRules` (`plugins[].after/req/requires`, `group`, `groups[].after` transitively; string and `{name}` references) and reorders managed plugins with a stable topsort; `inc`/`incompatible`, conditions and cycles become warnings without sync failure; `collectionConfig.excludePluginRules` is respected. `PluginsSyncReport` expanded with `plugin_rules_applied`/`plugin_rule_warnings`; CLI human shows them; live `plugins sync --dry-run` on `fallout4` remains 66 managed plugins/0 warnings (current collection has empty pluginRules), unit tests for after/groups/cycle/incompatible.
- **Material swap – sibling NIFs**: core `materials::find_material_sibling_nifs` scans the same directory as the main NIF and selects NIFs that use the same materials to be replaced (e.g. `_1st.nif`, `1stPersonFemaleBody.nif`). `build_material_swap_zip_multi` processes multiple targets in one mod zip and `MaterialSwapBuildReport` now contains `mesh_paths` + `swaps` (backwards-compatible `mesh_path`/`swap` for the main NIF). GUI includes siblings automatically (header shows `+ N sibling NIF(s)`), CLI has `--include-siblings`; live tested on `FemaleBody.nif` + `FemaleBody_1st.nif`: one mod with both swapped NIFs and 2 swap reports in JSON.
- Docs (MANUAL 7j/7m + command overview) and GUI collection message/status line updated. Tests/clippy green.

### Phase 4 — results (part 84: isolate collection warnings per mod + visual warnings)
- Rule engine adapted to Roy's preference: warnings no longer block the rest of the rules/load order. `apply_collection_mod_rules` tracks per mod which mods gave a warning (missing counterpart, cross-category, conflict, cycle) and ignores only the `before`/`after` rules involving such a mod; remaining rules are applied via stable topsort. Cycles are partially resolved: only rules of mods in the cycle are dropped (clear warning), the rest is sorted; if that unexpectedly fails, the order remains with warning. `apply_plugin_rules` does the same per plugin: conditional rules are now skipped (no longer applied unconditionally), `inc`/`incompatible` and cycles only mark/isolate the affected plugins, and remaining edges are applied. Tests updated for partial application of valid rules alongside a cross-category warning and for cycle isolation.
- Warnings persistent + visual: `CollectionState` has `mod_rule_warnings`/`mod_rule_conflicts`/`plugin_rule_warnings` (default empty for old states); `apply_collection_mod_rules` and `plugins sync` store them via `save_collection_state`. Collections dialog has a dynamic orange warning panel with header `! COLLECTION WARNINGS (N)` and the first lines (layout shifts downloads list down, max 3 lines); the Mods toolbar button `Collections` turns orange with `[!]`/`[!N]` as long as warnings exist. CLI human already shows collection and plugin rule warnings; JSON report fields remain filled. Docs/PLAN updated; tests/clippy green.

### Phase 4 — results (part 85: modRules above category + unknown categories to UNCATEGORIZED)
- Category warnings removed: category is purely administrative. `before`/`after` rules between different categories are now always applied as hard load-order constraints; resolved edges are stored in `CollectionState.mod_order_edges` (`ModOrderEdge`). New `loadorder::sort_mod_ids_with_edges`: edges first (hard constraints, also cross-category), then category rank for free mods, then existing order; cyclic edges are ignored locally while preserving the rest. Used in `deploy`, `plugins sync` (base order of mods/plugins), `profiles order`, GUI mods list/moves and `collections rules`. Live dry-run still works; unit tests for cross-category edge, category/rest priority, cycle fallback and state edges.
- Unknown Nexus/collection categories are explicitly set to `UNCATEGORIZED` in `Store::set_nexus_category`/backfill (was `None`); `category_rank`/`category_label` treat it as UNCATEGORIZED. Real warnings (missing counterpart, conflict, cycle) still isolate only the affected mods/plugins and apply the rest; visual warning panels/toolbar badge remain. Docs/PLAN updated; tests/clippy green.

### Phase 4 — results (part 86: own Fallout 4 location — GUI/CLI/config + Wine prefix users)
- Core `config::GamePaths` (`fo4_game_path`, `fo4_prefix_path`, `fo4_launch_command`) in `<config>/game_paths.json` with `load_game_paths`/`save_game_paths`; `games::detect_fo4` now follows CLI override > `MODSMITH_FO4_PATH` > config > Steam, and uses for the prefix `--prefix-path` (call sites) / `MODSMITH_FO4_PREFIX` > config > Steam `compatdata/377160/pfx`. New `games::fo4_local_appdata_dir`/`fo4_documents_dir` detect existing Wine users under `drive_c/users/*` (incl. custom usernames alongside `steamuser`) with fallback `steamuser`; `plugins::sync_plugins` and `collections` INI tweaks use these helpers instead of hardcoded `steamuser`.
- CLI: new `modsmith config show` and `modsmith --json config set --fo4-game-path/--fo4-prefix-path/--fo4-launch-command` (+ `--clear-fo4-*`), validates directories and canonicalizes; existing `--game-path`/`--prefix-path` and env overrides continue to work.
- GUI: `Settings` has three new rows (Fallout 4 install path, Proton/Wine prefix, launch command) with path/command prompt (`PromptAction::SetFo4*`), displays paths truncated from the tail, saves to `game_paths.json`; empty Enter clears to auto. The Play button uses, when set, the custom launch command via `sh -c` instead of Steam; deploy/sync/collections use the config automatically via `detect_fo4`.
- Tests: unit tests for Wine user dir resolution (custom username + fallback); `games`/core/CLI build green. Docs: expanded MANUAL section 7n (GOG/custom/Proton explanation, GUI steps, CLI examples, precedence, verification) + Settings/command overview/PLAN updated.

### Phase 4 — results (part 87: Data folder choice for messy mod archives)
- Core: `ModRecord.data_root` (default) + `store::ArchiveDataRoot`/`ArchiveLayoutReport`; `store::inspect_archive_layout` extracts to temp and scores candidate roots on data indicators (data folders, FOMOD, root plugins/BA2/INI, mixed Data+game-root). Pure wrappers around only `Data/` are not shown as separate candidates; `needs_choice` is true with independent candidates (e.g. `Variant A/Data` vs `Variant B/Data`). `add_archive_with_data_root` validates `--data-root` (traversal/absolute rejected), uses the chosen folder as starting point with the same normalization/FOMOD/mixed-root logic and saves `data_root`. Automatic import chooses, when root indicators are missing, the best-scoring candidate; existing wrapper/Data/FOMOD archives keep working. Unit test for variant archive + manual root + traversal.
- CLI: `mods roots <archive>` (JSON + human with `[recommended]`, files/score/indicators) and `mods add --data-root <dir>`.
- GUI: `ArchiveLayoutDialog` **Select Data folder in archive** with candidate list (recommended, path, files, indicators, fomod/mixed), Up/Down/click/Enter/Install/Esc; opened automatically by `Add Mod`/download import when `needs_choice`, and via `--open-archive <archive>` for screenshots/agents. Modal key/mouse/wheel handling and rendering visually checked on `variants.zip` (2 candidates, recommendation visible).
- Docs: MANUAL section 7o (automatic heuristic, GUI dialog, CLI, examples, safety) + command overview/help; PLAN updated; tests/clippy green.

### Phase 4 — results (part 88: Convert to Body for CBBE Physics/3BBB)
- New Studio core module `modsmith_studio::convert`: `ConversionPlan`/`ConvertedSlider`/`TargetDefault`, `plan_conversion` (aliases `Source=Target` → exact case-insensitive → conservative normalized unique match; invert conversion `100-v` when invert flags differ; GenWeights big/small; warnings for source sliders with non-default value without target, target defaults, invalid/duplicate aliases, low overlap, GenWeights mismatch and Fusion Girl/Atomic Girl warning; empty overlap = error). `write_converted_nif` (loose NIF + `_0` sibling + `.tri`) and `write_converted_data_files` (Data layout according to target set `OutputPath`/`OutputFile`, `.tri`, GenWeights variants); 4 unit tests for exact/invert, aliases/normalized/defaults, unsupported target/empty overlap, alias parser.
- CLI `studio convert`: body mode with `--dir/--set/--preset/--preset-file/--value`, `--target-dir`, `--target-set`, `--map`, `--out`, `--install-mod`/`--profile`/`--asset-dir`/`--asset-ba2`, `--dry-run`; outfit mode (`--mode outfit`) reuses conform logic with `--out-dir` or `--in-place` and `--dry-run`; `studio conform` arm now reuses the same `run_conform_project` helper. Live verified on CBBE Body + Ess → CBBE Body Physics: 84/84 mapped, 0 warnings; NIF+TRI written; isolated-store install `CBBE Physics Converted` with FemaleBody.nif/.tri + 3 textures and enabled in profile; outfit dry-run on Milk Apron → CBBE Body Physics: 84 OSD records.
- GUI: `ConvertDialog` via Studio `File → Convert to Body... (Ctrl+Shift+C)` and `--open-convert`; source = current sliders or mannequin body; live preview of mapping summary + warnings; fields target dir (empty = project+mannequin; Enter/F5 reloads sets), target body set (←/→ cycles through 370 CBBE sets; physics/3BBB at top), action `Build target body` / `Conform current outfit`, mod name (default `<target> Converted`; empty = NIF-only), output NIF, profile, bundle textures; body mode installs asset-only mod or writes NIF; conform mode reuses `apply_conform_to_body` (existing Conform button refactored) and reloads the project. Modal key/mouse/wheel guards, help lines and visual screenshot check (CBBE Body/Ess → CBBE Body Physics, 84/84, 0 warnings) performed. Fusion Girl/Atomic Girl remain explicitly out of scope with warning.
- Docs: MANUAL section 7p (how it works, mapping rules, GUI fields, CLI examples, outfit conform, honest limitations) + command overview/help; PLAN updated; tests/clippy green. 3BBB/TWB not locally installed: generic mapping/aliases tested, not verified in-game.

### Phase 4 — results (part 89: Material Swap completed — BC7 preview + dynamic Workbench skin)
- **BC7 DDS preview**: `dds::decode_dds` now supports DX10 DXGI 98/99 (`BC7_UNORM`/`BC7_UNORM_SRGB`) via a full BC7 decoder (modes 0–7, 64 2-subset/3-subset partition tables, p-bits, rotation, index selection, shared/unique P-bits, 2/3/4-bit indices); works automatically for Studio preview, Materials tab preview and swatches. Unit test with synthetic mode-6 DX10 block + optional real BC7 DDS smoke; during development verified against bcdec reference on 5000 random blocks (0 mismatches). `materials::fallback_swatch` only for missing/unknown formats.
- **Dynamic Workbench skin (MSWP/OMOD)**: `plugin::WorkbenchSkinSpec`/`MaterialSwapSubstitution`/`WorkbenchSkinReport`; `write_clothing_plugin` optionally writes `MSWP` (BNAM/SNAM pairs without Materials prefix), attach point (`TNAM=2`) + mod-association (`TNAM=5`) `KYWD`, armor `OMOD` (`FormType ARMO`, `DATA` 52 bytes with FormID,Int/ADD/property 13 MaterialSwaps → MSWP, `MNAM` = mod-assoc keyword, Value2 unused) and `COBJ` for the OMOD (empty = free, or components); `ARMO` gets `ma` in `KWDA`, `ap` in `APPR` and `FID` allocation 0x01000800–0x01000808. `materials::build_material_swap_workbench_zip` derives MSWP substitutions from the original NIF shapes/assignments, creates a new craftable ARMO/ARMA/COBJ item that references the original NIF (NIF is not copied/modified), bundles materials + textures + plugin in the Data zip. Unit tests for plugin structures/bytes and invalid substitutions.
- **CLI**: `studio materials apply --workbench` with `--workbench-item/--workbench-skin/--workbench-label/--workbench-plugin/--workbench-component` (requires `--install-mod`, not with `--out`); JSON contains `workbench`, `mod_build.plugin.workbench_skin` and substitutions. Live dry-run + isolated-store install tested on CBBE FemaleBody + Adonis.BGSM: plugin `ModSmith_Adonis_Workbench_Body.esl` with ARMO 1/ARMA 1/COBJ 2/KYWD 3/MSWP 1/OMOD 1, 2 textures bundled, enabled in profile; plugin record bytes checked against vanilla/`[JO] Milk Apron` conventions.
- **GUI**: Materials tab has second toggle `Workbench skin` next to profile toggle (focus/key/mouse/Tab/Space/click; layout test); mode switches dynamic build; success message shows plugin, item, skin, slot and in-game steps. Help lines/docs updated.
- **Docs**: MANUAL 7m expanded (two modes, plugin contents, in-game steps, CLI flags, honest limitations: new craftable item instead of override, no first-person in dynamic item, not tested in-game), 7e BC7 text updated and command overview; PLAN updated; tests/clippy green.

### Phase 4 — results (part 90: advanced collections — file-based load orders + CP2077 modlist.txt)
- **Collection model**: `CollectionManifest.load_order` is now flexible (`serde_json::Value`, array or keyed object) and `resolve_collection_load_orders` converts `loadOrder`/`fbLoadOrders` to `CollectionLoadOrderEntry`/`CollectionFileLoadOrder` in `CollectionState.file_load_orders`; `load_order_warnings` and `collection_tools` are preserved. `cyberpunk2077-archive` and legacy CP2077 `loadOrder` are supported; `cyberpunk2077-redmod`/other non-empty orders and `tools` give clear warnings without breaking install; empty orders (such as empty `cyberpunk2077-redmod`) produce no noise. Real CP2077 manifests (`qcikzt` r31) checked.
- **Deploy**: `DeployManifest.generated_files` + `OperationReport.generated_files`/`load_order_warnings`; for CP2077 deploy writes `archive/pc/mod/modlist.txt` (enabled entries that are deployed first in collection order, remaining profile archives in ASCII order after them; mod's own modlist is not overwritten; existing modlist is backed up and restored on purge; dry-run shows action). Repeated deploy is `unchanged`; purge cleans up generated files/restores backup; removing the order restores backup/cleans up. Unit tests for resolve/warnings/keyed loadOrder and deploy/dry-run/idempotent/purge/restore.
- **CLI/GUI**: `collections install` JSON contains `file_load_orders`/`load_order_warnings`/`collection_tools` and human shows them; GUI message shows file load orders/warnings, Collections warning panel contains `load_order_warnings`, installed-collection row shows number of file load orders. Docs/PLAN updated; tests/clippy green.

### Phase 4 — results (part 91: standalone ModSmith profile archive — export/import for Steam Deck)
- **Core `portability`**: `export_profile` atomically writes a `.zip` with `modsmith-profile.json` (schema/kind, profile incl. exact mod order/categories, full `ModRecord` metadata and optional `CollectionState` with rules/load orders/INI tweaks) + `mods/<id>/root/...` from all enabled mods (incl. mixed-layout `source_path`); existing output path requires `overwrite`; missing mod/file is an error; `.part` is cleaned up on error. `import_profile` validates up front schema/kind, safe paths (no traversal/symlinks), completeness and SHA-256/size of all files in a temp dir; reuses identical mods, refuses conflicts without `overwrite` (`Error::Conflict`), can rename (`--name`, collection state follows), restores profile + collection state and reapplies FO4 collection INI tweaks on the target machine (prefix override/detection; `--skip-ini-tweaks`). Reports `ExportProfileReport`/`ImportProfileReport`.
- **CLI**: `modsmith --json profiles export <profile> --out <zip> [--yes]` and `profiles import <zip> [--name N] [--dry-run] [--yes] [--prefix-path P] [--skip-ini-tweaks]` with human summary, warnings, conflict exit code and JSON reports.
- **GUI**: Mods toolbar expanded with **Export...** and **Import...** (12 responsive buttons, warning index Collections shifted); prompt + confirmation dialog for overwriting/conflicts (`ModsConfirm::ExportProfileOverwrite`/`ImportProfileOverwrite`), refreshes profiles/mods/collection status and selects imported profile; `--open-profile-export`/`--open-profile-import` for tests. Help line updated.
- **Tests/docs**: `crates/core/tests/portability_flow.rs` (roundtrip with mixed-layout mod, categories/order, collection state incl. file load orders/tools/warnings, INI tweak application; dry-run; export overwrite; conflict/--yes; rename; foreign archive validation). MANUAL 7q + command overview; clippy/tests green. Not yet run on physical Deck; MO2/Vortex import follows.

### Phase 4 — results (part 92: import of complete MO2 and Vortex profiles)
- **Store `plan_loose_mod_dir`**: plans loose mod folders (MO2 `mods/<name>`, Vortex staging) with MO2 RootBuilder `root/` merge, exclusion of `meta.ini`/`fomod/`/`__pycache__`, wrapper/`Data/`/mixed-layout normalization and the same root heuristics as archive import; returns physical and deploy paths per file.
- **Core `migration`**: `import_mo2_profile` and `import_vortex_profile` with `ManagerImportOptions` (game/name/source profile, dry-run, overwrite, enabled-only, apply INI, prefix, staging) and `ManagerImportReport` (counts, enabled/imported/reused/overwritten/missing/skipped, bytes, plugins, file load orders, warnings). Mods are copied to temp once and hashed, get a deterministic id (name+content), metadata/Nexus info from MO2 `meta.ini` or Vortex `attributes`; existing identical mods are reused, conflicts require `--yes`.
  - **MO2**: `modlist.txt` (+/-; MO2 top = highest priority → reversed to ModSmith low→high), `*Unmanaged`/CC/DLC and missing folders with summary warnings, `meta.ini`/`fomod` excluded, disabled mods imported by default too (stored, not enabled). FO4: `loadorder.txt` + `plugins.txt` (`*`) → synthetic collection state (`slug: mo2-import`) `manifest.plugins`; `fallout4*.ini` → `ini_tweaks` + apply. CP2077: archive order derived from MO2 priority (`cyberpunk2077-archive`, highest first) for deploy `modlist.txt`. Real MO2 dry-runs: FO4 258 mods/~43GB/21k files/323 plugins, CP2077 44 mods/557 files.
  - **Vortex**: JSON state export (file or folder; `state.v2` DuckDB gives clear explanation), profile selection by name/id/Default/`--game`, staging from `settings.mods.installPath` or `--staging`, mods from `persistent.mods[gameId]` + enabled from `profile.modState`, collection-installer entries skipped, Nexus attributes, FO4 plugin-loadOrder from top-level `loadOrder` (sorted by `loadOrder`, enabled flags), CP2077 file load orders from `persistent.loadOrder`/`loadOrders` or derived from mod order, `enabledINITweaks` → `ini_tweaks`; warning for unimported Vortex mod rules/missing plugin state. Synthetic collection state (`slug: vortex-import`).
- **CLI**: `profiles import-mo2` and `profiles import-vortex` with human summary + JSON; `manager_import_human` shows counts/warnings/plugins/file load orders/INI.
- **GUI**: existing **Import...** prompt now accepts, besides ModSmith archive, also `mo2:<instance>::<profile>` and `vortex:<state.json>::<profile>`, with `ModsConfirm::ImportMo2Overwrite`/`ImportVortexOverwrite`, profile selection and status message; help line updated.
- **Tests/docs**: `crates/core/tests/migration_flow.rs` (MO2 roundtrip incl. mixed/RootBuilder, disabled mod, plugins, INI tweaks, conflicts/enabled-only, CP2077 archive order; Vortex JSON CP2077 file load order/disabled/reuse/staging and FO4 plugins+INI tweaks). MANUAL 7q/7r + command overview; clippy/tests green. Not yet tested at scale on clean Deck.

### Phase 4 — results (part 93: MO2/Vortex Fallout import with ModSmith category aliases + dry-run report)
- **Alias list**: `loadorder::CATEGORY_ALIASES`/`category_from_alias` with explicit aliases for MO2 categories (`categories.dat`) and Nexus categories (`nexuscatmap.dat`) to the 12 ModSmith categories (including Home/Settlement, Crafting - Home/Settlement, Player Settlement → WORLD CHANGES; Body/Face/Hair, Clothing, Tattoos, Character Presets → OUTFITS & APPEARANCE; User Interface, Pip-Boy → UI / HUD; Audio/Radio/Voice → AUDIO; Weather/Lighting/Models/Textures/ENB/ReShade → VISUALS; Bug Fixes/Performance → PATCHES & FIXES; Patches → PATCHES; Utilities/Modders Resources → FRAMEWORKS; Weapons/Armour/Ammo/Equipment → WEAPONS & ARMOR; etc.); `category_from_nexus` uses the alias list first and otherwise falls back to the existing keyword heuristic.
- **MO2 import**: reads `categories.dat` (id→name) and `nexuscatmap.dat` (id→name) from the MO2 instance and `category`/`nexusCategory` from each `meta.ini`. Per mod: Nexus category first (name more reliable than the sometimes shifted MO2 ids), then MO2 category(ies), otherwise `UNCATEGORIZED`. `ModRecord.category` and `nexus_category` are set (categories are also updated when reusing existing mods). Vortex uses `attributes.category` if present.
- **Reporting**: `ManagerImportReport` expanded with `categories_assigned`/`categories_uncategorized`, `category_aliases` (`source` nexus/mo2/vortex/unmapped, `alias`, `target`, `mods`, `examples`) and `category_assignments` (per mod). CLI human dry-run prints the alias list with counts and examples; GUI status shows assigned/uncategorized. `--json` contains the full list.
- **Dry-run on real MO2 FO4 instance**: 258 mods, 193 assigned / 65 uncategorized (3× `Miscellaneous` unmapped + 62 without category metadata); aliases including Nexus `Crafting - Home/Settlement` 32× → WORLD CHANGES, `Clothing` 22× → OUTFITS & APPEARANCE, `User Interface` 16× → UI / HUD, `Player Settlement` 15× → WORLD CHANGES, `Gameplay` 11× → GAMEPLAY. Tests for alias mapping and MO2 categories (Nexus priority + MO2 fallback); docs 7r updated.

### Phase 4 — results (part 94: Material Swap finished — first-person in dynamic item + existing ARMO override)
- **First-person in dynamic Workbench item**: `WorkbenchSwapSpec` has `first_person_male/female`, `auto_first_person` (default on) and `armor_override`; `materials::detect_first_person_sibling_models` scans NIF siblings in the same folder that use the same original materials and recognizes `_1st.nif`/`1stPerson...`/`F...1st...` (female classification for `female`, `_f.nif`, `F...1st`, `...1stPersonF`); `build_material_swap_workbench_zip` puts them in `ARMA` `MOD4`/`MOD5` and reports `first_person_male/female`. CLI: `--workbench-first-person`, `--workbench-first-person-female`, `--no-auto-first-person`; GUI uses automatic detection. Live dry-run on CBBE `FemaleBody.nif` automatically found `1stPersonFemaleBody.nif`.
- **Existing ARMO override**: `plugin::ArmorOverrideSpec`/`ArmorOverrideReport`, `read_armor_source` reads source plugin (TES4 masters/flags), searches `ARMO` by FormID, editor ID or unique ARMO, and `patch_armor_override_fields` copies all existing fields and adds its own `ma` to `KWDA`/updates `KSIZ` and its own `ap` to `APPR`; `write_clothing_plugin` in override mode writes no new `ARMO`/`ARMA`/item recipe, adopts the source plugin's masters + the source plugin itself (own FormID base `own_index<<24 | 0x800`) and reuses the MSWP/OMOD/KYWD/COBJ-OMOD generation; source-plugin master warning for regular ESP. CLI: `--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]` with search in path, FO4 Data and store; GUI: `E` in Materials tab opens prompt, empty clears override, summary/message show existing ARMO. Unit test for override record/KSIZ/KWDA/APPR/OMOD on generated source plugin; live dry-run on `ModSmith_Clean_Outfit.esl` (ARMO `0x01000802`, 17 fields preserved, masters `Fallout4.esm` + source ESL, only ARMO 1/COBJ 1/KYWD 2/MSWP 1/OMOD 1).
- **Docs/reporting**: MANUAL 7m updated (two Workbench modes, first-person, override, CLI flags, GUI `E`, limitations); CLI/GUI messages show first-person and override. Tests/clippy green; not yet tested in-game.
### Phase 4 — results (part 95: Hide Studio/Materials tabs for non-Fallout profiles)
- GUI: `studio_available_for_profile_game`/`studio_tools_available`/`enforce_workspace_for_profile`: when a Cyberpunk 2077 or Starfield profile is selected, the topbar tabs **Studio** and **Materials** are not drawn and only **Mods** remains visible. `refresh_mods`, `ensure_profiles_loaded`, startup, and `render` force back to Mods if a hidden tab was active (including closing the material dialog and notifying which game is selected). `Tab`, `Ctrl+2`, `Ctrl+M`, topbar clicks, and Studio/Materials File menu actions are blocked for non-FO4 profiles; Settings/Controls/Quit remain accessible via the File menu. Mods hint then shows only `F5: refresh`. Unit test for the availability rule; docs/PLAN updated; clippy/tests green.

### Phase 4 — results (part 96: CP2077 completed — collection n0nymh, REDmod order, and CP2077 INI tweaks)
- **Collection `n0nymh` (CET+Essentials r49)**: installed live in profile `cyberpunk2077`: 11/11 mods (Codeware, Virtual Atelier, RED4ext, TweakXL, Equipment-EX, ArchiveXL, BrowserExtensionFramework, mod_settings, redscript, Cyber Engine Tweaks 1.37.1, No Intro Videos), 41,6 MB downloads, 138 files, 0 errors; deployed live to the CP2077 install (138 hardlinks, 0 conflicts/backups). CP2077 categories are the Nexus labels themselves (`Modders Resources`, `User Interface`, `Characters`, `Appearance`).
- **REDmod order**: `CollectionLoadOrderEntry.redmod_path` parses `data.redmodInfo.relativePath` from fbLoadOrders; `resolve_collection_load_orders` now accepts `cyberpunk2077-redmod` without warning; `deploy::cp2077_redmod_plan` writes `V2077/modlist.txt` (CRLF, deployed `mods/<folder>` directories, collection order first-wins, remaining ASCII, disabled/missing warned, backup/restore via generated files, mod's own file not overwritten). Unit test `cp2077_collection_redmod_order_writes_v2077_modlist_and_restores_on_purge`.
- **CP2077 INI tweaks**: `ini::apply_cp2077_tweaks`/`resolve_cp2077_config_target` (platform/pc → base → r6/config → bin/x64 → safe relative paths; `.modsmith.bak`; missing targets as warnings); `CollectionInstallReport.ini_tweak_warnings`; applied in collection installation, portable profile import, and MO2/Vortex import. Unit test `cp2077_tweaks_target_platform_config_and_report_missing`.
- Docs/PLAN updated; tests/clippy green. Still open: Starfield and REDmod compilation via `redMod.exe deploy` (order file is written; local game has no REDmod tool).

### Phase 4 — results (part 97: CP2077 uses Nexus categories)
- `Store::set_nexus_category` and `backfill_nexus_categories` (marker `mod_categories_v3`) set `category` and `nexus_category` for `cp2077` directly to the Nexus label (e.g. `User Interface`, `Characters`, `Appearance`) instead of the Fallout mapping; FO4 continues to map as before. `loadorder::category_label_for_game`/`category_rank_for_game`: CP displays Nexus labels verbatim and gives rank 0, so CP profile order is not reordered by labels; deploy, `profiles order`, GUI list/grouping/drag/context menu, and MO2/Vortex import (CP: take Nexus/MO2 label raw) use the game-aware helpers. Unit tests for `set_nexus_category` (CP vs FO4) and CP label/rank; docs/PLAN updated.

### Phase 4 — results (part 98: Actually deploy REDmod via Proton)
- `deploy::run_cp2077_redmod_deploy`: detects `tools/redmod/bin/redMod.exe` + `metadata.json` and runs via Proton (`STEAM_COMPAT_DATA_PATH=<compatdata/1091500>`, `STEAM_COMPAT_CLIENT_INSTALL_PATH`, automatic Proton script detection via `games::steam_libraries` or `MODSMITH_PROTON`) `run redMod.exe deploy -reportProgress -root ... -rttiSchemaPath=... -modlist=V2077/modlist.txt`; `RedmodDeployReport` (`attempted`,`success`,`tool_installed`,`runner`,`exit_code`,`modlist`,`output`,`warnings`) in `OperationReport.redmod_deploy`. `cp2077_redmod_plan` now writes `V2077/modlist.txt` as soon as REDmods are deployed (collection order or ASCII default). Deploy automatically invokes REDmod after writing if there are REDmod directories in the profile; GUI Deploy shows the result, GUI Play stops on REDmod error; missing tool/Proton = clear warning and otherwise no block.
- Tests: fake-Proton unit tests for success/failure/missing tool in `deploy_flow`; existing REDmod-order test remains green; clippy/tests green. Real `redMod.exe` deploy has not yet been performed with an actual REDmod (n0nymh contains no REDmods; the Proton run itself worked without args).

### Phase 4 — results (part 99: CP2077 completed — modded launch, headless play, and REDmod cache)
- **Core `launch`**: `LaunchPlan`/`PlayOptions`/`PlayReport`, `build_launch_plan`, `resolve_game_root`, `redmod_tooling_installed`, and `launch::play` combine deploy + Fallout 4 plugin sync + launch. CP2077 gets `-modded` as soon as `REDprelauncher.exe` + `tools/redmod/bin/redMod.exe` are present or REDmods have been deployed: `steam -applaunch 1091500 -modded`, fallback `steam://run/1091500//-modded`; FO4 honors the custom launch command. GUI Play uses `launch::play` and reports deployed/synced/launched incl. modded/REDmod status.
- **Headless CLI**: `modsmith --json play --profile <profile> [--game-path <path>] [--prefix-path <prefix>] [--dry-run]` (dry run writes/starts nothing and shows deploy, plugin, and launch plan). Live dry run on `cyberpunk2077`: 138 files unchanged, launch `steam -applaunch 1091500 -modded`.
- **REDmod hardening**: Windows `Z:\` paths for `redMod.exe`; reads `tools/redmod/bin/REDmodLog.txt` into `report.output` and marks `[REDMod][Error]`/failed/invalid root as an error even with exit code 0; a pure reorder of the same REDmods clears `r6/cache/modded` before deploy (`generated_files` action `reset`); purge removes `r6/cache/modded` (`remove`/`would_remove`). Fake-Proton unit tests extended; reorder/purge cache integration test added.
- **Real REDmod probe**: temporary REDmod (`mods/ModSmithProbe`) deployed to the live CP2077 install via isolated store: Proton `redMod.exe deploy` logged `Found mod`, stages 2/3/9/10, and `Commandlet deploy has succeeded`, wrote `r6/cache/modded/mods.json`; purge removed mod files, `V2077/modlist.txt`, and the cache. Probe cleaned up; live `n0nymh` profile remains 11 mods/138 files (contains no REDmods). In-game launch of `n0nymh` was not performed by the agent.

### Phase 4 — results (part 100: collection tools — parser, list, and explicit runner)
- **Model/parser**: `CollectionTool` normalizes manifest `tools` (`name`/`exe`, `args`, `cwd`, `env`, `shell`, `detach`, `onStart`; string/numeric args and env are supported). Invalid, duplicate, or exe-less entries are skipped with clear warnings; `resolve_collection_load_orders` now only emits actual tool problem warnings (valid tools no longer produce a warning) and `CollectionInstallReport.collection_tool_defs` contains the definitions. Raw manifest is retained in the collection state.
- **Core `collections::list_collection_tools` / `run_collection_tool`**: resolves relative `exe`/`cwd` against the game root, detects runner (`native`/`shell`/`proton`), enumerates existence; never starts automatically. Native tools directly or via `sh -c` (`shell`), Windows `.exe`/`.com`/`.bat`/`.cmd` via Proton (`proton run ...`; batch via `cmd.exe /c` with Wine path, `STEAM_COMPAT_DATA_PATH` from prefix or `compatdata/<appid>`, Proton via `MODSMITH_PROTON` or automatic detection). `env` and `cwd` are applied; waiting is the default unless `detach: true` or `--detach`, `--wait` forces it; `dry_run` starts nothing and a real run requires `yes`/`--yes`. `CollectionToolRunReport` contains runner/path/args/cwd/env/dry_run/launched/detached/pid/exit_code/success/display/output.
- **CLI**: `collections tools --profile P [--game-path]` and `collections run-tool --profile P "<name>" [--game-path] [--prefix-path] [--dry-run] [--yes] [--wait|--detach]`; non-zero exit of the tool gives CLI exit code 1 with tool output in the error message. GUI shows tool count and names in the collection row/installation message (run via CLI).
- **Tests**: core unit tests for parser, native tool (dry run/blocking without yes/execution with env+cwd), Windows `.exe` and `.bat` via fake Proton; CLI end-to-end test for tools list, dry run, missing `--yes`, successful run, missing exe, and failing tool (exit code 1). Docs/PLAN updated; clippy/tests green.

### Phase 4 — results (part 101: Collection tools GUI + onStart)
- Collections dialog has a fifth action **Tools...** (layout changed to 5 responsive buttons) + `--open-collection-tools` (opens Collections and the tool dialog). `open_collection_tools_dialog` loads `collections::list_collection_tools`; modal `CollectionToolsDialog` shows selectable tools (Up/Down, wheel, click), runner/args/cwd/env/onStart, and exists/missing status; `Run...`/Enter asks for second confirmation, blocks during run (`...`) and shows result/error in dialog+status. Missing exe is refused.
- `onStart` enforced in the GUI: `hide`/`hide_recover` hide the window during the tool run (background thread waits for exit; ControlFlow::Poll) and restore/focus after completion; `close` starts the tool detached and sets `quit_requested`; normal tools follow `detach`. `poll_collection_tool_result` processes the thread results. CLI runner remains unchanged.
- Tests: layouts/unit tests for 5-button bar and tool dialog; X11 GUI smoke test with `--open-collection-tools` (max-frames exit 0) on synthetic collection; existing tests/clippy green.

### Phase 4 — results (part 102: Import Vortex live `state.v2` directly)
- `migration::load_vortex_state`: now reads live `state.v2` directly. Vortex's DuckDB `level_pivot` extension stores the raw `kv` table physically as a LevelDB directory (`key` = Redux path with `###`, `value` = JSON string). ModSmith copies `state.v2` to a temporary directory, opens it with `rusty-leveldb` (pure Rust, no DuckDB runtime/extension needed), and reconstructs the nested state (objects/arrays/primitives such as `settings`, `persistent`, `loadOrder`); the live database is never locked or modified. A `state.v2` directory or userData directory containing `state.v2` is supported directly; JSON exports continue to work and `state.v2` takes precedence in a directory. Clear error for missing CURRENT/corrupt directory or a regular file named `state.v2`.
- CLI help/docs updated; new dependency `rusty-leveldb = "4.0.2"`. Unit test builds a real LevelDB fixture (`settings`/`persistent`/`loadOrder` keys), loads it via a userData directory and a direct `state.v2` directory, and imports the FO4 profile with mods, plugins, INI tweak, and Nexus metadata.
- Still open: live state.v2 file was not present on this machine (Vortex config not found), so validation is against the LevelDB fixture; Vortex dependency/conflict rules and collection installer entries are still not imported.

### Phase 4 — results (part 103: Real 3BBB/TWB conversions + OSD parser/resolver fixes)
- Real 3BBB/TWB downloads from `~/Downloads` tested with CBBE `Ess` preset: `CBBE Body` → `CBBE 3BBB Body` (84/84, 0 target defaults, 1 preset set warning) and → `TWB 3BBB Body` (84/84, 95 TWB sliders at default, 2 warnings; 179 target sliders). Both builds wrote morphed NIF + `.tri` (2,5 MB / 10,2 MB); installed in isolated store as `CBBE 3BBB Converted`/`TWB 3BBB Converted` (NIF, TRI, 3 textures, `OUTFITS & APPEARANCE`). Outfit conform dry run to `CBBE 3BBB Body` (Milk Apron) found the 3BBB body.
- Three real bugs found/fixed:
  1. **Missing OSD data warning**: `write_converted_nif`/`write_converted_data_files` only carried over plan warnings and silenced missing OSD data (assumed an 8-byte TRI). `conversion_build_warnings` now carries over `MorphSession::report` warnings + missing OSD data per shape (with examples).
  2. **`local="true"` resolution**: according to BodySlide's `SliderSet::ResolveSliderDataFile`, local slider data belongs under the set `DataFolder` (not the shared Shape `DataFolder`, e.g. CBBE); TWB's `The Wasteland Body.osd` was therefore missed. `morph::resolve_data_paths` fixes this; unit test added.
  3. **Trailing spaces in OSD names**: TWB uses `True Wasteland BodyShades ` (with space) in OSP and OSD; `parse_data_ref` trimmed the text and broke the lookup. Only XML whitespace is still stripped; trailing spaces are preserved (unit test).
- CBBE `ShapeData` dependency remains necessary with separate mod directories (3BBB/TWB OSP refers to `ShapeData/CBBE/CBBEBody.osd` for shared sliders); with deployed Data that directory is already present. Both archives were tested in an isolated store; in-game Fallout 4 verification of the 3BBB/TWB body is still open. Docs/PLAN updated; tests/clippy green.

### Phase 4 — results (part 104: Dialog X + Games management/adding)
- **Dialog window X**: all modal windows get a red X button in the top right via `active_dialog_panel` + `draw_dialog_close_button`; `handle_dialog_close_click` (early mouse click) closes/cancels via `close_active_dialog` with the same semantics as Esc (prompt, settings, controls, build/batch/convert, import/preset, FOMOD, Nexus, Collections + delete-confirm, Collection Tools (confirmation/busy/Esc behavior), archive-layout, mods-confirm, quit-confirm, Games). Panels are calculated centrally from the existing layout functions. `build_common_dialogs` has been removed from the Studio branch and is now rendered after each tab (Mods/Materials/Studio), so Prompt/Settings/Controls/Games also work over Mods/Materials.
- **Games config**: `config::GameConfig` (`managed`, `install_dir`, `prefix_dir`) in `game_paths.json` under `games`; `GamePaths::is_game_managed/configured_install_dir/configured_prefix_dir` and `set_game_managed/set_game_install_dir/set_game_prefix_dir`. Default managed=true (old auto-detection behavior); manual paths for cp2077/starfield, FO4 continues to use the existing fields. `games::canonical_game/display_name/is_managed`, `game_registry`, `detect_*_installed` (ignores managed for management) and managed gating in `detect_fo4/cp2077/starfield`; Starfield detection added (deploy not yet). Deploy refuses a disabled game without an explicit `--game-path`; GUI New Profile refuses disabled games with a reference to Games.
- **GUI Games & managed libraries**: Settings row + right-click profile → Manage games... opens `GamesDialog` (`--open-games` for tests): list per game with checkbox/managed, detection path/source/manual path/prefix, toggling (Enter/Space/click), Set path... (prompt per game; empty = auto), Clear path (Backspace/click), Close/X; after a change immediate reload and status. Prompt actions `SetCp2077GamePath`/`SetStarfieldGamePath`; FO4 path prompt uses the same helper. CLI: `games add <game> --path <path> [--prefix-path]`, `games enable|disable <game>`, `config show` shows registry.
- **Tests**: CLI end-to-end test for `games add` (config source), `games detect`, `profiles create`, `games disable` → detect empty + deploy exit 2 invalid_input, `games enable` → dry-run deploy ok, unknown game exit 2; GUI layout test for Games dialog + X button; X11 GUI smoke test with `--open-games` (max-frames exit 0). Docs/PLAN updated; tests/clippy green.

### Open phase-0 items
- Release build against old glibc / CI workflow.

### Backlog — planned features
- **Material swap**: static NIF swap (incl. automatic same-folder sibling NIFs), Materials tab with live 3D preview, BC7 preview, dynamic Workbench skin (`MSWP`/`OMOD`/keywords/recipe) with new craftable item + automatic/explicit first-person model, and existing ARMO override are completed; still open: in-game verification of the dynamic plugin (new and override) and the existing ARMO override on real mod outfits.
- **Collections**: `modRules`, `pluginRules`, `loadOrder`/`fbLoadOrders` (CP2077 archive `modlist.txt` + REDmod `V2077/modlist.txt` + automatic `redMod.exe deploy` via Proton, cache reset, and purge), CP2077 INI tweaks, collection tools (parse/list/GUI runner/`onStart`), CP2077/Nexus categories, Steam Deck export/import, MO2/Vortex import, and direct Vortex `state.v2` import are completed; in addition, dialog X buttons and manual game management/adding (managed toggle, paths, Starfield detection) are completed; still open: Starfield deploy/INI tweaks, in-game verification of the live collections, and full real imports/exports on a clean machine/Deck.
- **3BBB/TWB**: real conversions/builds verified with the downloads from 18 Dec 2026; OSD parser/resolver bugs fixed (trailing spaces, local datafolder, missing-data warnings). Still open: in-game Fallout 4 verification.

## 6. Risks

- **Phase 4 is the largest and least predictable**, especially weight painting, conforming, and physics preview (Bullet/HDT-SMP).
- **Nexus API**: app registration and one-click downloads for free accounts go through `nxm://`; Premium for direct downloads. Both flows build.
- **Collections**: format is not stably documented; test against real collections.
- **FBX**: SDK cannot be freely bundled; optional or dropped.
- **SteamOS**: case sensitivity, hardlinks across mountpoints, varying Proton prefix paths.
