# ModSmith Windows Support — Working Document

> **Status:** Living scope / design working document — no Windows implementation started yet.  
> **Created:** 2026-12-21 · **Last updated:** 2026-12-21  
> **Purpose:** Scope native Windows support, keep decisions and open questions in one place, and provide ready answers for questions about the Windows ↔ Steam Deck profile export/import workflow.  
> **Related:** `docs/MANUAL.md` §7q (profile export/import), §7r (MO2/Vortex/Wabbajack import); §5 below (Steam Deck export FAQ); question/decision log at the bottom.  
> **Maintenance rule:** add new user/internal questions to §11 and the decision log, and update §5 when export/import behaviour is implemented or clarified. Do not delete old decisions; mark them superseded with a date.

**Target:** Native Windows build of ModSmith with feature parity for mod management, Collections, Wabbajack import, Studio, Material Swap, Records & Conflicts, MenuMaker/MenuRepair, profile export/import and the headless CLI.

## 1. Goal

Run ModSmith natively on Windows x64, managing Windows installations of **Fallout 4**, **Cyberpunk 2077** and **Starfield** without WSL, Wine or Proton. The Linux build must keep its current behaviour and release path.

Windows support means more than compiling with MSVC: game detection, user-data locations, deploy/backup semantics, launching, collection tools, GUI paths and packaging all contain Linux-specific assumptions that must become explicit platform services.

## 2. Target platforms and constraints

### In scope

- Windows 10 22H2 and Windows 11, x86_64 (`x86_64-pc-windows-msvc`).
- Rust stable with the Visual Studio C++ Build Tools (`nifly` and the studio shim are C++17).
- Normal, non-administrator user account. No system-wide install and no UAC prompt for normal use.
- Steam installations, including libraries on other drives and paths with spaces/non-ASCII characters.
- The same three games: Fallout 4 (`fo4`), Cyberpunk 2077 (`cp2077`) and Starfield (`starfield`).
- Manual game path overrides and environment variables remain supported.
- Same mod formats and store format as Linux: profiles, store mods, deploy manifests, backups, pinned Nexus metadata and collection state are portable between OSes.

### Out of scope for Windows v1

- macOS, WSL, Windows ARM64, 32-bit Windows, Windows 7/8.
- Automatic detection of Epic, GOG Galaxy, Xbox/Microsoft Store or other launchers. A manually supplied install path may work, but is not a tested store integration.
- Automatically installing or updating F4SE, REDmod, SFSE, LOOT or other external tools.
- Proton/Wine prefixes on Windows.
- `.sh` collection tools (there is no native shell); native `.exe`, `.bat`, `.cmd` and `.hta` tools are supported.
- Linux-only Steam launch-options VDF patching on Windows. Windows launch behaviour is defined below.
- `nxm://` protocol registration in the Windows registry (candidate for v1.1; the CLI `nxm handle` command still works).
- Bundling a mod manager or archive utility with a non-redistributable licence.

## 3. Current Linux assumptions that block Windows

| Area | Current behaviour | Windows impact |
|---|---|---|
| Config/data paths | `$HOME`, `$XDG_CONFIG_HOME`, `$XDG_DATA_HOME` | Must use Windows per-user folders and retain explicit env overrides. |
| Game install detection | `~/.local/share/Steam`, `~/.steam/steam`, `libraryfolders.vdf` | Must discover Steam from the registry/standard locations and still parse `libraryfolders.vdf`. |
| Game user data | Proton prefix `compatdata/<appid>/pfx/...` | Must use Windows `Documents\My Games\...` and `%LOCALAPPDATA%\...`; `Plugins.txt` is directly in LocalAppData. |
| INI editor | Steam/Proton prefixes plus `~/Documents` | Must use Windows Known Folders so OneDrive/redirected Documents work. |
| Deploy | `std::os::unix::fs::MetadataExt` for device checks; Unix hardlinks/renames | Must replace Unix metadata calls, handle Windows replace semantics and file locking. |
| Atomic writes | `std::fs::rename(temp, target)` overwrites on Unix | Windows rename does not reliably replace an existing target; needs one shared atomic-replace helper with retry/error handling. |
| Launch | `sh -c`, `steam` CLI, `steam.sh`, `xdg-open` | Must use `steam://`/`steam.exe`, native loader launches and Windows URL opening. |
| Steam launch-options helper | Reads `/proc` and edits `localconfig.vdf` with Linux/Proton presets | Must be hidden/disabled on Windows (or replaced by a later Windows-specific helper). |
| Collection tools | `.hta`/`.exe` through Proton, other tools via `sh -c` | Must run Windows executables/scripts natively; reject `.sh` tools. |
| GUI environment | `XDG_CONFIG_HOME`, `$HOME`, `xdg-open`, X11/Wayland comments/workarounds | Must resolve config through the core platform layer, use the Windows shell to open URLs and verify winit/wgpu on Windows. |
| Tests | Unix permissions and fake Proton shell scripts | Must gate Unix-only fixtures and add Windows fixtures/tests. |
| Packaging | Debian 12 AppImage | Must add Windows binaries, runtime handling, shortcut/installer and signing. |

