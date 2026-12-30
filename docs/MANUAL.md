# ModSmith — manual (Fallout 4 workflow after installation)

This manual describes what you do after the initial installation: adding mods, making choices, deploying, syncing plugins and starting the game. Everything can be done with the CLI; `--json` gives machine-readable output for agents.

## Linux install and starter (before section 0)

Recommended one-command install (no root; x86_64 Linux):

```sh
curl -fsSL https://raw.githubusercontent.com/madmedicnl/modsmith/master/install.sh | bash
```

This installs the AppImage under `~/.local/share/ModSmith/ModSmith.AppImage` and creates `~/.local/bin/modsmith-gui` (self-contained launcher script; this is the file to add under **Steam → Games → Add a Non-Steam Game... → Browse**), `~/.local/bin/modsmith-steam` (same starter), `~/.local/bin/modsmith` (CLI wrapper) and `~/.local/share/applications/modsmith.desktop` (app menu + `nxm://` handler). The starter falls back to `APPIMAGE_EXTRACT_AND_RUN=1` when `libfuse2` is missing. For a manual AppImage download, just run `chmod +x ModSmith-*-x86_64.AppImage` and `./ModSmith-*-x86_64.AppImage`; `--dir` and `--set` are optional and only open a BodySlide Studio project immediately. If `~/.local/bin` is not in `PATH`, add it to `~/.profile` and log in again. In Linux file dialogs press **Ctrl+H** to show hidden dot-folders (`.steam`) or **Ctrl+L** to type a path directly.

## 0. First run: install F4SE, REDmod and SFSE

ModSmith does not install external script extenders or DLC; they are separate downloads. The first time the GUI starts it opens **Before you mod: game prerequisites** and reports the status for every detected game (one-time modal; close with **Continue**, `Enter`, `Esc` or `X`). You can reopen the same check at any time via **File → Settings... → Game prerequisites: F4SE / REDmod / SFSE (Enter)** or run `modsmith games prerequisites` (add `--json` for automation). A game that is not detected shows `[NOT DETECTED]`; set its path in the Settings Games dialog first.

| Game | What ModSmith checks | How to install it |
|---|---|---|
| **Fallout 4** | `f4se_loader.exe` in the Fallout 4 game root (next to `Fallout4.exe`) | Download **F4SE** from its official site <https://f4se.silverlock.org/> and extract `f4se_loader.exe` plus its DLLs into the game root. For xSE PluginPreloader mods also place `WinHTTP.dll` and `xSE PluginPreloader.xml` there, and use the launch option in section 1. |
| **Cyberpunk 2077** | `tools/redmod/bin/redMod.exe` and `tools/redmod/metadata.json` | Install the free **REDmod** DLC in Steam: Cyberpunk 2077 → Manage → DLC → enable **REDmod**. REDmod mods need this tooling; ModSmith's Deploy runs `redMod.exe deploy` through Proton when it is present. |
| **Starfield** | `sfse_loader.exe` in the Starfield game root (next to `Starfield.exe`) | Install **SFSE** (Nexus Mods Starfield mod 106) into the game root (`sfse_loader.exe` + its DLL), and use the start option in section 1. |

The check is informational and never blocks installing mods or deploying files; after installing a missing tool, restart Steam/the game and open the check again. The same dialog also points to **File → Settings... → Steam launch options** (section 1). The modal is remembered in `studio-gui.json` (`prerequisites_seen`) so it appears once per configuration; the Settings row and CLI stay available permanently.

## 1. One-time: Steam launch options for Linux (Fallout 4, CP2077, Starfield)

Steam → game → Properties → Launch Options is where Linux/Proton launch wrappers live. Set the options for each game you mod; **ModSmith does not silently change Steam's launch options when you deploy or press Play** — use the exact commands below or the built-in helper in **File → Settings...**.

**Fallout 4 — F4SE + xSE PluginPreloader**
```
WINEDLLOVERRIDES="winhttp=n,b" bash -c 'args=("$@"); for i in "${!args[@]}"; do case "${args[$i]}" in *Fallout4Launcher.exe|*Fallout4.exe) args[$i]="${args[$i]%/*}/f4se_loader.exe";; esac; done; exec "${args[@]}"' -- %command%
```
- Starts `f4se_loader.exe` instead of `Fallout4Launcher.exe`/`Fallout4.exe`; `WINEDLLOVERRIDES="winhttp=n,b"` lets the `WinHTTP.dll` xSE PluginPreloader load. Install F4SE in the game root first.
- The start window (`Fallout4Launcher.exe`) should disappear; F4SE starts directly. Check: `~/.local/share/Steam/steamapps/compatdata/377160/pfx/drive_c/users/steamuser/Documents/My Games/Fallout4/F4SE/f4se.log` must exist and be populated.
- Alternatively leave Steam's launch options empty and configure ModSmith's own **Fallout 4 launch command** (Settings or `config set --fo4-launch-command`) to start F4SE/Proton when using ModSmith's Play button.

**Cyberpunk 2077 — CET/redscript/REDmod**
```
WINEDLLOVERRIDES="winmm,version=n,b" TZ=UTC %command%
```
- `WINEDLLOVERRIDES` loads mod DLLs through Proton. `TZ=UTC` avoids the redscript "game won't launch" issue on some Proton versions; without redscript you can use `WINEDLLOVERRIDES="winmm,version=n,b" %command%` instead.
- If you launch directly from Steam with REDmods and need REDmod to recompile on startup, append `-modded` after `%command%`; ModSmith's Play already passes `-modded` automatically when REDmod tooling/REDmods are active.

**Starfield — SFSE**
```
bash -c 'exec "${@/Starfield.exe/sfse_loader.exe}"' -- %command%
```
- Replaces `Starfield.exe` with `sfse_loader.exe` in Steam's command so SFSE plugins load. Install/deploy SFSE (`sfse_loader.exe` + its DLL) into the Starfield game root first. For loose-file mods also apply the `modding-ready` Starfield preset (`modsmith ini apply-preset --game starfield --preset modding-ready`) or use a collection that ships INI tweaks.

**Built-in helper (Settings + CLI)**
- **GUI:** select the FO4/CP2077/Starfield profile in Mods, close Steam completely (Steam → Exit; in Steam Deck Desktop Mode exit the Steam client), then open `File → Settings...`, scroll to **"Steam launch options: apply for selected profile game (Enter)"** and press Enter. ModSmith writes the recommended options above to every `userdata/<account>/config/localconfig.vdf`, creates `localconfig.vdf.modsmith.bak` first and writes atomically. It refuses while a `steam`/`steamwebhelper` process is running (restart Steam afterwards). The result and backup path appear in the status line.
- **CLI:** `modsmith --json games launch-options` lists all presets and current localconfig files; add a game for a read-only preview/current value. Applying requires `--apply`; `--reset --apply` clears the option; `--steam-root <dir>` overrides auto-detection. Run `modsmith games prerequisites` (or `--json`) to print the external prerequisite status from section 0. Examples:
```sh
modsmith --json games launch-options
modsmith --json games prerequisites
modsmith --json games launch-options cp2077
modsmith --json games launch-options fo4 --apply
modsmith --json games launch-options starfield --apply
modsmith --json games launch-options cp2077 --reset --apply
```
The helper never edits Steam's files while Steam is running and never changes game files.

## 2. What is where

| Path | Contents |
|---|---|
| `~/.local/share/modsmith/store` | shared mods (`mods/<id>/root`), downloads, profiles, deploy manifests, collection state, backups, parked-dlls, duplicates |
| `~/.config/modsmith/nexus_api_key` | Nexus API key (0600, never in git) |
| `~/.local/share/Steam/steamapps/common/Fallout 4/Data` | deployed data files (hardlinks to the store) |
| `.../common/Fallout 4/` (game root) | F4SE loader, `f4se_*.dll`, `WinHTTP.dll`, `xSE PluginPreloader.xml`, etc. |
| `compatdata/377160/pfx/.../Documents/My Games/Fallout4` | `Fallout4Custom.ini`, `Fallout4.ini`, saves, F4SE logs |
| `compatdata/377160/pfx/.../AppData/Local/Fallout4` | `Plugins.txt`, `UserDownloadedContent.txt` |
| `compatdata/1716740/pfx/.../Documents/My Games/Starfield` | `StarfieldPrefs.ini`, `StarfieldCustom.ini`, saves |
| `compatdata/1716740/pfx/.../AppData/Local/Starfield` | `Plugins.txt` |
| `/mnt/Reserve/modsmith-reinstall-...` | full backup from before the clean reinstall |

## 3. Standard workflow after every change

1. **View status**
   ```sh
   modsmith --json status
   modsmith --json profiles order fallout4
   ```
2. **Add mod**
   - Local archive: `modsmith --json mods add /path/mod.zip --name "Name"`
   - Nexus link: `modsmith --json nxm handle "nxm://..." --profile fallout4`
   - Collection: `modsmith --json collections install <slug> --profile <profile> [--include-optional] [--dry-run]`
3. **Check FOMOD**
   - Automatic installation never skips a mod: invalid/missing choices fall back to the default option and this is recorded in `fomod.auto_selected` / `fomod.reason`, or in `fomod_defaulted` for collections.
   - View choices: `modsmith --json mods show <mod-id>`
   - Choose again (only needed if the mod has no in-game settings menu):
     ```sh
     modsmith --json mods configure <mod-id> --fomod-choices choices.json
     ```
     `choices.json` may use the Nexus collection format (`{"options":[{"name":"Step","groups":[{"name":"Group","choices":[{"name":"Option","idx":0}]}]}]}`) or `{"Step/Group":["Option"]}`. Invalid options fall back to default with a notification.
4. **Set category / load order** (low → high, a later mod wins file conflicts):
   `UNCATEGORIZED`, `FOUNDATION`, `PATCHES & FIXES`, `FRAMEWORKS`, `UI / HUD`, `AUDIO`, `VISUALS`, `GAMEPLAY`, `WEAPONS & ARMOR`, `OUTFITS & APPEARANCE`, `WORLD CHANGES`, `PATCHES`, `OVERWRITE`.
   ```sh
   modsmith --json mods categorize <mod-id> "OUTFITS & APPEARANCE"
   modsmith --json mods add-category "My Favorites"
   modsmith --json mods categories
   modsmith --json mods categorize <mod-id> "My Favorites"
   modsmith --json mods categorize <mod-id> --clear
   ```
   Within the same category, the enable order applies (`profiles enable` appends at the end). For collections, the collection's explicit plugin order and `enabled` flags take precedence.
5. **Enable/disable**
   ```sh
   modsmith --json profiles enable fallout4 <mod-id>
   modsmith --json profiles disable fallout4 <mod-id>
   ```
   DLLs of a disabled mod are immediately moved out of the game folder to `<data>/parked-dlls/fallout4/<path>.off` and therefore never stay active.
6. **Deploy** (always after changes):
   ```sh
   modsmith --json deploy --profile fallout4 --dry-run
   modsmith --json deploy --profile fallout4
   ```
   - 0 conflicts = done. Exit code 4 means a file outside the deploy manifest would be overwritten; only with `--force --yes` (first creates a backup in the store; purge restores it).
   - Runtime files modified by the game (e.g. `F4SE/Plugins/BetterConsole.mem`) do not block a deploy as long as the mod itself is unchanged.
   - Folder names are merged case-insensitively (`scripts` + `Scripts` → one folder).
7. **Sync plugins (FO4)**
   ```sh
   modsmith --json plugins sync --profile fallout4 --dry-run
   modsmith --json plugins sync --profile fallout4
   ```
   - Optional LOOT masterlist sorting (also enabled in the GUI Settings row `Plugins: sort with LOOT masterlist`): add `--loot` (or `--loot-masterlist <path>` / `--loot-userlist <path>`). See section 7s.
   - Writes `Plugins.txt` (exactly that capitalization; the game ignores lowercase on Linux). Only mods from this profile's deploy manifest are managed; unmanaged lines and comments are preserved. Backup: `Plugins.txt.modsmith.bak`.
   - Also writes `UserDownloadedContent.txt`: DLC lines are preserved, Creation Club lines are present with `*` as long as the CC mod is deployed, and the remaining plugins reflect `Plugins.txt`. Backup: `UserDownloadedContent.txt.modsmith.bak`.
8. **Play** via the F4SE launch option. After a change in the game (e.g. the in-game Mod menu that rewrites `Plugins.txt`), simply run `deploy` and `plugins sync` again. For Starfield profiles `plugins sync` does the same for `AppData/Local/Starfield/Plugins.txt` (`*Plugin.esp` lines, unmanaged lines/comments preserved, same backup and state tracking; no `UserDownloadedContent.txt` step), and `play` syncs Starfield plugins before launching.

**Manual archive import:** in the Mods workspace choose **Add Mod**; type or paste the archive path, click **Browse...** (or press **Tab** in the path prompt) to choose a `.zip`/`.7z`/`.rar` via the native file picker (zenity, kdialog or yad), then press **Enter**. Cancelling the picker leaves the current value unchanged.

**Nexus `nxm://` links and downloads:** opening an `nxm://` mod link shows the Nexus dialog and starts the download for the selected profile; the dialog shows live phase text, byte/percent progress and a progress bar (resolving file info, requesting link, downloading, verifying, installing archive). The same progress appears in the status bar. Collection links use the collection installer.

## 4. Creation Club and Bethesda.net downloads

Both are now regular ModSmith mods, so you enable/disable them via the profile:

- **Creation Club Content** (`682b6e6fd1813b0e`): 135 files for the 45 active CC items (plugins + their own BA2s). Disable: `profiles disable fallout4 682b6e6fd1813b0e` → `deploy` → `plugins sync`. The CC files disappear from `Data/` and the CC lines from `UserDownloadedContent.txt`; enabling them again reverses everything.
- **46 Bethesda.net mods** are each a separate store mod (`<name>`, e.g. `2lmcamping`, `3dscopes`, `broadwaydiner`, `dinoshelf`, `msf`, `v111canteen_s4vc02`, `wastelandresources`, etc.), enabled in the order the game had them. They appear after the collection plugins in `Plugins.txt`. They can be disabled individually with `profiles disable fallout4 <mod-id>`; then `deploy` + `plugins sync`.
- **Duplicate**: the Bethesda download of Settlement Management Software overwrote `mso_sms.esp`. The collection provides `mso_sms.esp` + separate scripts; that version is authoritative. The Bethesda files (`mso_sms.esp`, `mso_sms - main.ba2`) are safely stored in `~/.local/share/modsmith/duplicates/mso_sms-bethesda/` and are not deployed.
- Note: `cclub - slocum joe's.esl` starts with `cc` but is a Bethesda.net mod, not Creation Club; it belongs with the Bethesda mods and is in `Plugins.txt`.
- **Left unmanaged**: 25 CC BA2s from the base installation that do not belong to the active CC items and `Scripts/TS_Diagnostics/Fallback.pex` (runtime file from Transfer Settlements). ModSmith does not touch them.

## 5. Current Fallout 4 profile state

- Profile `fallout4`: 83 enabled mods = collection `is2qjo` revision 6 (36 mods after disabling the bundle PluginPreloader config) + Creation Club Content + 46 Bethesda.net mods.
- 939 deployed files (hardlinks), 0 conflicts.
- `Plugins.txt`: 65 plugins with `*` (collection first, then the Bethesda mods in their original order; `SKKFastStartNewGame.esp` active).
- `UserDownloadedContent.txt`: 6 DLC + 45 CC + 65 plugins.
- xSE PluginPreloader uses the `ImportAddressHook` config of mod 33946; the collection bundle `[Module 01 - Settings] PluginPreloader.zip` is disabled because the `OnThreadAttach` variant crashed the preloader.
- ReShade is not active yet; the installer is at `Data/Tools/ReShade_Setup_6.7.1.exe` and must be run manually once.

## 6. Cleanup, rollback and backups

- **Purge** (remove everything of a profile from the game; DLLs are parked as `.off`):
  ```sh
  modsmith --json purge --profile fallout4 --dry-run
  modsmith --json purge --profile fallout4 --yes
  ```
  Modified files are not deleted but reported in `skipped_modified` and remain in the manifest.
- **Backups** in the store: `backups/<profile>/...` (overwritten game files), `parked-dlls/<profile>/...`, `duplicates/...`.
- **Clean reinstall**: back up saves (or use `/mnt/Reserve/...`), close Steam, delete the game folder + `compatdata/377160`, reinstall, `mods add`/collection again, `deploy`, `plugins sync`.
- **Rotate the Nexus key** after use; never in git or logs.

## 7. Troubleshooting

| Symptom | Cause / solution |
|---|---|
| Fallout start window appears | Launch option only replaces `Fallout4.exe`; use the version above that also replaces `Fallout4Launcher.exe`. |
| F4SE starts and stops immediately | Check `F4SE/xSE PluginPreloader.log`; with `Unknown initialization method`, the XML uses `OnThreadAttach` instead of `ImportAddressHook`. |
| Mods/plugins not active, Fast Start does not work | `Plugins.txt` (capital P) is missing or has no `*`; run `plugins sync`. |
| Scripts/SWFs "missing" while they exist | Case split between `scripts/` and `Scripts/`; deploy resolves this (case-insensitive folder mapping). Do not rename folders manually. |
| Collection bundle downloaded but not installed | `collections install ... --include-optional`; bundles and INI tweaks are then included. |
| Game has rewritten `Plugins.txt`/`UserDownloadedContent.txt` | Run `deploy` and `plugins sync` again; unmanaged lines are preserved. |
| In-game settings menu missing after FOMOD install | `mods configure <id> --fomod-choices choices.json`; defaults are always installed. |
## 7a. BodySlide builds as mod (Studio)

A morphed body/outfit is built as a regular ModSmith mod:

```sh
modsmith --json studio build --dir <BodySlide-dir> --set "CBBE Body" \
    --preset "CBBE Curvy" --install-mod "CBBE Curvy Body" --profile fallout4
modsmith --json deploy --profile fallout4
modsmith --json plugins sync --profile fallout4   # only needed if the mod has plugins
```

- The NIF goes to `Data/<OutputPath>/<OutputFile>.nif`; with `GenWeights`, both `_1.nif` (big weights) and `_0.nif` (small weights) are built and put into the mod together. The mod automatically gets category `OUTFITS & APPEARANCE` (last in that group, so it overrides outfit mods).
- Outfit OSPs (CBBE Automatron etc.) work with the same commands; `--dir` must be the BodySlide directory with `SliderSets/`, `ShapeData/` and `SliderPresets/`.
- Without `--install-mod`, `--out <path>.nif` writes the file to a standalone path; `--screenshot preview.png` renders a preview.
- Interactive adjustment: `studio-gui --dir <BodySlide-dir> --set "CBBE Body" --preset "CBBE Curvy"` (Wayland, arrow keys/mouse, `R` reset, `P` preset, Esc closes).
- Zaps (`zap="true"` sliders, including `zaptoggles`) remove vertices from the built NIF/TRI; UV morphs go along into the TRI. `studio-gui` does not yet show zaps in the preview (and uses the big variant). Outfit Studio edits (conforming/weight paint) and clothing records (ARMO/ARMA/COBJ) are available via the commands in 7b/7c/7d/7f; a `--craft-name` on `studio build` makes a mashup craftable at the chemistry station.

## 7b. Making a mashup from clothing items (Studio)

Combine separate shapes from multiple BodySlide sets into one standalone project:

```sh
modsmith --json studio mashup --name "Mechanist Arm Mashup" \
    --out-dir ~/Projects/modsmith-studio/MechanistArm \
    --part "/path/BodySlide::CBBE Automatron - Mechanist::MechanistBody:0" \
    --part "/path/BodySlide::CBBE Automatron - Robo Armor - Arm Heavy L::ArmLF:0"

modsmith --json studio morph --dir ~/Projects/modsmith-studio/MechanistArm \
    --set "Mechanist Arm Mashup" --value Breasts=75 --screenshot preview.png
modsmith --json studio build --dir ~/Projects/modsmith-studio/MechanistArm \
    --set "Mechanist Arm Mashup" --value Breasts=75 \
    --install-mod "Mechanist Arm Mashup" --profile fallout4
```

- `--part` is `<BodySlide-dir>::<set-name>::<shape1,shape2>`; omit the shapes part for all shapes of the set. Body sets (with `OutputFile` `FemaleBody`/`MaleBody`) only supply a reference; their shapes are **not** put into the outfit NIF but reported in `excluded_body_shapes`/warnings. Use the body set in the GUI as a mannequin (`--mannequin-set`).
- The output directory contains a standalone `SliderSets/`, `ShapeData/` (composed NIF + only the required OSD files) and `SliderPresets/`; the original sets are no longer needed for Studio/BodySlide.
- `--weights-nif <painted.nif>` takes over the bone weights from a NIF edited with the GUI/`weights-paint` into the build (shape name + equal vertex count; otherwise reported in `weights.shapes_skipped`).
- `--install-mod` creates a mod in OUTFITS & APPEARANCE with the built NIF + TRI at `Data/<OutputPath>/<OutputFile>.nif/.tri`. The NIF gets `BODYTRI` extra data and dynamic flags; UV morphs go along into the TRI. With `--asset-dir <path>` (repeatable, e.g. the source mod directory or game `Data`), the textures named by the NIF are looked up case-insensitively and put into the mod as well; with `--asset-ba2 <file.ba2>` (repeatable) they are also extracted from FO4 BA2 archives (`assets.copied_from_ba2`). Missing textures are listed in `assets.missing`.
- **Craftable clothing (chemistry station)**: add `--craft-name "<name>"` to `studio build` (with `--install-mod`) to generate, besides the NIF/TRI, a Fallout 4 plugin too (`<name>.esl` or `--craft-plugin <name>.esp`). It contains an `ARMO` item with `FULL` = the given name, an `ARMA` record for the built NIF and a `COBJ` recipe at `WorkbenchChemlab` (chemistry station) that makes the item. By default the recipe costs 4× cloth (`--craft-component 001223C7:4`; repeatable, hex FormID: count); `--craft-value`, `--craft-weight`, `--craft-category` and `--craft-editor-id` are optional. The plugin is automatically written as a master `Fallout4.esm` (light ESL or regular ESP) and put in the mod's `Data/`; after `deploy` + `plugins sync` it is in `Plugins.txt`.
- **First-person (automatically based on the preset)**: Fallout 4 renders first-person arms/torso separately; a proper outfit should therefore have first-person models. With `--asset-dir`/`--asset-ba2`, the textures of the included first-person NIF(s) are bundled too, not just those of the main NIF. Pass a first-person source NIF with `--first-person-nif <file>` (ARMA `MOD4`, also used for `MOD5` if there is no separate female variant) and optionally `--first-person-female-nif <file>` (ARMA `MOD5`). `studio build` automatically applies the same preset/values as on the body/outfit: the position deltas of the morphed reference shape are transferred onto the first-person mesh via nearest neighbors, which is placed as `<OutputFile>_1st.nif` / `<OutputFile>_1st_f.nif` in `Data/Meshes/...` and included in `MOD4`/`MO4T` + `MOD5`/`MO5T`. The `first_person` report shows `morphed` and `max_displacement`; without a matching reference shape the NIF remains unchanged with a warning. Use `--first-person-raw` if the source NIF is already morphed and only needs to be copied. Without a first-person NIF there is a warning in `craft.warnings` (and in the human output). BodySlide itself usually does not generate a first-person mesh; use e.g. the `1stPerson...nif` from the body/outfit source.
- Not yet: BGSM materials and advanced armor mods; the plugin records are validated against real FO4 records, but crafting and first-person display in-game still need to be tested. Without `--craft-name`, `--install-mod` is still an asset override (no new item).

## 7c. Conforming: making an outfit follow the body (Studio)

If an outfit (or mashup part) has no data for certain body sliders, derive it from the body:

```sh
modsmith --json studio conform --dir <outfit-BodySlide-dir> \
    --set "CBBE Automatron - Mechanist" \
    --body-dir <body-BodySlide-dir> --body-set "CBBE Body" \
    --out-dir <new-project-dir> [--smooth 1] [--max-results 10]
```

- Uses the k nearest body vertices (inverse-distance weighting) to project the body morph onto each outfit vertex; sliders the outfit already has remain untouched.
- Writes a new `<Name>_conform.osd` in `ShapeData/<DataFolder>/` and rewrites the OSP (other sets in the same OSP file are preserved). `--out-dir` creates a copy; `--in-place` modifies the source project.
- After that, `studio morph`/`studio build`/`studio-gui` work on the copied directory with the new sliders.

## 7d. Viewing and painting bone weights (Studio, CLI)

```sh
modsmith --json studio weights-info --nif FemaleBody.nif --shape CBBE
modsmith --json studio weights-paint --nif FemaleBody.nif --out FemaleBody_painted.nif \
    --shape CBBE --bone LBreast_skin --center 2.5,8.0,15.0 --radius 2.5 \
    --weight 0.75 --mode add --smooth 2
```

- Selection via `--vertices 0-9,20,30-40` or a sphere in model space (`--center x,y,z --radius r`).
- `--mode set|add|subtract`, weight 0..1; afterward the weights are normalized per vertex and limited to the 4 strongest influences (FO4 `BSTriShape`, via `nifly::SetShapeVertWeights`).
- Works on the built/deployed FO4 NIFs; the interactive brush in `studio-gui` follows later.

## 7e. Interactive weight painting (studio-gui)

Start the GUI as usual and press **Tab** to switch to Weights mode:

- Left: bone list (click or arrow keys/PgUp/PgDn to choose).
- In the 3D view: left-drag paints the selected bone; right-drag rotates; middle mouse button pans; mouse wheel zooms; `F` resets the camera. In Sliders mode: left rotates, right pans, wheel zooms.
- `[` / `]` brush radius, Left/Right brush strength, `M` switches add/subtract/set.
- `S` saves the weights to `--weights-out <path>` (default `studio_painted.nif`); Tab switches back to Sliders.
- In Sliders mode: `V` switches for GenWeights sets between big (`_1`) and small (`_0`), `Z`/`Y` are undo/redo, `P` cycles presets (big + small values; the active preset is shown in the **PRESET** bar above the slider list), `L` opens the preset picker (or click the PRESET bar), `F` resets the camera.
- The mesh colors red/orange based on the weights of the selected bone; zaps work live in the preview (index buffers are rebuilt dynamically).
- **Camera/rotation**: the GUI starts in **frontview** (character looks straight at the camera). Left-dragging in the 3D view is a turntable (yaw around the vertical axis) with tilt (pitch); right/middle-dragging pans, the wheel zooms, `F` resets to frontview. The order is fixed such that horizontal dragging does not roll and vertical dragging tilts naturally.
- **Layers on/off**: the **LAYERS** panel is hidden by default; **right-click** in the 3D view (without dragging) toggles the panel open/closed (right-dragging keeps rotating/panning the camera). Click a row to toggle that layer: each outfit shape separately (`[x] MechanistBody:0`), the mannequin (`[x] Mannequin (...)`) and all textures (`[x] Textures`; off = flat shading). Hidden layers remain outside the render but the camera framing stays stable; handy for isolating UV/texture problems or clipping. `B` remains the shortcut for the mannequin.
- **Alpha cutout (Layers)**: the LAYERS popup (right-click in the 3D view) now has, besides shapes, mannequin and Textures, a toggle **Alpha cutout**. When enabled, the mesh shader discards (`discard`) fragments at textures with transparent pixels (alpha < 0.5), so hair, translucent fabrics and cutout details look right; textures without alpha remain unchanged. By default the option is **off** (textures are then shown opaque); start with `--alpha-cutout` to enable it directly. The option is purely preview: NIF/textures are not modified. Normal/specular maps are supported too (see Textures in the preview); BC7 (DX10 98/99) is supported by the built-in decoder.
- **Mannequin/phantom body (preview only)**: `--mannequin-set "CBBE Body"` loads a body set as reference next to the outfit; `--mannequin-dir <path>` chooses a different BodySlide directory, `--mannequin-preset <name>` explicitly chooses the body preset (`none` = raw defaults) and `--mannequin-hidden` starts with the mannequin hidden. With `--preset-file <preset.xml>` (repeatable) you load extra preset XML files from e.g. a mod or game directory (such as `CBBE EXPORT/Tools/BodySlide/SliderPresets/Ess.xml`); those presets appear in the Load Preset list and can be chosen directly as body/game preset with `--mannequin-preset Ess`. Without `--mannequin-preset`, the GUI automatically chooses a matching **game/body preset** from the loaded BodySlide presets: first `--preset` if it fits the body (same set or ≥5 shared slider names), otherwise the best matching preset of the body set (e.g. `CBBE Curvy` from `CBBE.xml`; preferably no `(Outfit)`/`Zeroed` variant). A small outfit test preset with a different set (such as the demo preset) is therefore no longer applied to the mannequin and cannot stretch the body. Changes to shared sliders follow along during adjustment; `--value` continues to apply to both. The chosen preset is shown in the log line `mannequin preset: ...` and on the status line after File → New. With **File → Load Preset... (Ctrl+L)** you choose a different body/game preset in the GUI; it becomes the new mannequin preset and is preserved across File → New. **B** toggles the mannequin on/off; the camera framing stays the same. The mannequin is never exported: `studio build`, `batch`, `mashup` and plugins contain only outfit shapes; the GUI only writes the chosen outfit/weights. Body/reference shapes (`FemaleBody`/`MaleBody` sets) are rejected by `studio mashup` and reported in `excluded_body_shapes`.
- **Textures in the preview**: per shape, the diffuse `_d.dds`, normal `_n.dds` and specular `_s.dds` are loaded from the NIF and sampled onto the mesh. Search paths: `--texture-dir <path>` (repeatable; loose `Data`/mod root, also automatically the parent directories of `--dir`) and `--texture-ba2 <archief.ba2>` (repeatable). Supported DDS: DXT1/DXT3/DXT5 (BC1/BC2/BC3), BC4/BC5 (`ATI1`/`ATI2`/`BC4 `/`BC5 `/DX10), BC7 (`DX10` DXGI 98/99) and uncompressed 24/32-bit. Normal maps are attenuated (0.6×) applied tangent-space via screen derivatives (UV/world position); specular maps only give a very subtle highlight based on the red channel (FO4 smooth spec maps are not PBR glossiness; the previous max-RGB highlight made skin/fabric shine like wet plastic). Missing aux maps fall back to neutral (normal) or black (specular); missing or unsupported textures (e.g. BC6H or older exotic formats) produce a message on stderr and fall back to flat color. Alpha cutout is separate in LAYERS (see above). Example:
  ```sh
  ./target/debug/studio-gui --dir "/path/BodySlide" --set "CBBE Body" --preset "CBBE Curvy" \
      --texture-dir "$HOME/.local/share/Steam/steamapps/common/Fallout 4/Data"
  ```
- The interface uses the embedded monospace font **Courier Prime** (SIL OFL) for slider/bone labels and status lines.
- `--paint-shape <name>` selects the shape (default the first shape of the set).
## 7f. Clothing vs. setdressing and inspecting plugins (Studio)

- **Clothing/outfit** = `ARMO` (item) + `ARMA` (addon/model) records; craftable via a `COBJ` recipe at the **chem station** with the name of your choice. A clothing mashup without these records is an asset override, not a new craftable item.
- **Setdressing/settlement** = `STAT`/`MISC`/`FLST` + workshop COBJs; that is a separate workflow and is never modeled as clothing.

Making a clothing mashup craftable as a separate mod:

```sh
modsmith --json studio build --dir ~/Projects/modsmith-studio/MijnOutfit \
    --set "Mijn Outfit" --install-mod "Mijn Outfit" --profile fallout4 \
    --craft-name "Mijn Outfit" --craft-component 001223C7:4 \
    --first-person-nif "/path/clothing/1stPersonFemaleBody.nif"
modsmith --json deploy --profile fallout4
modsmith --json plugins sync --profile fallout4
```

Standalone plugin generation (without Studio build):

```sh
modsmith --json studio plugin-clothing --out MijnOutfit.esl \
    --name "Mijn Outfit" --model "Armor/MyOutfit/outfit.nif" \
    --first-person-model "Armor/MyOutfit/outfit_1st.nif" \
    --value 60 --weight 1.5 --component 001223C7:4
```

- `ARMO` gets `FULL="<name>"`, `ARMA` points to the NIF under `Data\Meshes` (`MOD2`/`MOD3`) and optionally first-person (`MOD4`/`MOD5`); the `COBJ` recipe uses `BNAM=00102158` (`WorkbenchChemlab`, chem station) and creates the newly created `ARMO` item. `.esl` writes a light master (own FormIDs `01000800+`), `.esp` a regular plugin; the master is only `Fallout4.esm`.
- Recipe ingredients are hex FormIDs with a count, for example `--component 001223C7:4` (4× cloth); the default is 4× cloth.
- For inspection, call:

```sh
modsmith --json studio plugin-records --file Data/SomeMod.esp --sig ARMO --limit 3
modsmith --json studio plugin-records --file Data/SomeMod.esp --sig COBJ --limit 3
modsmith --json studio plugin-info --file Data/MijnOutfit.esl
```

## 7g. Inspecting plugins and carrier ESL (Studio)

```sh
modsmith --json studio plugin-info --file Data/SomeMod.esp
modsmith --json studio plugin-carrier --out MyMod.esl --author "ModSmith"
modsmith --json studio build ... --install-mod "My Mod" --carrier-esl MyMod
```

- `plugin-info` shows master/light flags, masters, and record counts per signature (read-only).
- `plugin-carrier` writes a minimal Fallout 4 light-master ESL without records (e.g. for a plugin slot or BA2 carrier); `--carrier-esl <name>` includes `Data/<name>.esl` in a generated mod. For clothing with records, use `studio plugin-clothing` or `studio build --craft-name` (see 7f); do not combine those with the same filename as `--carrier-esl`.
- New clothing records (`ARMA`/`ARMO`/`COBJ` + recipe category `KYWD`) are generated by `plugin-clothing`/`--craft-name`; setdressing (`STAT`/`MISC`/workshop COBJ) has no generator yet.

## 7h. Batch build (all outfits at once) and managing presets

Mass build of all (or selected) slider sets with one preset, like BodySlide's Batch Build:

```sh
modsmith --json studio batch --dir <BodySlide-dir> --preset "CBBE Curvy" \
    --out-dir <output-dir> [--install-mod "Batch Outfits" --profile fallout4] \
    [--set "CBBE Body"] [--exclude "CBBE Body Physics"] [--filter "Automatron"] \
    [--on-conflict first|skip|last|error] [--allow-partial] \
    [--first-person-nif <1stPersonSource.nif>] [--first-person-raw]

modsmith --json studio build --dir <BodySlide-dir> --set "CBBE Body" \
    --preset "CBBE Curvy" --preset-file /path/mod/SliderPresets/Essie.xml --out body.nif
```

- `studio batch` (alias `build-all`) builds each selected set to `<OutputPath>/<OutputFile>.nif` (+ `.tri`, and `_1`/`_0` with GenWeights) with a Data-relative layout (`Meshes/...`) under `--out-dir`; `--install-mod` packages the files as a store mod in category `OUTFITS & APPEARANCE` and `--profile` enables it. The mod is placed at the end of the profile order so that it is loaded and deployed last within `OUTFITS & APPEARANCE` (new or rebuilt outfits thus win over older outfit and body mods in that category). It builds NIF/TRI assets (replacements/outfits), not per-item craftable plugin records; use `studio build --craft-name` for those. **Complete builds are enforced when installing/enabling a mod:** `--install-mod`/`--profile` with `--filter`, `--set` or `--exclude` that leaves any set out is rejected before building (`incomplete batch build would skip N of M slider set(s)`), so outfits cannot silently be omitted; use `--allow-partial` only for deliberate debugging subsets. A report also exposes `available`, `selected` and `excluded` counts.
- **First-person per set in batch**: pass `--first-person-nif <source.nif>` (e.g. `1stPersonFemaleBody.nif` from the body mod). For each built set, the same source is morphed with the preset/values of *that* set (via the same kNN delta method as `studio build`) and placed as `<OutputFile>_1st.nif` next to the main NIF; the file is included in the mod zip and appears per set in `report.items[].first_person` (`morphed`, `max_displacement`, `warnings`). `--first-person-raw` copies the source unchanged. Without `--first-person-nif`, no first-person files are built.
- **Same outfit target (`OutputPath`+`OutputFile`)**: sets are grouped after case-insensitive normalization. By default (`--on-conflict first`), the alphabetically first set is built as winner for every conflicting output so no output is left out; losers are reported in `report.conflicts`/`report.items`. `last` picks the alphabetically last set, `skip` skips every set in the conflict group (opt-in only), `error` aborts before building. Separate mods with the same outfit remain separate mods; on deploy, the later mod wins according to category/load order.
- **Presets from mods / deviating sliders**: presets match by slider name (case-insensitive); values are 0..100 with `size="big"`/`"small"`. A preset with a different `set` name is applied to matching sliders with a warning; slider names missing from the set are ignored and listed in `warnings` (nothing silent). Load additional preset files directly with `--preset-file <xml>` (repeatable) or import them into the BodySlide folder with `studio preset-import --dir <path> --file <xml> [--yes]`; existing `SliderPresets/*.xml` are always loaded.
- **Save preset**: `studio preset-save --dir <path> --name "Essie" [--set "CBBE Body"] [--base-preset "CBBE Curvy"] [--defaults] [--value Breasts=80 ...] [--small-value ...] [--yes]` writes `SliderPresets/Essie.xml`. In `studio-gui`, **S** in Sliders mode saves the current big/small values under `--preset-save-name <name>` (default `SavedPreset`). Import an old preset file (such as `Essie` from a previous install) with `preset-import`.

## 7i. Studio GUI: File menu, projects, and Outfit Edit mode

The GUI now has a top bar with **File** (click or shortcut):
- `Open... (Ctrl+O)` — path prompt for a BodySlide folder, optionally `path::set-name`; sets are loaded and the current slider values are adopted where possible.
- `Save Project (Ctrl+S)` — writes the edited base NIF back to the project (`<name>.nif`, with `.nif.modsmith.bak` backup) and clears the dirty marker (`*` in the title).
- `Save Project As... (Ctrl+Shift+S)` — copies the project folder to an empty/new folder, writes the edits there, and switches to the copy.
- `Build Mod... (Ctrl+B)` — opens a build dialog: mod name, optional craft item name (empty = asset mod only), optional first-person NIF path (morphed with the current preset), optional profile to enable the mod in immediately (**←/→** cycles through `<none>` + available profiles, as a dropdown), and `Bundle textures` on/off (uses `--texture-dir`/`--texture-ba2` + project folders). The mod is placed in the store as a zip (category `OUTFITS & APPEARANCE`), including NIF/TRI, first-person NIF, textures, and — if a craft name is filled in — an ESL/ESP with ARMO/ARMA/COBJ recipe at the chem station. `↑`/`↓` selects a field, typing edits, `Enter` moves to the next field / toggles / builds, `Esc` cancels.
- `Batch Build... (Ctrl+Shift+B or the **BATCH BUILD...** button at the bottom right in Sliders mode)` — opens a dialog to build all (or name-filtered) BodySlide sets in the current project folder at once via `batch::batch_build_with_progress` (Data-relative layout `Meshes/...`). The build runs in the background: the dialog remains responsive, shows a live progress bar with percentage, the current set number/set name and the counters `built/skipped/failed`, and then reports `packaging and adding mod to store...` while zipping/installing; on success the window closes and the summary appears in the status line. **Important:** if you leave the preset field empty, Batch Build uses the **current slider values from Studio** (so after adjusting the body, build all outfits directly with those values); type `-` for raw slider defaults or type the name of a loaded preset. Fields: **Preset / values** (empty = current Studio slider values, `-` = slider defaults, or a preset name from `--preset-file`/Load Preset), **Set name filter** (substring, empty = all sets; **not allowed when a Mod name is filled in**, because filtering would skip outfits), **Mod name** (store mod; empty = do not package), **Output dir** (optional separate output), **First-person source NIF** (optional; per set morphed to `<OutputFile>_1st.nif`), **First-person copy raw** (Enter/Space or ←/→ toggles; unlike morphing), **Profile to enable** (optional; requires a mod name; FO4/CP2077; **←/→** cycles through `<none>` + profiles), and **Conflict policy** (default `first`, cycles `first`/`skip`/`last`/`error` with Enter or ←/→; `first` builds one winner per conflicting output and picks `CBBE Body` in CBBE body conflicts). `↑`/`↓` selects a field, typing edits, `Enter` moves to the next field / toggles / cycles the policy / starts **BUILD BATCH**, `Esc` cancels (during a running build, fields, `Esc`, X, and the buttons are ignored). On success the files (NIF/TRI/GenWeights variants) are zipped as a store mod in category `OUTFITS & APPEARANCE` and optionally enabled in the profile; that enable places the mod at the end of the profile order, so as **last within `OUTFITS & APPEARANCE`** (wins over earlier outfit mods). The status line reports `batch built X/Y set(s) ... installed mod ... enabled last in OUTFITS & APPEARANCE of '<profile>'`. With 0 built sets (e.g. all sets skipped by conflict policy `skip`), the dialog stays open with an explanation; then choose `first`/`last` or a filter. `--open-batch` opens the dialog directly (screenshots/agents).
- `Export NIF... (Ctrl+E)` — exports the current morphed/edited outfit as a NIF (without mannequin); handy for separate preview or your own build.
- `Save Preset` / `Save Preset As...` — saves the current slider values to `SliderPresets/<name>.xml`; `S` in Sliders mode remains the quick preset save.
- `Quit` — exits (also `Esc`/`Q`).
The path prompt works with typing, `Backspace`, `Enter` (OK), and `Esc` (cancel).

