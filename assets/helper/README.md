# ModSmith Settlement Tools helper mod assets

`ModSmithSettlementTools.psc` and `ModSmithSettlementStatus.psc` are the Papyrus
sources for the optional helper mod. They are compiled to `.pex` with Caprica
0.3.0 for Fallout 4. `ModSmithSettlementTools` provides the MCM dropdown action
(live state read-back and discovery/fast-travel changes). `ModSmithSettlementStatus`
is attached to a start-game-enabled quest in `ModSmithSettlementTools.esp` and
refreshes live marker states into MCM settings on game load, when the pause
menu/MCM opens, and with a lightweight repeating timer (`RefreshInterval`, 2
seconds) so markers discovered during normal play update even without opening
MCM first. It reads and writes MCM settings directly (no cross-script calls) and
guards MCM with `MCM.IsInstalled()`.
At install time ModSmith generates `ModSmithSettlementTools.esp` (master:
`Fallout4.esm`, with a QUST whose VMAD carries the marker FormID array), both
compiled PEX files, `Data/MCM/Config/ModSmithSettlementTools/config.json`
listing settlement map markers from the active profile, and
`Data/MCM/Config/ModSmithSettlementTools/settings.ini` registering default
integer values for every dropdown id (required so MCM accepts live updates).

The helper mod only uses vanilla Papyrus `ObjectReference.AddToMap`,
`ObjectReference.IsMapMarkerVisible`, `ObjectReference.CanFastTravelToMarker`,
`ObjectReference.EnableFastTravel`, F4SE `RegisterForExternalEvent` and MCM
`IsInstalled`/`GetModSettingInt`/`SetModSettingInt`/`RefreshMenu`. It defines `Discover`, `ToggleFastTravel`
(legacy), `LiveState`, `SyncSetting` and `SetSettlementState` (dropdown states
0-3). No external mod code or assets are reused.

Dropdown display states are live: 0 Undiscovered, 1 Discovered only, 2 Discovered
+ fast travel; option 3 is the Fast travel off action (after applying, status
snaps to 1). Setting IDs use signed decimal marker FormIDs:
`iState_<signed marker FormID>:Settlements`.

Rebuild PEX (requires Caprica and Fallout 4 Papyrus source stubs):

    caprica ModSmithSettlementTools.psc ModSmithSettlementStatus.psc -g fallout4 -o out -f FO4.flg -i <FO4 Papyrus source dir>

Compile flags used for this build: Hidden, Conditional, Default, Const,
Mandatory, Collapse. The PEX in this directory is already compiled.
