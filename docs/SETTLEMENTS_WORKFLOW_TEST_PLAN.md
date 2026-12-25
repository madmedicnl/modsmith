# ModSmith Settlements Workflow — Tester Checklist

Practical checklist for validating the Fallout 4 **Settlements** workflow in ModSmith **1.6.7-beta** (local AppImage). It covers the optional in-game helper MCM dropdown, the scoped settlement patch, and GUI usability. No coding knowledge is needed; follow the steps in order and record what you see.

Use this document as the source of truth for expected behaviour. If something differs, that is a finding — report it.

---

## 1. Preconditions

Complete every item before testing.

1. **Back up your Fallout 4 saves.**
   - Find the save folder (Windows: `Documents\My Games\Fallout4\Saves`; Proton/Linux: usually `.../Steam/steamapps/compatdata/377160/pfx/drive_c/users/steamuser/Documents/My Games/Fallout4/Saves`).
   - Copy the whole `Saves` folder somewhere safe. ModSmith does not create save backups for you.
   - Do not save over your only good save during testing.
2. **Close Fallout 4 completely** (and the launcher) before using ModSmith.
3. **Start ModSmith 1.6.7-beta** from the local AppImage and select your Fallout 4 profile.
   - If the AppImage will not start because FUSE 2 is missing, launch with `APPIMAGE_EXTRACT_AND_RUN=1 ./ModSmith-1.6.7-beta-x86_64.AppImage`.
4. **Helper prerequisites (only needed for Test A):**
   - **F4SE** installed and the game started through F4SE.
   - **Mod Configuration Menu (MCM)** installed and enabled for the profile.
   - Launch Fallout 4 at least once before testing so MCM has initialised.
5. **Optional scrapping mods:** Scrap Everything and/or Wastelander's Janitor Cart are optional. They add the recipes/automation that make "can I scrap this?" meaningful in Test B; ModSmith's scoping works without them. If installed, keep them enabled.
6. **Remove `tmm 1`.** Check your console auto-exec/startup files and any `.bat` you normally run, and remove `tmm 1`. Also do not type it during testing.
   - `tmm 1` reveals every map marker globally. Saves created after running it are **unsuitable for undiscovered-marker tests** because markers are already discovered and the map state cannot be trusted for "before" results.
   - Use a clean save that has never had `tmm 1` run, or start a new save. Keep one clean pre-test copy so you can retest each option from the same starting point.