Relevant code areas: `crates/core/src/{config,games,deploy,bethesda_ini,plugins,launch,steam_launch,collections,loot,prerequisites,profile_settings,nexus,wabbajack,portability,store}.rs`, `crates/studio/src/bin/studio-gui.rs`, `crates/studio/build.rs`, `crates/cli/src/main.rs`.

## 4. Required behaviour and design

### 4.1 Platform layer

Add one platform module in core (for example `crates/core/src/platform.rs` with `windows`/`unix` submodules) and keep `#[cfg]` logic at that boundary. Proposed API surface:

- `config_dir()`, `data_dir()` — same env overrides (`MODSMITH_CONFIG_DIR`, `MODSMITH_DATA_DIR`) on all platforms, then:
  - Windows config: `%APPDATA%\ModSmith`
  - Windows data/store: `%LOCALAPPDATA%\ModSmith`
  - Linux: existing `$XDG_*` / `$HOME/.config` / `$HOME/.local/share` behaviour unchanged.
- Known-folder resolution using the Windows Shell API rather than hard-coded `%USERPROFILE%` paths: `Documents` (includes OneDrive redirection), `LocalAppData`, `RoamingAppData`.
- `steam_roots()` / `steam_libraries()`: Windows registry (`HKCU\Software\Valve\Steam\SteamPath`, 32/64-bit install fallback), `MODSMITH_STEAM_ROOT`, standard Steam paths, then `libraryfolders.vdf`.
- `same_volume(a, b)` / same-file checks: cross-platform file identity (candidate: `same-file` crate) instead of `MetadataExt::dev`.
- `atomic_replace(temp, target)`: one cross-platform helper for JSON/profile/plugin/INI/settings/GUI writes. Must replace existing files safely on Windows, fsync where appropriate, and retry transient sharing violations with a bounded retry.
- `normalize_display_path()`: strip canonicalization `\\?\` verbatim prefixes from user-facing/stored display paths while accepting that `std::fs::canonicalize` returns them on Windows.
- `open_url(url)`, `is_process_running(name)`: native Windows implementations; Linux keeps current `xdg-open`/`/proc` behaviour.
- Path helpers must accept both `/` and `\` in user/archive input, preserve exact game filenames such as `Plugins.txt`, and never produce duplicate directories differing only by case on Windows.

### 4.2 Game detection and user-data locations

- Detect Steam game installs from all discovered Steam libraries; default install folders remain `steamapps/common/Fallout 4`, `Cyberpunk 2077`, `Starfield`. Windows install root is the game directory; `Data` remains the FO4/Starfield data dir.
- No Proton prefix is required on Windows (`prefix_dir = None`). Existing `game_paths.json` remains backwards-compatible; add optional per-game override folders for Windows user-data locations when auto-detection is insufficient.
- Fallout 4:
  - plugins/content: `%LOCALAPPDATA%\Fallout4\Plugins.txt` and `UserDownloadedContent.txt`
  - INIs/saves: `Documents\My Games\Fallout4`
- Starfield:
  - plugins: `%LOCALAPPDATA%\Starfield\Plugins.txt`
  - INIs/saves: `Documents\My Games\Starfield`
- Cyberpunk 2077:
  - `UserSettings.json`: `%LOCALAPPDATA%\CD Projekt Red\Cyberpunk 2077\UserSettings.json`
  - game files: install root (`archive/`, `bin/`, `r6/`, `tools/redmod/`, ...)
- Prerequisite detection keeps the same tools and files (`f4se_loader.exe`, `tools/redmod/bin/redMod.exe` + `metadata.json`, `sfse_loader.exe`) with Windows-appropriate hints and no Proton references.
- LOOT discovery includes Windows user config/cache locations plus explicit `--loot-masterlist`/`--loot-userlist` and existing config overrides.

### 4.3 Launch and external tools

- `Play` on Windows:
  - Ensure Steam launch is used for `cp2077`; add `-modded` when REDmod tooling/REDmod deployment is active.
  - For `fo4`/`starfield`, launch the script extender (`f4se_loader.exe` / `sfse_loader.exe`) directly when present in the game root, otherwise fall back to the Steam launch URL/command. If Steam is not running, start/request it and report a clear error if the game cannot be started.
  - Custom Fallout 4 launch commands use Windows command semantics (`cmd /C`, documented in UI/CLI) rather than `sh -c`; empty means the default above. No shell command interpreter is used for normal Steam/REDmod launches.
- Linux Steam launch-options helper is not shown in Windows Settings and the CLI path returns an explicit “Linux only” error on Windows. Linux releases keep it unchanged.
- Collection tools on Windows:
  - resolve tool paths case-insensitively and run `.exe` natively;
  - `.bat`/`.cmd` via `cmd.exe /C`, `.hta` via `mshta.exe`;
  - report `.sh` tools as unsupported with a warning instead of invoking a missing shell.
- All GUI “Open Nexus page / browser” actions use the platform `open_url` helper.

### 4.4 Deploy/store/backup semantics

- Preserve the existing content-addressed store and manifest format. No breaking schema change is planned.
- Hardlink from store to game when both are on the same volume and the filesystem supports it; fall back to copy on cross-volume/exFAT/ReFS/FAT as today. Report method accurately.
- Backups, purge, generated-file restore, DLL parking and profile settings must work when destinations already exist and when Defender/indexing briefly locks a file. Errors must identify the locked path and leave the manifest consistent.
- Case-insensitive lookup continues to reuse existing directory casing; tests run on actual Windows filesystems for duplicate-casing, backslash paths, spaces and Unicode names.
- Archive extraction: ZIP and 7z remain built in. RAR needs a Windows-capable extractor decision (see risks); if no redistributable option is selected, Windows must return a clear “RAR not supported on this build” error rather than failing at a missing `bsdtar`.
- No admin rights: all writes stay inside the user store, the user's game folders and user configuration. Never modify system folders.

### 4.5 GUI, Studio and CLI

- Core path changes apply to the GUI settings file (`%APPDATA%\ModSmith\studio-gui.json` on Windows) and all dialogs; remove unconditional `$HOME`/XDG assumptions.
- Verify `winit`/`wgpu` window creation, resize, DPI scaling, focus/minimize redraw behavior and hidden-window logic on Windows (DX12 and Vulkan adapters; clear error if no suitable adapter).
- The same workspace set is available: Mods/Profiles, Collections, Studio, Materials, Records & Conflicts, MenuMaker, MenuRepair, Bethesda INI Editor, Games manager, prerequisites, export/import, Wabbajack import.
- Linux-only actions/hints are hidden or clearly disabled on Windows: Steam launch-options helper, Proton prefix wording, AppImage/FUSE instructions.
- Headless CLI (`modsmith.exe --json ...`) keeps command names, JSON schema, exit codes (`0/1/2/3/4`) and `--dry-run`/`--yes` semantics. PowerShell/cmd usage examples are documented.
- `studio-gui.exe` should be a GUI-subsystem executable on Windows (no console window when launched normally); `modsmith.exe` remains the console/CLI binary. A shared launcher/start-menu entry can be added for double-click use.

### 4.6 Packaging and distribution

- Build Windows x64 artifacts in CI or a reproducible Windows build container: `modsmith.exe`, `studio-gui.exe`, `nifview.exe` (and any needed runtime DLLs), plus `README`, licence and release notes.
- Prefer a statically linked MSVC CRT or explicitly bundle the required VC runtime so a clean user machine needs no developer prerequisites.
- Deliverables:
  1. portable ZIP for testing;
  2. per-user installer (MSI or equivalent) installing under `%LOCALAPPDATA%\Programs\ModSmith`, with Start Menu shortcut and uninstall entry, without requiring admin rights.
- Authenticode-sign the executables and installer before public release; SmartScreen and antivirus behaviour must be tested. Certificate procurement is an external prerequisite, not a coding task.
- Update README, MANUAL, release notes and Nexus description with Windows paths, launch behavior, known limitations and installer/zip download instructions.
- Keep the Linux AppImage build and release path unchanged.

## 5. Windows ↔ Steam Deck profile export/import

This is the first area we expect questions about. **Current status:** exporting/importing a ModSmith profile archive (`docs/MANUAL.md` §7q) works on the Linux build and is documented for PC → Steam Deck. Windows support is planned; this section defines the required target behaviour and the short answers we can give while it is being built.

### 5.1 What the profile archive already is

- A `.zip` with `modsmith-profile.json` plus `mods/<mod-id>/root/...` for every enabled mod in the selected profile.
- Self-contained for deployed mod content: it includes mixed-layout `source_path` files, profile mod order/categories, Nexus/FOMOD metadata, collection state (manifest, rules, load/file order, tools, INI tweaks) and profile settings such as `UserSettings.json`.
- **Not included:** the game itself, game install paths, Proton prefixes, deploy manifests, downloads/cache archives, FOMOD `raw/` source, disabled mods not in `profile.mods`, or external tools such as F4SE/SFSE/REDmod. After import the user runs **Deploy** and (for FO4) **Sync Plugins** or **Play** on the target machine.
- Game files/mod formats are identical on Windows and Steam Deck/Linux; the target machine still needs its own game installation and script extender/REDmod tooling.

### 5.2 Required cross-platform behaviour for Windows v1

1. **Both directions work:** Windows PC → Steam Deck (Linux AppImage) and Steam Deck → Windows PC import/export of the same profile archive. Also Windows → Windows/Linux PC as the format allows.
2. **OS-neutral archive content:** archive member names and all relative file metadata use `/`; no absolute Windows drive paths or Linux home paths are required to locate files. Store paths are resolved relative to the store root after import. Non-functional source/display strings must never be used for file resolution and should not leak machine-specific paths into new exports.
3. **Paths:** export/import on Windows accepts backslash and forward-slash paths, spaces, Unicode and long/normal Windows paths. Output archive selection defaults to the user's Downloads folder (`%USERPROFILE%\Downloads`); Linux keeps the existing `~/Downloads`/current default.
4. **Case-collision safety:** a profile exported on case-sensitive Linux can contain two different files differing only by case (for example `Scripts/Foo.pex` and `scripts/foo.pex`). Importing it on Windows must detect case-insensitive collisions during validation and fail with a clear conflict/invalid error **before modifying the store or profile**. Never silently merge or overwrite. Duplicate entries in the zip and symlink entries remain rejected as today.
5. **Collection INI tweaks:** the collection state travels unchanged. On import to the Steam Deck/Linux build, reapply to the detected Proton prefix / `Documents/My Games` as today (`--prefix-path` stays available on Linux). On Windows, reapply to the target's native Known-Folder locations (`Documents\My Games\<game>`), with configured per-game INI folder overrides honored; do not require `--prefix-path` on Windows. `--skip-ini-tweaks` keeps the tweaks in collection state without applying them.
6. **`UserSettings.json` / profile settings:** stored in the profile archive and applied on the target by the deploy/settings path: Linux writes inside the Proton prefix; Windows writes `%LOCALAPPDATA%\CD Projekt Red\Cyberpunk 2077\UserSettings.json` with `.modsmith.bak` backup and restore on purge. Preserve the file as-is; warn that graphics/control settings may not suit every device.
7. **Target-specific paths are not in the archive:** game install path, user data/INI locations, deploy directory and deployed `Plugins.txt` are per-machine. Importing does not deploy, sync `Plugins.txt`, or overwrite game paths.
8. **Atomic and resumable-safe file handling:** export writes to a temp `.part` archive and uses the Windows-safe atomic replace helper; an existing archive is only overwritten with explicit overwrite/`--yes`. File locks/Defender scanning errors report the path and leave no partial target.
9. **Archive format compatibility:** keep the existing `modsmith-profile` schema 1 format unless an additive, optional field is strictly needed. Linux builds must still import archives created by Windows (and vice versa). Exported collection/profile metadata must preserve exact order, categories, collection rules and settings.
10. **Defaults and UX:** GUI **Export...** / **Import...** prompts show platform-correct default paths and labels on Windows; all error messages mention the archive and path in native Windows form (no bare `$HOME`/AppImage instructions). Documentation gets a Windows → Steam Deck workflow section with the same steps as §7q.

### 5.3 Short answers for users (planned v1)

Use these as the initial FAQ; update status wording when Windows support ships.

| Question | Answer while Windows v1 is in development |
|---|---|
| Can I build a profile on Windows and export it to my Steam Deck? | Yes, this is an explicit v1 requirement. Export uses the same self-contained `*.zip` profile archive as on Linux; copy it to the Deck, import in the ModSmith Linux AppImage, then Deploy (and Sync Plugins/Play for Fallout 4). |
| Can a Steam Deck export be imported on Windows later? | Yes, bi-directional round-trip is in scope and will be tested. The same archive format is used. |
| Do I need to install ModSmith on the Deck differently for Windows exports? | No. The Deck continues to use the Linux AppImage. It only receives the profile archive; no Windows build or Wine/Proton wrapper for ModSmith is needed. |
| Are game paths or `C:\...` paths baked into the archive? | No. Game paths, prefixes, deploy manifests and downloads are not part of the archive. Only relative mod content and metadata are portable. Source/display strings are non-functional and must not block import. |
| Do INI tweaks and `UserSettings.json` move with the profile? | Collection INI tweaks and profile `UserSettings.json` are stored in the archive. They are reapplied to the target machine's own INI/settings folders when possible; backups are made and missing folders produce a warning. `--skip-ini-tweaks` disables INI application on import. |
| What happens if the Deck profile has two files whose names differ only by case? | Windows validation refuses the import with a clear case-collision error before changing anything. Fix/rename the conflicting files on Linux or use a profile without the collision. |
| Why are some mods/configurations missing after import? | Only enabled mods in `profile.mods` and their installed store content are exported; disabled mods, downloads, FOMOD `raw/` sources and external tools are not included (see §7q). Reconfigure FOMOD on the source machine or re-add mods as needed. |
| Do I need F4SE, SFSE, REDmod or LOOT on both machines? | Yes, external tools are installed per machine (Windows native paths or Steam Deck/Proton prefixes) and are not copied by profile export. ModSmith only checks/uses their detected paths. |
| Does Wabbajack/Collections content survive the transfer? | Installed mod files and collection/Wabbajack profile metadata/state in the profile are exported; the Wabbajack list file, Nexus downloads/cache archives and original archives are not. Existing installs import as normal installed mods. |
| Will a Windows export overwrite my Deck profile? | Import refuses conflicts unless `--yes`/overwrite is passed; GUI shows a confirmation dialog. |
| Where should I put the zip and how do I import? | Any shared drive/USB/SD/network path works. On Windows use **Mods → Export...**; on the Deck **Mods → Import...** with the `.zip` path (or `modsmith profiles import <zip>`), then **Deploy**, then **Sync Plugins**/**Play**. |

### 5.4 Cross-platform test cases (required for Windows v1)

- Windows **export** → Linux/Steam Deck-like **import** → verify mod count, exact order, categories, hashes, collection state, INI tweaks and `UserSettings.json`; deploy + plugins sync in an isolated game tree.
- Linux/Deck-like **export** with mixed separators/Unicode/space paths → Windows **import** → deploy/purge; repeat reverse direction.
- Linux export containing `Foo.pex` and `foo.pex` (or directories differing only by case) → Windows import fails in validation with a case-collision error and leaves the store/profile untouched.
- Windows export overwriting existing destination requiring `--yes`/GUI confirmation; interrupted/failed export leaves no final target and cleans `.part`.
- Import from Windows archive on a machine with redirected Documents/OneDrive; INI tweaks land in the detected native folder or configured override and make `.modsmith.bak` backups.
- Linux AppImage regression tests still pass; no absolute source paths are required on import.

## 6. Work breakdown and rough estimate

Estimates are engineer-days for one developer familiar with the codebase; they include implementation and automated tests, not release waiting time.

| Phase | Deliverables | Estimate |
|---|---|---|
| 0. Build/CI spike | Windows CI job; MSVC compile of all workspace crates including C++ `nifly`; list/fix unconditional Unix imports; verify winit/wgpu and `studio-gui` start on Windows; decide RAR extractor and signing plan. | 1–2 d |
| 1. Platform foundation | Core platform module: config/data paths, Known Folders, atomic replace with retries, path normalization, same-volume helper, URL opener, process check, Windows tests; refactor current `$HOME`/XDG/rename/MetadataExt call sites. | 4–6 d |
| 2. Game detection, user data, launch | Registry/VDF Steam discovery, Windows FO4/CP2077/Starfield paths, INI editor Known Folders, Plugins.txt/UDC sync, prerequisites, Play/Steam/script-extender launch, native collection tool runner, Linux helper hidden/disabled on Windows. | 4–6 d |
| 2b. Cross-platform profile transfer | Platform-neutral path normalization, Windows-safe export temp/output handling, native INI/settings target mapping on import, case-collision validation, Windows ↔ Steam Deck round-trip tests, FAQ/docs. | 2–3 d |
| 3. Deploy hardening | Windows hardlink/copy/backup/purge/DLL parking/generated-file tests; file-lock diagnostics and manifest consistency; case/Unicode/backslash/drive tests. | 3–5 d |
| 4. GUI/Studio polish | Windows settings path, shell URL opening, DPI/window smoke tests, DX12/Vulkan adapter validation, hide Linux-only UI/hints, CLI examples and platform hints. | 3–5 d |
| 5. Packaging/docs | Static CRT/image, ZIP, per-user installer, Start Menu entry, version info, release docs, Nexus description update; code signing integration. | 2–4 d |
| 6. QA and beta hardening | Clean-VM installs, real-game smoke tests, cross-drive and redirected-Documents cases, regression pass on Linux and Windows, bug fixes. | 3–6 d |

**Rough total:** 22–37 engineer-days (about 4.5–7.5 working weeks for one engineer, including test/QA overhead and the cross-platform profile-transfer work). The first usable internal Windows beta should be possible after phases 0–3 (roughly 14–22 engineer-days) with a minimal test installer; full parity and public release readiness require phases 4–6.

### Suggested milestones

- **M0 — Compiles and runs tests:** Windows CI green, CLI/GUI starts, known Unix-only failures gated.
- **M1 — Core usable:** detects Steam games, deploys/purges a Fallout 4 profile on Windows, syncs `Plugins.txt` and edits INIs, launches through Steam/F4SE; Windows export imports on a Deck-like Linux fixture.
- **M2 — Feature parity beta:** Cyberpunk and Starfield, Studio/Materials/Records/MenuMaker/MenuRepair, Collections, Wabbajack, Nexus, MO2/Vortex import, Windows ↔ Steam Deck export/import, CLI JSON parity.
- **M3 — Release candidate:** installer/zip, code signing, clean-VM tests, README/MANUAL/Nexus docs, Linux regression green.

## 7. Acceptance criteria

Windows v1 is done when all of the following are evidenced on Windows 10 22H2 and Windows 11 x64 (clean VM, normal user):

1. `cargo test --workspace` and `cargo clippy --workspace --all-targets` are green on Windows CI; Linux CI remains green.
2. Fresh portable ZIP and installer start `studio-gui.exe` and `modsmith.exe --json ...` without Visual Studio or other developer tools.
3. Steam Fallout 4, Cyberpunk 2077 and Starfield are auto-detected from default and secondary Steam libraries; manual path overrides work.
4. Fallout 4: install ZIP/7z mod, FOMOD defaults, deploy to Data (hardlink same volume and copy cross-volume), sync `Plugins.txt` and `UserDownloadedContent.txt`, open/edit INIs with backups, launch F4SE/Steam; purge restores backups and removes only managed files.
5. Cyberpunk 2077: archive mods deploy, `archive/pc/mod/modlist.txt` and `V2077/modlist.txt` generated, REDmod deployment runs native `redMod.exe` (not Proton), `Play` uses modded launch when appropriate; `UserSettings.json` profile settings apply/restore.
6. Starfield: deploy, `%LOCALAPPDATA%\Starfield\Plugins.txt` sync and INI editing work; Studio-only workspaces remain hidden for Starfield as on Linux.
7. GUI workflows work with Windows paths containing spaces, Unicode, multiple drives and redirected Documents: profile export/import, Collections install/tools, Wabbajack `.wabbajack` import (Nexus Premium requirement documented and tested with a cached/small fixture), Nexus API key handling, MO2/Vortex imports and drag-order/deploy.
8. Studio, Materials, Records & Conflicts, MenuMaker and MenuRepair pass their existing automated tests on Windows; manual smoke tests confirm wgpu preview/window/DPI behavior on at least two GPU vendors (or DX12 + Vulkan adapters).
9. No Windows crash path tries to execute `sh`, `xdg-open`, `bsdtar` (unless explicitly configured for RAR), reads `/proc`, or assumes `$HOME`/XDG paths; Linux-only features are clearly hidden or return a documented unsupported error.
10. Windows installer/uninstaller, Start Menu entry, version strings and Authenticode status are documented; README/MANUAL/Nexus description contain accurate Windows setup, paths, limitations and screenshots/checks.
11. Linux AppImage still builds, starts and passes the workspace tests; no store/profile format regression.
12. Profile export/import is cross-platform: a profile exported on Windows imports on a Linux/Steam Deck-like fixture and vice versa, preserving mods, order, categories, collection state, INI tweaks and `UserSettings.json`; deploy/plugins sync succeed on both targets after import.
13. Case-only path collisions in a Linux-exported archive fail Windows import during validation without modifying the store; Windows paths with spaces/Unicode/redirected Documents import/deploy correctly.
14. Documentation, GUI labels/default paths and Nexus/MANUAL/README text explain Windows ↔ Steam Deck export/import accurately; archived source/display paths are never required for file resolution.

## 8. Test strategy

- **Automated on Windows CI:** existing Rust tests with `#[cfg(unix)]` fixtures isolated; new platform tests for `%APPDATA%`/`%LOCALAPPDATA%` overrides, Known Folder paths, registry/VDF parsing (fixture/registry abstraction), backslash paths, case-insensitive duplicate file/directory handling, atomic replace over existing files, hardlink/copy fallback, Windows command-line quoting, LAUNCH plan generation and collection tool plan generation.
- **Isolated integration fixtures:** generated fake Wabbajack/package archives, temp stores, temp game trees with `Data`, `Documents/My Games`, `AppData/Local` structure and fake `f4se_loader.exe`/`redMod.exe` where safe; no real game files in CI.
- **Manual clean-VM matrix:** Windows 10 22H2 + Windows 11 x64; standard user; Steam on secondary drive; OneDrive-redirected Documents; paths with spaces/Unicode; Defender enabled; clean install; upgrade/uninstall; ZIP/7z/RAR (per decision).
- **Real-game smoke tests:** one real Fallout 4 profile, one Cyberpunk 2077 REDmod profile and one Starfield profile; capture exact versions and result before release.
- **Cross-platform profile archive tests:** fixture archives exported by a Windows-labelled path style and by a Linux-labelled path style; round-trip on both platforms or simulated target roots; validation rejects case-only collisions, zip traversal/symlink entries and tampered hashes; check INI/UserSettings target mapping (Proton prefix vs Windows Known Folders), output overwrite/`.part` cleanup and source/display paths not required for import.
- **Regression:** Linux test suite and AppImage smoke tests on the same commit.

