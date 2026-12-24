# Settlements: All Settlements Extended and Conquest notes

This note records the technical research behind ModSmith's 1.6.3-beta settlement extension-cell support.

## All Settlements Extended (Nexus 25316, tested 2.0.2)

Archive: `AllSetsExtended.esp` + `AllSetsExtended - Main.BA2` (27 border STAT meshes under `Meshes\Neeher\ASE`).

- Master: `Fallout4.esm` only; regular ESP.
- Adds 27 border STATs, 2 LAYRs, 13 new buildable trigger/border REFRs, and overrides 238 CELLs plus 8,360 existing refs (REFR/ACHR), 28 LCTNs, 7 PGREs, 1 PHZD, 1 WRLD.
- It does not add workbenches or map markers; it extends 29 base-game exterior Commonwealth settlements.
- It keeps precombine/previs fields (`VISI`, `RVIS`, `PCMB`, `XCRI`, `XPRI`) intact on 237 exterior cells. The 238th cell is the persistent holding cell `Fallout4.esm:018AA2`, which has no precombine fields and must never be stripped/patched as a settlement cell.
- Ownership signals:
  - `CELL.XLCN` points to the settlement workshop location (`LCTN`) for most cells (including some empty cells).
  - A ref belongs to a workbench when a winning `REFR.XLKR` pair targets the workbench REFR with a workshop link keyword (`WorkshopItemKeyword`, `WorkshopInternalPowersItem`, `WorkshopLinkedPrimitive`, `WorkshopLinkedBuildAreaEdge`, etc.). Its parent cell is then an extension cell.
  - `XLCN` alone misses cells without it and cells assigned to neighbouring locations; `REFR.XLRL` mirrors cell locations and is not ownership evidence. The reliable union is `XLCN == settlement location` OR a linked ref's parent cell.
- Shared cells exist (Sanctuary and Red Rocket: `00DD5E`, `00DD7F`, `00DD80`), so selecting either strips them; ModSmith marks cells `shared` and dedupes.
- `XPRM` geometry is only an approximate fallback; ModSmith does not use it for patch targets.

### ModSmith implementation

- `crates/core/src/settlements.rs` parses winning `CELL.XLCN`, `REFR.XLRL` and `REFR.XLKR` (with latest override semantics for cells/refs).
- `SettlementInfo.cells` contains the main cell plus extension cells with `source` (`main`, `xlcn`, `linked-ref`) and `shared` metadata; the persistent holding cell (workbench parent) is excluded.
- `settlements patch` (CLI and GUI) strips all resolved cells for the selected settlement and restores all other audit cells.
- Audit aggregates across resolved cells (`cell_count`, `audited_cell_count`, `affected_cell_count`, worst risk, union of removed fields/plugins).
- Tested on the real ASE 2.0.2 plugin + Fallout4.esm base: 29 settlements with extension cells; e.g. Abernathy 8 cells, Sanctuary 15, Spectacle Island 39, Red Rocket 11, Castle 14, Jamaica Plain 12. (Counts include the main cell and depend on the active base plugins.)

## Conquest (Nexus 12511, tested 1.3)

Archive: `Conquest.esp` + `Conquest - Main.ba2` + `Conquest - Textures.ba2` + readme.

- Conquest is a runtime settlement/camping framework, not a static collection of settlements.
- Its ESP contains 10 disabled prototype slots (10 LCTNs, 10 parking cells, 10 disabled workshop REFRs/map markers, buildable triggers, menus/globals). Scripts (`_Camp_SettlementManagerScript`, `_Camp_WorkshopScriptEx`, `_Camp_PlaceableCampsite`, etc.) create/move/enable a slot at the player's chosen site at runtime; built slots, positions, discoveries and inventories live in the save.
- Static scanning cannot know where a player placed a Conquest settlement; its prototype cells are dummy parking cells and the real settlement can be in an arbitrary existing world cell.
- A static patch for the prototype slot would target an unrelated parking cell. Listing the 10 prototype markers in the MCM helper would also expose disabled placeholder markers.

### Decision

- No dedicated Conquest support initially.
- Generic guard: settlements whose workbench REFR has the initially-disabled flag are treated as templates/prototypes:
  - the settlement scanner adds a note;
  - the optional helper MCM skips them and reports them in `skipped_disabled_workbenches`.
- Later options: runtime Papyrus companion/export, save parsing, or manual cell FormID input; all are deferred until settlement scrapping is proven.
