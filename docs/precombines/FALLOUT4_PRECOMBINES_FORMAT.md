# Fallout 4 precombines and previs — Step 3a format findings

Read-only research notes from the installed Fallout 4 1.11.240 install and the active `fallout4` profile on this machine. No game, plugin or profile files were changed to obtain this data.

Use `modsmith precombines probe` to reproduce the live values. The probe is read-only.

## Selected test cells

The test set covers the requested locations:

| Requested location | Cell key | Editor ID | Display name | Kind | Grid (Commonwealth `0x0000003C`) |
| --- | --- | --- | --- | --- | --- |
| Broadway Diner | `Fallout4.esm:00DAA6` | `Gluttonydiner` | — | exterior | `(7, 12)` |
| Red Rocket interior | `Fallout4.esm:05E62F` | `RedRocket01` | Mole Rat Den | interior | — |
| Red Rocket exterior | `Fallout4.esm:00DD9F` | `RedRocketExt` | — | exterior | `(-17, 19)` |
| Red Rocket exterior 02 | `Fallout4.esm:00DDA0` | `RedRocketExt02` | — | exterior | `(-18, 19)` |
| Red Rocket cave exterior | `Fallout4.esm:00DDC0` | `RedRocketCaveExt` | — | exterior | `(-17, 18)` |
| Sanctuary exterior | `Fallout4.esm:00DD60` | `SanctuaryExt` | — | exterior | `(-20, 21)` |

The surrounding Sanctuary exterior cells (`SanctuaryExt02`..`SanctuaryExt10`) exist in the same worldspace and can be probed by Editor ID as well.

Reproduce the probe command used for the baseline:

```sh
modsmith --json precombines probe --profile fallout4 \
  --cell Gluttonydiner --cell RedRocket01 --cell RedRocketExt \
  --cell RedRocketExt02 --cell RedRocketCaveExt --cell SanctuaryExt
```

## CELL subrecords observed

The following fields are present in the base `Fallout4.esm` CELL records of the test cells:

| Subrecord | Observed payload | Finding |
| --- | --- | --- |
| `VISI` | 2 bytes, `24 1F` on all test cells | Present only as a marker/flag pair on these precombined cells; semantics not needed for the probe. |
| `PCMB` | 2 bytes, `24 1F` on all test cells | Same marker/flag pair as `VISI` on these cells. |
| `RVIS` | 4-byte FormID-like value | Exterior previs file ID: `0x0000DAA7` (`Gluttonydiner`), `0x0000DDC1` (`RedRocketExt`, `RedRocketExt02`, `RedRocketCaveExt`), `0x0000DD61` (`SanctuaryExt`). Absent on interior `RedRocket01`. |
| `XPRI` | variable array of 32-bit values | Present on the test cells (12..208 bytes); semantic layout is not needed for 3a and remains to be checked in 3b. |
| `XCRI` | variable blob, parsed below | Precombined mesh hash list and reference→mesh pair mapping. |
| `XCLC` | `x: i32`, `y: i32`, 4 bytes flags | Exterior grid coordinates. |

`RVIS` resolves the previs file path for exterior cells; for interiors the cell's own FormID is used.

## XCRI layout

`XCRI` payload is a little-endian array structure:

```text
u32 mesh_hash_count
u32 pair_word_count            # always 2 * reference_pair_count
u32 mesh_hashes[mesh_hash_count]
u32 pair_words[pair_word_count] # pairs of (refr_form_id, mesh_hash), both u32
```

Verified invariants on the base test cells:

- Payload length is exactly `8 + 4 * mesh_hash_count + 4 * pair_word_count`.
- `pair_word_count` is even.
- `mesh_hashes` are unique 32-bit hash suffixes.
- Every pair's second word is one of `mesh_hashes`.
- Every pair's first word is a `REFR` FormID present in the cell (base records).
- Pair FormIDs are unique; not every REFR in a cell is included (dynamic/non-combined references are omitted).

The reference FormID in a pair is relative to the cell owner's master/plugin FormID space; the hash is the 8-hex suffix of a precombined mesh:

```text
Meshes/PreCombined/<CELL_ID_8HEX>_<HASH_8HEX>_OC.NIF
```

`XCRI.mesh_hash_count` equals the number of `_OC.NIF` files; `pair_count` is `pair_word_count / 2`.

## Previs and mesh assets

Assets for the base test cells were found in `Fallout4 - MeshesExtra.ba2` (General/GNRL BA2):

```text
Meshes/PreCombined/<CELL_ID_8HEX>_<HASH_8HEX>_OC.NIF   (combined mesh per XCRI hash)
Meshes/PreCombined/<CELL_ID_8HEX>_Physics.NIF           (collision)
Vis/<OWNER_PLUGIN>/<UVD_ID_8HEX>.UVD                    (previs)
```

- Interior: `UVD_ID` = cell FormID (`RedRocket01` → `Vis/Fallout4.esm/0005E62F.UVD`).
- Exterior: `UVD_ID` = resolved `RVIS` (`Gluttonydiner` → `0000DAA7`, `SanctuaryExt` → `0000DD61`, Red Rocket exteriors → `0000DDC1`).
- For base cells the owner plugin is `Fallout4.esm`.
- `RVIS` values are resolved through the winning CELL plugin's master list.