## 9. Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| `nifly` C++ sources or `studio/build.rs` do not compile cleanly with MSVC | Blocks Studio and all linked binaries | Do the MSVC spike in phase 0; patch compile flags/source shim with upstream-compatible changes; keep CMake/cc paths minimal. |
| Windows rename/file-lock behavior breaks atomic writes, purge or DLL parking | Data loss or failed updates on running games/Defender | Central `atomic_replace` with bounded retry; abort with path-specific errors while preserving manifest/backups; test with open/locked files. |
| `canonicalize` returns `\\?\C:\...` paths | Broken display paths, tool arguments and path comparisons | `normalize_display_path` at platform boundary; test paths with spaces/Unicode/long names. |
| Direct script-extender launch/Steam state differs from Linux | Play fails or mods load without F4SE/SFSE/REDmod | Explicit launch plan per game; launch Steam URL as fallback; report clear preflight errors; validate on real installs. |
| Case-insensitive filesystem changes existing deploy assumptions | Duplicate files/directories or wrong backup restoration | Keep existing case-insensitive merge helper; add Windows-native tests for differing case and mixed separators. |
| RAR licensing/extractor availability | Feature regression vs Linux `.rar` support | Decide extractor in phase 0; preferably a redistributable library/extractor; if unavailable, fail clearly and document RAR unsupported on Windows v1. |
| SmartScreen/antivirus flags unsigned binaries | Users cannot install/run easily | Procure Authenticode certificate early; sign exes/installer; test ZIP/installer on clean VM. SmartScreen reputation may still take time. |
| DX12/Vulkan driver/window differences | Studio/Materials preview fails on some PCs | Test on Intel/NVIDIA/AMD; clear wgpu adapter error; keep software/fallback path only if verified. |
| Redirected Documents / multiple Steam libraries | Game paths/INI not found | Use Known Folder API; enumerate registry + `libraryfolders.vdf`; expose manual overrides and test them. |
| Scope creep into Linux fixes during port | Delay | Keep Linux behavior behind existing code paths; regressions must be fixed in separate commits/tests; `cfg` only at platform boundary. |
| Cross-OS profile archives differ in casing, separators or target paths | A profile exported on one OS fails or corrupts on the other; user-visible Steam Deck transfer issues | Keep archive schema OS-neutral with `/` members, validate case-collision early, map INI/settings to target platform, test both directions and document limitations in §5. |

