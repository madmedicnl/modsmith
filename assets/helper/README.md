# ModSmith Settlement Tools helper mod assets

`ModSmithSettlementTools.psc` is the Papyrus source for the optional helper mod.
It is compiled to `ModSmithSettlementTools.pex` with Caprica 0.3.0 for Fallout 4.
At install time ModSmith adds an empty `ModSmithSettlementTools.esp` (master:
`Fallout4.esm`), the compiled PEX, and a generated
`Data/MCM/Config/ModSmithSettlementTools/config.json` listing settlement map
markers from the active profile.

The helper mod only uses vanilla Papyrus `ObjectReference.AddToMap` and
`ObjectReference.EnableFastTravel`. It defines `Discover`, `ToggleFastTravel`
(legacy) and `SetSettlementState` (dropdown states 0-3). No external mod code
or assets are reused.

Rebuild PEX (requires Caprica and Fallout 4 Papyrus source stubs):

    caprica ModSmithSettlementTools.psc -g fallout4 -o out -f FO4.flg -i <FO4 Papyrus source dir>

Compile flags used for this build: Hidden, Conditional, Default, Const,
Mandatory, Collapse. The PEX in this directory is already compiled.