Baseline (base `Fallout4.esm` CELL record):

| Cell | Editor ID | XCRI meshes | XCRI pairs | Physics | Previs file |
| --- | --- | ---: | ---: | --- | --- |
| `00DAA6` | `Gluttonydiner` | 29 | 144 | `0000DAA6_Physics.NIF` | `Vis/Fallout4.esm/0000DAA7.UVD` |
| `05E62F` | `RedRocket01` | 17 | 532 | `0005E62F_Physics.NIF` | `Vis/Fallout4.esm/0005E62F.UVD` |
| `00DD9F` | `RedRocketExt` | 45 | 367 | `0000DD9F_Physics.NIF` | `Vis/Fallout4.esm/0000DDC1.UVD` |
| `00DDA0` | `RedRocketExt02` | 41 | 317 | `0000DDA0_Physics.NIF` | `Vis/Fallout4.esm/0000DDC1.UVD` |
| `00DDC0` | `RedRocketCaveExt` | 37 | 148 | `0000DDC0_Physics.NIF` | `Vis/Fallout4.esm/0000DDC1.UVD` |
| `00DD60` | `SanctuaryExt` | 26 | 488 | `0000DD60_Physics.NIF` | `Vis/Fallout4.esm/0000DD61.UVD` |

All expected `_OC.NIF`, `_Physics.NIF` and `.UVD` entries were found in `Fallout4 - MeshesExtra.ba2`.

## Current active profile baseline

The active profile has these winning CELL providers (read-only snapshot):

| Cell | Winning plugin (order) | Winning XCRI | Note |
| --- | --- | --- | --- |
| `00DAA6` | `broadwaydiner.esp` (290) | 29 meshes / 144 pairs | Broadway Diner preserves the base XCRI. |
| `05E62F` | `OA_LootableMaterialsCrates_vanilla_mergedDLC.esp` (91) | 17 / 532 | Preserves base XCRI. |
| `00DD9F` | `nimrouthomedecorexp.esp` (277) | 45 / 367 | Preserves base XCRI. |
| `00DDA0` | `Scrap Everything - Ultimate Edition.esp` (267) | **absent** | Winning CELL drops `PCMB`/`VISI`/`RVIS`/`XCRI`; later Precombines Baker / rebuild path is needed. |
| `00DDC0` | `Scrap Everything - Ultimate Edition.esp` (267) | **absent** | Same. |
| `00DD60` | `Scrap Everything - Ultimate Edition.esp` (267) | **absent** | Same. |

This distinction is deliberate for 3a/3b: Broadway Diner and Red Rocket interior/exterior still carry precombine data, while Scrap Everything's exterior overrides do not. Both states are useful test cases.

## Precombined NIF observations (preview for 3b)

Extracted with ModSmith's read-only BA2 lookup/probe path and inspected only via strings/header:

- NIF version header string: `Gamebryo File Format, Version 20.2.0.7`.
- Original tool path string points at CK-generated `...\\CombinedMeshes\\PreCombined\\<CELL>_<HASH>_OC.hkt`.
- Block/string names seen: `NiNode`, `BSXFlags`, `BSMeshLODTriShape`, `BSPackedCombinedSharedGeomDataExtra`, `BSLightingShaderProperty`, `BSShaderTextureSet`, `NiAlphaProperty`, `BSTriShape`.
- Physics NIF additionally contains Havok blocks (`bhkNPCollisionObject`, `bhkPhysicsSystem`).

These are only observations; full NIF block layout and geometry-merging generation are 3b work. No precombine files were generated or changed in 3a.

## Probe implementation

`modsmith precombines probe --profile <profile> --cell <query> ...` is read-only:

- Resolves the active CELL winner through ModSmith's Records index.
- Reads every provider's CELL record (`EDID`, `FULL`, `VISI`, `PCMB`, `RVIS`, `XCLC`, `XCRI`).
- Parses and validates `XCRI`.
- Resolves `RVIS` through the winning plugin's masters.
- Checks loose files and base `Fallout4 - MeshesExtra.ba2` / `Fallout4 - Meshes.ba2` for every expected `_OC.NIF`, `_Physics.NIF` and `.UVD` entry.
- Makes no writes and does not deploy, purge or change the load order, so the game stays playable via ModSmith.


## Step 3b start — read-only base planner and eligibility rule

`modsmith precombines plan --profile fallout4 --cell <EditorID|FormID|key> ...` reads the base `Fallout4.esm` CELL/REFR records, builds a conservative precombine eligibility plan, resolves each candidate's base `STAT`/`SCOL` record and `MODL` path, checks model presence in the base mesh BA2 names, and compares the plan with the shipped `XCRI` pairs. It writes nothing and does not merge active mod overrides yet.

Current conservative eligibility rule (step 3b start):