7. **Deploy + Sync Plugins**, then **restart Fallout 4** before testing. (In ModSmith: Deploy from the Mods workspace, then Sync Plugins.)
8. **Enable Papyrus logging** so Test A can be checked:
   - In `Documents\My Games\Fallout4\Fallout4Custom.ini` add or set:
     ```ini
     [Papyrus]
     bEnableLogging=1
     bEnableTrace=1
     ```
   - Log location: `Documents\My Games\Fallout4\Logs\Papyrus.log` (Proton: under `.../compatdata/377160/pfx/drive_c/users/steamuser/Documents/My Games/Fallout4/Logs/Papyrus.log`). F4SE writes `f4se.log` under `Documents\My Games\Fallout4\`.
   - Each test session appends to the log or starts fresh; note the timestamp before you begin.

**Testing tip:** the Settlements workspace shows the selected settlement's **marker RefID** in its details panel, and the helper MCM tooltip shows the same RefID (8 hex digits). Record it with every finding — names alone are ambiguous with mod-added settlements.

---

## 2. Test A — Optional helper mod and MCM dropdowns

This tests **ModSmith Settlement Tools**, the optional in-game helper (`ModSmithSettlementTools.esp` + Papyrus script + MCM config). It is never installed automatically.

### A1. Install or update the helper

1. In ModSmith open the **Settlements** tab.
2. Look at the helper status row near the bottom:
   - Not installed: `Optional in-game helper mod (MCM + F4SE): not installed | Install helper mod (H)`
   - Installed, disabled: `... installed, disabled | Enable + update (H)`
   - Installed and enabled: `... installed & enabled (N markers) | Update MCM list (H)`
3. Press **`H`** or click that row. Wait for the status to report installed/updated, marker count and page count.
   - Expected: a normal PATCHES mod named **ModSmith Settlement Tools** is created/updated and enabled last in the profile. It contains `ModSmithSettlementTools.esp`, `Scripts/ModSmithSettlementTools.pex`, `Scripts/ModSmithSettlementStatus.pex`, `MCM/Config/ModSmithSettlementTools/config.json`, and `MCM/Config/ModSmithSettlementTools/settings.ini`.
   - Expected: the audit summary helper line shows `Helper mod: installed + enabled | N marker(s) | MCM ready` when MCM is detected and enabled. If MCM is not detected it still lets you install, but warns; the console `.bat` fallback (Discover buttons) still works without the helper.
4. **Deploy + Sync Plugins**, then **restart Fallout 4** through F4SE.
5. In game, open the **MCM** (pause menu → Mod Configuration), select **ModSmith Settlement Tools**.
   - If the menu is missing: confirm the helper shows installed + enabled in ModSmith, Deploy + Sync Plugins completed, and the game was fully restarted after that. Note whether `f4se.log` shows F4SE loaded.

### A2. MCM layout checks

Expected on the reference profile (59 detected markers):

- Intro section **ModSmith Settlement Tools** with explanatory text and a count line: `Settlements with a map marker: 59. Without a marker (not listed): ...`.
- **4 pages** of **15 settlements each**: `Settlements 1-15`, `Settlements 16-30`, `Settlements 31-45`, `Settlements 46-59` (last page has 14 rows). On your profile the page count follows the marker count shown in the helper status; every full page has 15 rows.
- **Each settlement is one compact row:** settlement name as the label, with a single state dropdown on the same row. There should not be a separate section header per settlement, nor two dropdowns per settlement.
- Each dropdown offers exactly these four options, in this order:
  1. `Undiscovered`
  2. `Discovered only`
  3. `Discovered + fast travel`
  4. `Fast travel off (keep discovered)`
- On opening the MCM/pause menu, the dropdowns show **live state** from the current save: markers never found show `Undiscovered`; discovered markers with fast travel available show `Discovered + fast travel`; discovered markers with fast travel disabled show `Discovered only`. They must not all show `Fast travel off`.
- Hovering/expanding help shows the settlement name and 8-hex-digit RefID.
- Settlements without a linked map marker are not listed; the intro count reports how many were skipped.

Record: number of pages and page names, row layout (single row vs broken/wrapped), any clipped names or overlapping dropdowns.

### A3. Dropdown behaviour per option

Use a clean save where the chosen test marker is **undiscovered** (hidden on the map). Pick a settlement you can reach on the map later, e.g. Sanctuary if it is still undiscovered in that save. **Make a backup copy of the save before each option** — discovery is permanent in that save and MCM cannot undo it.

Selecting a different option applies immediately via `SetSettlementState(markerFormID, optionIndex)`.

| Dropdown selection | Exact expected in-game behaviour | Expected notification | Papyrus log expectation |
|---|---|---|---|
| `Undiscovered` | Live status only; selecting it does nothing and cannot reset discovery. The row refreshes back to the real state. | `ModSmith: no change; undiscovered cannot be restored` | No helper error |
| `Discovered only` | Calls `Enable(false)` then `AddToMap(false)`. The marker appears on the world map as discovered, but fast travel to it is **not** enabled. Row then shows `Discovered only`. | `ModSmith: discovered only (no fast travel)` | No helper error |
| `Discovered + fast travel` | Calls `Enable(false)` then `AddToMap(true)`. The marker appears on the world map and fast travel to it works (normal game restrictions still apply, e.g. enemies nearby or Survival rules). Row then shows `Discovered + fast travel`. | `ModSmith: discovered + fast travel` | No helper error |
| `Fast travel off (keep discovered)` | Calls `EnableFastTravel(false)`. If the marker was visible it stays visible but fast travel is disabled; the row then shows `Discovered only`. On an undiscovered marker it does not reveal it (row stays `Undiscovered`). | `ModSmith: fast travel disabled` | No helper error |

Additional expected behaviour:

- **Live refresh must work both directions.** A marker you discover by walking/exploration must show `Discovered + fast travel` (or `Discovered only` if fast travel is off) the next time you open the pause menu/MCM, without using ModSmith. The helper syncs on pause-menu/MCM open only; there is no background polling while playing. After loading an earlier save where a marker is undiscovered, it must show `Undiscovered` again. If dropdowns do not change after opening the pause menu/MCM, or all rows show the same option, report that as a failure (check `Papyrus.log` for `ModSmithSettlementStatus` errors and `ModSmith Settlement Status: OnInit (...)` trace lines).
- Selecting `Discovered only`, `Discovered + fast travel` or `Fast travel off` must update that row immediately after the action (`MCM.RefreshMenu`) even while the menu stays open.
- Opening the MCM as the very first thing after game load should already show correct statuses (the quest refreshes on init, load and pause-menu open).
- **Every row on every page** works the same way (spot-check at least one row on each of the four pages, and verify navigation to pages 2–4 works).
- The MCM list is static: adding/removing settlement mods or changing the profile requires pressing `H` again in ModSmith, then Deploy + Sync Plugins and a game restart.

### A4. Papyrus log check

After selecting each option at least once, quit to desktop and open `Papyrus.log`:

- Search for `ModSmithSettlementTools` and `Type mismatch`.
- **Pass:** no line containing `Type mismatch for argument 1`, no "cannot be bound"/undefined-function errors from `ModSmithSettlementTools`, and no errors tied to selecting a dropdown. Notifications match the table above and the map changes.
- **Fail example:** selecting an option silently does nothing or logs `Type mismatch for argument 1` (this was a real bug fixed by typed MCM parameters). Report the full log lines and surrounding context.

What to report for Test A: which settlement + RefID, starting marker state (hidden/visible, fast travel working or not), option chosen, notification text, map result, any Papyrus errors, and whether it reproduces after a full game restart on a fresh copy of the clean save.

---

## 3. Test B — Scoped settlement patch (Sanctuary first)

This creates a `PATCHES` mod that **strips** precombine/previs fields (`VISI`, `RVIS`, `PCMB`, `XPRI`, `XCRI`) from all resolved cells of the selected settlement so Scrap Everything can scrap there, while **restoring** those fields on other audit cells that e.g. Scrap Everything stripped. Later non-precombine CELL edits (lighting etc.) are kept.

> **Warnings before you start**
> - Back up saves again and work on a copy. Test on **Sanctuary first**; it is the low-risk baseline. Do not start with a dense urban settlement flagged high risk.
> - **Current scanner scope:** the selected settlement's resolved **main cell plus extension cells** are stripped. Extension cells come from matching `CELL.XLCN` and refs linked to the workbench via `REFR.XLKR` workshop link keywords (this covers All Settlements Extended build areas). Shared cells (for example Sanctuary and Red Rocket) are stripped for either settlement. Dynamic Conquest settlements are not resolved statically; its disabled prototype workbenches are skipped by the helper.
> - **ModSmith does not auto-deploy** the patch. You must run Deploy + Sync Plugins yourself.
> - Pressing `P` again creates another patch mod (filename gets a suffix). Press once per test settlement.

### B1. Create the patch in ModSmith

1. Open the **Settlements** tab and wait for the settlement list and audit to finish loading.
2. Select **Sanctuary** (listed as Sanctuary Hills if that is the profile's display name).
3. Check the **SELECTED SETTLEMENT** details and **AUDIT SUMMARY**:
   - Details show main cell, extension cell count/shared count when applicable, and audit line (precombines on/off, previs on/off, risk, affected cells/audited cells, winning plugin, removed fields).
   - Header or status shows `audit loaded`; audit summary shows a `Restore scope: N audit cell(s) with missing precombine/previs fields` line. Screenshot this before patching.
   - If the audit is still loading, wait. Pressing `P` before it loads must refuse with a message like `patch failed: settlement audit is not loaded; press Refresh (F5) and wait for the audit before creating the strip/restore patch` — it must not silently create a strip-only patch. (Optional negative check; otherwise just wait.)
4. Press **`P`** or click **Create scoped patch (P)** once. Wait for completion.
   - Expected status: `created mod <id> 'ModSmith Settlement Patch Sanctuary': Data/<plugin>.esp stripped <n> cell(s) (<n> field(s) deleted), restored <m> cell(s) (<m> field(s) restored)...; enabled last in '<profile>'; Deploy + Sync Plugins nodig`.
   - Record mod ID, plugin filename (e.g. `ModSmith_Settlement_sanctuary.esp`), stripped cell/field counts, restored cell/field counts, and any warning count/message.
5. Open **Mods**:
   - Expected: new mod **ModSmith Settlement Patch Sanctuary** in category **PATCHES**, enabled and ordered last (or after any mods it must override, including Scrap Everything / Wastelander's Janitor Cart).
6. Click **Deploy**, wait for it to finish, then **Sync Plugins**. Confirm the patch is still enabled and near/at the end of the plugin order.
7. Fully close ModSmith if you like; keep the pre-test save backup untouched.

### B2. Verify in Fallout 4

1. Start the game (F4SE if using the helper; the patch itself does not need F4SE).
2. Load a save where you are **outside Sanctuary's cell** — an interior cell or a distant region. If your only save is inside Sanctuary, load it, walk/travel out, save in a different cell, then reload that new save. A cell already loaded from before the patch may keep old precombine/previs data, so reloading outside is required.
3. Travel to Sanctuary normally and wait a few seconds for the cell to load.
4. With **Scrap Everything** and/or **Wastelander's Janitor Cart** active, test scrapping inside Sanctuary:
   - **Expected inside Sanctuary's resolved cells (main + extension cells, if any):** objects that Scrap Everything normally makes scrappable can now be scrapped in the workshop/scrapping interface (including structures Scrap Everything unlocks); the workshop opens and scrap recipes/automation work. No missing menu entries.
   - **Expected in other cells:** cells that are not part of Sanctuary's resolved cells and were previously stripped by Scrap Everything should have their precombine/previs fields restored. Objects there that Scrap Everything used to allow scrapping should no longer be newly scrappable, and scenery/precombines should remain intact. Exception: cells shared with another settlement you deliberately strip.
   - Watch for visual breakup, flickering, disappearing architecture, falling through the world, crashes, or Papyrus errors.
5. Take screenshots: map/location, what scrapped inside Sanctuary, a neighbouring area that should be intact, and the workshop scrap menu. Note specific objects you scrapped and roughly where they were.
6. Quit without overwriting your clean backup save.

### B3. Rollback

1. In ModSmith **Mods**, disable **ModSmith Settlement Patch Sanctuary** (remove it from the profile if you prefer; optionally delete the store mod afterwards — deleting files is optional and separate from rollback).
2. Run **Deploy + Sync Plugins** again. This removes the deployed patch plugin from the game Data folder.
3. Start Fallout 4 and load a save made **before** the patch test (or any save in a cell outside Sanctuary, then reload outside).
4. Verify scrapping/scenery returns to the pre-patch behaviour. Do not save over the clean backup.
5. If the patch caused a problem, report whether it still reproduces after disabling + Deploy + Sync Plugins and loading a save outside the cell.

What to report for Test B: Sanctuary RefID/plugin filename, pre-patch audit details (risk, restore scope), patch status counts, scrap results inside and outside, any warning messages, and rollback result.

---

## 4. Test C — GUI usability checklist

Check each item in the **Settlements** workspace (and note anything clipped, confusing, or unresponsive).

### Settlement list and details
- [ ] Settlement list loads and shows name, source plugin, main cell, workbench RefID, marker RefID, confidence.
- [ ] Row count in the panel header matches the header count and what is selectable.
- [ ] Long or mod-added settlement names are readable, not cut off ambiguously.
- [ ] Selected row is clearly highlighted.
- [ ] Mouse wheel scrolls the list; click selects the correct row; `↑`/`↓`, `PgUp`/`PgDn`, `Home`/`End` move selection and scroll correctly (including to first/last row).
- [ ] Selected settlement details show cell/audit information (including main + extension cell count / shared count when applicable) and fit without overlapping the next panel.

### Audit summary and helper status
- [ ] Audit loads automatically after the list; header/status changes to `audit loaded` with risk-cell counts.
- [ ] Audit summary shows global INI findings, mod INI scan/findings, risk cells (total/high/medium/low), settlements/affected/plugins scanned, restore scope, warnings, and helper status (installed state, marker count, MCM ready/not detected/not enabled).
- [ ] Long audit lines wrap cleanly; audit panel scrolls with the mouse wheel and shows a visible position indicator when scrollable.
- [ ] Helper row label is correct for each state: not installed / installed, disabled / installed & enabled (N markers) / working.

### Buttons, shortcuts and status
- [ ] Buttons work by mouse: **Refresh (F5)**, **Discover + fast travel (Enter)**, **Discover only (Shift+Enter)**, **Create scoped patch (P)**, helper row (**H**).
- [ ] Keyboard works: `F5` refreshes; `Enter` writes the discover + fast travel `.bat`; `Shift+Enter` writes the discover-only `.bat`; `P` creates a patch; `H` installs/updates helper; `Esc` returns to Mods.
- [ ] Lowercase/uppercase letter keys behave the same; Ctrl/Alt combinations do not accidentally trigger actions.
- [ ] Discover action with a marker RefID writes `ModSmith_Discover_<slug>.bat` in the Fallout 4 game root; status shows the path and whether fast travel is enabled. (You do not need to run it in game—Test A covers actual discovery.)
- [ ] A settlement without a marker RefID refuses with a clear message instead of writing a broken `.bat` (if you can find one).
- [ ] Status messages are readable, wrap within the footer, and do not cover buttons or the key-hint line; error messages say what failed and what to do next.
- [ ] Footer key hints are fully visible, not clipped; report any truncated text, overlapping panels, tiny/low-contrast text, confusing labels, unexpected language, or missing feedback.

---

## 4b. Optional Test D — All Settlements Extended / Conquest

All Settlements Extended 2.0.2 and Conquest 1.3 are installed in the ModSmith store (category `WORLD CHANGES`) but are **not enabled** in the active `fallout4` profile unless you enable them yourself. They are optional and never required by ModSmith.

If you want to validate the extension-cell support:

1. In Mods enable **All Settlements Extended**, then **Deploy + Sync Plugins** and restart Fallout 4. (Back up saves first; ASE changes settlement build borders.)
2. Open **Settlements**. Select Sanctuary or Abernathy Farm and check the detail panel:
   - expected: `cells (N): main + M extension(s) ...` with cell sources such as `[linked-ref]` or `[xlcn]`, and shared cells marked `[shared]`.
   - On a base plugin + ASE 2.0.2 test scan Sanctuary resolved 15 cells (main + extension), Abernathy Farm 8, Castle 14, Spectacle Island 39; see `docs/SETTLEMENTS_ASE_CONQUEST_NOTES.md`; exact counts depend on your full load order and other settlement expanders.
   - The persistent holding cell must never appear in the cell list.
3. Check the audit detail shows `audited X of N` and `affected A of X` counts; create a Sanctuary patch with `P`, confirm the status reports multiple cells stripped (not just 1), then Deploy + Sync Plugins and test scrapping inside the extended Sanctuary build area (and shared cells with Red Rocket) on a backed-up save outside the cell.
4. Rollback as in Test B.

Optional Conquest check (not required; dedicated Conquest support is deferred):
- Enabling Conquest should add a scanner note about initially-disabled template workbenches, and the helper MCM should **not** list its 10 disabled prototype map markers in "Settlements with a map marker". Report any Conquest prototype marker that appears in the MCM list.

## 5. What evidence to send back

For every finding (and at least one pass record per test), include:

1. **Exact steps** you performed, in order, including which settlement/row you clicked and which option you selected.
2. **Settlement name and RefID** (marker RefID and/or cell if shown), profile name, plugin filename and mod name/ID for any generated patch.
3. **Expected vs actual** result — quote the expected line from this checklist and the actual notification/status/message.
4. **Screenshots** of the MCM pages/rows, map before and after, ModSmith Settlements workspace (header, details, audit summary, status bar), Mods list/load order, and in-game scrap result or visual problem.
5. **Logs:** the relevant `Papyrus.log` lines (search for `ModSmithSettlementTools`, `Type mismatch`, and around the timestamp) and `f4se.log` if F4SE/MCM failed to load. Copy the lines into the report or attach the files with the timestamp noted.
6. **Reproduction:** state whether the issue still happens after a full game restart, and after loading a save made **outside** the cell (for Test B). Say whether it also happens on a fresh clean save without `tmm 1`.
7. **Environment:** ModSmith build (1.6.7-beta AppImage), Fallout 4 version, F4SE version, MCM version, whether helper is installed/enabled, and which relevant mods were active (Scrap Everything, Wastelander's Janitor Cart, All Settlements Extended, etc.).

---

## 6. Results template

Copy this into your report and fill it in.

```markdown
# ModSmith Settlements Test Report