**Modes** (Tab switches: Sliders → **Edit** → Weights → Sliders). The active mode is shown on the left in the sidebar (`SLIDER MODE 1/67`, `EDIT ...`, `WEIGHTS ...`), while the outfit name is centered above the 3D viewport:
- **Standard workflow (body → adjust → batch build → preset → exit)**: start via the starter or choose **LOAD BODY / SET...** at the top. That dialog shows the BodySlide sets from the project folder with **body sets at the top** (`CBBE Body`, `CBBE Body Physics`, `CBBE Body Reduced`, `CBBE NeverNude`, ...) and the outfits below; type to filter, `↑`/`↓` selects, `Enter`/**Load** loads. Then adjust the body sliders, click **BATCH BUILD...** at the bottom right (builds all outfits with the current slider values), press `S` to save the preset, and exit with `Esc`. Open individual outfits only if you want to edit them separately.
- **Slider MODE / Sliders** is the BodySlide part: slider list + 3D preview; drag a track or use `←`/`→` to morph the selected slider, `P` next preset, `L` or click the **PRESET** bar to choose a preset, `R` reset, `S` save preset.
- **Edit** is the Outfit-Studio-like work mode. The left panel list shows the shapes of the set; click or `↑`/`↓` selects the active shape.
- Tools can be chosen with the two rows of buttons above the shape list (**SELECT / MOVE / INFLATE / DEFLATE / SMOOTH / LASSO** and **BRUSH / FLATTEN / PINCH / DELETE / CONFORM**) or with the keys: `1` **Select** (left drag = rectangle selection; cyan outline overlay without face tint, so texture and clipping remain visible), `2` **Move** (1:1 with the cursor in the screen plane), `3` **Inflate** / `4` **Deflate** (along the normals; dominant drag axis up/right = tool direction, factor 1.0 = about one model pixel per mouse pixel), `5` **Smooth** (click applies a gentle Laplacian pass, factor 0.25), `6` **Lasso** (drag a closed loop around vertices; the yellow loop and the resulting selection area are shown immediately), `7` **Brush** (`BRU`; drag a brush circle over the shape to select vertices within the radius; the circle follows the cursor; with `[`/`]` you adjust the radius in steps of 5 px, as in Weights), `8` **Flatten** (click: pulls the selection toward the average plane of the selection, factor 0.5), and `9` **Pinch** (click: pulls the selection tangentially toward the center, factor 0.25, without folding thin cloth inward). Flatten/Pinch are repeatable and undoable. For box, lasso, and brush selection: **Shift** = add to the existing selection, **Ctrl** = remove (brush: Shift or Ctrl = subtract). `+`/`=` and `-`/`_` nudge the selection by exactly **one screen pixel** per press (scaled with zoom/radius; repeatable, with undo). `A` = select all, `C` = clear selection. **DEL** (or `Delete`/`Backspace`) removes the selected vertices from the active shape: triangles on them disappear, OSD slider diffs are remapped to the remaining vertices, and on Save Project the same vertex delete is applied to the NIF via nifly (preserving skinning/partitions). This is not undoable; the undo stack is cleared, the change gets `*`, and the weight editor must be reloaded after saving/reopening. **CONF** (or File → Conform to Mannequin Body) aligns the outfit slider data to the loaded mannequin body: missing body sliders are added via conforming as a new `<set>_conform.osd` and the OSP is updated; then the project reloads. While dragging, the status line shows how many vertices are being edited. From front view, inflate along the normals is mainly depth; rotate right to see the silhouette.
- `Z`/`Y` are undo/redo of edits; right drag rotates the camera, middle mouse button pans, `F` resets to front view, `B` toggles the mannequin. In Edit mode, the **plain mouse wheel nudges** the selection (up = outward, down = inward; pixels per click configurable) and **Alt + mouse wheel zooms** the camera.
- Edits are stored as base offsets on the shapes, so sliders/presets and conforming keep working; in Edit mode zaps are temporarily disabled so vertex indices remain stable. Saving is done via File → Save Project (or Ctrl+S); exporting via Export NIF.
- Start options for agents/smoke tests: `--start-mode sliders|weights|edit` and `--start-tool select|move|inflate|deflate|smooth|lasso|brush|flatten|pinch`.
- **Collapse/pin sidebar**: the Studio sidebar (sliders/weights/edit) also has a **P** button at the top right. By default it is pinned open; click P to unpin it, after which it collapses to a narrow edge strip and slides open on hover at the left edge (the viewport then uses the full width). F1 lists the shortcut/explanation.
- **Controls / Help (F1)**: the footer hint is short (`F1: HELP  TAB: MODE  ESC: QUIT`). **F1** or `File → Controls / Help... (F1)` opens a wide, readable popup with a large **header** (H1: `Controls / Help`), separate section headings (GENERAL, SLIDERS MODE, EDIT MODE, ...), and regular, legible body text that wraps to the window width instead of being truncated. All controls per mode (Sliders/Edit/Weights), the current (possibly customized) keys from Settings, and mouse behavior are listed in it; `Esc`/`F1` closes, `↑`/`↓`/`PgUp`/`PgDn` or the wheel scrolls on small windows. The footer otherwise only shows temporary status messages, truncated to the window width.
- **Nexus API key & usage counter**: `File → Settings...` has the row **Nexus API key** at the bottom. Press it (`Enter`) for a masked input prompt; `Enter` saves the key to `<config>/nexus_api_key` (chmod 0600) and validates it immediately with Nexus (name/Premium are reported). Empty `Enter` removes the stored key. The key never appears in logs/JSON/settings. Only in the **Mods** tab is the Nexus API usage shown at the bottom right: `Nexus API: hourly remaining/limit  daily remaining/limit` (or `not connected` / `key set (no usage yet)`); on narrow windows (<720px) the counter moves to its own line above the status line. The core reads the `X-RL-Hourly-*`/`X-RL-Daily-*` response headers from every Nexus call and stores them in `<config>/nexus_usage.json`; `F5` in Mods refreshes the counter from that file.
- **Dialog windows on laptop resolutions**: all modal windows (File menu dialogs, Collections/Downloads, FOMOD, Load Preset, Import Clothing, Nexus, Prompt, Settings, Controls/Help, confirmations) use a **1.18× larger dialog font** (body text ≈ 14 px instead of ≈ 12 px) with larger titles and buttons. Dialog dimensions are clamped to the window size (`clamp`/`min(window - 12)`), long titles/hints/values are dynamically truncated to the available width and lists scroll; layout and buttons remain within the window on narrow windows (e.g. 798 px wide or 1024×600). On startup the GUI automatically chooses a window size that fits the primary monitor (max. 1280×800, 86% of the monitor size, minimum 640×480); `--window-size 1024x600` (or `WxH`) forces a logical starting size.
- **Settings**: `File → Settings...` opens a settings panel (↑/↓ selects row, Enter = record keyboard binding or toggle boolean, ←/→ = adjust value, Esc = close/save). At the bottom are **Fallout 4 install path**, **Fallout 4 Proton/Wine prefix path**, **Fallout 4 launch command** (Enter opens a path/command prompt; empty Enter clears to auto-detection; see 7n) and **Games: add/manage installed games** (Enter opens the Games manager). All action keys are rebindable (mannequin, camera reset, variant, undo/redo, preset save/next/reset, select/move/inflate/deflate/smooth, select-all/clear, nudge +/-) plus sensitivities: wheel nudge pixels per click, camera rotation speed, smooth strength, inflate/deflate drag scale, and **Confirm before quitting** (default `on`). If it is on, `Esc`, `Q`, `Ctrl+Q`, File → Quit, and closing the window first ask for confirmation (`Enter`/`Y` = stop, `Esc`/`N` = cancel; with unsaved mesh edits a clear warning is shown). If you set it to `off` in Settings, everything closes immediately as before. Settings are stored in `$XDG_CONFIG_HOME/modsmith/studio-gui.json` (or `~/.config/modsmith/studio-gui.json`), overridable with `--settings <file>`; the Tab mode order remains fixed (Sliders → Edit → Weights).
## 7j. Mods & Profiles workspace in the GUI

At the top of the GUI there are tabs for **Mods** (default on open), **Studio**, **Materials** (material swap; `--start-workspace materials`), **Records** (xEdit-style records/conflicts; see 7t) and **MenuMaker** (custom workshop menus; `--start-workspace menu`, see 7u). `Tab` switches from Mods to Studio; `--start-workspace studio` opens Studio directly. **For a Cyberpunk 2077 or Starfield profile, Studio, Materials, Records and MenuMaker are hidden**: those tools work on Fallout 4 NIF/plugin formats, not on the CP2077 engine. Only the **Mods** tab then remains visible; `Tab`, `Ctrl+2`, `Ctrl+M`, the Materials button and File menu actions for Studio give a clear message instead of switching to Studio. **Starfield profiles are deliberately limited to mod management and collections in the GUI:** the File menu then contains only Controls/Settings/Quit (the standalone Game INI Editor menu entry is hidden/blocked for Starfield), and the FO4-only **Merge assets...** mod context-menu entry is hidden for non-FO4 profiles; Collections and mod/profile actions remain available. For a Fallout 4 profile (or with no profile selected), all tabs remain visible. Also with `--new-empty` the GUI starts in **Mods** by default; the empty mannequin (with game/body preset) is ready as soon as you go to Studio. Only explicit Studio actions (`--start-workspace studio`, `--open-import`, `--open-preset`, File → New or Ctrl+I/N in Mods) switch to Studio.
- **Studio header**: the active mode appears on the left in the sidebar (`SLIDER MODE`, `EDIT`, `WEIGHTS`, `STATIC OUTFIT`, `EMPTY OUTFIT`); the outfit name is centered above the 3D viewport (with `*` for unsaved mesh edits). The sidebar texts remain within the column and the PRESET bar shows the active preset and `P next / L load`.
- **Dialog windows close with X**: every modal window (Prompt, Settings, Controls/Help, Build Mod, Batch Build, Convert to Body, Import Clothing, FOMOD, Load Preset, Nexus Download, Collections, Collection Tools, Archive layout, Games, confirmations and Quit confirmation) has a red **X** button at the top right. Clicking it closes or cancels the window exactly like `Esc` (on a confirmation: cancel; on Collection Tools during confirmation: abort confirmation). Shared windows (Prompt/Settings/Controls/Games) are now also drawn above the Mods and Materials tabs.
- **Manage and add games**: `File → Settings → Games: add/manage installed games` or right-click a profile → **Manage games...** opens the modal **Games & managed libraries** dialog. It shows Fallout 4, Cyberpunk 2077 and Starfield with a `[x]` managed flag, the detected/configured install path and source. `↑`/`↓` or click selects a game; `Enter`/`Space` or **Toggle managed** toggles it on/off; `P`/click **Set path...** opens a prompt to add an installation folder (or `Data` folder) and automatically turns managed on; empty Enter or **Clear path**/`Backspace` clears the manual path (back to auto-detection). `Esc`/**Close**/X closes. By default every game is managed (`true`, existing auto-detection behaviour); a disabled game is not auto-detected and **Deploy** refuses it without an explicit `--game-path` (profiles are preserved). Manual paths for CP2077/Starfield are stored in `game_paths.json` under `games.<id>.install_dir`/`prefix_dir`, FO4 uses the existing `fo4_game_path`/`fo4_prefix_path` (plus `games.fo4.managed`). Starfield profiles can be deployed/purged, have their plugins synced (`Play` does this automatically), and be launched via Steam (`play`); Starfield plugin sync writes `AppData/Local/Starfield/Plugins.txt` inside the configured/detected Proton prefix. Headless: `games add`, `games enable`, `games disable` and `config show`.
- **Categories from Nexus metadata**: collection mods adopt `details.category` on installation. For **Fallout 4** (e.g. `Bug Fixes`, `Utilities`, `Gameplay`, `Models and Textures`, `Armour`, `Player Settlement`), that Nexus category is stored as `nexus_category` and mapped to the Fallout load order category if the mod does not yet have its own category; unknown categories fall back to `UNCATEGORIZED`. For **Cyberpunk 2077** we instead use the **Nexus categories themselves** (e.g. `User Interface`, `Characters`, `Appearance`, `Modders Resources`, `Visuals and Graphics`) as `category` and `nexus_category`; those labels are shown unchanged and do not affect the CP2077 load order (the profile order remains authoritative). Existing mods have been migrated (`state/mod_categories_v3`); `mods add --game <fo4|cp2077|starfield>` can specify the game explicitly.
- **Right-click menu on a mod** (MO2 style): right-clicking a mod row opens a context menu with the mod name, **Rename mod...** (edit the recognisable title in the mod list; `Enter` saves, `Esc` cancels; only metadata changes, mod ID/order/deploy remain the same), **Enable/Disable mod**, **Set category... >** (submenu `UNCATEGORIZED` + 12 categories + custom categories, active one marked with `*`), **Move earlier/later in load order** (within the same category; swaps the enable order in the profile), **Configure FOMOD...**, **Update from Nexus** and **Reinstall (full reinstall)** (only for mods with a Nexus ID; Update checks the latest MAIN file, downloads it with live progress and replaces the store mod while keeping the mod ID/name/category/profile and FOMOD choices when possible; Reinstall asks for confirmation and re-extracts the installed Nexus archive from scratch, using the cached source archive when its SHA-256 matches or redownloading the installed file ID; for a mod with a parsed FOMOD config the confirmation offers **Enter/K = keep old FOMOD choices** or **R = re-run the FOMOD installer**, where re-run reinstalls with defaults and opens the FOMOD dialog so options can be chosen before Deploy; both require Nexus API access for downloads and need Deploy + Sync Plugins afterwards), **Check Nexus update** (only for mods with a Nexus ID; requires a Nexus API key; compares the installed file and version with the newest MAIN file from the Nexus file list and reports up-to-date or new file/version in the status line; another MAIN variant with the same version, such as ESL alongside ESP, does not count as an update), **Open Nexus page** (opens `https://www.nexusmods.com/<game>/mods/<id>` in the browser via `xdg-open`, also without an API key) and **Remove mod from store...** (confirmation modal; only allowed if the mod is not enabled in any profile and has no deployed files in a manifest — disable first and deploy/purge) and **Merge assets...** (opens the asset-merge dialog; see 7t). At the bottom of the category submenu is **`+ New category...`**: type a name and press `Enter`; the category is saved in `state/mod_categories_custom.json`, then appears in the submenu and in the category view, and the selected mod is assigned to it immediately. The same actions are available headless via `modsmith --json mods add-category "<name>"`, `modsmith --json mods categories`, `modsmith --json mods categorize <id> "<name>"` and `modsmith --json mods rename <id> "<new title>"`. Custom categories appear in the category view and deploy order after the fixed categories (after `OVERWRITE`, rank 13). A click outside the menu or `Esc` closes it; changes are saved immediately and the list refreshes. Clicks on category headers are ignored; left-clicking the mod name/row **selects** only (highlight + accent bar), while a click on the **[x] checkbox** toggles the mod on/off.
- **Change FOMOD options later**: `Configure FOMOD...` in the right-click menu (or `--open-fomod <mod-id>`) opens, for mods with a parsed FOMOD config (`fomod.config`), a step-by-step **FOMOD Installer** wizard similar to MO2/Vortex: `STEP X of Y | <step name>`, group headers with the selection type (`Choose one`, `Choose any`, `Choose at least one`, `Required`) and selected count, radio/checkbox markers, and a right-hand **Option Details** panel showing the focused option's name, group/type, default tag, installed-entry count, the option's **FOMOD image** (`<image path="...">`, JPG/PNG/BMP/GIF loaded from the extracted `fomod/` tree and scaled to fit) and wrapped description (HTML tags/line breaks are cleaned up; the mouse wheel scrolls a long description). On opening, `ModuleConfig.xml` is re-read from `raw/` so images also appear for mods installed before image support. `↑`/`↓` selects an option, `Space` or click toggles (SelectExactlyOne picks one, SelectAny freely, SelectAtLeastOne keeps at least one on, SelectAll is fixed), `←`/`→` or `PageUp`/`PageDown` or the **Back**/**Next** buttons switch steps, wheel over the list scrolls it. Steps hidden by the FOMOD's flag conditions (for example the Basic language step when Light sorting is selected) are hidden automatically and the wizard updates as you change options. `Enter` or **Apply** calls `Store::configure_fomod` with the chosen options and rebuilds the mod files (reports fallback defaults if the core had to fall back); the GUI then automatically deploys the selected profile and syncs plugins so the new/removed files take effect. `Esc`/**Cancel** closes without changes; errors remain visible in the dialog. The `mods configure` CLI remains equivalent. The Mods search box has a clickable **`[x]`** clear button when a filter is active.
- **Game ownership of mods**: every mod now has an explicit `game` in `meta.json` (`fo4`/`cp2077`/`starfield`). On `Add Mod...` a new mod gets the game of the selected profile; `profiles enable`/`enable_mod` fills in the game if it is still empty and **refuses** a mod in a profile of another game; Nexus imports adopt the Nexus game. Existing records are migrated once via profile membership/Nexus (and for loose old files via a legacy fallback). The Mods list filters exclusively on `record.game == profile.game`; so the `cyberpunk2077` profile shows no Fallout mods and an empty list reports `no mods for game '<game>' in the store`.
- **Top menu bar & Tools menu**: the workspace menu bar stays compact with `File`, `Mods`, `Studio` and `Tools`. The former `Materials`, `Records`, `MenuMaker` and `Settlements` tabs, plus **Item Sorter...** and **MenuRepair...** for Fallout 4, now live in the **Tools** dropdown (Tools is shown when at least one entry is available; the current tool is highlighted, the menu closes on outside click/Esc and fits at 640x480 and larger). The **More...** Mods menu now only holds profile/mod management actions (Purge, New Profile, View, Collections, Nexus, Export, Import); tool actions live under **Tools**. All GUI text is globally clamped to a **12 px minimum** (menu labels ≈14 px, headers ≥12 px), so dialogs and menus remain readable on Steam Deck and other low-resolution displays.
- **Button row**: the Mods toolbar keeps one compact row of primary buttons (`Refresh`, `Deploy`, `Sync Plugins`, `Add Mod...`, `More...`) at any supported window size (including 1024x600 and 640x480). Secondary actions live in the **More...** dropdown: `Purge`, `New Profile...`, `View: Load Order/Category`, `Collections...`, `Nexus...`, `Export...` and `Import...`. Tools (`Materials`, `Records`, `MenuMaker`, `Settlements`, `Item Sorter...` and `MenuRepair...` for FO4) live in the top-bar **Tools** dropdown. Menu labels render at ≈14 px and headers at ≥12 px (minimum 12 px rule), rows are 30 px high; the menu stays inside the window, closes on outside click/Esc, shows a warning dot when collections have warnings, and disables unavailable tools. Short labels are used on narrow buttons.
- **Search/filter fields & exits (usability):** every search/filter box (Mods, Records, MenuMaker, Materials picker/dialog, Nexus, Collections, Import/Preset/Set pickers, INI editor, Asset Merge) has a clickable **[x]** clear button when text is present; clearing resets the list. `Esc` clears applied filters before leaving the current view. The Materials target picker has a **BACK** button and the swap dialog a **CLOSE** button; both exit without applying and return to the workspace you came from. The **File** menu only opens in Mods and Studio, so other workspaces no longer keep an invisible File menu that steals clicks; Records/MenuMaker/Materials/Settlements keys work normally.
- **Mouse-friendly confirmations/dialogs:** confirmation panels (Mods purge/remove/delete/reinstall/profile import-export, quit, MenuMaker delete, Collections delete, Records cleaned-NAVM warning, INI delete/restore/preset) now show clickable **CANCEL** and **CONFIRM** buttons in addition to `Enter/Y` and `Esc/N`. **Settings**, **Build Mod** and **Convert to Body** accept mouse clicks: click a row to select it; click again (or the action row `BUILD`/`CONVERT`/`CANCEL`) to act; text rows remain editable by typing once selected. In Materials, clicking the currently assigned material again removes that slot assignment. Workspace titles are positioned for narrow (640 px) windows.

### Native Item Sorter (Fallout 4)

`Tools → Item Sorter...` opens the Item Sorter dialog for the selected Fallout 4 profile.

**Own FallUI configuration (FIS no longer required):** the native Item Sorter writes FIS2-style `[Tag]` names into item records (`ModSmith_ItemSorter.esp`) and also generates its own FallUI configuration inside the `ModSmith Item Sorter` mod:
- `Data/Interface/ItemSorter/ModSmith Item Sorter.xml` — own TagConfiguration listing all supported tag keywords with FallUI Icon Library mappings;
- `Data/Interface/ItemSorter/ModSmith/ModSmith Categories.xml` — own tag groups and Pipboy/container tabs (Weapons, Apparel, Aid, Misc/Junk, Ammo with subcategories such as Pistols, Rifles, Melee, Explosives, Armors, Power Armor, Medicine, Drugs, Food, Drinks, Holotapes, Keys, Notes, Ammo types, Resources, Scrap) plus an «All» group; subcategory names use FallUI guillemets and the config includes its translation file and MCM binding.
On install (non-dry-run) ModSmith writes `sItemSorterTagConfig=ModSmith Item Sorter.xml` into `Data/MCM/Settings/FallUI.ini` (with a timestamped backup) so FallUI Inventory uses the ModSmith tag config. FIS - The NEW FallUI Item Sorter is then not needed; it may stay installed but is unused. Only **FallUI - Inventory** and **FallUI - Icon Library** are required for the item list, icons and subcategory display. Pass `--keep-fis` to keep an existing FIS config instead of generating/selecting the own config.
- In-game MCM checklist: **FallUI - Inventory → Lists → Item sorter** = `ModSmith Item Sorter.xml`; **FallUI - Inventory → Itemlist** subcategories enabled (`bSubcategoriesEnabled=1`); `bIconsEnabled=1`. In `FallUI.ini`, `sItemSorterTagConfig` can also be checked there.
- Load order: keep `ModSmith_ItemSorter.esp` late in **PATCHES**, after all item mods. The sorter captures the winning records at build time, so after changing the load order rebuild the sorter and run **Deploy + Sync Plugins**.

Dialog and CLI behaviour:

- **Run / Enter** builds `ModSmith_ItemSorter.esp` as the `PATCHES` mod `ModSmith Item Sorter`, enables it last (when Enable is on), and auto-runs Deploy + Sync Plugins. `Dry run` analyzes and validates the plugin in a temporary directory without installing, deploying or changing the profile.
- **Add keyword rule... / A** asks for `RECORDS | WORDS | TAG`, for example `WEAP | katana, wakizashi | Sword`. Words match case-insensitively against EDID, display name and resolved keywords; rules are saved to `<store>/state/itemsort_rules.json` and run before the built-in heuristics. `D` toggles dry run, `E` toggles enable-last, `PageUp/PageDown` scroll the report.
- The sorter scans the active load order (last provider wins), strips existing `[Tag]` prefixes, prefixes `FULL` with a FIS2 tag for `ALCH`, `AMMO`, `ARMO`, `BOOK`, `KEYM`, `MISC`, `NOTE` and `WEAP`, and removes `INRD` from tagged weapons/armor. Plugins are validated with ModSmith's plugin inspector before installation.
- Localized plugins (`Fallout4.esm`, DLC, localized CC/mod plugins) store `FULL` as a 4-byte string-table id instead of a literal name. ModSmith resolves those ids from the plugin's `<Plugin>_en.STRINGS` table (loose `Data/Strings` first, then the game BA2 archives) before writing `[Tag] Name`; it never copies raw string-table ids into names. Rebuilding updates the existing `ModSmith Item Sorter` store mod in place (same mod ID/load-order position) rather than creating duplicates. Currently English (`_en`) string tables are resolved; non-English installs should not use the sorter until language selection is added.
- CLI equivalent: `modsmith itemsort build --profile fallout4 --dry-run` or without `--dry-run` (optionally `--rules <file>`, `--install-mod [NAME]`, `--enable`); `modsmith itemsort tags` lists supported FIS2 tags. Rules JSON supports `record_types`, `edid_contains`, `name_contains`, `keywords_any`, `any_contains` and `tag`.
- MVP limitations: INNR records/subrecords are not rewritten (INRD is removed instead); heuristics are approximate; winning records from light (ESL) plugins are skipped and reported. No automatic in-game test.
- **Search (Ctrl+F)**: press `Ctrl+F` in the Mods tab (or click the search field above the buttons) to search mods. Typing filters live on name, mod ID, load order category, Nexus category and Nexus filename; multiple words must all match (AND, case-insensitive). The title shows `(X match(es) of Y mod(s))` and the status line shows the number of matches; `↑`/`↓`/wheel scroll, `Enter` selects the first match and scrolls to it, `Backspace` deletes a character, `Esc` clears the search query and closes the search field. During search, categories stay expanded so all hits are visible; clicking the mod list releases the search field but keeps the filter active until `Esc`. `Ctrl+F` again focuses the search field again.
- **Drag-and-drop load order**: drag an enabled mod row up or down within the same category. **Auto-scroll:** if during dragging you enter the top strip of the window (above the list + 48 px) or the bottom ~56 px of the window, the mod list scrolls automatically (1 row per ~45 ms) until you move the cursor back into the list or reach the edge of the list. A green line shows whether it will go before or after the mod under the cursor; the ghost text shows `Drag '<name>' within <category>`. Only dropping on an enabled mod in the same category works; the order is saved immediately in the profile and the list refreshes (`moved '<mod>' before/after '<target>' in load order`). `Esc` or releasing outside the list cancels. Moving between categories remains via the right-click menu `Set category...` + `Move earlier/later`.
- **Nexus downloads (`Nexus...`)**: the `Nexus...` button in the Mods toolbar (or `--open-nexus`) opens the Nexus Download dialog. Paste an `nxm://...` link or a Nexus mod page URL (`https://www.nexusmods.com/fallout4/mods/<id>...`) or simply `domain:mod_id[:file_id]`. `Fetch`/`Tab` retrieves the mod's file list via the Nexus API (API key required; shows file ID, name, category and size); pick a file with `↑`/`↓` or click and press `Enter`/`Download`. With a direct `nxm://` link, `Enter`/`Download` downloads immediately. The task runs in the background; afterwards the archive is imported into the store, linked to the selected profile game and enabled in the selected profile (FOMOD defaults are reported; `nxm://.../collections/...` installs the collection). On a mod download ModSmith automatically retrieves the real Nexus mod category via GraphQL (`mod(gameId, modId)`), stores it as `nexus_category` and maps it via the category table to the load order category if the mod does not yet have an explicit category; the status line shows the category. If retrieval fails, the download is not aborted. For free Nexus accounts a valid `nxm://` link with key/expires/user_id is required; without credentials the Nexus API may refuse a download (Premium/API key or nxm link). Errors and progress appear in the dialog/status line; `Esc` closes the dialog while a running task finishes in the background. On Linux the desktop entry declares `MimeType=x-scheme-handler/nxm;` and `%u`; point `x-scheme-handler/nxm` at ModSmith with `xdg-mime default modsmith.desktop x-scheme-handler/nxm && update-desktop-database ~/.local/share/applications`. A clicked `nxm://` link launches ModSmith in the Mods workspace with the URL pre-filled and, when a matching selected/unique game profile and Nexus API key are available, starts the download immediately; otherwise the Nexus dialog explains what is missing.
- **Collections & Downloads...**: the `Collections...` button opens a modal dialog (or start directly with `--open-collections`). At the top is the installed collection of the selected profile (name, slug, revision, number of manifest mods, installation time and domain) from `state/collections/<profile>.json`. Below you can type a collection slug or Nexus URL (`https://www.nexusmods.com/.../collections/<slug>` or `nxm://...`); `Tab` toggles **Optional** and `Enter` or **Install** starts `collections::install_collection` with downloads (optionally included) in a background thread so the GUI stays responsive. The status line and the dialog report counts installed/reused/skipped/errors and any FOMOD defaults; afterwards mods and collection status are refreshed. While the installation runs, Mods actions (deploy/purge/toggle/Play) are blocked with a message; the window can still be closed (`Esc`) and the footer status shows the final result.
- **Check (dry-run)**: the **Check (dry-run)** button at the bottom left of the collection dialog inspects the entered collection via the Nexus API without downloading or installing anything (runs in the background; GUI stays responsive). The message shows name, slug, revision, number of mod files (required/optional) and how many would be processed with the current Optional toggle in the selected profile; afterwards you can choose **Install** directly. Errors/warnings appear in the dialog and status line.
- **Collection settings**: on installation the collection's **INI Tweaks** (`INI Tweaks/*.ini`, target file from the filename such as `... [Fallout4.ini]`) are automatically applied for Fallout 4 to the Proton prefix (`Documents/My Games/Fallout4`) with `.modsmith.bak` backups; the applied files/keys are in `ini_tweaks_applied` and are shown in the GUI message and collection status (`N INI tweak(s)`). Also adopted: FOMOD choices from the collection, mod phase order, Nexus categories, `dinput` deploy root and the plugin order + enabled/disabled flags (`Plugins.txt` sync).
  - **modRules (FO4)**: `before`/`after` rules are **hard load order constraints and take precedence over the category**: rules between different categories are also applied (rules first, then our category for free mods, then the existing order). The resolved edges are stored in `mod_order_edges` and used by deploy, `plugins sync`, `profiles order`, the GUI list and `collections rules`. `conflicts` produce a warning if both mods are present. **Warnings do not block the rest**: only rules that concern a mod that gave a real warning (uninstalled counterpart, conflict or cycle) are ignored for that mod, while all other rules and the normal load order are applied as usual; on a cycle only the rules of the mods in the cycle are removed and the rest is sorted. A category is purely administrative: an unknown Nexus category is set to `UNCATEGORIZED` and gives no warning. All messages are in `mod_rule_warnings`/`mod_rule_conflicts`; applied rules in `mod_rules_applied`. Reapply existing collections: `modsmith --json collections rules --profile <profile> [--dry-run]` (saves edges and warnings in the collection state).
  - **Starfield `loadOrder`**: Starfield collection manifests store their authored plugin order and enabled flags in the top-level `loadOrder` list (`id`/`name` = plugin filename, `enabled`); `plugins sync` uses those entries for managed plugins (unlisted deployed plugins keep category order and are appended), without the generic "stored but not applied" warning. Collection `modRules` (`before`/`after`/`conflicts`) and FOMOD `choices` work for Starfield profiles as well; references to mods missing from the profile/manifest produce non-fatal warnings.
  - **pluginRules (FO4)**: during `plugins sync` the LOOT-like `pluginRules` of the installed collection are applied to the managed plugins: per-plugin `after`/`req`/`requires`, `group` membership and `groups[].after` (transitively), with stable topological sorting. Here too per-plugin isolation applies: on a condition, `inc`/`incompatible` or cycle only the rules of the affected plugin(s) are ignored (with a message), while the remaining rules and the base/load order are applied; sync never fails on rules. `collectionConfig.excludePluginRules: true` skips the rules. Counts/warnings are in `PluginsSyncReport.plugin_rules_applied`/`plugin_rule_warnings` and are kept in the collection state. The top-level `plugins` list remains the base order and supplies enabled/disabled flags.
  - **Visual warnings**: the Collections dialog shows a prominent orange warnings panel (`! COLLECTION WARNINGS (N) - rules from involved mods ignored; remaining/load order applied`) with the first rules and adjusts the downloads list accordingly; the toolbar button `Collections` turns orange with `[!]` as long as collection warnings remain open. Warnings from `modRules` and `pluginRules` are kept in `state/collections/<profile>.json` (`mod_rule_warnings`, `mod_rule_conflicts`, `plugin_rule_warnings`) and are thus also visible after reopening the GUI.
  - **File-based load orders (CP2077)**: `loadOrder` and `fbLoadOrders` are converted on installation to `CollectionState.file_load_orders`. For Cyberpunk 2077, `cyberpunk2077-archive` (or a legacy `loadOrder`) is written on **Deploy** to `archive/pc/mod/modlist.txt`: enabled collection entries deployed in the profile come first in the given order (first wins), followed by all other deployed `.archive` files in ASCII order. An existing `modlist.txt` is backed up before the first write and restored on **Purge**; deploy manifest and JSON report (`generated_files`, `load_order_warnings`) show `create`/`update`/`write+backup`/`unchanged`/`restore_backup`. A `modlist.txt` supplied by a mod is not overwritten (warning). `cyberpunk2077-redmod` is applied as `V2077/modlist.txt`; other unsupported orders are kept but not applied (clear warning); `tools` are stored normalized as `collection_tool_defs`/`collection_tools` and only run explicitly (see below). Invalid or duplicate tool definitions go into `load_order_warnings`; all warnings are shown in the Collections warning panel and are available via `--json collections install`/`deploy`.
  - **Collection tools (explicit run)**: the `tools` array of a collection (`name`/`exe`/`args`/`cwd`/`env`/`shell`/`detach`/`onStart`) is parsed and stored in the collection state (alongside the raw manifest). Installation and deploy never start a tool automatically. `modsmith --json collections tools --profile <profile> [--game-path <path>]` shows the normalized definitions with resolved `resolved_exe`/`resolved_cwd`, runner (`native`/`shell`/`proton`) and whether the executable exists. `modsmith --json collections run-tool --profile <profile> "<name>" [--game-path <path>] [--prefix-path <prefix>] [--dry-run] [--yes] [--wait|--detach]` starts one tool; actually running requires explicit `--yes` (without `--yes` or with `--dry-run` nothing is started). Relative `exe`/`cwd` are resolved against the game install root; `env` is passed; `cwd` defaults to the executable's folder. Windows tools (`.exe`/`.com`/`.bat`/`.cmd`/`.hta`) run via Proton (`proton run <exe> ...`, batch files via `cmd.exe /c`, `.hta` via `mshta.exe`; Proton via `MODSMITH_PROTON` or automatic Steam detection; `STEAM_COMPAT_DATA_PATH` from `--prefix-path` or `compatdata/<appid>`); native tools run directly or via `sh -c` with `shell: true`. By default ModSmith waits for completion unless the tool has `detach: true` or `--detach` is given; `--wait` forces waiting. The report (`CollectionToolRunReport`) contains `runner`, `dry_run`, `launched`, `detached`, `pid`, `exit_code`, `success`, `display`, `output`; a non-zero exit code makes the CLI exit with code 1 and the tool output in the error message.
  - **GUI Collection Tools**: the Collections dialog has a fifth button **Tools...** (also `studio-gui ... --open-collection-tools` opens it directly). The modal Collection Tools dialog shows the tools of the selected profile; `↑`/`↓`, mouse wheel or click selects, **Run...**/`Enter` asks for confirmation (second `Enter`/click starts the external tool), `Esc` cancels confirmation or closes. Missing executables are refused; during a run the button shows `...` and closing/starting is blocked until the task is finished. `onStart: "hide"`/`"hide_recover"` hides the ModSmith window while the tool runs and restores/focuses it afterwards (ModSmith has no system tray; both restore after exit); `onStart: "close"` starts the tool detached and closes ModSmith afterwards. `detach`/waiting and error messages follow the same core runner as the CLI.
  - **CP2077 INI tweaks**: collection INI files (`INI Tweaks/... [rendering.ini].ini`) are applied for Cyberpunk 2077 to the configuration files in the game install (`engine/config/platform/pc/` takes precedence, then `engine/config/base/`, `r6/config/`, `bin/x64/`); existing files get a `.modsmith.bak` backup and missing targets appear as `ini_tweak_warnings` (installation continues). Portability import and MO2/Vortex import also reapply CP2077 tweaks.
  - **CP2077 REDmod order and deploy**: `fbLoadOrders` with id `cyberpunk2077-redmod` is stored and on **Deploy** written to `V2077/modlist.txt` (CRLF; deployed REDmods in collection order, other deployed `mods/<name>` folders in ASCII after them; disabled/missing entries skipped with warning). As soon as REDmod folders are deployed in `mods/`, `V2077/modlist.txt` is always generated (also without collection order, ASCII default). An existing `V2077/modlist.txt` is backed up and restored on **Purge**; a file supplied by a mod is not overwritten.
  - **REDmod compilation (Proton)**: if `tools/redmod/bin/redMod.exe` and `tools/redmod/metadata.json` are present, **Deploy** automatically runs `proton run redMod.exe deploy -reportProgress -root <game> -rttiSchemaPath=<metadata> -modlist=<V2077/modlist.txt>` after writing the files, with `STEAM_COMPAT_DATA_PATH=<...>/compatdata/1091500` (Proton script automatically from Steam libraries or `MODSMITH_PROTON`). The paths for `redMod.exe` are passed as Windows `Z:\...` paths. The result is in `OperationReport.redmod_deploy` (`attempted`, `success`, `tool_installed`, `runner`, `exit_code`, `output`, `warnings`); ModSmith also reads `tools/redmod/bin/REDmodLog.txt` into `output` and treats `[REDMod][Error]`/`failed`/invalid root as an error even if `redMod.exe` returns exit code 0. The GUI shows `REDmod deploy done` or the error, and **Play** does not start the game if the REDmod deploy fails. If the REDmod tool or Proton is missing, Deploy continues with a clear warning (the order is still in `V2077/modlist.txt`). On a pure reorder of the same REDmods, Deploy first deletes `r6/cache/modded` (redMod does not notice an order swap by itself; `generated_files` shows `reset`). **Purge** removes the `r6/cache/modded` generated by REDmod (action `remove`, or `would_remove` in dry-run).
  - **Starfield INI tweaks**: collection INI tweaks are applied for Starfield profiles to `Documents/My Games/Starfield` inside the configured/detected Proton prefix (`--prefix-path` or `games.starfield.prefix_dir`; existing files get `.modsmith.bak` backups). Portability import and MO2/Vortex import also reapply Starfield tweaks when a prefix is available.