1. `REFR` is in the cell's temporary children group (`GRUP` type 9).
2. Reference flags (without compressed 0x40000) are `0` or `0x8000`.
3. Reference has `NAME` + `DATA`, and only allowed extra subrecords: `XSCL`, `XLYR`, `XMSP`, `XALP`.
4. Base object signature is `STAT` or `SCOL`, has `MODL`, and does not have marker flag `0x800000`.
5. `MODL` resolves case-insensitively to a file in `Fallout4 - MeshesExtra.ba2` or `Fallout4 - Meshes.ba2`.

Base comparison results (six test cells):

| Cell | Temporary REFRs | Eligible by rule | Shipped XCRI pairs | Eligible in base XCRI | Eligible extra | Base XCRI pair not eligible | Models missing |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `Gluttonydiner` | 194 | 144 | 144 | 144 | 0 | 0 | 0 |
| `RedRocket01` | 795 | 533 | 532 | 532 | 1 | 0 | 1 |
| `RedRocketExt` | 478 | 400 | 367 | 367 | 33 | 0 | 0 |
| `RedRocketExt02` | 508 | 357 | 317 | 317 | 40 | 0 | 1 |
| `RedRocketCaveExt` | 196 | 148 | 148 | 148 | 0 | 0 | 2 |
| `SanctuaryExt` | 756 | 601 | 488 | 488 | 113 | 0 | 0 |

Conclusions:

- Recall against shipped `XCRI` is 100% across the six cells: every reference paired in base XCRI passes the conservative rule.
- `Gluttonydiner` and `RedRocketCaveExt` match the shipped precombine set exactly.
- Extras are mostly settlement/workshop-style objects (debris, ruined player-house furniture, street lamps, branches, vehicles) plus a few markers/missing-model entries excluded by the explicit filters. They may be deliberately left out of vanilla precombines so they remain individually scrappable/movable, and vanilla plugins may also predate later cell edits. The planner marks these separately (`eligible_not_in_base_xcri`) so 3b can decide a safer settlement/scrap policy before geometry generation.
- `RedRocket01` has one extra eligible ref (`MarshScumM01`), likely a non-precombined/decoration entry in the vanilla cell; it stays visible in the plan as an extra.

Next 3b work: parse the precombined 3D source meshes, determine the chunk assignment (current 45/41/26... XCRI hashes per cell), merge geometry, and rebuild the precombine/Physics NIF pair with collision and XCRI/CELL output. Nothing has been generated or installed.


## Safe scrap policy (optional, planner-side)

`modsmith precombines plan ... --scrap-opt-in <categories>` classifies eligible base-cell references and reports which ones a policy would leave out of a generated precombine (so they stay individual, removable references):

- selectable categories: `debris`, `foliage`, `props`, `vehicles`, `structures`, `workshop_objects`;
- shortcut `all-except-terrain` selects all six selectable categories;
- always protected: `terrain` (terrain/ground/water-like paths and EDIDs) and `unknown` (unclassified; never selectable);
- an explicit `--scrap-opt-in terrain` is rejected.

This is **classification only** in the read-only planner. It does not yet generate precombines, add workshop scrap recipes, or make objects scrappable in game. Classification is heuristic from the base object `EDID` and normalized `MODL` path.

Important design constraints:

- Vanilla base precombines already omit many settlement/workshop debris and player-house objects (the extras visible in the planner table), which keeps them independently removable. A safe builder must preserve that property instead of baking opt-in scrap objects into new combined geometry.
- Excluding an object from the combined mesh is not enough to make it a good scrap target: load-bearing architecture/floors/stairs, water/terrain, workshop/quest actors/markers, navmesh and collision matters. Removing floors or structures can still make the player fall through or break traversal even if the precombine remains valid.
- `all-except-terrain` is therefore a broad, reviewable opt-in rather than a blanket safe default. Prefer `debris,foliage,props` or `debris,props,vehicles,workshop_objects` first; add `structures` only per-cell after review.
- A precombine-breaking scrap mod (Scrap Everything) also changes workshop scrapping mechanics. A builder-side policy can remove the need to disable/break precombines for selected objects, but it does not by itself replace those workshop recipe changes.

Example (base planner, all-except-terrain):

| Cell | Eligible | Leave uncombined | Selected categories | Protected unknown |
| --- | ---: | ---: | --- | ---: |
| `Gluttonydiner` | 144 | 89 | debris 39, foliage 42, props 4, structures 4 | 55 |
| SanctuaryExt | 601 | 454 | debris 133, foliage 274, props 32, structures 14, vehicles 1 | 147 |
| RedRocketExt | 400 | 317 | debris 104, foliage 195, props 10, structures 6, workshop_objects 2 | 82 |
| RedRocketExt02 | 357 | 277 | debris 112, foliage 134, props 25, structures 6 | 79 |
| RedRocketCaveExt | 148 | 121 | debris 25, foliage 61, props 10, structures 25 | 27 |
| RedRocket01 | 533 | 231 | debris 101, foliage 52, structures 78 | 301 |

The high `unknown` counts show why unclassified objects stay protected by default and why a real builder needs explicit per-cell review before leaving structures out.