## 10. Decisions to confirm

Recommended defaults are noted; these affect the estimate.

1. **Minimum OS:** Windows 10 22H2 + Windows 11 x64 (**recommended**), rather than Windows 11 only.
2. **Distribution:** portable ZIP + per-user MSI (**recommended**); code-signing certificate budget available before public beta.
3. **RAR on Windows:** require bundled redistributable RAR extractor for parity, or explicitly mark RAR unsupported in Windows v1 if no clean option exists. **Recommendation:** investigate libarchive/`bsdtar` redistribution or a licensed pure-Rust path in phase 0; do not ship unrar binaries with unclear redistribution terms.
4. **Script extender launch:** direct `f4se_loader.exe`/`sfse_loader.exe` when present with Steam fallback (**recommended**), versus always Steam launch and asking users to configure Steam launch options manually.
5. **Windows v1.1 extras (defer unless requested earlier):** `nxm://` protocol handler registration, Windows-specific launch-options helper, native-store detection beyond Steam, portable/USB store mode.
6. **Windows ↔ Steam Deck scope:** support both Windows → Steam Deck and Steam Deck → Windows profile export/import in v1 (**recommended**); a one-way Windows → Deck-only implementation would reduce validation coverage and is not recommended.
7. **Default Windows file locations:** `%USERPROFILE%\Downloads\<profile>-modsmith.zip` for export/import prompts, `%APPDATA%\ModSmith` config and `%LOCALAPPDATA%\ModSmith` store (**recommended**).
8. **Windows INI target override:** auto-detect via Windows Known Folders plus existing per-game manual INI folder setting; keep `--prefix-path` Linux-only (clear error on Windows) and add an explicit Windows target override only if real testing shows redirects are not detected (**recommended**).