- Tester:
- Date/time:
- ModSmith: 1.6.7-beta local AppImage
- Fallout 4 version / F4SE / MCM:
- Profile:
- Relevant mods (Scrap Everything / Wastelander's Janitor Cart / other settlement mods):
- Clean save without tmm 1: yes / no
- Helper status from ModSmith (installed/enabled, markers): 
- Audit status (risk cells, restore scope, warnings):

## Test A — Helper MCM

| Settlement (marker RefID) | Page | Starting state | Option selected | Expected notification | Actual notification | Expected map result | Actual map result | Pass/Fail | Papyrus log lines |
|---|---|---|---|---|---|---|---|---|---|
|  |  | undiscovered / discovered | Default / Discovered only / Discovered + fast travel / Fast travel off |  |  |  |  |  |  |
|  |  |  |  |  |  |  |  |  |  |

MCM layout checks (pages, rows, clipping): 

Papyrus log check (no "Type mismatch for argument 1"): pass / fail — quote lines:

Reproduced after full restart on fresh save copy: yes / no / not retested

## Test B — Scoped settlement patch

| Check | Expected | Actual | Pass/Fail |
|---|---|---|---|
| Audit loaded before P | Header/status "audit loaded"; restore scope shown |  |  |
| Patch created | "ModSmith Settlement Patch Sanctuary" in PATCHES, enabled last, counts shown |  |  |
| Deploy + Sync Plugins | Plugin deployed; still enabled after sync |  |  |
| Scrap inside Sanctuary resolved cells | Works with Scrap Everything / Janitor Cart |  |  |
| Neighbouring cells | Restored/intact, not newly scrappable, no visual breakage |  |  |
| Rollback (disable + Deploy + Sync, pre-patch save) | Prior behaviour restored |  |  |
| Reproduces on save loaded outside cell after restart | yes / no / not applicable |  |  |

Plugin filename, stripped/restored counts, warnings:

In-game notes and object locations:

## Test C — GUI usability

| Area | Pass/Fail | Notes / screenshot |
|---|---|---|
| Settlement list, selection, scrolling, keys |  |  |
| Details panel and audit matching |  |  |
| Audit summary, wrapping, scroll |  |  |
| Helper status and install/update flow |  |  |
| Buttons and keyboard shortcuts |  |  |
| Status messages and footer hints |  |  |
| Clipping / layout / clarity issues |  |  |

## Issues found

| # | Test | Settlement (RefID) | Steps | Expected | Actual | Reproducible after restart / outside-cell reload | Evidence files |
|---|---|---|---|---|---|---|---|
| 1 | A / B / C |  |  |  |  |  |  |
```