- **Downloads**: the dialog shows all archives under `<data>/downloads` by default, or under the custom downloads folder from **File → Settings → Downloads folder** / `modsmith config set --downloads-dir <dir>` (size + relative path). Click a row to select it; **Import selected** imports the archive via the same flow as `Add Mod...` (FOMOD defaults are reported); **Delete selected...** asks for confirmation (`Enter`/`Y` = delete, `Esc`/`N` = cancel) and deletes only files inside the downloads folder (empty subfolders are cleaned up); **Refresh** reloads the list. Mouse wheel and `↑`/`↓` scroll the list; `Esc` closes the dialog.
- **Play button per profile**: each profile row has a green **Play** button on the right. Click it to, in one go: deploy the profile, for Fallout 4 sync `Plugins.txt`/`UserDownloadedContent.txt` (and for Starfield sync `AppData/Local/Starfield/Plugins.txt`), and then start the game via Steam (`steam -applaunch 377160` for FO4; `steam -applaunch 1091500 -modded` for CP2077 when REDmod tooling (`REDprelauncher.exe` + `tools/redmod/bin/redMod.exe`) is present or REDmods are deployed, otherwise `steam -applaunch 1091500`; `steam -applaunch 1716740` for Starfield; fallback `steam.sh` or `steam://run/1091500//-modded` / `steam://rungameid/...`). The same flow is available headless as `modsmith --json play --profile <profile> [--game-path <path>] [--prefix-path <prefix>] [--dry-run]`. The task runs in the background so the GUI does not freeze; the button shows `...` and the status line reports deploy/sync/start results. On a deploy conflict, REDmod error or sync error the game is not started and the error appears in the status line.
- **Delete profile**: right-click a profile in the list → **Delete profile...** (confirmation modal `Enter`/`Y`; refused as long as the profile has deployed files — purge first).
- **Left**: the profiles from the store (`profiles` list, with game and number of mods). Click a profile to select it. The last chosen profile is saved in `studio-gui.json` (`last_profile`) and automatically selected on next start; if there is no history yet, it picks the profile with the most mods (or otherwise the first). The sidebar is **pinned** open by default; click the **P button** at the top right of the sidebar to unpin it. When unpinned, the sidebar collapses into a narrow strip on the left after use; move the mouse to the left edge to make it appear again (hover-peek). The mod list then shifts along so you can work focused.
- **Top right**: buttons `Refresh`, `Deploy`, `Purge`, `Sync Plugins`, `Add Mod...`, `New Profile...`, `View: Load Order/Category`, `Collections...`, `Nexus...`, `Materials...`.
  - `Add Mod...` opens a path prompt for a `.zip`/`.7z`/`.rar` archive; the core imports it into the store (FOMOD pitfalls are handled automatically with defaults and reported). Afterwards the mod appears in the list.
  - `New Profile...` asks for `<name> [game]` (game defaults to `fo4`) and creates the profile; the new profile is selected immediately.
  - `Deploy` runs `deploy::deploy` without force (conflicts report as an error in the status line; nothing is overwritten).
  - `Purge` first asks for confirmation (`Enter`/`Y` = purge, `Esc`/`N` = cancel) and then runs `deploy::purge`.
  - `Sync Plugins` runs `plugins::sync_plugins` for Fallout 4 profiles.
- **Mod list and display**: by default grouped by load order category (`UNCATEGORIZED` through `OVERWRITE`), with a category header (`> FOUNDATION (3)`) and per mod a **load order number** (`#1`, `#2`, ...) for enabled mods; disabled mods are at the bottom of their category with `--`. The hash/ID column has been removed. With the button **`View: Load Order`** (current view: categories) / **`View: Category`** (current view: flat load order) — or the Settings row `Mods list: group by category` — you switch between category view and a flat load order view (enabled mods numbered `#1`, `#2`, ... in effective order, below that a `DISABLED` header with the rest; in that view the category tag is on the right). The category view is also load order: the categories are in the fixed load order (UNCATEGORIZED → FOUNDATION → ... → OVERWRITE) and within each category the mods are in effective order; the `#n` numbers simply run across the categories. So the button shows where you are switching to; the title above the list shows the current sorting (`sorted by category` / `sorted by load order`). Clicking a **category header** (`[-] FOUNDATION (3)`) collapses or expands that category; when collapsed the header shows `[+] ...` with the total number of mods. The collapse/expand state is remembered in `studio-gui.json` (`collapsed_categories`) and thus also applied after restart. Clicking a mod row **selects** that mod (highlight); clicking the **[x] checkbox** enables/disables the mod in the selected profile. Disabling immediately parks active DLLs via `deactivate_mod_dlls`. The fixed hint line above the buttons has been replaced by a tooltip: as soon as you move the mouse into the mod list, a hover explanation appears for 2 seconds with select/toggle/right-click menu and the Ctrl +/-/0 font keys; leaving the list and entering it again shows it again.
- **Font size**: profile names and mod names in this tab are **14 px** by default (meta lines 12 px); with **Ctrl + / Ctrl -** (only in the Mods tab, not in Studio) you change the size in steps of 1 px (7-24 px), **Ctrl+0** resets to 14 px. The row height scales along, and the value is stored in Settings (`Mods/profiles font size (px)`).
- `F5` refreshes the lists, the mouse wheel scrolls the mod list, the status line at the bottom shows results/errors. `Ctrl+B` (Build Mod), `File → Open/...` and `File → Settings...` automatically switch to Studio where their dialogs live.
- Not yet in this tab: collection inspection/dry-run before installation, direct download from a mod URL and drag-and-drop ordering (remain CLI).

## 7k. Logo and application icon

The logo is in `assets/modsmith-logo.png` (1254 x 1254 RGBA, transparent background), with scaled icons `modsmith-logo-512/256/128/64/32/16.png` and `assets/modsmith.ico` for Windows. `studio-gui` embeds the 128px icon: the logo sits 20 x 20 px on the left in the top bar before the word `File` and is set as the window icon via `winit::window::Icon` (on Wayland the desktop/.desktop integration determines the taskbar icon; the PNGs and the `.ico` are ready for packaging).

## 7l. Studio: File > New (empty mannequin) and importing clothing from mods

- **File → New (empty mannequin) (Ctrl+N)**: starts a new empty outfit project with the loaded preview mannequin and resets the mannequin to its **game/body preset** (the preset automatically chosen at startup, or `--mannequin-preset <name>`; see 7e). This way an empty mannequin keeps the configured game body shape instead of an outfit or test preset. (Start the GUI with `--mannequin-set <BodySlide-set>` to see a body; without a mannequin the viewport stays empty with a message.) The outfit has zero shapes/sliders; the title shows `New Outfit` and the project directory is only created on the first import (`<data>/studio/new-outfit-<timestamp>`). `Export NIF`, `Build Mod...`, `Save Project As` and `Conform` refuse cleanly until clothing has been imported.
- **File → Import Clothing... (Ctrl+I)**: opens a modal import dialog. At the top are all `.nif` files from the installed ModSmith store mods (`[modname] Meshes/...nif`); type to filter by mod/path, `↑`/`↓` selects, `Enter` or **Import** imports, `Esc`/Cancel closes. You can also paste a `.nif` path (or `~/...`) directly into the filter field and press `Enter`; that file is then imported directly. Clicking a row with the mouse selects it; the mouse wheel scrolls.
- **Import behavior**: the first import in an empty project creates a standalone BodySlide-format project (`SliderSets/*.osp`, `ShapeData/.../<name>.nif`, `SliderPresets/`) with all shapes from the chosen NIF as **static** shapes (no slider data/OSD). Subsequent imports in a project without sliders add shapes to the same source NIF and `.osp` (conflicting shape names get `_2`, `_3`, ...); a project with BodySlide sliders first asks for File → New. The source directory of the NIF is added to the texture search paths (alongside `--texture-dir`/`--texture-ba2`), so textures from the same mod appear directly in the preview. In Sliders mode, a static project shows `STATIC - no sliders; TAB: Edit`; with `Tab` you go to Edit (sculpt/delete/conform), Weights and then Build Mod/Export NIF; the mannequin always remains preview-only and is never exported.
- **File → Load Preset... (Ctrl+L or `L`, or click the PRESET bar above the slider list)**: opens a preset picker with all loaded presets from the project/BodySlide folders (`[set] name (N values)`; the active preset has a `*`). At the top is the target: for an empty/static project without slider data, the preset is applied to the **mannequin** and immediately counts as the game/body preset (and the File → New snapshot is updated); for a project with sliders, the preset is applied to the **outfit** (first defaults, then the preset values; undo/redo keeps working and shared sliders propagate to the mannequin). `↑`/`↓` selects, typing filters by preset name/set, `Enter` or **Load** loads, `Esc`/Cancel closes; mouse click/wheel also work. Presets that match the target are listed at the top; missing slider names or a mismatched preset set are reported in the status line. `--open-preset` starts the dialog directly (screenshots/agents).
  - **Browse... (import preset)**: the **Browse...** button at the bottom left of the preset picker opens a path prompt (`~/Downloads/` suggested). Enter the path to a BodySlide preset `.xml` (e.g. from a mod or download) and press `Enter`: the XML is validated (`<Preset>` entries required), imported as a copy to `<project>/SliderPresets/<name>.xml` and the preset picker reopens with the first imported preset selected so you can immediately press `Enter`/Load. Existing files are **never overwritten**: on a name conflict, `_2`, `_3`, ... is appended. Errors (file not found, invalid XML, no presets) appear in the dialog/status line; `Esc` in the path prompt cancels.
- **CLI (headless)**: `modsmith --json studio import-clothing --out-dir <project-dir> --name "New Outfit" --nif <file.nif>` creates such a project; add `--append --name "New Outfit"` to add another piece of clothing.

## 7m. Material Swap (beginner-friendly, Fallout 4)

Material swapping without NIF or plugin knowledge: choose an outfit/weapon NIF, view the material slots with preview swatches, choose a `.bgsm`/`.bgem` from the scanned material library and create a new mod in one click. There are two modes:
- **Static NIF swap** (default): Fallout 4 meshes reference a material file via `BSLightingShaderProperty`; the swap rewrites that reference in a copy of the NIF and bundles the material + textures. No plugin needed; the original remains untouched.
- **Workbench skin (dynamic)**: creates an `MSWP` + `OMOD` plugin (`pwMaterialSwaps` ADD) with attach point/mod association keywords and an Armor Workbench recipe for the skin. By default, this adds a new craftable piece of clothing (ARMO/ARMA + chemistry station recipe) that references the **original** NIF (with an automatically found first-person model); with an **existing ARMO override** you apply the skin directly to an existing armor record without a new item. The NIF itself is not copied/rewritten.

The swap has its **own Materials tab** in the top bar (`Mods | Studio | Materials`; only visible with Fallout 4 profiles) with its own live 3D preview, so the Studio preview/mannequin is not touched.