## 11. Question and decision log

Append new questions here with date and keep answers in sync with §5. **Planned** means target behaviour for Windows v1, not shipped yet.

| Date | Question / topic | Answer / decision | Status / owner |
|---|---|---|---|
| 2026-12-21 | Can a profile built on Windows be exported to a Steam Deck? | Yes, v1 requirement: self-contained profile archive; export on Windows, copy `.zip`, import in Linux Deck AppImage, deploy/sync/play. | Planned — to verify in Windows v1 |
| 2026-12-21 | Can a Steam Deck export be imported on Windows? | Yes, v1 requirement: bi-directional round-trip; same archive schema; INI/settings reapplied to Windows locations. | Planned — to verify in Windows v1 |
| 2026-12-21 | What about `C:\` paths, Proton prefixes and game paths? | Not stored/required in the profile archive; target machine uses its own detected game/user folders. | Planned — see §5.2 |
| 2026-12-21 | What happens to INI tweaks and `UserSettings.json`? | Collection INI tweaks and profile `UserSettings.json` travel in the archive and are reapplied with backups; `--skip-ini-tweaks` skips INI apply. | Planned — see §5.2 |
| 2026-12-21 | What if files differ only by case (Linux → Windows)? | Windows import rejects case-insensitive collisions in validation before modifying store/profile. | Planned — add test |
| 2026-12-21 | Are downloads/FOMOD raw/disabled mods transferred? | No: only enabled profile mods' installed content + metadata/state; see §7q limits. | Existing ModSmith behaviour |

## 12. Proposed first implementation plan after scope approval

1. Phase 0 spike behind a `windows` CI target.
2. Build the platform module and migrate config/data/Steam/known-folder/FS helpers with unit tests.
3. Add Windows game detection and user paths; make deploy/purge/plugins/INI work in a temp-store fixture.
4. Make profile export/import platform-neutral: native target INI/settings mapping, case-collision validation, Windows atomic archive output and both-direction round-trip fixtures.
5. Add native Windows launch and collection tools; hide Linux-only UI.
6. Package a signed/zip beta and perform clean-VM/real-game smoke tests; update docs, §5 FAQ and Nexus page.


## 13. Four-subagent implementation split (working agreement)

Status: working agreement for execution; not started. Each subagent gets its own git worktree/branch. Only the coordinator merges, runs Windows CI/VM verification and decides when to push. Subagents do not commit/push to the shared branch.

| Subagent | Scope | Owned files/areas | Assigned model | Rationale |
|---|---|---|---|---|
| **W1 — Platform, build & packaging** | MSVC build spike; platform module; config/data dirs; Known Folders; `atomic_replace`; `same_volume`; `open_url`; process check; Windows CI; ZIP/installer/signing | `crates/core/src/platform/**`, `config.rs`, shared fs helper in `store.rs`, Nexus key storage, `packaging/**`, CI, `Cargo.toml`/lock | Online, strongest coding model | Highest architectural risk: Windows APIs, MSVC/`nifly`, atomic writes, packaging/signing. |
| **W2 — Games, launch & tools** | Steam registry/VDF detection; Windows user data; prerequisites; Play/Steam/F4SE/SFSE; native collection tools; INI/Plugins/LOOT; profile-settings mapping | `games.rs`, `prerequisites.rs`, `launch.rs`, `bethesda_ini.rs`, `plugins.rs`, `profile_settings.rs`, `loot.rs`, collection tool-runner part of `collections.rs`, game/launch CLI slices | Online, strong model | Platform-/game-specific behaviour needing validation in real installs. |
| **W3 — Deploy & cross-platform transfer** | Hardlink/copy/locks/backups/purge/DLL parking; path normalization; case-collision validation; Windows ↔ Steam Deck export/import; `.part` archives; RAR decision | `deploy.rs`, `portability.rs`, `archive.rs`, path handling in `wabbajack.rs`, `deploy_flow.rs`, `portability_flow.rs` | Online, strong model | Highest data-integrity and portability risk, especially export/import validation. |
| **W4 — GUI polish, docs & QA artefacts** | GUI path/browser calls; hide Linux-only UI/hints; Windows labels; README/MANUAL/FAQ/working doc; test fixtures; static Unix-assumption audit; manual smoke checklists | `studio-gui.rs`, `nifview.rs`, `README.md`, `docs/MANUAL.md`, this working document, fixture/checklist files | Local model, with online review for GUI code/runtime | High-volume lower-risk work: docs, question log, search, fixtures and mechanical UI updates. |

### Shared rules

1. **Platform contract first.** W1 defines exact signatures: `config_dir()`, `data_dir()`, `documents_dir()`, `local_appdata_dir()`, `atomic_replace(temp, target)`, `same_volume(a, b)`, `normalize_display_path(path)`, `open_url(url)`, `is_process_running(name)`, `steam_roots()`. W2–W4 build against this contract; no new ad-hoc `$HOME`, `/proc`, `sh -c` or `rename` workarounds.
2. **MSVC/CI spike gates parallel work.** W1 starts the Windows build/CI spike first because `nifly` C++/MSVC and `winit`/`wgpu` startup are the largest unknowns.
3. **Single ownership for hot files.**
   - `config.rs` and shared `store.rs` helpers: W1 only.
   - `crates/cli/src/main.rs`: W2 owns game/launch slices; other agents send patches to the coordinator.
   - `studio-gui.rs`: W4 is owner, limited to mechanical changes after the platform contract; an online reviewer checks the diff.
4. **No direct commits/pushes.** Coordinator merges in order: W1 → W2 → W3 → W4 (or W1/W3 parallel after W1), with Windows CI and Linux regression checks after each merge.
5. **W4 status discipline.** User-facing FAQ answers stay marked **Planned** in §5/§11 until W3/W2 tests prove the behaviour; then W4 updates them with evidence.

### Sequence and local-model boundary

1. **Start wave:** W1 build/CI spike + platform contract; W2/W3 inspect modules and write failing tests; W4 audits Unix assumptions and prepares FAQ/working-doc structure.
2. **Parallel build wave:** W2/W3 implement against the platform API; W4 migrates mechanical GUI callsites/texts; W1 finishes CI/packaging.
3. **Integration wave:** coordinator merges W1 → W2 → W3 → W4, runs Windows CI and Linux regression tests.
4. **Cross-platform QA wave:** W3 delivers Windows ↔ Steam Deck round-trip fixtures; W4 updates FAQ/question log from verified behavior; online reviewer/coordinator performs Windows-VM smoke checks.

The local model is primarily assigned to W4: question/decision log, working-doc/FAQ/README/MANUAL updates, static searches for `$HOME`/XDG/`/proc`/`sh`/`xdg-open`/AppImage assumptions, fixture and PowerShell/hand-smoke checklist creation, and mechanical GUI text/path changes. It may do small mechanical Rust refactors/tests if capable, but should not independently implement Windows APIs, MSVC build fixes, launch logic or export/import validation. A local model runs on the Linux machine and provides no Windows runtime; verification always happens through Windows CI or a Windows VM.

## 14. Change log

- 2026-12-21 — Initial Windows support scope created.
- 2026-12-21 — Converted to a living working document; added Windows ↔ Steam Deck export/import requirements, FAQ, test cases, question log, extra phase estimate and open decisions.
- 2026-12-21 — Recorded the four-subagent workstream split, file ownership, model assignment, merge sequence and local-model boundary.
- Dec 22 2026 — Linux `nxm://` desktop association and GUI positional `nxm://` URL handling implemented; Windows registry registration remains planned for v1.1.