**GUI**
- **Materials tab / target chooser**: click **Materials** at the top (or start with `--start-workspace materials`), click the Mods toolbar **Materials...** button, or use `File → Material Swap... (Ctrl+M)`. No model is preloaded: the Materials workspace first asks **what you want to work on** with a searchable target chooser listing the current **Studio outfit/project** (when loaded) and every Fallout 4 store mod with a main NIF. Type to filter, `↑`/`↓`/`PgUp`/`PgDn`/`Home`/`End` select, and click or press `Enter` to load the highlighted target; `Esc` closes the chooser back to the tab it came from. Opening it from Mods with a selected mod preselects that mod, but still waits for confirmation. For a Studio target the new mod uses the set's `OutputPath`/`OutputFile` mesh path; for a mod target it uses the first (main) NIF (`_1st` variants are skipped if a regular NIF exists) and its relative `Meshes/` path. **Related NIFs in the same directory** (e.g. `Outfit.nif` + `Outfit_1st.nif` or `1stPersonFemaleBody.nif`) that use the same materials to be replaced are automatically included as additional swap targets and placed in the same mod; the header reports `+ N sibling NIF(s)`. The Materials workspace uses the same readable 1.42× font scale as Records/MenuMaker (minimum body/detail text ~14 px) with 62 px material rows so names, diffuse names and paths stay legible at normal and fullscreen sizes.
- **Layout**: at the top left, a **live 3D preview** (for a Studio target: the current outfit + visible mannequin; for a Mods target: the shapes from the main NIF) on which the chosen replacement material is applied immediately; below it **1. SLOT** (shape(s) + current material + original 4×4 swatch, arrow `>` and replacement swatch once you have chosen a material). On the right, **2. MATERIALS** (filtered library with swatch, name, source mod, diffuse filename and format). By default, the library scans the Fallout 4 Data directory and the Fallout 4 mods in the ModSmith store; additional directories are passed with `--material-root <dir>` (repeatable). At the bottom are two toggles — **Enable in profile** and **Static NIF / Workbench skin** — plus **APPLY & INSTALL** and **CLEAR**; the header shows the target and result/warnings. When the Workbench toggle is on, the summary shows `workbench skin (MSWP/OMOD plugin)` and `APPLY & INSTALL` builds the dynamic variant instead of a static NIF swap. In Workbench mode, **`E`** opens a prompt for an existing armor override (`<plugin>[:0xFormID|editor-id]`, empty = clear); the plugin choice is shown in the summary. New craftable items automatically include a sibling first-person NIF (`_1st.nif`, `1stPerson...`, `F...1st...`) from the same directory if it uses the same original materials; this appears as `first-person '...'` in the success message.
- **Controls**: click a slot, then click a material in the library to assign it directly to that slot; the original and replacement swatches appear side by side in the slot row and the **3D preview** immediately shows the outfit/weapon with the new BGSM/BGEM (the material's diffuse/normal/specular are loaded for this; the preview uses its own buffers/textures and does not touch the Studio scene). `Tab` switches between slot list → filter → library → install toggle → workbench toggle → **APPLY & INSTALL** → **CLEAR**; `↑`/`↓` selects (in the library, `Enter` assigns the chosen material), typing in the filter field filters live, `Backspace` deletes a character, `Esc` or **CLEAR** clears the assignments. The toggle `[x] Install & enable in profile: <profile>` (on by default if there is a Fallout 4 profile) enables the new mod directly in the chosen/FO4 profile; the mod is always placed in the store as a zip.
- **Output**: one new store mod containing the swapped NIF(s) at `Data/<mesh-path>` (main NIF + automatically found sibling NIFs), the chosen `.bgsm`/`.bgem` at `Data/Materials/...`, and the textures referenced by the material at `Data/Textures/...` (insofar as they are found via the search paths/BA2s). Missing textures are listed in `missing_textures`; textures already in the game/BA2s do not need to be bundled. After success, the tab stays open with a green success message, the assignments are cleared and the status line reports mod ID/name, number of shapes/materials/textures and any missing textures; the source project/source mod and the Studio preview remain unchanged (the new mod overwrites via deploy). `--open-materials` starts the Materials tab with the target chooser open (screenshots/agents).

**Workbench skin: what the plugin contains and how to use it in-game**
- The mod zip contains: `Data/<plugin>.esl` (or `.esp`), the replacement material(s) at `Data/Materials/...` and the textures at `Data/Textures/...`; the target NIF is **not** included or modified. The source mod supplying the NIF must therefore remain installed, enabled and deployed.
- The plugin contains: `MSWP` (original material → replacement material, paths relative to `Data\Materials`), `KYWD` attach point (`TNAM=2`, label e.g. `Appearance`) and mod association (`TNAM=5`), an armor `OMOD` with `Form Type=ARMO`, attach point, `MNAM` = mod association keyword and one `FormID,Int` property `MaterialSwaps` (ADD, FormID = MSWP), and a `COBJ` for the OMOD (Armor Workbench recipe; free by default, or with `--workbench-component`).
- **New craftable item** (default): an `ARMO`/`ARMA`/`COBJ` item for the chemistry station (default 4× cloth) with the attach point keyword in `APPR`, the mod association keyword in `KWDA` and `ARMO` name/`FULL` equal to `--workbench-item`. The `ARMA` record references the source model and any automatically found first-person model(s) (`MOD4`/`MOD5`); configurable explicitly with `--workbench-first-person <mesh-path>` and `--workbench-first-person-female <mesh-path>`, disable automatic detection with `--no-auto-first-person`. Without a first-person model, only a warning follows (the plugin is still written).
- **Existing ARMO override** (`--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]` or GUI `E`): instead of a new item, the existing `ARMO` record from the source plugin is copied over (all fields/subrecords and record flags are preserved) and extended with the new `ma` keyword in `KWDA` (with updated `KSIZ`) and `ap` keyword in `APPR`; the source plugin (with its own masters) is added as a master and the new own FormIDs shift accordingly (own mod index = number of masters; e.g. `0x02000800` with one extra master). No new `ARMO`/`ARMA`/item recipe is created; the existing `ARMA`/first-person models of the target item therefore remain intact. The skin appears directly in the Armor Workbench of that existing item. The source plugin must be installed/enabled (as a master); for a regular non-ESM/ESL ESP, the plugin gives a clear warning (use a `.esp` output or ESM flag if needed). Without a selector, ModSmith chooses automatically if the plugin contains exactly one `ARMO`; otherwise the error shows the available FormIDs/editor IDs.
- In-game: after deploy + `plugins sync` (or via the GUI), for a new item first craft the item at a chemistry station (name = `--workbench-item`, default the `--install-mod` name) and go to the **Armor Workbench**; with an existing ARMO override, go directly to the **Armor Workbench** with that existing item. Under the slot `Appearance` (or your `--workbench-label`) you see the skin (`--workbench-skin`, default the material name) and can apply/remove it. The base look remains the original NIF materials.
- The GUI uses default names: item `<source-mod> (<material>)`, skin `<material>`, label `Appearance`, plugin `ModSmith_<sanitized item>.esl`; the CLI gives full control via `--workbench-item`, `--workbench-skin`, `--workbench-label`, `--workbench-plugin`, `--workbench-component`.
- **Fusion/Complexity**: `--workbench` by default creates a new craftable item variant with dynamic skin slot, or overrides an existing `ARMO` with `--workbench-existing-armor`. A new ARMO can get an automatically found first-person model; an override keeps the existing first-person model. `--workbench` cannot be combined with `--out` (no NIF is written) and requires `--install-mod`.

**CLI (headless/agents)**
```sh
modsmith --json studio materials scan [--root <mod/Data-dir> ...] [--filter "coat"] [--game-path <FO4-dir>]
modsmith --json studio materials inspect --nif <file.nif>
modsmith --json studio materials apply --nif <source.nif> --replace "*=Adonis" \
    --root <mod-dir> --mesh-path "Meshes/Armor/Coat.nif" --include-siblings \
    --install-mod "Coat Adonis Swap" --profile fallout4
modsmith --json studio materials apply --nif <source.nif> --replace "Armor/Coat.bgsm=Coat_Red.bgsm" \
    --root <mod-dir> --out gewijzigd.nif [--dry-run]
# Dynamic Workbench skin (MSWP/OMOD plugin + craftable item)
modsmith --json studio materials apply --nif <source.nif> --replace "*=Adonis" \
    --root <mod-dir> --mesh-path "Meshes/Armor/Coat.nif" --workbench \
    --install-mod "Coat Adonis Workbench" --workbench-item "Coat (Adonis)" \
    --workbench-skin "Adonis Skin" --workbench-label "Appearance" \
    --workbench-plugin "Coat_Adonis.esl" --workbench-component "001223C7:1" \
    --profile fallout4 [--dry-run]

# Override existing outfit ARMO (no new item; plugin gets the source plugin as master)
modsmith --json studio materials apply --nif <source.nif> --replace "Armor/Coat.bgsm=Coat_Red.bgsm" \
    --root <mod-dir> --mesh-path "Meshes/Armor/Coat.nif" --workbench \
    --workbench-existing-armor "ExistingOutfit.esl" \
    --install-mod "Coat ExistingOutfit Red" --profile fallout4 [--dry-run]
```
- `scan` parses both binary BGSM/BGEM (diffuse/normal/smooth-spec + other textures) and Material Editor JSON (`.bgsm` with `sDiffuseTexture` etc.) and shows per entry `data_path`, `name`, `format`, `source_label`, `diffuse`, `normal`, `specular` and all `textures`.
- `inspect` shows per shape the raw material reference, the normalized `Materials/...` form and the texture paths from the NIF.
- `apply`: `--replace "<selector>=<replacement>"` (repeatable; selector `*`, a shape name or a material path; without `=`, the replacement applies to all shapes). The replacement may be an existing `.bgsm`/`.bgem` path, a `Materials/...` path from the library, or an unambiguous material name; with multiple matches of the same name, an ambiguous error with examples follows. `--out <file.nif>` writes only the swapped NIF (overwriting an existing file requires `--yes`); `--install-mod <name>` builds the Data-layout zip and places it in the store (category via `--category`, default `OUTFITS & APPEARANCE`), with optional `--profile` to enable it. `--mesh-path` is required if the source path is not under a `Meshes/` directory; `--include-siblings` with `--install-mod` also includes NIFs in the same directory that use the same materials to be replaced (e.g. `_1st.nif`); the JSON report then contains `mesh_paths` and one entry per NIF in `swaps` (the old `mesh_path`/`swap` field remains the main NIF). `--no-bundle-textures` skips textures (only material + NIF); `--ba2 <file.ba2>` (repeatable) lets textures come from archives; `--dry-run` validates and shows the plan (swap report, mod_build files, library_size) without writing a NIF/mod. With `--workbench` (only in combination with `--install-mod`, not with `--out`), `apply` builds the dynamic Workbench skin: `--workbench-item <name>`, `--workbench-skin <name>`, `--workbench-label <label>`, `--workbench-plugin <file.esl|.esp>`, `--workbench-component <hex:count>` (repeatable; empty = free OMOD recipe), `--workbench-first-person <mesh-path>`, `--workbench-first-person-female <mesh-path>`, `--no-auto-first-person` and `--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]`; the JSON result contains `workbench: true`, `mod_build.plugin_file`, `mod_build.first_person_male/female`, `mod_build.armor_override` (on override), `mod_build.plugin.workbench_skin` (MSWP/OMOD/keyword/recipe FormIDs + substitutions), `mod_build.substitutions` and the plugin report with masters/record signatures.
- **Limitations**: static swap via NIF reference; dynamic swap via `MSWP`/`OMOD` in a new craftable item (with an automatically found first-person model if a sibling NIF with the same materials is in the same directory) or as an override of an existing `ARMO`. The dynamic plugin (new and override) has been verified with unit tests, real MO2/CBBE dry runs and structural validation, but has not yet been tested in-game; for a first-person outfit whose first-person NIF is in a different directory, pass the path explicitly or use the static swap (GUI automatically includes same-folder sibling NIFs, CLI with `--include-siblings`). The swatches and 3D preview use the same DDS decoder (BC1/2/3/4/5, BC7 DX10 98/99 and uncompressed); missing or not-yet-supported formats (e.g. BC6H) show a fallback swatch/solid color, but the material is always still bundled normally.

## 7n. Custom Fallout 4 location (GOG, custom install or Proton/Wine prefix)

By default, ModSmith looks for Fallout 4 in Steam libraries (`~/.local/share/Steam`, `~/.steam/steam` and `steamapps/libraryfolders.vdf`) and uses the Proton prefix `steamapps/compatdata/377160/pfx`. If you installed Fallout 4 via **GOG**, a custom Wine/Proton prefix or a non-standard directory, you can record the paths. This works for both the GUI and the CLI.

**What you need**
- **Game directory**: the directory containing `Fallout4.exe` and `Data/` (or directly the `Data` directory). With GOG/Lutris this is, for example, `.../drive_c/Games/Fallout 4` or the Linux directory where the game is located.
- **Proton/Wine prefix**: the directory containing `drive_c` (with Steam: `.../steamapps/compatdata/377160/pfx`; with Lutris/Wine: the prefix directory containing `drive_c`). This contains `Plugins.txt` (`drive_c/users/<user>/AppData/Local/Fallout4/Plugins.txt`) and the Fallout 4 INIs (`drive_c/users/<user>/Documents/My Games/Fallout4/`). ModSmith looks for existing user directories under `drive_c/users/*` (so also a custom Wine username alongside `steamuser`); if they do not exist yet, it falls back to `steamuser`. Start the game once in that prefix so the directories exist.
- **Launch command (optional)**: only needed if you want to use the **Play** button in the GUI without Steam. The command is executed on Play via `sh -c <command>`, after deploy and `plugins sync` have finished. Leave empty = default Steam launch (`steam -applaunch 377160`). Example: a custom script that starts Proton/Wine + F4SE.

**GUI**
1. Open `File → Settings...`.
2. Scroll to the rows at the bottom:
   - **Fallout 4 install path (Enter to set)**
   - **Fallout 4 Proton/Wine prefix path**
   - **Fallout 4 launch command (optional)**
   - **Downloads folder (Enter to set)** (existing folder for Nexus/collection archives; empty `Enter` restores `<data>/downloads`)
3. Press `Enter` on a row, type or paste the path (or command) and press `Enter`. An empty `Enter` clears the setting and resets it to auto-detection/default; `Esc` cancels.
4. The values are saved immediately in `<config>/game_paths.json` and used by **Deploy**, **Play**, **Sync Plugins**, Collections (INI Tweaks), the material library and all further actions. The config path is shown at the bottom of the Settings window.

**CLI (headless/agents)**
```sh
# View current configuration, env overrides and the detection result
modsmith config show
modsmith --json config show

# Set paths (if they do not exist, ModSmith gives a clear error)
modsmith --json config set \
    --fo4-game-path "/path/to/Fallout 4" \
    --fo4-prefix-path "/path/to/prefix" \
    --fo4-launch-command "/path/to/start-fallout4.sh" \
    --downloads-dir "/mnt/Reserve/modsmith-downloads"

# Clear one or more fields (back to auto-detection / Steam / default downloads)
modsmith --json config set --clear-fo4-game-path
modsmith --json config set --clear-fo4-prefix-path --clear-fo4-launch-command
modsmith --json config set --clear-downloads-dir
```
The configuration is stored in `<config>/game_paths.json` (`$MODSMITH_CONFIG_DIR/game_paths.json` or `~/.config/modsmith/game_paths.json`).

**Precedence order**
- Game directory: `--game-path <dir>` on a command > `MODSMITH_FO4_PATH` > `game_paths.json` > Steam auto-detection.
- Prefix: `--prefix-path <prefix>` (with `deploy`/`plugins sync`/`collections install`) > `MODSMITH_FO4_PREFIX` > `game_paths.json` > Steam `compatdata/377160/pfx`.

`--game-path`/`--prefix-path` therefore remain useful for a one-off override; `config set` is intended for persistent settings (and is what the GUI uses). Check your setting with `modsmith --json games detect` or `modsmith config show` (shows `install_dir`, `data_dir`, `prefix_dir` and `source`) and then test safely with `deploy --dry-run` and `plugins sync --dry-run`.

## 7o. Mods with an unclear archive structure (choosing a Data folder)

Most mods are extracted correctly automatically: a single wrapper directory (`MyMod/Data/...`), loose `Data/` files and FOMOD archives are recognized, and mixed archives such as F4SE (`Data/...` plus loader DLL/EXE in the root) are split into data root and game root. For really messy archives — for example multiple variants (`Variant A/Data`, `Variant B/Data`), a wrapper directory with a README alongside it or an unknown directory structure — ModSmith asks which directory is the **Data directory**, just like MO2.

**What ModSmith does automatically**
- Wrapper directories and `Data/` directories are stripped down to the directory containing data folders (`Meshes`, `Textures`, `Materials`, `Scripts`, `Interface`, `Sound`, `F4SE`, etc.) or plugins (`.esp`/`.esm`/`.esl`), `.ba2` and `fomod`.
- FOMOD installations keep working; the chosen/automatic Data root is used as the starting point.
- The chosen root is stored in the mod metadata (`data_root` in `mods show`).

**GUI: Select Data folder**
- With `Add Mod...` (or import of a download), ModSmith inspects the archive. If it has one clear root (or only related wrapper/Data directories), it is imported directly.
- If there are multiple **independent** candidates, the **Select Data folder in archive** dialog opens:
  - at the top are the archive name, format and an explanation;
  - each row shows the directory in the archive (e.g. `Variant A/Data`), or `(archive root)`, with the number of files, the recognized indicators (`.esp, meshes`, `fomod`, `mixed Data + game root`) and which option is `[recommended]` (the automatic choice);
  - `↑`/`↓` or clicking selects, `Enter` or **Install** imports with that Data directory, `Esc`/Cancel cancels;
  - errors (e.g. directory disappeared) remain visible in the dialog.
- For screenshots/agents: `studio-gui --open-archive <archive>` opens the dialog directly (Mods workspace).

**CLI (headless/agents)**
```sh
# View the candidates without importing
modsmith --json mods roots /path/to/variants.zip
modsmith mods roots /path/to/variants.zip

# Import with the chosen Data directory ("" or "." = archive root)
modsmith --json mods add /path/to/variants.zip --name "Variant B" --data-root "Variant B/Data"

# Without --data-root, ModSmith automatically uses the recommended root
modsmith --json mods add /path/to/variants.zip
```
- `mods roots` shows per candidate `path`, `files`, `score`, `indicators`, `recommended`, `has_fomod`, `mixed_data_root`, plus `auto_root` and `needs_choice`.
- `--data-root` accepts a relative directory within the archive (with `/` or `\`); paths with `..` or absolute paths are rejected. An unknown directory gives a clear error.
- Without `--data-root`, ModSmith chooses the best candidate if there are no direct data indicators at the archive root; when in doubt, the GUI dialog is the safe route.

## 7p. Converting to CBBE Physics / 3BBB (Convert to Body)

With **Convert to Body** you convert a body preset or slider state to another CBBE-derived body set — for example from `CBBE Body` with preset `Ess` to `CBBE Body Physics`, or to **3BBB/TWB** — and you can conform an outfit to that target body. The flow is available in the GUI (`File → Convert to Body...`, `Ctrl+Shift+C`) and fully headless via `studio convert`.

**What it does**
- **Slider mapping**: each source slider is mapped by name to the target set:
  1. explicit aliases (`--map "Source=Target"`),
  2. exact name (case-insensitive),
  3. conservative normalized name (case/punctuation ignored, only if that name is unique on both sides).
- **Invert**: if the source and target slider have a different `invert` flag, the value is converted with `100 - value`. GenWeights `big` and `small` are carried along; if the target set has no GenWeights, small values are ignored; if the source has no GenWeights and the target set does, the target set keeps the default small values.
- **Warnings** instead of silently losing data:
  - source sliders without a target equivalent that had a **non-default** value are reported by name (skipped);
  - target sliders not present in the source keep their default and are reported by name (e.g. extra 3BBB/TWB sliders);
  - invalid/duplicate alias mappings, low overlap, missing GenWeights, and sets resembling Fusion Girl/Atomic Girl produce clear warnings.
- **CBBE Body → CBBE Body Physics** has the same 84 sliders: 84/84 mapped exactly, 0 warnings (verified live locally with preset Ess). **3BBB/TWB** is CBBE-derived; identical sliders are carried over automatically, extra sliders keep defaults or get an alias via `--map`. **Fusion Girl / Atomic Girl** have a different topology and are **not** supported; the tool warns and does not promise a correct conversion.
- The result is a genuinely morphed target body NIF (+ `.tri`, and `_0` sibling with GenWeights). When installed as a mod it uses the target set's `OutputPath`/`OutputFile`, category `OUTFITS & APPEARANCE`, and optionally bundled textures (by default via the same texture-dir/BA2 resolver as Studio).

**GUI: Convert to Body**
Start with `File → Convert to Body...` (`Ctrl+Shift+C`) or directly with `studio-gui ... --open-convert`. The source is the current slider state (or the mannequin body if the project has no sliders). Before executing, the dialog shows a live summary: source → target, `X/Y slider(s) mapped`, number of target defaults, number of skipped source sliders and the first warnings.

Fields (with `↑`/`↓`, typing, `←`/`→` and `Enter`):
1. **Target BodySlide dir** — empty = current project directory + mannequin directory; for a 3BBB/TWB installation in a different mod, enter the BodySlide directory here (e.g. `<3BBB-mod>/Tools/BodySlide` or the deployed `Data/Tools/BodySlide`). Note: 3BBB/TWB sets reference the `CBBE` ShapeData of the CBBE mod for shared sliders; that directory must be present in the same BodySlide dir/`ShapeData` (or via the deployed Data tree). Missing OSD slider data is reported as a warning in `output_report.warnings` instead of silently continuing without morph; press `Enter` (or `F5`) to re-read sets.
2. **Target body set** — `←`/`→` cycles through the found sets; physics/3BBB sets and `CBBE Body Physics` are listed at the top. The default choice is the first matching set.
3. **Action** — `Build target body` or `Conform current outfit`.
4. **Mod name** — default `<target> Converted`; in body mode this is installed as a store mod (asset-only, no plugin). Clearing it switches to exporting only a NIF.
5. **Output NIF path** — used in body mode when Mod name is empty (default `converted_<target>.nif` in the project directory).
6. **Profile to enable** — optional; enables the installed mod in that profile.
7. **Bundle textures** — `[x]` on/off; bundles referenced textures from `--texture-dir`/`--texture-ba2` and the project/target directory trees.
8. **CONVERT** — executes the action; **CANCEL**/`Esc` closes.

- **Build target body**: maps the current values and writes the converted target body NIF/TRI; optionally installs the mod and then shows the result on the status line. It does not change the current Studio preview/source project.
- **Conform current outfit**: uses the current outfit set and the chosen target body set as reference; missing slider data is added as `<outfit>_conform.osd` and the OSP is updated (the project is then reloaded). Then build the outfit as usual with **Build Mod.../Batch Build...**. This is the same technique as `File → Conform to Mannequin Body` and `studio conform`, now with free choice of target body.
- The dialog is modal (`↑`/`↓`, `←`/`→`, typing, `Enter`, `F5`, `Esc`); mouse clicks beneath it are blocked.

**CLI (headless/agents)**
```sh
CBBE="$HOME/Games/.../Caliente's Beautiful Bodies Enhancer -CBBE-/Tools/BodySlide"
ESS="$HOME/Games/.../CBBE EXPORT/Tools/BodySlide/SliderPresets/Ess.xml"

# 1. View only the mapping plan (write nothing)
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" \
    --preset Ess --preset-file "$ESS" \
    --target-set "CBBE Body Physics" --dry-run

# 2. Convert and write standalone NIF/TRI
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" \
    --preset Ess --preset-file "$ESS" \
    --target-set "CBBE Body Physics" --out /tmp/FemaleBody_1.nif

# 3. Convert and install as mod (with texture bundling) in a profile
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" \
    --preset Ess --preset-file "$ESS" \
    --target-set "CBBE Body Physics" \
    --install-mod "CBBE Physics Converted" --profile fallout4 \
    --asset-dir "$(dirname "$(dirname "$CBBE")")" \
    --asset-ba2 "$HOME/.local/share/Steam/steamapps/common/Fallout 4/Data/Fallout4 - Textures1.ba2"

# 4. 3BBB/TWB in a different mod directory, with manual aliases
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" --preset Ess --preset-file "$ESS" \
    --target-dir "$HOME/Games/.../3BBB Physics (CBBE - TWB)/Tools/BodySlide" \
    --target-set "3BBB" --map "Breasts=Breasts" --map "Nipples=Nipples3BBB" \
    --out /tmp/3bbb_body.nif --dry-run

# 5. Conform outfit to the target body (copy; or --in-place)
modsmith --json studio convert --mode outfit --dir <outfit-BodySlide-dir> --set "JO_Milk_Apron" \
    --target-dir "$CBBE" --target-set "CBBE Body Physics" --out-dir <new-project-dir> [--dry-run]
```
- `--dry-run` shows the plan/the conform calculation without writing files or mods.
- Body mode: `--out <file.nif>` and/or `--install-mod <name>` (with `--profile`, `--asset-dir`, `--asset-ba2`); without `--dry-run` at least one output is required. `--install-mod` writes `Data/<OutputPath>/<OutputFile>` via the target set (with `.tri`).
- `--map Source=Target` is repeatable; unknown or duplicate mappings appear as warnings in `plan.warnings`.
- Outfit mode: `--out-dir <dir>` makes a copy and conforms it; `--in-place` modifies the source project; `--max-results`, `--smooth` control the conforming. `--out`/`--install-mod`/`--profile` are not allowed in outfit mode (use `studio build`/`studio batch` afterwards).
- JSON contains in body mode `plan` (`mapped`, `mapped_count`, `unmapped_source`, `target_defaults`, `warnings`, per slider `source`/`target`/`matched_by`/`invert_adjusted`/`source_value`/`target_value`/`target_small`), `output_report` and/or `installed_mod`; in outfit mode `report`, `project_dir`, `osd_path`.

**Limitations (honest)**
- Only body sets with the same CBBE-derived topology (CBBE, CBBE Physics, 3BBB/TWB and similar sets) are intended; Fusion Girl/Atomic Girl are out of scope. For an unknown set the tool gives a warning, but does not replace topology.
- Conversion copies slider values and builds a new body; adapting existing outfits to 3BBB/TWB is done via **Conform current outfit** / `--mode outfit` followed by Build/Batch. Physics bones/extra bones in 3BBB are determined by the target set/NIF itself.
- **3BBB/TWB verified locally** with the downloads `CBBE 3BBB Body` and `TWB 3BBB Body` alongside the CBBE `ShapeData` dependency: `CBBE Body` + `Ess` → `CBBE 3BBB Body` mapped 84/84 (0 target-defaults, 1 presetset warning); → `TWB 3BBB Body` mapped 84/84 with 95 TWB-specific sliders at default (2 warnings). Both builds wrote a valid morphed NIF + full `.tri` (2.5 MB and 10.2 MB respectively) and installed into an isolated store as `CBBE 3BBB Converted`/`TWB 3BBB Converted` (NIF, TRI, 3 textures, category `OUTFITS & APPEARANCE`; TWB kept the 2 plan warnings for 95 target-defaults and presetset). The TWB OSP turned out to use trailing spaces in OSD names (`True Wasteland BodyShades `) and `local="true"` slider data should, per BodySlide, be looked up under the set `DataFolder`; both parser/resolver bugs are fixed and covered with unit tests. In-game (Fallout 4 itself) the 3BBB/TWB body has not yet been launched.
## 7q. Standalone ModSmith profile archive (export/import for Steam Deck)

Use **Export** to create a single standalone `.zip` archive of a complete profile, intended to be restored on another machine (for example a Steam Deck) with **Import**. The archive contains:

- `modsmith-profile.json` with schema/kind, export time, the profile (name, game, exact mod order), the complete `ModRecord` metadata of all enabled mods (names, categories, Nexus references, FOMOD choices, deploy roots, file hashes), and the collection state if present (collection manifest, `modRules`/`pluginRules`, `load_order`/`fbLoadOrders`, warnings, tools, INI tweaks).
- `mods/<mod-id>/root/...` with the actual file content of every enabled mod, including mixed-layout `source_path` files (e.g. F4SE `Data/` + game-root files). Only the deployed/configured `root` content is included; `raw/` (FOMOD source) and downloads are not.

**CLI**

```sh
# Export (overwrite existing archive only with --yes)
modsmith --json profiles export fallout4 --out ~/fallout4-modsmith.zip [--yes]

# Import (dry-run only shows the plan; overwriting existing profile/mods requires --yes)
modsmith --json profiles import ~/fallout4-modsmith.zip [--name steamdeck] [--dry-run] [--yes] \
    [--prefix-path <Proton-prefix>] [--skip-ini-tweaks]
```

- `profiles export` writes atomically (`.part` file + rename), refuses an existing output path without `--yes`, and reports incomplete or changed profiles (missing mod/file or file content no longer matching the recorded SHA-256) as an error. The JSON report contains `profile`, `game`, `archive`, `mods`, `files`, `bytes`, `collection`, `collection_slug`/`collection_name`, and `warnings`.
- `profiles import` first validates the entire archive (schema/kind, safe paths with no traversal/symlinks, expected files present, sizes and SHA-256 checksums against the metadata) in a temporary directory under the store, before touching existing data. Mods with exactly the same metadata + files are reused; differing existing mods or an existing profile produce a `conflict` (exit code 4) unless `--yes`. With `--name` you import under a different profile name (collection state moves with it). The JSON report contains `profile`, `game`, `profile_replaced`, `mods_imported`, `mods_reused`, `mods_overwritten`, `mods_total`, `files`, `bytes`, `collection_restored`, `ini_tweaks_applied`, `warnings`.
- Collection INI tweaks (FO4) are reapplied after import to the target machine's Proton prefix (`--prefix-path`, or automatically via Settings/`game_paths.json`/Steam); if no prefix is found, they remain in the collection state with a warning. `--skip-ini-tweaks` skips applying them.
- **What import does not do**: deploy or synchronize `Plugins.txt`, or overwrite game paths/prefix paths. Afterward, on the Deck, run `modsmith deploy --profile <name>` and for Fallout 4 `modsmith plugins sync --profile <name>` (or use the **Deploy** and **Sync Plugins** buttons in the GUI).

**GUI**

The Mods toolbar has **Export...** and **Import...** (13 responsive buttons for Fallout 4, 12 for other games). **Export...** opens a path prompt defaulting to `~/<profile>-modsmith.zip`; if the file already exists, a confirmation dialog follows (`Y/Enter` = overwrite). **Import...** asks for an archive path, a Wabbajack file (`/path/list.wabbajack` or `wabbajack:/path/list.wabbajack`), or `mo2:<MO2-instance>::<profile>` / `vortex:<state.json>::<profile>` for the MO2/Vortex import below; on conflicts with existing profiles/mods, a confirmation dialog follows (`Y/Enter` = import). Wabbajack and other long imports run in a background job with progress in the status line while the window stays responsive. After import, profiles/mods/collection status are refreshed and the imported profile is selected; the status line shows counts, restored collection, applied INI tweaks, and warnings. For agents/screenshots: `--open-profile-export` and `--open-profile-import` open the respective prompt directly.

**Steam Deck workflow**

1. On the PC, export: `modsmith profiles export fallout4 --out /mnt/Deck/fallout4-modsmith.zip` (or GUI **Export...**).
2. On the Deck, start ModSmith and import: `modsmith profiles import /path/fallout4-modsmith.zip --name fallout4` (or GUI **Import...**).
3. Check the game location in **Settings** (Steam Deck usually uses the same Steam library structure; GOG/custom via `config set`).
4. Run **Deploy** and, for Fallout 4, **Sync Plugins**; the Deck can then use the profile directly.

**Limitations (honest)**
- The archive is a ModSmith format (not an MO2/Vortex archive); MO2 and Vortex profile imports follow as a separate feature.
- Game paths, Proton prefix paths, downloads, and FOMOD `raw/` directories are not in the archive. Later FOMOD reconfiguration on the Deck requires the source archive again; the chosen/installed content and FOMOD metadata are in the archive.
- Animations/scripts have not been run on a physical Deck; export/import was tested locally with isolated stores, including mixed-layout mods, collection state, INI tweaks, dry-run, conflicts, and rename.

## 7r. Importing complete MO2, Vortex and Wabbajack profiles

Besides ModSmith's own profile archive, complete profiles from **Mod Organizer 2** and **Vortex** can be imported, and **Wabbajack `.wabbajack` modlists** can be converted into ModSmith profiles. All are available headless via CLI (`--json`, `--dry-run`, `--yes`) and via the GUI **Import...**.

### Mod Organizer 2

```sh
# First review the plan without copying files or writing a profile
modsmith --json profiles import-mo2 /path/to/mo2-fallout4 --dry-run

# Import the Default profile (enabled + disabled mods) including plugins/loadorder and FO4 INIs
modsmith --json profiles import-mo2 /path/to/mo2-fallout4 --mo2-profile Default \
    --name fallout4-mo2 [--prefix-path <Proton-prefix>] [--skip-ini-tweaks] [--dry-run] [--yes]

# Copy only enabled mods (faster, less disk space)
modsmith --json profiles import-mo2 /path/to/mo2-fallout4 --enabled-only

# A standalone MO2 profile directory (with modlist.txt) can also be given directly as the path
modsmith --json profiles import-mo2 /path/to/mo2-fallout4/profiles/Default --dry-run
```

- **What is included**: all mods listed in `profiles/<name>/modlist.txt` that exist in `mods/`. `+` mods are enabled in `profile.mods`, `-` mods are also imported into the store by default but not enabled (with `--enabled-only` they are skipped). MO2's order (top = highest priority) is converted to ModSmith's low→high deploy order (`profile.mods`, last wins); imported mods deliberately get category `UNCATEGORIZED` so the MO2 order is preserved exactly. `*Unmanaged:`, `*Creation Club:`, and `*DLC:` lines and missing mod directories are skipped with a summary warning.
- **Mod content**: the `mods/<name>` directory is copied one-to-one into the store (hashes computed during copying; deterministic mod id based on name+content). `meta.ini` and `fomod/` directories are excluded (MO2 has already applied FOMOD choices); MO2 RootBuilder `root/` content is merged with the mod root and the same wrapper/`Data/`/mixed-layout normalization as archive import is applied. Nexus metadata (`modid`, first `fileid`, `installationFile`) is taken from `meta.ini`. Identical mods are reused; differing existing mods or an existing target profile require `--yes`.
- **Categories (Fallout)**: as many mods as possible get a ModSmith category directly via the alias list (`CATEGORY_ALIASES` in `loadorder.rs`, based on MO2 `categories.dat` and Nexus `nexuscatmap.dat`). Per mod, the Nexus category (`nexusCategory` → name via `nexuscatmap.dat`) is mapped first, then the MO2 category(ies) (`category` ids via `categories.dat`); unknown aliases fall back to the existing name heuristic. Mods without usable category information remain `UNCATEGORIZED`. The dry-run shows the applied alias list (`source-alias -> ModSmith-category`, number of mods, and examples) and the JSON report contains `category_aliases` (aggregated) and `category_assignments` (per mod, with `matched_by`: `nexus`/`mo2`/`unmapped`). Note: as always, these categories determine the ModSmith load order (category order); after import, check the order and adjust where needed.
- **Plugins (FO4)**: `loadorder.txt` (order) and `plugins.txt` (`*` = enabled) are stored in a synthetic collection state (`slug: mo2-import`, name `MO2 profile import: <profile>`) as `manifest.plugins`; `modsmith plugins sync` uses it as the base order and enabled/disabled flags. The GUI also shows this collection state in Collections; it is only the plugin/loadorder carrier, not a Nexus collection.
- **INI settings (FO4)**: `fallout4.ini`, `fallout4prefs.ini`, and `fallout4custom.ini` from the MO2 profile directory are stored as `ini_tweaks` and applied after import to the target machine's Proton prefix (`--prefix-path`, or automatically; `--skip-ini-tweaks` skips applying them; without a prefix, a warning follows).
- **Cyberpunk 2077**: the MO2 priority order is converted to the deploy order and a `cyberpunk2077-archive` file load order is derived containing all `.archive` files from enabled mods, highest priority first (matching MO2's top mod, which is intended to load first/win). **Deploy** then writes `archive/pc/mod/modlist.txt` from it.
- **Dry-run**: walks the mod directories and counts files/bytes, but copies/hashes nothing and writes nothing. Tested on the real MO2 FO4 instance (258 mods, ~43 GB, 323 plugins) and CP2077 instance (44 mods, 557 files, file load order `cyberpunk2077-archive`).

### Vortex

Vortex 2.x stores its live state in `state.v2`: a DuckDB database via the `level_pivot` storage extension, which physically stores the raw `kv(key, value)` table as a LevelDB directory (`key` = Redux path separated by `###`, `value` = JSON string). ModSmith reads it **directly**: the `state.v2` directory is copied to a temporary directory and read with a pure-Rust LevelDB reader, after which the nested state is reconstructed (the live database is never locked or modified). Do close Vortex for a consistent snapshot. **JSON state exports** also continue to work: a full state backup (`temp/state_backups_full/*.json`), a support bundle `state/state.json`, or a state JSON written via Vortex MCP / `fo4ctl`. You can provide a `state.v2` directory, the Vortex userData directory containing `state.v2`, or a JSON file/directory; a present `state.v2` takes precedence over `state.json`/backups.

```sh
# Review the plan (staging is taken from settings.mods.installPath or via --staging)
modsmith --json profiles import-vortex ~/.config/Vortex --vortex-profile Default --dry-run

# Import with an explicit staging directory (e.g. if Windows' Vortex paths differ)
modsmith --json profiles import-vortex /path/state.json --staging /path/Vortex/fallout4/mods \
    --vortex-profile Default --name vortex-fo4 [--game fo4] [--enabled-only] \
    [--prefix-path <prefix>] [--skip-ini-tweaks] [--dry-run] [--yes]
```

- **Profile selection**: `--vortex-profile` matches the profile name or profile id. Without this option, the only profile (or `Default`, optionally filtered by `--game`) is chosen; with multiple candidates, a list of available profiles follows. The game is derived from `profile.gameId` (`fallout4` → `fo4`, `cyberpunk2077` → `cp2077`, `starfield` → `starfield`) or specified via `--game`.
- **Mods**: `persistent.mods[gameId]` supplies the staging directory per mod (`installationPath`), name, and Nexus metadata (`attributes.modId`/`fileId`/`fileName`). Enabled/disabled comes from `profile.modState[modId].enabled`; collection installer entries (`type: collection`) are skipped. By default, disabled mods are also copied to the store (`--enabled-only` skips them). The same loose-directory normalization, RootBuilder-like `root/` merge, metadata exclusion, and deterministic mod id as with MO2 are used.
- **Order**: enabled mods are placed in the order of `modState`/`mods` in `profile.mods` (last wins). Mods with Vortex dependency/conflict `rules` produce a warning that those rules were not converted; after import, check the mod order. For **CP2077**, `persistent.loadOrder[profileId]` (or `persistent.loadOrders[profileId]['cyberpunk2077-archive']`) is adopted as the file load order; if it is missing, the archive order is derived from the mod order (highest priority first, as with MO2).
- **Plugins (FO4)**: top-level `loadOrder` from the state (object per plugin with `name`, `enabled`, `loadOrder`) is sorted by `loadOrder` and stored as `manifest.plugins` in the synthetic collection state (`slug: vortex-import`). If plugin state is missing from the JSON export, a warning follows and ModSmith determines the plugin order during `plugins sync`.
- **INI tweaks**: `INI Tweaks/<name> [<Target>].ini` files from enabled mods that are in `enabledINITweaks` are collected as `ini_tweaks` and (FO4) applied to the Proton prefix, as with MO2.
- **Dry-run/conflicts**: identical to MO2: `--dry-run` shows counts/bytes/warnings without copying; existing target profiles or differing existing mods require `--yes`.

**GUI**

The **Import...** button in the Mods toolbar opens a single prompt that accepts four forms:

- a path to a ModSmith profile archive (`.zip`, see 7q);
- a path to a Wabbajack modlist (`.wabbajack`, or `wabbajack:<path>`);
- `mo2:<MO2-instance-dir>::<MO2-profile>` (the `::<profile>` part may be omitted if `Default` or the only profile is used);
- `vortex:<state.json-or-dir>::<Vortex-profile>` (profile part may be omitted if there is one/Default profile).

On conflicts, the same confirmation dialog appears (`Y/Enter` = overwrite); afterward, mods/profiles/collection state are refreshed and the imported profile is selected. The status line shows counts, plugins/file load orders, warnings and, for Wabbajack, archive download/extract progress.

**Limitations (honest)**
- MO2 FOMOD choices have already been applied by MO2; the original MO2 archives/`raw/` directory are not included. MO2 categories are not mapped (all `UNCATEGORIZED`) to preserve the exact MO2 priority.
- Vortex live `state.v2` is read directly via the underlying LevelDB files (DuckDB's `level_pivot` extension); a JSON export remains usable as an alternative. Vortex dependency/conflict `rules` and collection installer entries are not imported (warnings). Vortex profile-specific saves/INI backups outside the state are not included.
- No deploy or `plugins sync` during import; afterward, run **Deploy** and, for Fallout 4, **Sync Plugins**. Both MO2/Vortex imports were tested locally with synthetic fixtures and dry-runs on real MO2 instances; a full large-scale MO2/Vortex import on a clean Steam Deck has not yet been performed in practice.

### Wabbajack modlists

ModSmith imports a `.wabbajack` modlist (Wabbajack's zip container with a `modlist` JSON) for **Cyberpunk 2077**, **Fallout 4** or **Starfield**. The list's `GameType` chooses the game. The GUI **Import...** accepts `/path/to/list.wabbajack` or `wabbajack:/path/to/list.wabbajack` and runs the import as a background job.

```sh
# Show the import plan without downloading or writing
modsmith --json profiles import-wabbajack /path/to/list.wabbajack --dry-run

# Import the default/selected Wabbajack profile as a ModSmith profile
modsmith --json profiles import-wabbajack /path/to/list.wabbajack --name cybervision --yes

# Pick another profile inside the list, or only enabled mods
modsmith --json profiles import-wabbajack /path/to/list.wabbajack --source-profile "Test" --enabled-only

# Re-apply profile settings and mod order to an existing imported profile
modsmith --json profiles import-wabbajack /path/to/list.wabbajack --settings-only --yes
```

- **What is imported:** the selected Wabbajack/MO2 profile (`ModOrganizer.ini` selection, or `--source-profile` / `--wabbajack-profile`), its enabled/disabled mod list and priority order (converted to ModSmith's low-to-high deploy order), `settings.ini` / `UserSettings.json`, all importable mods (disabled mods too by default; `--enabled-only` skips them), inline files, and octodiff patches (`PatchedFrom` / binary patches) applied to archive files.
- **Archives:** only Nexus archives are downloaded. ModSmith resolves each archive's Nexus `modID`/`fileID` metadata and uses already-downloaded archives in the download cache when present. Missing Nexus archives are fetched with the configured Nexus API key (`~/.config/modsmith/nexus_api_key` or `MODSMITH_NEXUS_KEY`). **A Nexus Premium API key is required for automatic archive downloads**; a free member account cannot supply the direct download links here. Any required archive that is not a Nexus archive makes a full import fail (it aborts before changing the profile) and is listed in the report. `--dry-run` reports archive counts, total size, cached count and unsupported archives without downloading.
- **GUI behaviour:** the profile is created and selected after the background job finishes; if the target profile already exists, the confirmation dialog asks before overwriting (`Y/Enter` = overwrite). The status line shows the current phase and archive/extract counts. After import, run **Deploy** and (for Fallout 4) **Sync Plugins**.
- **Limitations (honest):** only Nexus archives are supported; non-Nexus downloaders/archives, Wabbajack-specific installers and game-specific post-install steps are not emulated. Only the default/selected Wabbajack profile is imported (use `--source-profile` in the CLI for another profile); profile naming/game overrides are not exposed in the GUI prompt. The inline fixture and settings-only update are unit-tested; a complete large real-world Wabbajack list has not yet been verified end-to-end in practice.

## 7s. LOOT masterlist plugin sorting (Fallout 4)

`plugins sync` can sort the managed Fallout 4 plugins using a LOOT `masterlist.yaml` (and an optional `userlist.yaml`). The existing deploy/base order remains the stable tie-breaker. Sorting never removes or disables plugins.

**CLI**
```sh
# Preview LOOT-sorted Plugins.txt without writing
modsmith --json plugins sync --profile fallout4 --dry-run --loot

# Apply; explicit files override auto-detection
modsmith --json plugins sync --profile fallout4 --loot \
    [--loot-masterlist /path/to/masterlist.yaml] \
    [--loot-userlist /path/to/userlist.yaml]
```

**GUI**
- **Settings** has the row **Plugins: sort with LOOT masterlist (Sync Plugins)** (default `on`; press `Enter`/`Left`/`Right` to toggle and save). Clicking **Sync Plugins** then uses the same masterlist/userlist logic. Status and JSON `report.loot` show how many plugins moved, how many constraints were applied, and any warnings. Set it to `off` (or omit `--loot` on the CLI) to keep the plain category/collection order.

**Masterlist and userlist discovery**
- Masterlist, highest precedence first: explicit `--loot-masterlist`; `MODSMITH_LOOT_MASTERLIST`; `<config>/loot/fallout4/masterlist.yaml` (or `fallout4-masterlist.yaml`); the LOOT cache in the game prefix (`.../drive_c/users/<user>/AppData/Local/LOOT/games/Fallout4/masterlist.yaml`); then the default Steam Fallout 4 prefix, `~/Faugus/*` and `~/.wine` prefixes.
- Userlist (optional): explicit `--loot-userlist`; `MODSMITH_LOOT_USERLIST`; `<config>/loot/fallout4/userlist.yaml`; or `userlist.yaml` next to the masterlist. A userlist entry with `group` overrides the masterlist group; its `after`/`req`/`inc` entries add user rules. Example:
  ```yaml
  groups:
    - name: UserLate
      after: [Late Fixes & Changes]
  plugins:
    - name: MyOverride.esp
      group: UserLate
  ```
- **User has the final say**: the toggle/`--loot` chooses whether LOOT sorting runs; unconstrained plugins keep their existing order; `userlist.yaml` overrides masterlist groups and adds rules; invalid/conditional rules and cycles are reported as warnings and ignored instead of breaking sync.

**What is used from LOOT metadata**
- `groups[].after` chains and transitive group membership (including `default`), with cycles ignored + warning.
- Per-plugin `group`, `after`, `req`, and `inc` (incompatibilities produce warnings); regex plugin names and literal names are both matched case-insensitively.
- Plugin master dependencies (`MAST` subrecords from the deployed `TES4` header) are added as hard load-after edges.
- Masterlist/userlist `msg`, `dirty`, `clean`, `tag`, `url` and file/version conditions are not evaluated; entries carrying a `condition` are skipped with a warning. Unknown groups fall back to `default` with a warning.
- If LOOT sorting is enabled but no masterlist is found, sync keeps the normal order and reports a warning (`LOOT sorting skipped...`).
- The report (`report.loot`) contains `applied`, `masterlist`, `userlist`, `groups`, `metadata_entries`, `constraints_applied`, `plugins_moved`, and `warnings`.

## 7t. Records & Conflicts workspace (xEdit-style browser + safe overrides)

**Merge mod assets (GUI + CLI):** in the **Mods** tab right-click any mod and choose **Merge assets...**. The modal lists Fallout 4 store mods (Right-clicked mod preselected; enabled mods are marked). `Tab` cycles **Name → Filter → source list → enable toggle → MERGE → Close** (Shift+Tab backwards). In the list `↑`/`↓`/`PageUp`/`PageDown`/`Home`/`End` select a mod and `Space` toggles it; selected mods show their merge order `[1]`, `[2]` (later selected mods override earlier paths for case-insensitive duplicate filenames). Click a row to select it, click its left checkbox area to toggle, click the name/filter fields to edit, click the toggle, **MERGE** or **Close**; the wheel scrolls the list. The filter matches name, mod ID and category. The enable toggle defaults on and enables the merged mod last in the selected Fallout 4 profile. **MERGE** runs in a background thread; the dialog stays open, shows `MERGING...`, then reports installed mod ID/title, file counts (copied loose, BA2 archives/entries extracted, overridden, plugins skipped), profile enable status and warnings (or the error); Close/`Esc`/X closes after completion (closing is refused while the merge is running) and the mod list refreshes on success. The CLI equivalent is `modsmith --json mods merge-assets --name "Merged Assets" [--profile <profile>] [--enable] [--dry-run] --mod <id-or-title> --mod <id-or-title>...`. Resolve plugins/records with the Records tools separately. Source order follows the `--mod` arguments (later mods override earlier paths case-insensitively); plugin files (`.esp`/`.esm`/`.esl`) are skipped. Loose scripts (`.pex`/`.psc`), facegen/mesh/texture files are copied; Fallout 4 `.ba2` archives with an embedded filename table are extracted entry-by-entry to loose `Data/` files so the merged mod no longer depends on the source plugin to load its archives. BA2 archives without a filename table are copied unchanged with a warning (they may still require the source plugin to load); game-root files are skipped with a warning. Source mods are never modified.

Phase 2 adds safe single-record override creation with field editing while keeping the source plugins untouched.

**Inspector**
- **Left sidebar:** active plugins in effective load order (`#order name [base/esl/mod] record-count`). Click a plugin to filter conflicts to records it provides; click again to clear the filter; wheel scrolls.
- **Conflict list:** every record provided by at least two active plugins, including base-master overrides. Rows show signature, canonical master-independent FormID key (`owner:XXXXXX`), EDID/FULL if available, provider count, winning plugin and `[ITM]` when the winner is identical to master. Override resolution normalizes FormIDs across master lists, light plugins and ESLs.
- **Detail pane:** provider chain in load order (last = winner) and the selected provider's record subrecords (signature, size, text preview or hex). Click a provider row or use `[`/`]` to select any provider in the chain; the selected row is marked with `>`, the load-order winner with `[WINNER]`. Providers whose record data is byte-identical to the owner/master record are marked `[ITM]` and the detail pane shows an ITM note (identical-to-master / no effective change). Deleted reference records (reference signatures with the Deleted flag `0x20`) are marked `[UDR]`; the plugin sidebar shows `itm:N` and `udr:N` counts. Empty/deleted override records are labelled. Wheel scrolls the subrecord list.
- **Controls:** `Ctrl+F` or `/` focuses search (FormID, EDID, FULL, signature or plugin name; substring, case-insensitive); `Up`/`Down`, `PageUp`/`PageDown`, `Home`/`End` select conflicts/records; `[`/`]` cycle the editable source provider in conflict view; `O` opens the compare/edit columns for the selected conflict provider or browsed record; `B` toggles the all-records browser for the selected mod plugin (also works for single-mod edits with no conflict); `Ctrl+N` creates a new empty base plugin; `C` cleans ITM records from the selected provider's plugin in conflict view; mouse wheel scrolls plugins/list/detail; `F5` or **REFRESH** rebuilds the index in the background (progress shown in the status line); `Esc` clears search, leaves record browser, clears plugin filter, then returns to Mods. All Records/detail/override-dialog text stays readable (workspace base scale 1.42 and dialog 1.40, giving ~14 px minimum instead of 12 px).
- **All-records browser (`B`):** click a mod plugin in the left sidebar and press `B` (official base/DLC plugins are refused). The middle list then shows every record of that plugin — including records that are not conflicts — with signature, raw FormID, EDID/FULL, offset and `[Z]` when compressed. Search with `/` or `Ctrl+F` filters on signature/EDID/FULL/raw or low FormID. `O` opens the compare/edit dialog for that record; if it already participates in a conflict the normal provider columns are shown, otherwise it is edited as a single-provider record. `B` or `Esc` returns to the conflict list.
- **Empty base plugin:** `Ctrl+N` opens a prompt (default `NewBase.esp`; `.esp` = regular plugin, `.esl` = light master). Enter creates a valid empty TES4 plugin as store mod `Base <plugin>` in category `PATCHES`, enabled last in the selected profile; the active base target is also saved in `<store>/state/records_base.json`, so it survives restarting ModSmith. Entering the filename of an existing `Base <plugin>` mod on `Ctrl+N` re-attaches to it. Existing active plugin filenames, other store mod filenames and official base/DLC/Creation Club plugin names are refused. After **Deploy + Sync Plugins** (and `F5`) the empty plugin is active; the status line shows the active base target. While a base is active, `O` defaults to appending to it (see below); `T` in the override dialog switches that save between the base and a new single-record mod. `Ctrl+N` again creates/replaces the active base target. Multiple created/resumed base targets are saved together in `<store>/state/records_base.json`; `F6` cycles the active base target among them (the status line shows the active base).
- **New records (`N`):** with an active base whose master list is already seeded (at least one master), `N` opens a `SIG:EditorID` prompt (e.g. `KYWD:MyKeyword`). ModSmith allocates the next object ID from the base HEDR, writes a new record at the plugin's own master slot, updates `next_object_id`, optionally writes `EDID`, and reports the new raw FormID. Because a plugin's own records occupy the slot at `masters.len()`, later appends that would add a new master slot to a base containing own/new records are refused; finalize the master list before creating records directly in the base. Then run **Deploy + Sync Plugins**, `F5`, browse the base with `B` and use `O`/`A` to add or edit its fields.

**Create Override (Phase 2)**
- Click **CREATE OVERRIDE (O)** in the detail header or press `O` with a conflict selected. The dialog copies the **editable provider** (click its row or cycle with `[`/`]`); overriding an earlier/non-winning provider and enabling the new patch last effectively picks that version as the conflict winner after deployment. The dialog shows:
  - `Plugin file (.esp / .esl)` — target filename for a new mod (`.esl` sets light/ESL flags; `.esp` writes a regular plugin);
  - `Record flags` — editable `0x` hex value (the compressed bit is always cleared on write);
  - an **xEdit-style side-by-side subrecord table**: rows are the union of subrecords aligned by signature + occurrence (`FULL[2]` when repeated), columns are providers in load order. The `REF` column (column 1) is always the record's master/owner plugin; when the owner is an official base-game/DLC/CC plugin (`Fallout4.esm`, DLC, CC), column 1 instead defaults to the chosen source mod and `R` cycles the reference between non-base mod columns. `EDIT*` marks the editable source column (the provider selected before `O`); the source may be the reference column (typical single-mod edit) or another column. Cells differing from the reference are amber; cells missing in a column show `-`; edited source cells show `*` in cyan.
- **Decoded values:** common fields are shown and edited symbolically instead of raw hex:
  - flags: `CELL` `DATA` (cell flags), `WRLD` `DATA`, `REFR` `FNAM` (map marker flags: Visible / Can Travel To / Show All Hidden / Use Location Name), `CONT` `DATA` (container flags in the first byte), `FURN` `FNAM`;
  - enum: `GLOB` `FNAM` (Short/Long/Float/Boolean);
  - record flags row: active named flags are shown after the hex value for `REFR`, `ACHR`, `CELL`, `WRLD`, `CONT`, `FURN`, `ARMO`, `ALCH` and `NPC_` records.
  Pressing `Enter` on a decoded field pre-fills its symbolic value. Flags accept names separated by `|` or `,` plus `none`; enums accept the name, decimal or `0x` value; `hex: BYTES` always forces exact raw bytes. Fields with unknown bits or no schema stay text/hex.
- `Up`/`Down` selects a row; `Enter` or `Space` enters edit mode on the selected field in the `EDIT*` source column: text/zstring fields are edited as text; binary fields accept hexadecimal bytes and must keep their exact byte length. `Enter` applies, `Esc` cancels the edit. When the selected field exists in another column but not yet in `EDIT*` (cell `-`), `Enter` copies that field from the `REF` column (or the first provider that has it) into the override copy and marks it `*`; press `Enter` again to edit it. `C` copies the selected field's value from the `REF` column into the source even when the source already has that field (useful for resolving to the master/reference value). `A` opens an add-subrecord prompt: `SIG:HEXBYTES` (raw hex, e.g. `DATA:00 01`), `SIG:hex:HEXBYTES` or `SIG:text:TEXT` (text gets a trailing NUL) adds a new subrecord to the editable override copy; `XXXX` is refused because large fields are wrapped in `XXXX` overflow automatically when written and unwrapped when read. `Delete` removes the selected field from the editable override copy; the row remains visible as `—` when other providers still have it, and can be copied back. `Ctrl+Z` undoes and `Ctrl+Y` or `Ctrl+Shift+Z` redoes field/flag/target edits (up to 50 steps); cancel with `Esc` discards the undo history without touching source plugins. `R` cycles the reference mod when the master is a base-game plugin; when the master is a mod/custom master the reference is locked to that master. `T` toggles the save target between the active empty base and a new single-record mod.
- `Ctrl+S` or **CREATE OVERRIDE** writes a single-record plugin using the source master list (plus the source plugin as an extra master when the record belongs to that plugin), preserving raw FormIDs, record form version and field order. Compressed source records are decompressed and written uncompressed. The plugin is packed into a new store mod `Override <plugin>`, category `PATCHES`, enabled last in the selected profile. Run **Deploy** and **Sync Plugins**, then `F5` to re-index the deployed records.
- **Appending to an empty base:** when an empty base is active (`Ctrl+N`), `O` opens the same dialog as **Append Record Override** with row 0 showing the base target (`Base <plugin> / <plugin>`); press `T` to toggle row 0 between the active base and a new single-record `Override <plugin>` mod. In append mode, editing row 0 is disabled (press `T` first). `Ctrl+S` or **APPEND TO BASE** adds the edited record to the base plugin, or replaces the existing record with the same signature + raw FormID. Other base records are preserved. Masters are reconciled safely: missing source masters/source plugin are appended at the end of the base master list (refused if the base contains its own/new records at that slot); when a source master ends up at a different index, ModSmith remaps the record header FormID plus known FormID-bearing fields (`KWDA`, `EFID`, `FLST` `LNAM`, `COBJ` `FVPA`/`FNAM`/`YNAM`/`ZNAM`/`CNAM`/`BNAM`/`ANAM`, `ALCH` `ENIT`/`YNAM`/`ZNAM`/`CUSD`, `AMMO` `DNAM`/`YNAM`/`ZNAM`, `ARMO` links/sounds, `REFR`/`ACHR` `NAME`/`XLCN`/`XLRL`/`XOWN`/`XESP`/`XLKR`/`XLRT`/`XEMI`/`XMBR`/`XLYR`/`XRFG`, `WRLD`/`CELL`/`FURN`/`CONT` links, `MISC`/`BOOK`/`ACTI`/`NPC_`/`LVLI`/`STAT`/`WEAP`/`ARMA` direct FormID fields (including `WEAP` `DNAM`/`FNAM`/`CRDT`/`DAMA`, `BOOK` `DNAM`, `CNTO` inventory items, `DAMC` resistances, `APPR` attach slots, `COED` owner) and `CTDA` condition comparison/parameter/reference FormIDs based on the Fallout 4 condition-function table) and then rescans every byte offset against the full object-ID set of each re-indexed slot. If no embedded FormID reference remains, the append succeeds; if one remains in an unknown/unsupported layout, it is refused with a clear error instead of corrupting references. The base mod's `Data/<plugin>` file and metadata hash/size are updated atomically; run **Deploy + Sync Plugins**, then `F5` to re-index. Press `T` to save to a new mod instead if sources use incompatible embedded references.
- **Multi-select & batch append (`Space`, `M`, `P` twice):** `Space` marks/unmarks the selected conflict (`[*]` in the list; status shows the marked count), and `M` clears all marks. With an empty base active (`Ctrl+N`) and a conflict selected, `P` shows a confirmation preview count; a second `P` appends/replaces the selected provider's source plugin records for the marked conflicts if any are marked, otherwise for all currently filtered conflicts. `[ITM]` providers are skipped; incompatible records are collected in `<store>/state/batch_append_last.json` and summarized in the status line while compatible records are still written. The base mod is updated once, then run **Deploy + Sync Plugins** and `F5`.
- **Clean unneeded masters (`Shift+C`):** on the selected provider/plugin, filtered plugin, browsed plugin, or CLI `plugins clean-masters`, ModSmith scans record headers and every byte offset of decompressed field payloads against all object IDs owned by each master. Provably-unused masters are removed, including non-trailing ones: all remaining records get remapped headers plus known FormID fields and a full byte-offset verification; if an unknown/nested layout still references a shifted master, ModSmith falls back to safe trailing-only cleanup and reports skipped unused masters instead of corrupting anything. The result is packed as store mod `Clean Masters <plugin>` in `PATCHES`, enabled last; official base plugins are refused.
**Clean ITM + UDR (Phase 3)**
- Select any provider in a mod plugin that has cleanup candidates (the plugin sidebar shows `itm:N` and/or `udr:N`; provider rows show `[ITM]`/`[UDR]`) and press `C` (the detail pane shows a "Press C to clean..." line with both counts). `C` also works from the all-records browser (`B`) on the browsed mod plugin, and in conflict view when a plugin is filtered even if it has no remaining conflict rows, so UDR-only plugins can be cleaned too. ModSmith writes a cleaned copy of that whole plugin:
  - ITM records (identical to owner/master) are removed and groups that become empty are pruned; HEDR's record counter is lowered;
  - deleted reference records (`REFR`/`ACHR`/`ACRE`/`PHZD`/`PGRE`/`PMIS` with Deleted flag `0x20`) are undeleted by clearing `0x20` and setting the Initially Disabled flag `0x800`; their data is preserved;
  - all other record bytes remain byte-identical.
- The cleaned plugin is packed as store mod `Cleaned <plugin>` in category `PATCHES`, enabled last in the selected profile; it keeps the original filename, so after **Deploy** it replaces the original plugin on disk. The source plugin/mod is never modified; official base plugins are refused. Run **Deploy + Sync Plugins**, then `F5` to re-index.
- Deleted NAVM records (`NAVM` with Deleted flag `0x20`) are detected and counted as `navm:N` in the plugin sidebar and shown as `DELETED NAVM` in provider detail. When `C` would clean a plugin with deleted NAVM records, an extra warning confirmation appears: `ENTER`/`Y` deletes those NAVM records from the cleaned copy and cleans it; `S` cleans without touching NAVM; `Esc`/`N` cancels. This is intentionally explicit because deleting navmeshes can affect navigation/NAVI links and requires manual undo or Creation Kit/NAVI repair; the source plugin is never modified. CLI: `--delete-deleted-navmeshes` requires `--yes`; reports include `deleted_navmesh_count` and `removed_deleted_navmeshes`.
- Offsets come from the active index, so refresh with `F5` first after any plugin change.
- **Limits:** cleaning removes ITM records and fixes UDR reference flags; deleted NAVM records are detected/reported and can be deleted only after the extra warning confirmation (or CLI `--delete-deleted-navmeshes --yes`) because navmesh damage cannot be automatically undone; unused masters are removed when header/field remapping can be verified at every byte offset; non-trailing unused masters fall back to report-only/trailing-only when an unknown nested layout would need remapping; raw `0xFE` light-master FormIDs are rejected (normal ESL own/override records use their normal master-index FormIDs and work); creating FormIDs and new records in a base is supported once its master list is fixed, using xEdit-compatible low-12-bit IDs starting at `0x800` for `.esl` targets and low-24-bit IDs starting at `0x800` for `.esp`; FormID remapping of references inside arbitrary subrecord payloads is covered for the known field layouts listed above and verified by a full byte-offset rescan; unknown nested layouts are refused instead of guessed. Merging external scripts/BA2/facegen/navmesh assets is not implemented; decoded field schemas cover the common fields listed above while other fields are edited as text or hex bytes. Source plugins are never modified.

CLI equivalents for the record tools:

```sh
# list all records of a mod plugin (not only conflicts)
modsmith --json plugins records --profile fallout4 --plugin "slocumsjoe-extras.esp" \
    [--filter <text>] [--limit 200] [--loot]

# dry-run or write/install ITM+UDR cleaning
modsmith --json plugins clean --profile fallout4 --plugin "slocumsjoe-extras.esp" \
    [--dry-run] [--out cleaned.esp] [--install-mod] [--loot] \
    [--delete-deleted-navmeshes --yes]

# create a new record with allocated FormID in a base plugin
modsmith --json plugins new-record --profile fallout4 --base-plugin SlocumJoePatch.esp \
    --signature KYWD --editor-id MyKeyword [--set "CNAM:text:Tag"] [--flags 0x0]

# remove provably-unused trailing masters
modsmith --json plugins clean-masters --profile fallout4 --plugin "slocumsjoe-extras.esp" \
    [--dry-run] [--out cleaned-masters.esp] [--install-mod] [--loot]

# copy a conflict provider into an override, optionally editing fields/flags,
# writing a file, installing a PATCHES mod, or appending into a base plugin
modsmith --json plugins override --profile fallout4 \
    --key "Fallout4.esm:00123456" [--source-plugin "slocumsjoe-extras.esp"] \
    [--set "DATA:hex:0102"] [--delete OLDX] [--flags 0x00000000] \
    [--plugin-name MyOverride.esp] [--out override.esp] [--install-mod] \
    [--base-plugin SlocumJoePatch.esp] [--loot]
```

Read-only conflict index:

```sh
modsmith --json plugins conflicts --profile fallout4 --limit 20 [--filter <text>] [--loot] \
    [--game-path <path>] [--prefix-path <prefix>]
```

JSON includes `plugins`, `scanned_records`, `total_conflicts`, `matching_conflicts`, the limited `conflicts` (providers with plugin order/name, raw FormID, offset, signature, identifiers) and `warnings`. On the reference Fallout 4 setup this indexed 299 active plugins / ~2.48M records in a few seconds and found ~64.7k multi-provider records.

## 7u. MenuMaker: custom Fallout 4 workshop menus

MenuMaker creates custom tiles in the Fallout 4 workshop build menu from existing workshop `COBJ` recipes, without editing the source plugins or mods.

**MenuMaker tab (GUI)**
- Click the **MenuMaker** tab (Fallout 4 profiles; hidden for Cyberpunk 2077/Starfield profiles). `--start-workspace menu` opens it directly. The tab scans the active profile in a background thread (base game, DLC, Creation Club and enabled store mods) and lists workshop menu items (`COBJ` records whose `BNAM` is a `WorkshopWorkbench*` keyword or whose `FNAM` filter keyword is in the `WorkshopMenuMain` FLST tree). Each row shows the item name, source mod/plugin, workbench and existing menu path; the right pane shows a **textured 3D front-view preview** rendered offscreen from the created object's model (`MODL`, resolved from loose Data/store files or game BA2 archives) plus diffuse textures resolved from the shape's `.bgsm`/`.bgem` material (`sDiffuseTexture`/diffuse DDS) or embedded NIF texture paths, with alpha cutout for transparent textures and a straight-on front camera (+Y faces the viewer), followed by source, workbench, existing menu, model path and description. If no diffuse texture is available the shape falls back to the solid preview color; models with no readable NIF show a placeholder. Texture/material lookups reuse a lazily-opened BA2 cache per profile so selecting additional items does not re-open every archive.
- **Custom menus (left):** `N` or **+ New menu... (N)** opens a name prompt (max 80 characters). `[` / `]` or clicking a row switches the selected menu; the lower list shows that menu's configured items with an **x** button to remove one. `D` deletes the selected custom menu after an `ENTER / Y` confirmation (`ESC` / `N` cancels).
- **Catalog (middle):** `Ctrl+F` or `/` focuses search (name, editor ID, key, source mod/plugin, workbench, existing menu path; multiple terms = AND). `↑`/`↓`/`PageUp`/`PageDown`/`Home`/`End` select; wheel scrolls; click a row to select it, click **+ Add** / **- Remove** (or press `Space`/`Enter`) to toggle the selected item in the selected custom menu. `F5` rescans the profile catalog and rebuilds the generated plugin; `Esc` clears search or returns to Mods.
- **Generated plugin:** MenuMaker keeps its state in `<store>/state/menumaker.json` and writes/reuses a store mod named **MenuMaker** (category `OVERWRITE`) containing `ModSmith_MenuMaker.esp`. Creating a menu enables that mod last in the selected profile. Each custom menu is generated as a top-level recipe-filter `KYWD` (`FULL` = menu name) plus an `ARTO` preview icon linked to that keyword (`KWDA`; model from the first configured item's `MODL`, falling back to the vanilla `Interface\Workshop\Icon_Resources.nif`). Duplicated `COBJ` recipes get unique editor IDs and `FNAM` pointing at the custom menu keyword. The override of `WorkshopMenuMain` preserves existing menu entries and appends each custom menu keyword directly as a top-level entry; using a keyword directly (instead of a per-menu `FLST` whose first keyword is also the recipe filter) avoids the Fallout 4 Next-Gen formlist first-keyword display trap where items attached to the display keyword stay hidden. Masters are `Fallout4.esm` plus each active source plugin (and its masters); FormIDs in copied COBJ fields are remapped to the generated plugin's master slots. Source mods/plugins are never modified. Run **Deploy** and **Sync Plugins** afterwards to make the generated plugin active in Fallout 4.
- **Orphan check / removed mods:** when a mod is removed from the store (right-click → **Remove mod from store...**), ModSmith immediately prunes its MenuMaker items from state and rebuilds the generated plugin so no orphan item is left in a custom menu (the status line reports how many orphan items were removed). A disabled/inactive source mod's items are kept in state for later re-enabling but are temporarily omitted from the generated plugin and reported as inactive; `F5` refreshes after re-enabling. CLI `menumaker check` performs the same prune/rebuild check.
- **Readability:** the MenuMaker workspace uses the same 1.42× base text scale as Records (~14 px minimum at the normal window size) and dialogs/confirmations use the shared readable dialog scale.

**CLI parity**
```sh
# list workshop items in a profile (filter substring; limit 0 = all)
modsmith --json menumaker items --profile fallout4 --filter chair --limit 50

# create a custom menu (enabled last in the profile unless --no-enable)
modsmith --json menumaker create --name "My Chairs" --profile fallout4

# add items by catalog key, editor ID or exact item name (repeatable --item)
modsmith --json menumaker add "My Chairs" --profile fallout4 \
    --item "fallout4.esm:23843b" --item "workshop_co_Beachchair"

# remove one item, delete a whole menu, inspect state
modsmith --json menumaker remove "My Chairs" --item "fallout4.esm:23843b" --profile fallout4
modsmith --json menumaker delete "My Chairs" --profile fallout4
modsmith --json menumaker menus

# prune removed-mod orphans + rebuild, or force rebuild after source changes
modsmith --json menumaker check --profile fallout4
modsmith --json menumaker rebuild --profile fallout4

# render a textured front-view preview PNG for an item (uses its created object's model + materials/textures)
modsmith --json menumaker preview --profile fallout4 --item "fallout4.esm:23843b" \
    --out /tmp/chair.png --width 512 --height 384
```

**Limits and notes**
- The generated plugin exposes existing workshop menu items; it does not create new buildable objects, scripts, perks or crafting recipes. Duplicating a recipe adds the item to the custom menu while leaving the original recipe in its original menu.
- Source plugins that are regular `.esp` files are supported as masters without requiring ESM/ESL conversion: the generated plugin is enabled last in `OVERWRITE`, so Fallout 4 loads the source plugins first. Keep source plugins enabled and before `ModSmith_MenuMaker.esp` in the load order; avoid re-saving the generated plugin in the Creation Kit while it references regular-ESP masters (the CK can strip non-ESM masters). Items whose source plugin is inactive in the profile are skipped until their mod is enabled again (a MenuMaker rescan/rebuild or `menumaker check` refreshes the plugin).
- The generated plugin overwrites `WorkshopMenuMain`, preserving entries from the current winning record and appending custom menus at the end; other mods loading later may override the root menu list.
- 3D previews require a model path on the created object and a readable NIF (loose files or game Data/store BA2 archives); diffuse textures come from the shape material's diffuse map (`BGSM`/`BGEM`, binary or Material Editor JSON) or embedded NIF texture paths, and missing/unsupported textures fall back to the solid preview color. Previews use a straight-on front view (fallback when the model has no UVs is untextured). MenuMaker has been validated with catalog, plugin-structure, CLI, GUI, textured front-view rendering and orphan-cleanup tests, but **not yet launched inside Fallout 4** on this machine.

## 7v. MenuRepair: Fallout 4 workshop menu list repair

MenuRepair inspects the vanilla Fallout 4 workshop build menu FormID lists (`FULL`/`FLST` records whose editor ID starts with `WorkshopMenu`) and detects load-order breakage such as an old plugin overriding `WorkshopMenuMain` without later DLC/Creation Club entries. It is headless/CLI-only and never modifies source mods.

**GUI (Mods toolbar, Fallout 4 profiles only)**
- A **MenuRepair...** button appears on the Mods toolbar when the selected profile is Fallout 4 (`fo4`). It is intentionally multi-step: clicking the button opens a modal dialog, scans the active profile, and shows what is broken. There is **no default scope**: click **MAIN** (`WorkshopMenuMain` only — restores missing Raider/Creation Club entries) or **FULL** (all `WorkshopMenu*` lists needing repair, including dropped additions), then click **APPLY**. APPLY is disabled/dim until a scope is selected and a scan succeeded. Click **CANCEL**, **Esc**, or the window **X** to close without changing anything.
- **APPLY** creates/updates the `MenuRepair` store mod and enables it last in the profile, refreshes the Mods list, and selects the generated mod; it does **not** deploy or launch. The status bar shows the result and tells you to click **Deploy**, then **Sync Plugins** (or click **Play**), afterwards. Errors (for example a scan failure) stay in the dialog so nothing is partially written. Keyboard shortcuts in the popup: `M`/`1` = Main, `F`/`2` = Full, `Enter` = Apply (only after a scope is chosen), `Esc` = cancel.
- **Background jobs:** while Deploy, Sync Plugins, Purge, Play or another mods operation is running, the profile **Play** buttons are greyed out (the active Play button shows `...` only while Play itself is launching) so clicking Play cannot race the job. The busy/progress status line and the final "deploy finished" message keep drawing while an unfocused but visible window is open, so you still see progress after clicking another window; a fully occluded/minimized window redraws when it becomes visible again.

**Check**
- `modsmith menurepair check --profile <profile>` scans the base game/DLC/CC plugins plus every active store plugin for that profile (including generated `ModSmith_MenuMaker.esp`). For every vanilla `WorkshopMenu*` list it reports the winning provider, every provider's entry count, missing vanilla entries, added entries and duplicates.
- The summary lists menus needing repair and `--all` also prints healthy vanilla menus in human output. JSON always contains every checked menu with `providers`, `missing_vanilla`, `dropped_additions`, `duplicates`, `merged_entries` and `needs_repair`.
- A **full replacement** is a winning list that contains none of the vanilla entries (for example USO replacing `WorkshopMenu01Raider` with its own `USO Integrated` menu). These are reported as `full_replacement` and are not auto-repaired by `apply`; only partial/missing vanilla entries, duplicates and additions dropped by a later override are repaired. This keeps deliberate overhauls intact while restoring broken parent lists such as `WorkshopMenuMain`.

**Apply / generated patch**
- `modsmith menurepair apply --profile <profile>` builds a generated store mod named **MenuRepair** (category `OVERWRITE`) containing `ModSmith_MenuRepair.esp`, writes/updates it, and enables it last in the profile (use `--no-enable` to skip enabling, or `--dry-run` to preview without writing anything).
- For each selected menu needing repair, the generated `FLST` override contains the vanilla base entries in their original order followed by every provider's additions in load order, de-duplicated. All referenced entry plugins are added as masters with remapped FormIDs; the generated plugin is limited by Fallout 4's 254-master limit.
- State is stored in `<store>/state/menu_repair.json`. Re-running `apply` updates the same generated mod instead of creating a duplicate; if no menus need repair it writes nothing. Use `--menu <key|editor id|name>` (repeatable) to target a subset.
- After `apply`, run `modsmith deploy --profile <profile>` and `modsmith plugins sync --profile <profile>` (or `modsmith play`, which does both) to deploy the generated plugin into the game's `Data` folder and sync `Plugins.txt`. Re-run `menurepair check` after deploying to verify; because the patch mod is category `OVERWRITE` and enabled last, it wins over earlier `WorkshopMenuMain` overrides.

**Limits**
- MenuRepair checks plugin records only (`FLST` lists); runtime menu injection/repair from script frameworks such as Settlement Menu Manager or Workshop Framework cannot be seen in plugin files. Duplicate detection is per winner list; runtime duplicates need Workshop Menu Fixer or SMM.
- The generated patch restores/merges list entries; it does not fix disabled/missing COBJ recipes or script-launched menu behavior. Run `menurepair check` after enabling/disabling mods because winners and additions change with load order.

## 7w. Bethesda INI Editor (Fallout, Skyrim, Starfield, ...)

**File → Game INI Editor... (Bethesda)** opens a safe INI browser/editor for Bethesda games, independent of the selected FO4/CP2077 profile (it also works for games that ModSmith does not manage as mod profiles). Starfield profiles are limited to mod management and collections in the GUI, so Starfield is not listed in this editor; Starfield collection INI tweaks are still applied automatically on collection install/import, and the generic CLI `ini` commands remain available. Supported game ids and default `Documents/My Games/<folder>` names:
- `fo4` — Fallout 4 (`Fallout4.ini`, `Fallout4Prefs.ini`, `Fallout4Custom.ini`)
- `starfield` — Starfield (`Starfield.ini`, `StarfieldPrefs.ini`, `StarfieldCustom.ini`)
- `skyrimse` — Skyrim Special Edition / AE (`Skyrim.ini`, `SkyrimPrefs.ini`, `SkyrimCustom.ini`; alias `skyrim`)
- `skyrimle` — Skyrim original (`Skyrim.ini`, `SkyrimPrefs.ini`)
- `skyrimvr` — Skyrim VR
- `fallout3` — Fallout 3
- `falloutnv` — Fallout: New Vegas (`Fallout.ini`, `FalloutPrefs.ini`, `FalloutCustom.ini`)
- `oblivion` — The Elder Scrolls IV: Oblivion (`Oblivion.ini`)
- `morrowind` — The Elder Scrolls III: Morrowind (`Morrowind.ini`; usually needs a manual folder, see below)

The dialog lists every game with `[-]` when an INI folder was found (or `[!]` when not) and all `.ini` files found in that folder; preferred game files are sorted first. Detection order is: manual INI folder from config (`modsmith ini set-dir <game> <dir>`), the game's configured/Steam Proton prefix (`compatdata/<appid>/pfx/drive_c/users/<user>/Documents/My Games/<folder>`), then `~/Documents/My Games/<folder>`. If no folder is found (or you use Wine/Proton outside Steam), select the game header and press `D` (or click it) to enter the folder containing the game's INI files; an empty value clears the manual folder. `C` clears the manual folder immediately. The custom folder is stored in `config/game_paths.json` under `games.<id>.ini_dir`.

**Controls**
- `Tab` / `Shift+Tab` cycles focus **file list → filter → entries**; click a game/file/filter/entry to focus it.
- **File list:** `↑`/`↓`/`PageUp`/`PageDown`/`Home`/`End` select; `Enter`/`Space`/click loads a file (or opens the folder prompt on a game header); `D` sets a folder; `C` clears the manual folder; `F5` reloads folders/files (and the current file if it still exists). The left list marks the loaded file with `*`.
- **Filter:** `Ctrl+F` or `/` focuses it; typing filters entries live on section, key and value (AND terms, case-insensitive); `Backspace`, `Space`, `Ctrl+V` paste; `Enter` moves to the entries; `Esc` clears the filter first, then closes the dialog.
- **Entries:** `↑`/`↓`/`PageUp`/`PageDown`/`Home`/`End` select; `Enter` or `E` opens a value prompt pre-filled with the current value (empty values are allowed); `A` opens the add prompt (`Section:Key=Value`, e.g. `Archive:bInvalidateOlderFiles=1`); `Delete` removes the selected key after an `ENTER`/`Y` confirmation (`Esc`/`N` cancels); `R` restores the INI file from its `.modsmith.bak` after confirmation; `P` opens the built-in preset picker for the loaded game; `/` focuses the filter. Mouse wheel scrolls the file list or entries; the detail line shows the selected `section.key = value`.
- The message line at the bottom reports file metadata (encoding, line ending, entry/section count, warnings), load errors, edits with backup path, or failed operations.

**Safety**
- Writes are atomic (temporary file in the same directory, then rename) and preserve the original text encoding (UTF-8, UTF-8 BOM, UTF-16 LE/BE) and line endings (CRLF/LF). Invalid UTF-8/UTF-16 or invalid section/key/value input is refused rather than converted lossily.
- Before each write the previous file is copied to `<file>.modsmith.bak` (one-step backup; each save replaces that backup with the then-previous version). `R` restores that backup atomically. Restoring or saving never modifies other files.
- Comment lines, blank lines, key order and untouched lines are preserved. Editing one existing key replaces that key's line (`key=value`), so an inline comment on that specific line is not preserved; add new keys go inside the first matching section (or a new section is appended). Removing a key deletes its line(s); an empty section header is left in place.
- Missing files are not created by the GUI (load/edit only existing files; CLI `ini set --create` can create a file explicitly). No bets are made about game-specific meaning: values are edited raw, with no automatic validation or presets yet.

**CLI**
```sh
# detect folders and list INI files for all games
modsmith --json ini games

# show an INI file (optionally filter section/key/value)
modsmith --json ini show --game fo4 --file Fallout4Custom.ini [--filter archive]
modsmith --json ini show --path "/path/to/My Games/Skyrim Special Edition/Skyrim.ini"

# set/add and remove keys (dry-run first if desired)
modsmith --json ini set --game fo4 --file Fallout4Custom.ini \
    --section Archive --key bInvalidateOlderFiles --value 1 [--dry-run]
modsmith --json ini remove --game fo4 --file Fallout4Custom.ini \
    --section Archive --key bInvalidateOlderFiles [--dry-run]

# restore the previous file from <file>.modsmith.bak
modsmith --json ini restore --game fo4 --file Fallout4Custom.ini [--dry-run]

# set/clear a manual INI folder for any supported game (Skyrim etc.)
modsmith --json ini set-dir skyrimse "/path/to/My Games/Skyrim Special Edition"
modsmith --json ini set-dir skyrimse --clear
```
`--path <file.ini>` works as an alternative to `--game/--file` for any plain INI file. `ini set --create` explicitly creates a missing file (parent folders are created as needed). `show` and edit reports include path, encoding, line ending, sections/entries, old/new value, changed/dry-run status, removed line count, backup path and parse warnings.

**Starter presets (`P` in the editor / `modsmith ini presets` / `ini apply-preset`)**
These are conservative built-in starter tweaks — not the full BethINI database. Press `P` in the INI editor to open a preset picker for the loaded/selected game; `↑`/`↓` selects a preset, the pane previews every target file and `[Section] key=value`, `Enter`/`Space` opens an explicit confirmation (`ENTER`/`Y` applies, `Esc`/`N` cancels), and after applying the file list/document refresh with a summary message. Applying writes **once per file** (all keys of the preset together), creates one `.modsmith.bak` of the previous file first, and skips unavailable target files unless the preset explicitly marks `create_missing`.
- `fo4`:
  - `modding-ready` — writes/creates `Fallout4Custom.ini` with `[Archive] bInvalidateOlderFiles=1` and `sResourceDataDirsFinal=` (loose Data files; creates the file if missing).
  - `performance` / `balanced` / `quality` — edits `Fallout4Prefs.ini`: `[Display] iShadowMapResolution` = `1024` / `2048` / `4096`, `fShadowDistance` and `fDirShadowDistance` = `6000.0000` / `12000.0000` / `20000.0000`, `[Grass] fGrassStartFadeDistance` and `fGrassMaxStartFadeDistance` = `3000.0000` / `5000.0000` / `7000.0000`, `fGrassMinStartFadeDistance=400.0000`.
- `starfield`:
  - `modding-ready` — writes/creates `StarfieldCustom.ini` with the same `[Archive]` loose-file keys. Because Starfield profiles are limited to mod management/collections in the GUI, this preset is applied with the CLI (`modsmith ini apply-preset --game starfield --preset modding-ready [--dry-run]`) or via collection INI tweaks, not from the GUI preset picker.
- `skyrimse` / `skyrimle`:
  - `performance` / `balanced` / `quality` — edits `SkyrimPrefs.ini`: `[Display] iShadowMapResolution` = `1024` / `2048` / `4096`, `fShadowDistance` = `2500.0000` / `4000.0000` / `8000.0000`, `[Grass] iMinGrassSize` = `80` / `60` / `40`.
- Other supported games have no built-in presets yet (raw editing still works).
CLI:
```sh
modsmith --json ini presets [--game fo4]
modsmith --json ini apply-preset --game fo4 --preset performance --dry-run
modsmith --json ini apply-preset --game fo4 --preset performance
```
The report lists per file `changed/created/backup_path` and per edit `section/key/old_value/new_value/changed`; a repeated apply reports no changes and creates no new backup. These starter values are not verified in-game across all games yet; use `--dry-run` and edit raw values/preview first.

**Limits:** this is the safe read/edit/backups layer plus the starter presets above. The full BethINI preset database, per-setting validation/descriptions and game-version-specific tuning are **not** included yet; values are edited raw and presets are simple key/value sets. ModSmith does not manage Skyrim/Fallout 3/NV/Oblivion/Morrowind as mod profiles (only their INI files can be edited). Tested live by reading the installed Fallout 4 INI folder and the local Starfield Proton prefix (`StarfieldPrefs.ini`); `modding-ready`, editing/add/remove/restore, starter presets and custom folders were tested on isolated files; no real Skyrim installation was present for live detection testing.

## 7x. Precombines Baker integration and precombine audit

ModSmith can manage an externally installed **Precombines Baker** (Nexus Fallout 4 mod 111987) and report which Fallout 4 cells have references changed by the active load order. ModSmith does not bundle, rewrite or copy the mod or its source code; install it as a normal Fallout 4 mod and deploy it.

### What the integration detects

Fallout 4 only (profile game `fo4`). Files expected inside the Fallout 4 `Data` folder:

- `F4SE/Plugins/RuntimeBaker.dll`
- `F4SE/Plugins/RuntimeBaker/RuntimeBakerOffline.exe`
- `F4SE/Plugins/RuntimeBaker.ini`
- optional `MCM/Config/RuntimeBaker/config.json` and `MCM/Settings/RuntimeBaker.ini`

F4SE (`f4se_loader.exe` in the game root) is also checked. `RuntimeBaker.ini` is the effective configuration; when `Data/MCM/Settings/RuntimeBaker.ini` exists and contains a key, it overrides the same key from the plugin INI. ModSmith reads that layering and updates both files when you change a setting that is overridden in the MCM file.

Status also resolves the cache location from `iCacheLocation` (`0` next to `Fallout4.exe` as `Runtime Baker Cache`, `1` `%LOCALAPPDATA%\RuntimeBaker` in the detected prefix, `2` the `sCacheFolder` path) and warns about known compatibility problems found in the active profile:

- `PRP.esp`/PRP precombine patches: Precombines Baker replaces them; disable `PRP.esp` (keep only `PPF.esm` if you want its base mesh/flicker fixes).
- BROC/CBRO/Room Bounds and Portals / `No PreVis and PreCombines for Interior Cells`: incompatible, disable.
- Precombine/Previs Guardian and Precombines Runtime Breaker: no longer needed, remove.
- Scrap Everything/Spring Cleaning: supported (rebuilt settlement cells leave scrappable objects out).

These findings are advisory warnings only; ModSmith never changes your load order or plugins for them.

### CLI

```sh
modsmith precombines status --profile fallout4 [--game-path <path>] [--prefix-path <path>]
modsmith precombines config --profile fallout4 show
modsmith precombines config --profile fallout4 set <setting> <value> [--dry-run] [--yes]
modsmith precombines offline --profile fallout4 [--dry-run] [--yes] [--wait] [-- <extra args>]
modsmith precombines audit --profile fallout4 [--limit 200] [--game-path <path>] [--prefix-path <path>]
```

- `status` prints installation/version, paths, cache path, effective settings, deployment state, warnings and notes. `--json` returns the same data.
- `config set` changes one curated setting in `Data/F4SE/Plugins/RuntimeBaker.ini` (and in `Data/MCM/Settings/RuntimeBaker.ini` when that file already contains the same key). A backup `*.ini.modsmith.bak-<unix>` is made before writing; writing requires `--yes` unless `--dry-run`. Accepted setting names (INI key names also work):

| Setting | INI key | Values |
| --- | --- | --- |
| `enabled` | `[General] bEnabled` | `0`/`1` |
| `status-overlay` | `[General] bStatusOverlay` | `0`/`1` |
| `cache-location` | `[Cache] iCacheLocation` | `0` game folder, `1` `%LOCALAPPDATA%\RuntimeBaker`, `2` custom `sCacheFolder` |
| `cache-folder` | `[Cache] sCacheFolder` | path string (max 240 chars; `%LOCALAPPDATA%` supported; `%MO2%`/`%VORTEX%` reported unresolved) |
| `compress-files` | `[Cache] bCompressFiles` | `0`/`1` |
| `settlements` | `[Features] bSettlements` | `0`/`1` |
| `bake-mode` | `[Pipeline] iBakeMode` | `0` in-game, `1` offline only |
| `bake-previs` | `[Pipeline] bBakePrevis` | `0`/`1` |
| `optimize-intact-cells` | `[Pipeline] bOptimizeIntactCells` | `0`/`1` |
| `bake-during-play` | `[Pipeline] bBakeDuringPlay` | `0`/`1` |
| `previs-quality` | `[Pipeline] iPrevisQuality` | `0` Fast, `1` Exact, `2` Fast then Exact (aliases `fast`, `exact`, `fast-then-exact`) |
| `previs-menu-threads` | `[Pipeline] iPrevisMenuThreads` | `0` auto, or `1`..`64` |

Unknown keys are left untouched. Missing keys keep Precombines Baker's documented defaults, which ModSmith shows for a fresh install.

- `offline` runs `Data/F4SE/Plugins/RuntimeBaker/RuntimeBakerOffline.exe` through Proton (`proton run Z:\...\RuntimeBakerOffline.exe ...`) with `STEAM_COMPAT_DATA_PATH`, `STEAM_COMPAT_APP_ID=377160` and the Steam client path. **Deploy the profile first**: a real run refuses unless the deployment is current. Without `--yes` it refuses to launch an external executable; `--dry-run` prints the planned command without running it. By default the process is detached; `--wait` waits and reports its exit code and tail output. Extra arguments after `--` go to the Offline Baker (for example `-- --author MyMod.esp --companion` or `-- --help`; see the mod's own documentation). The integration does not pass undocumented flags for you.
- `audit` is ModSmith's own read-only plugin scanner (see below).
- `probe` (step 3a research, read-only): `modsmith precombines probe --profile fallout4 --cell <EditorID|FormID|key> [--cell ...]`. It resolves the active winning CELL record, parses its `XCRI` precombined mesh hashes and `(REFR -> mesh hash)` reference pairs, resolves `RVIS`, and verifies the expected `Meshes/PreCombined/<cell8>_<hash>_OC.NIF`, `<cell8>_Physics.NIF` and `Vis/<owner>/<uvd8>.UVD` entries in loose `Data` and the base `Fallout4 - MeshesExtra.ba2` / `Fallout4 - Meshes.ba2` archives. Format findings and the Broadway Diner / Red Rocket / Sanctuary baseline are in `docs/precombines/FALLOUT4_PRECOMBINES_FORMAT.md`. No files are written.
- `plan` (step 3b research, read-only): `modsmith precombines plan --profile fallout4 --cell <EditorID|FormID|key> [--cell ...]`. Reads base `Fallout4.esm` CELL/REFR/STAT/SCOL records, applies the conservative temporary-reference eligibility rule, resolves source models in base mesh archives, and compares the result against the shipped XCRI pairs. No files are written; active mod overrides are not merged yet. Optional `--scrap-opt-in debris,foliage,props,vehicles,structures,workshop_objects` (or `all-except-terrain`) marks selected eligible categories as leave-uncombined scrap candidates in the read-only report; `terrain` and `unknown` are always protected. The GUI equivalent exposes six `[Safe scrap]` ON/off rows (`debris`, `foliage`, `props`, `vehicles`, `structures`, `workshop_objects`) in **File → Settings → Precombines Baker: status, settings & audit**; toggle with Left/Right or Enter, then **Save settings** to persist the opt-in in GUI settings (terrain/unknown are always protected and not toggleable). The GUI dialog currently only stores/reports these choices; it does not generate precombines or scrap recipes yet. For the first own builder test: `modsmith precombines build --profile fallout4 --cell Gluttonydiner [--cell ...] --name "Precombine Test" [--dry-run] [--enable-in fallout4]` overlays active profile winning CELL/REFR/object records and writes inline `BSTriShape` `_OC.NIF` files to a new `PATCHES` mod; cells whose winning CELL drops XCRI/PCMB are skipped, and deleted refs are omitted from rebuilt geometry. The dialog action **Build inline precombine test mod (6 test cells)** runs it in the background for Gluttonydiner/SanctuaryExt/RedRocketExt/RedRocketExt02/RedRocketCaveExt/RedRocket01. It does not touch Physics/UVD/XCRI records and rejects non-empty scrap opt-in.

**Choose one precombine system.** ModSmith's internal precombine builder and Precombines Baker's runtime are mutually exclusive — never run both on the same profile. The internal builder refuses while Precombines Baker is active (`bEnabled=1`); `precombines config set enabled true` refuses while internal precombine mods are enabled in the profile; and `precombines status` / the status dialog warn if both are active (for example after a manual INI edit or MCM change). To switch: either disable the internal precombine mods (or do not build them) and use Precombines Baker, or disable the Precombines Baker mod / set `enabled=0` (and restart Fallout 4) and use the internal builder.

### GUI

Open **File → Settings...** and scroll to the bottom row **Precombines Baker: status, settings & audit (Enter)**. It opens a dialog for the currently selected Fallout 4 profile:

- header: installation/version status, INI path, cache found/not found, deployment current/not current and the resolved cache path;
- rows for the 12 settings above: `↑`/`↓` selects, `←`/`→` or `Enter` changes a value; changed rows are marked `*` against the saved effective value; `cache-folder` is read-only in the dialog (use `precombines config set cache-folder <path> --yes` for a custom path);
- **Save settings**: writes changed values with the same backup/MCM behaviour as the CLI;
- **Run Offline Baker via Proton**: starts the Offline Baker detached; requires the mod installed and deployment current; reports why when it cannot start;
- **Refresh precombines audit**: reruns the audit in a background thread; results (counts, top mod, top cell) are shown at the bottom of the dialog;
- status warnings (conflicts, missing files, cache issues) are shown at the bottom; `Esc` or `X` closes the dialog.

`--open-precombines` opens this dialog directly on startup (smoke tests/agents).

### Precombine impact audit

`precombines audit` scans active non-base Fallout 4 plugins and reports cell references that the effective load order changes relative to the master/owner records. It is a diagnostic, not a precombine builder: it does not generate meshes, visibility or plugins and does not touch any files.

- It groups record occurrences by plugin GRUP context: interior cell children (`GRUP` type 6/8/9/10 label = cell FormID) and exterior world children (type 1 label = worldspace FormID), then normalizes FormIDs through each plugin's master list.
- It uses ModSmith's record index to keep only the **effective winning provider** per record and ignores ITM (identical-to-master) overrides. Reference signatures reported are `REFR`, `ACHR`, `ACRE`, `PHZD`, `PGRE` and `PMIS`.
- Per cell it reports `changed_refs` (winning override that differs from the master), `deleted_refs` (deleted flag or UDR), `added_refs` (new reference in an existing cell), `cell_record_overrides` (winning non-ITM `CELL` record) and up to five example records, plus the contributing plugins.
- New cells/records belonging to the plugin itself are not counted as broken base-game precombines. `CELL` record overrides are counted separately because not every CELL edit changes placed objects.
- JSON is complete except `cells`, which is capped by `--limit` (default 200; `0` returns all). `cells_affected`, `cells_truncated`, per-plugin totals and warnings are always included. The audit can be noisy on large load orders; use it to find hotspots and decide whether to run the Offline Baker, not as proof that every flagged cell is visibly broken.

## 7y. Settlements: scoped precombines, audit and discover

Fallout 4 keeps performance high by baking static objects into **precombines** and precomputed visibility (**previs**). Scrap mods such as Scrap Everything let you scrap normally locked objects by stripping `PCMB`, `XCRI`, `VISI`, `RVIS` and `XPRI` from CELL records. If that happens for many cells (or globally via `bUseCombinedObjects=0`), dense areas such as downtown Boston lose draw-call batching and occlusion culling. This feature keeps the change scoped to the settlements you choose.

### Settlements workspace (GUI)
Open the **Settlements** tab (also `studio-gui --start-workspace settlements`). On entering the workspace ModSmith reads the selected Fallout 4 profile in the background:
- the settlement list (name, source plugin, main cell, workbench RefID, map marker RefID, confidence);
- the audit summary (global/mod precombine INI findings, CELLs missing precombine fields, risk levels, warnings);
- details for the selected settlement including its cell, workbench/marker and matching CELL audit (precombines/previs present, missing fields, winning/override plugins, risk).

Controls: `↑`/`↓` (or `PgUp`/`PgDn`, `Home`/`End`, mouse wheel/click) select/scroll; `F5` or **Refresh** reloads; `Esc` returns to Mods. Actions:
- **Discover + fast travel** (`Enter` or button): writes `ModSmith_Discover_<slug>.bat` to the Fallout 4 game root containing `prid <markerRefID>` and `cf "ObjectReference.AddToMap" 1`. Run `bat ModSmith_Discover_<slug>` in the game console.
- **Discover only** (`Shift+Enter` or button): the same with `AddToMap 0` (reveals the marker without fast travel).
- **Create scoped patch** (`P` or button): builds a new store mod `ModSmith Settlement Patch <name>` in category `PATCHES`, enabled last in the profile (no automatic deploy). Selected settlement cells keep precombines/previs stripped; non-selected CELLs in the audit that were missing precombine/previs fields are **restored** in the same plugin by merging the nearest earlier provider's `VISI`/`RVIS`/`PCMB`/`XPRI`/`XCRI` into the winning CELL, preserving later non-precombine edits. The action requires the audit to be loaded first so it never accidentally strips only. Then run **Deploy** and **Sync Plugins**.

### CLI
```sh
modsmith settlements list --profile fallout4
modsmith settlements audit --profile fallout4 [--limit N]
modsmith settlements discover --profile fallout4 "Sanctuary" [--fast-travel] [--dry-run]
modsmith settlements patch --profile fallout4 --settlement "Sanctuary" --enable
modsmith settlements patch --profile fallout4 --settlement "Red Rocket" --settlement "Hangman's Alley" --enable
```
`--settlement` accepts canonical key, EditorID or unique case-insensitive name/substring. `patch` details:
- default (`--mode all`): strip `VISI,RVIS,PCMB,XPRI,XCRI` from selected settlement cells; restore those fields on every other audit CELL that lacks them (e.g. Scrap Everything cells), preserving later CELL overrides;
- `--mode previs`: strip/restore only `VISI,RVIS`;
- `--delete-fields SIG,...`: custom signatures (restore mirrors the same list);
- `--no-restore-others` / `--strip-only`: old behavior, only strip selected cells;
- `--out <plugin.esp>` writes the plugin directly instead of packaging a store mod; `--dry-run` validates and reports without writing;
- without `--out`, a zip `Data/<plugin>` is imported as a new `PATCHES` store mod (`--name`, `--plugin-name` configurable); `--enable` enables it last. No deploy or plugin sync is performed automatically.

**Discover:** Fallout 4 has no per-marker console discovery command (only global `tmm`). The generated `.bat` uses the vanilla Papyrus function `ObjectReference.AddToMap(bool)` via `cf`; `prid` targets the marker RefID. It works for vanilla, DLC and statically detected mod-added settlements; dynamic settlements (Conquest) or markers not linked with sufficient confidence need a marker RefID override/runtime helper later. Console is unavailable in Survival without a mod. `AddToMap(true)` reveals/fast-travels the marker but whether it updates the "locations discovered" statistic/XP is not guaranteed; test and back up saves.

### Optional in-game helper mod (MCM/F4SE)

Revealing markers with a console `.bat` works without any extra mod, but some players do not want to use the console. ModSmith therefore offers an **optional** helper mod, **ModSmith Settlement Tools**. It is never installed automatically; install it only if you want the in-game menu.

In the Settlements workspace press **`H`** or click the third action row:
- not installed: `Optional in-game helper mod (MCM + F4SE): not installed | Install helper mod (H)`;
- installed but disabled: `... installed, disabled | Enable + update (H)`;
- installed and enabled: `... installed & enabled (N markers) | Update MCM list (H)`.

Installing/updating runs in the background and creates or updates a normal `PATCHES` store mod named `ModSmith Settlement Tools`:
- `ModSmithSettlementTools.esp` — helper plugin (master `Fallout4.esm`) containing a start-game-enabled status quest (`QUST` with VMAD marker FormID array) used for load-order/MCM detection and live status refresh;
- `Scripts/ModSmithSettlementTools.pex` — compiled Papyrus script bundled with ModSmith (`assets/helper/ModSmithSettlementTools.psc` is the source);
- `Scripts/ModSmithSettlementStatus.pex` — compiled quest script that refreshes live marker states when the pause menu or MCM opens (`assets/helper/ModSmithSettlementStatus.psc` is the source);
- `MCM/Config/ModSmithSettlementTools/config.json` — generated from the current profile settlement scan;
- `MCM/Config/ModSmithSettlementTools/settings.ini` — generated defaults registering every dropdown setting ID so MCM can read live updates.

The mod is enabled last in the profile when installed. Run **Deploy** and **Sync Plugins** afterwards (or **Play**), then open the game's Mod Configuration Menu:
- **Settlements 1-15 / 16-30 / ...** pages list detected settlements that have a linked map marker;
- each settlement is one compact row: **settlement name + a live state/action dropdown**:
  - `Undiscovered` — live status; Fallout 4 cannot return a discovered marker to undiscovered, so selecting it does nothing;
  - `Discovered only` — calls `ObjectReference.AddToMap(false)`: marker visible on the map, no fast travel;
  - `Discovered + fast travel` — calls `ObjectReference.AddToMap(true)`: marker visible and fast-travel enabled;
  - `Fast travel off (keep discovered)` — action that calls `ObjectReference.EnableFastTravel(false)`: marker stays visible, fast travel is disabled, then the row shows `Discovered only`.

The dropdown shows **live marker state** read from the current save: `Undiscovered`, `Discovered only` (`IsMapMarkerVisible` true, `CanFastTravelToMarker` false) or `Discovered + fast travel` (both true). The attached helper quest (`ModSmithSettlementStatus`) refreshes every marker's MCM setting when the pause menu or MCM opens and after each dropdown action, then calls `MCM.RefreshMenu()` when a value changed. There is no background polling while playing; opening the pause menu/MCM syncs immediately, so a marker discovered in normal play appears up to date the next time the menu opens. Option `Fast travel off (keep discovered)` is an action: it calls `EnableFastTravel(false)` and the row then shows `Discovered only`; `Undiscovered` cannot be restored (Fallout 4 has no Papyrus function to undiscover a marker, and selecting it does nothing). `Discovered only` calls `AddToMap(false)` and `Discovered + fast travel` calls `AddToMap(true)`. Settings IDs use signed decimal marker FormIDs (`iState_<signed marker FormID>:Settlements`). Native MCM passes plain JSON numbers as Scaleform floats, so the generated action uses MCM type prefixes (`"{i}<signed marker FormID>"` and `"{i}{value}"` for the dropdown index) to match Papyrus `Int` parameters.

The MCM list is static and generated at install/update time: after adding/removing settlement mods or changing the profile, press `H` again to regenerate it. The audit summary shows helper status (`installed + enabled`, marker count, MCM ready). Settlements without a linked map marker or with an **initially disabled workbench** (template/prototype workbench, e.g. dynamically created settlements) are skipped and counted in the install report (on the reference load order 59 of 95 detected settlements have markers). Conquest (Nexus 12511) settlements are created dynamically at runtime and its static ESP only contains disabled prototype slots; ModSmith intentionally does not list or patch those slots, and dedicated Conquest support is deferred. All Settlements Extended 2.0.2 extension-cell support is built in; its optional validation test is in `docs/SETTLEMENTS_WORKFLOW_TEST_PLAN.md`. The helper mod needs **F4SE** and **Mod Configuration Menu**; if MCM is not detected/enabled ModSmith warns but still lets you install or use the `.bat` fallback. Save before testing. No external helper code or assets are reused; the helper uses vanilla Papyrus natives plus F4SE `RegisterForExternalEvent` and MCM `IsInstalled`/`GetModSettingInt`/`SetModSettingInt`/`RefreshMenu`.

```sh
modsmith settlements helper status --profile fallout4
modsmith settlements helper install --profile fallout4 [--dry-run] [--no-enable]
modsmith settlements helper disable --profile fallout4
```

`helper install` installs or updates the helper mod (enabled last by default; `--no-enable` installs/updates without enabling). `--dry-run` scans and reports how many markers/pages would be generated without writing. `helper disable` removes the mod from the profile; the store mod and files remain until you deploy and optionally delete it. The console `.bat` actions remain available regardless of helper status.

The tester checklist for the full settlement workflow is in `docs/SETTLEMENTS_WORKFLOW_TEST_PLAN.md`.

**Extension cells and current limitations:** the scanner resolves the settlement's main cell (marker cell / interior workbench cell) and, for exterior settlement expanders, extension cells from the active plugins:
- cells whose winning `CELL.XLCN` points at the settlement's workshop location;
- parent cells of references whose `REFR.XLKR` links them to the settlement workbench via workshop link keywords (`WorkshopItemKeyword`, `WorkshopLinkedPrimitive`, `WorkshopLinkedBuildAreaEdge`, etc.).

This resolves All Settlements Extended 2.0.x's extended build areas (for example 13 extension cells for Sanctuary, 30+ cells for Spectacle Island on a test load order). Persistent holding cells are excluded. Cells shared by two settlements (e.g. Sanctuary and Red Rocket) are marked `shared` and stripped when either settlement is selected. `settlements patch` (CLI and GUI) strips every resolved cell of each selected settlement and restores all other audit cells. XPRM geometry is not used as a fallback; dynamic settlement frameworks such as Conquest are not statically resolved (its disabled prototype workbenches are skipped by the helper and marked as templates). Always review the audit risk warning for dense urban settlements before stripping them. The experimental packed-combine builder (`precombines build`) remains separate and is not required for this feature. Optional mods (Scrap Everything recipes, Wastelander's Janitor Cart automation, Place Everywhere) are auto-detected/reported; ModSmith does not require them for scoping.

## 8. Command overview

```sh
modsmith --json games detect
modsmith --json games add <fo4|cp2077|starfield> --path <path> [--prefix-path <path>]
modsmith --json games enable|disable <fo4|cp2077|starfield>
modsmith --json games launch-options [<game>] [--apply|--reset] [--steam-root <path>]
modsmith config show
modsmith --json config set --fo4-game-path <path> --fo4-prefix-path <prefix> [--fo4-launch-command <cmd>]
modsmith --json config set --clear-fo4-game-path --clear-fo4-prefix-path --clear-fo4-launch-command
modsmith --json status
modsmith --json mods add <archive> [--name N] [--fomod-choices choices.json] [--data-root <path>]
modsmith --json mods roots <archive>
modsmith --json mods list
modsmith --json mods show <mod-id>
modsmith --json mods configure <mod-id> [--fomod-choices choices.json]
modsmith --json mods categorize <mod-id> "<category>" | --clear
modsmith --json profiles create <name> --game <fo4|cp2077|starfield>
modsmith --json profiles enable|disable <profile> <mod-id>
modsmith --json profiles order <profile>
modsmith --json profiles export <profile> --out <archive.zip> [--yes]
modsmith --json profiles import <archive.zip> [--name <new>] [--dry-run] [--yes] [--prefix-path <prefix>] [--skip-ini-tweaks]
modsmith --json profiles import-mo2 <MO2-instance|profile-dir> [--mo2-profile <name>] [--name <new>] [--game <game>] \
    [--enabled-only] [--dry-run] [--yes] [--prefix-path <prefix>] [--skip-ini-tweaks]
modsmith --json profiles import-vortex <state.v2|Vortex-path|state.json> [--vortex-profile <name|id>] [--staging <path>] [--name <new>] \
    [--game <game>] [--enabled-only] [--dry-run] [--yes] [--prefix-path <prefix>] [--skip-ini-tweaks]
modsmith --json profiles import-wabbajack <file.wabbajack> [--source-profile <name>] [--name <new>] [--game <game>] \
    [--enabled-only] [--dry-run] [--yes] [--settings-only]
modsmith --json deploy --profile <profile> [--dry-run] [--force --yes]
modsmith --json play --profile <profile> [--game-path <path>] [--prefix-path <prefix>] [--dry-run]
modsmith --json precombines status --profile <profile> [--game-path <path>] [--prefix-path <prefix>]
modsmith --json precombines config --profile <profile> show
modsmith --json precombines config --profile <profile> set <setting> <value> [--dry-run] [--yes]
modsmith --json precombines offline --profile <profile> [--dry-run] [--yes] [--wait] [-- <args>...]
modsmith --json precombines audit --profile <profile> [--limit N] [--game-path <path>] [--prefix-path <prefix>]
modsmith --json precombines probe --profile <profile> --cell <EditorID|FormID|key> [--cell ...] [--game-path <path>] [--prefix-path <prefix>]
modsmith --json precombines plan --profile <profile> --cell <EditorID|FormID|key> [--cell ...] [--scrap-opt-in <categories>] [--game-path <path>]
modsmith --json purge --profile <profile> [--dry-run] [--yes]
modsmith --json plugins sync --profile <profile> [--dry-run] [--loot] [--loot-masterlist <path>] [--loot-userlist <path>]
modsmith --json plugins conflicts --profile <profile> [--filter <text>] [--limit N] [--loot] [--game-path <path>] [--prefix-path <prefix>]
modsmith --json collections inspect <slug> [--domain <domain>] [--revision N]
modsmith --json collections install <slug> --profile <profile> [--include-optional] [--revision N] [--dry-run]
modsmith --json collections rules --profile <profile> [--dry-run]
modsmith --json collections tools --profile <profile> [--game-path <path>]
modsmith --json collections run-tool --profile <profile> "<tool-name>" [--game-path <path>] [--prefix-path <prefix>] [--dry-run] [--yes] [--wait|--detach]
modsmith --json nxm handle "<nxm-url>" [--profile <profile>]
modsmith --json studio convert --dir <BodySlide-path> --set <source-set> [--preset N] [--preset-file <xml>] \
    --target-set <target-set> [--target-dir <path>] [--map Source=Target ...] [--dry-run] \
    [--out <file.nif>] [--install-mod <name>] [--profile <profile>] [--asset-dir <path> ...]
modsmith --json studio convert --mode outfit --dir <outfit-path> --set <outfit-set> \
    --target-dir <body-path> --target-set <body-set> [--out-dir <path> | --in-place] [--dry-run]
modsmith --json studio materials scan [--root <path> ...] [--filter <text>]
modsmith --json studio materials inspect --nif <file.nif>
modsmith --json studio materials apply --nif <source.nif> --replace "*=<material>" \
    --mesh-path "Meshes/..." --install-mod "<name>" [--include-siblings] [--profile fallout4] [--root <path> ...] [--dry-run]
modsmith --json studio materials apply --nif <source.nif> --replace "*=<material>" --mesh-path "Meshes/..." \
    --workbench --install-mod "<name>" [--workbench-item <item>] [--workbench-skin <skin>] \
    [--workbench-label <label>] [--workbench-plugin <file.esl|.esp>] [--workbench-component <hex:count> ...] \
    [--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]] \
    [--workbench-first-person <mesh-path>] [--workbench-first-person-female <mesh-path>] [--no-auto-first-person] \
    [--profile fallout4] [--root <path> ...] [--dry-run]
```
