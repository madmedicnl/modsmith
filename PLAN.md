# ModSmith — plan van aanpak

Modmanager en 3D-studio voor Linux/Steam Deck, native Wayland, zonder Wine of XWayland.
Werktitel: **ModSmith**. Licentie: **GPL-3.0-or-later**.

## 1. Vastgelegde beslissingen

| Onderwerp | Beslissing |
|---|---|
| Taal | Rust; C++ alleen als FFI-laag om bestaande GPL-bibliotheken (`nifly`, BodySlide-core) |
| UI/3D | `wgpu` + `winit` (Wayland-backend), `egui` of `iced`; Vulkan op Deck, GLES-fallback |
| Eigen ontwerp | Geen fork van Vortex; wel dezelfde externe formaten (Nexus-collecties, `nxm://`, FOMOD, plugins.txt, REDmod) |
| Eerste game | Fallout 4, daarna Cyberpunk 2077, daarna Starfield |
| BodySlide/OS-scope | Eerst FO4 body/outfit-sliders + native preview; weight painting, conforming, physics en FBX later |
| Nexus | Persoonlijke API-key; Premium-flow en free-flow (`nxm://` via browser) allebei ondersteunen |
| Deck | Desktop Mode eerst; controller/Game Mode in fase 5 |
| Repo | `~/Projects/modsmith` |
| Case-gevoeligheid | Paden altijd case-insensitief behandelen bij lookup/merge; nooit zustermappen die alleen in casing verschillen; CP2077 bekende mappen exact lowercase (zie `AGENTS.md`) |
| Laadvolgorde | Vaste kategoriereeks als default deploy-/laadprioriteit (zie sectie 3a) |
| DLL's bij uitzetten | Actieve DLL's worden direct uit de game-map verplaatst naar `parked-dlls/<profiel>/<pad>.off` (nooit actief achterlaten) |
| Bediening | Volledig headless per CLI te besturen door AI-agents, zonder TTY-prompts of GUI-dialogen |

## 2. Architectuur

Eén workspace, één binary (`modsmith`), submode `--studio` of los tabblad in dezelfde UI.

```
crates/
  core/      store, profielen, SQLite, downloads, Nexus API, nxm, collecties, FOMOD, deploy/purge
  games/     trait Game + plugins: fo4, cp2077, starfield
  studio/    NIF via nifly FFI, slider/outfit-formaten, mesh-bewerking, wgpu-renderer
  ui/        modlijst, collecties, conflicten, slider-paneel, 3D-viewport
  cli/       binary, argumenten, headless commands
```

### Data-opbouw

- **Store**: content-addressed op sha256, elke mod is een map in de store; nooit direct in de game-map wonen.
- **Profielen**: eigen modlijst, load order, deploy-manifest per profiel.
- **Deploy**: hardlinks store → game-map (zelfde filesystem, anders kopiëren), manifest met exact wat geplaatst is zodat purge niets van de gebruiker raakt. Geen overlayfs.
- **Portable**: standaard XDG-paden; `--portable` of `modsmith.portable` naast de binary zet alles in `./data/` en `./config/`.
- **API-key**: nooit in de repo of logs. Laden uit `$XDG_CONFIG_HOME/modsmith/nexus_api_key` (chmod 600), keyring, of env `MODSMITH_NEXUS_KEY`.

### Game-plugins

- **Fallout 4**: `Data/` deploy, `plugins.txt` + load order, INI, BA2-index, FOMOD, BodySlide-projecten. Next-Gen vs. downgrade-runtime is een compatibility rule.
- **Cyberpunk 2077**: REDmod, `archive/pc/mod`, `r6/scripts`, detectie CET/TweakXL/ArchiveXL, REDmod load order, Steam- en GOG-paden, aparte paden voor native Linux vs. Proton.
- **Starfield**: zelfde Bethesda-kern (Data, plugins.txt, BA2). `nifly` heeft voor Starfield alleen initiële ondersteuning zonder mesh/morph; studio is daar beperkt.

### Studio (BodySlide + Outfit Studio)

- UI en viewport nieuw in Rust/wgpu; kern (NIF, morphs, sliders, eventueel physics) uit de GPL C++-core via stabiele C ABI.
- Doel: Wayland-only, dus `WAYLAND_DISPLAY` zonder `DISPLAY`/XWayland moet de preview gewoon tonen.
- Output van een build wordt een gegenereerde mod in de store, niet een los bestand in `Data/`.

## 3. Agent-interface (vast ontwerpcontract)

Elke functie is vanaf de commandline te bedienen zonder menselijke tussenkomst. De GUI is een dunne laag bovenop dezelfde core.

- **Geen prompts**: nooit wachten op stdin, TTY of muis. Wat destructief is (purge, delete, overwrite) vereist een expliciete vlag (`--yes`), geen vraag. `--dry-run` toont het plan zonder uit te voeren.
- **Machine-leesbare output**: `--json` schrijft één JSON-object naar stdout (schema-versie, `ok`, data, fouten); voortgang en logs gaan naar stderr. Stabiele exitcodes: 0 ok, 1 fout, 2 ongeldige invoer, 3 niet gevonden, 4 conflict.
- **Idempotent en herstartbaar**: elke stap (download, install, deploy, purge, build) is los aanroepbaar en herhaalbaar; halverwege afbreken laat een geldige staat achter of een hervatbaar journaal.
- **Geen eerste-run-wizard**: config via env (`MODSMITH_NEXUS_KEY`, `MODSMITH_CONFIG_DIR`, `MODSMITH_DATA_DIR`), keybestand of CLI-vlaggen; paden naar games via `--game-path` of config. Geen D-Bus/portal nodig in headless modus.
- **Volledige dekking**: detectie, downloads, `nxm://`-verwerking, install, FOMOD-keuzes, collecties, profielen, load order, deploy/purge, save-snapshots, studio-builds en renders (PNG-offscreen) hebben alle een CLI-commando. `modsmith help --json` documenteert ze.
- **Inspectie**: `modsmith status --json` geeft de volledige toestand (games, profielen, actieve deploy, lopende taken) zodat een agent kan plannen zonder de UI te lezen.

## 3a. Default laadvolgorde (vast)

Van laag naar hoog prioriteit; bij conflicten wint de latere mod. Binnen dezelfde categorie geldt de enable-volgorde. Mods zonder categorie sorteren onderaan (vóór FOUNDATION). Deze volgorde geldt voor deploy-prioriteit en wordt in fase 3 ook de standaardgroepering voor plugins.txt; LOOT-regels kunnen later per plugin afwijken.

1. UNCATEGORIZED (alleen mods zonder categorie)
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

Categorie zetten: `modsmith mods categorize <mod-id> "<categorie>"` (of `--clear`); bekijken: `modsmith profiles order <profiel>`. BodySlide-output zal later standaard in OUTFITS & APPEARANCE landen, achteraan binnen die groep zodat builds outfits overschrijven.

## 4. Fasen

### Fase 0 — Spikes
- Workspace + CI opzetten (build tegen oude glibc-container).
- Bestaande BodySlide/OS Linux-build testen met `GDK_BACKEND=wayland`, XWayland uit; gap documenteren.
- `nifly` + `wgpu` proof-of-concept: FO4 NIF laden en tonen op pure Wayland.
- Nexus API-key valideren tegen `/v1/users/validate.json`.
- **Klaar als**: besluiten vastgelegd en de viewport toont een NIF zonder X11.

### Fase 1 — Kern + Fallout 4
- Store, profielen, archief-extractie (zip/7z/rar), deploy/purge met manifest.
- Steam/Proton-detectie en FO4-plugin.
- CLI: install, deploy, purge, list, profile.
- **Klaar als**: mod installeren, deployen, purgen werkt en FO4 ziet de mod.

### Fase 2 — Nexus + collecties + Cyberpunk 2077
- API-client, downloads met sha256-check, `nxm://`-handler, browser-flow voor free accounts.
- `collection.json` + regels, FOMOD-installer, CP2077-plugin.
- **Klaar als**: een Nexus-collectie voor CP2077 installeert en draait op Linux.

### Fase 3 — Bethesda-tools + Starfield
- plugins.txt/load order (libloot via FFI), INI, BA2/BSA, save-snapshots, Starfield-plugin.
- **Klaar als**: FO4/Starfield-load order klopt en saves terugzetten werkt.

### Fase 4 — Studio
- NIF/OSD/TRIA, sliders bouwen, wgpu-preview; daarna Outfit Studio-bewerkingen (conform, weight paint).
- **Klaar als**: CBBE-body laden, slider aanpassen, NIF bouwen en bekijken zonder XWayland.

### Fase 5 — Portable + Steam Deck
- `--portable`, AppImage/`tar.zst`, controller-navigatie, Game Mode-test.
- **Klaar als**: dezelfde bundel vanaf USB draait op desktop en Deck.

## 5. Stand van zaken

### Fase 0 — resultaten
- **Bestaande BodySlide/Outfit Studio Linux-build (6.2.0-bundel)**: start niet met `DISPLAY` leeg en `WAYLAND_DISPLAY` gezet; foutmelding `Unable to initialize GTK+, is DISPLAY set properly?`. De huidige Linux-build leunt dus op X11/XWayland. Eigen UI + wgpu-viewport is nodig.
- **`nifly` + wgpu-spike**: `nifly` (submodule `vendor/nifly`, commit `108d7d6`) bouwt via `build.rs`/`cc` als C++17; `nifview` laadt een Fallout 4-NIF (8 shapes, 95.503 vertices, 169.014 triangles), rendert via Vulkan op de NVIDIA RTX 4060 en schrijft een PNG. Venstermodus met `DISPLAY` en `XAUTHORITY` uitgezet op niri/Wayland: 10 frames gerenderd, 0 connecties naar de X11-socket, schone exit.
- **Nexus API**: key gevalideerd (`nexus status`), account Premium + Supporter.

### Fase 1 — resultaten
- Store (content-addressed, sha256), import van zip/7z en rar (via `bsdtar`), layout-normalisatie (`Data/` en wrapper-mappen strippen), idempotent `mods add`.
- Profielen (JSON-state, atomaire writes), mods aan/uit in prioriteitsvolgorde.
- Fallout 4-detectie via Steam `libraryfolders.vdf` + Proton-prefix (`compatdata/377160`), plus `--game-path`/`MODSMITH_FO4_PATH` override.
- Deploy/purge met preflight-conflictdetectie (exit 4), hardlink met copy-fallback, backup van vreemde bestanden (`--force --yes`), herstel bij purge, bescherming van gewijzigde bestanden, stale-file-opruiming bij disable.
- CLI volgens agent-contract: `games detect`, `mods add|list`, `profiles create|list|enable|disable`, `deploy`, `purge`, `status`, alle met `--json`, stabiele exitcodes en `--dry-run`.
- Integratietests (core + CLI) draaien groen; clippy schoon.

### Fase 2 — resultaten (deel 1)
- Nexus-client: accountvalidatie, modbestanden (`nexus files`), CDN-downloadlinks (Premium of nxm-key), GraphQL `collectionRevision`, collectie-archiefdownload.
- Downloader: streaming naar `.part`, md5-verificatie, hergebruik van geverifieerde downloads, sha256-registratie.
- `nxm://`-parser en `nxm handle <url> [--profile P]` voor modbestanden en collecties; live getest met een CP2077-mod (md5 klopte, geïmporteerd en ge-enablet).
- Collecties: `collections inspect`, `collections install --profile P [--revision N] [--dry-run]`; downloadt curator-archief, parseert `collection.json`, downloadt pinned `modId`/`fileId` per mod, verifieert md5, importeert in de store, enablet in fasevolgorde, slaat manifest + `modRules`/`fbLoadOrders` op in `state/collections/<profile>.json`. Dry-run live getest op `iszwwe` (364 mods).
- CP2077-detectie via Steam en `--game-path`; deploy/purge werkt nu voor `fo4` en `cp2077` (game-root als data-dir, `archive/`, `bin/`, `r6/`, `mods/` blijven behouden bij layout-normalisatie).
- Unit- en integratietests voor nxm-parser, collectiemanifest, CP2077-deploy en mapnormalisatie.

### Fase 2 — resultaten (deel 2: FOMOD)
- **FOMOD-beleid (vast)**: bij automatische installatie faalt een FOMOD nooit de import. Ongeldige of ontbrekende keuzes vallen per group terug op de default-optie (SelectExactlyOne/SelectAtLeastOne: eerste optie; SelectAny: Required/Recommended; SelectAll: alles behalve NotUsable). Bij een onparsebare config wordt de databoom zonder `fomod/` geïnstalleerd. Elke terugval wordt vastgelegd in `record.fomod` (`auto_selected`, `reason`) en gerapporteerd; de melding verwijst naar `modsmith mods configure <mod-id> --fomod-choices <file.json>` voor als de mod geen settingsmenu in-game heeft.
- FOMOD-parser (`roxmltree`) met UTF-8/UTF-16 BOM-ondersteuning (FOMOD Creation Tool schrijft UTF-16LE), stappen/groups/plugins, `conditionFlags`, `conditionalFileInstalls` en `folder`/`file`-mappings met traversal-bescherming.
- `mods add --fomod-choices <file>`, `mods show <mod-id>`, `mods configure <mod-id> [--fomod-choices <file>]`; collectie-`choices` (Nexus-formaat) worden automatisch doorgegeven; `collections install` rapporteert `fomod_defaulted` met hints.
- Live getest op CP2077-mod 906/9719 (UTF-16LE FOMOD, twee stappen): correct geparsed, defaults gekozen, alleen `archive/pc/mod/basegame_clean.archive` in de root.
- Tests: 9 fomod-unittests + 3 integratietests (defaults, expliciete keuzes, onparsebaar).

### Fase 1 — aanvulling: DLL-deactivatie
- `profiles disable <profiel> <mod>` parkeert onmiddellijk alle actieve DLL's van die mod in de game-map: ze worden verplaatst naar `<data>/parked-dlls/<profiel>/<doelpad>.off` en uit het deploy-manifest gehaald. Niet-DLL-bestanden blijven tot de volgende deploy/purge.
- Ook stale-opruiming bij `deploy` (mod uitgezet/verwijderd) en `purge` verplaatsen DLL's naar de `.off`-parkeerplek in plaats van ze te laten staan of stil te verwijderen; rapporten hebben `parked_dlls`.
- Extensiecheck is case-insensitive (`.dll`, `.DLL`). Bug gevonden en gefixt: een oude parked `.off` was een hardlink naar dezelfde store-inode als de opnieuw gedeployde DLL, waardoor `rename()` een no-op was; de oude parkeerplek wordt nu eerst verwijderd.
- In-game gedrag onder Proton nog niet live getest; dit is op bestandsniveau getest.

### Fase 2 — nog open
- Collectie `modRules`/`fbLoadOrders` toepassen op load order en bestandsconflicten.
- Externe (niet-Nexus) collectiebronnen en optionele mods selecteren.
- Volledige live collectie-install (364 mods) nog niet gedraaid; alleen dry-run en losse mod.

### Fase 2 — resultaten (deel 2: collecties compleet)
- `collections install --include-optional` neemt optionele mods (phase 666) mee.
- Bundled mods uit het collectie-archief (`bundled/<fileExpression>/`) worden als zip in de store gezet; `details.type: dinput` krijgt deploy-root `game` (installatiemap i.p.v. `Data/`).
- INI Tweaks (`INI Tweaks/<naam> [<Fallout4|Fallout4Custom>].ini`) worden bij FO4 automatisch samengevoegd in de prefix (`Documents/My Games/Fallout4`) met `.modsmith.bak`-backup; opgeslagen in de collectiestate.
- Gemengde archieven (F4SE: `Data/**` plus loader-bestanden in de root) krijgen per bestand een deploy-root: `Data/**` → data-root zonder `Data/`-prefix, loader-DLL/EXE → game-root, docs/`src/` overgeslagen. Root-bestanden met `.dll/.exe/.ini/.xml/.asi/.bat/.cmd` (bijv. xSE PluginPreloader `WinHTTP.dll`) gaan automatisch naar de game-root.
- `plugins sync` gebruikt de expliciete `plugins`-volgorde en `enabled`-vlaggen uit de geïnstalleerde collectie (eerst genoemde plugins in collectievolgorde, daarna overige in categorievolgorde).
- Live geïnstalleerd: Fallout 4 collectie **is2qjo** ("Module 01 - Basics & Tools", revisie 6), 37/37 mods incl. 11 optionele, 0 fouten, 2 bundles, 4 INI-tweaks toegepast. FOMOD Color Map 4K kreeg de collectiekeuze (`4k With All Locations`).
- Live gedeployd: 707 bestanden als hardlink (0 kopieën, 0 conflicten), o.a. `f4se_loader.exe`, `f4se_1_11_240.dll`, `WinHTTP.dll`, `xSE PluginPreloader.xml` in de game-root en `Data/F4SE/Plugins/*.dll`, `Data/Scripts/`, `Data/unofficial fallout 4 patch.esp`.
- Live `plugins sync`: 19 plugins in collectievolgorde geschreven naar `plugins.txt` (incl. `ArmorKeywords.esm`, `ConcealedArmor.esm`, `TransferSettlements.esp`, optionele plugins).
- Linux-fix: deploy resolveert doelpad-componenten case-insensitief (bestaande map wint), zodat `scripts/` + `Scripts/` en `interface/` + `Interface/` samenvoegen zoals op Windows. Transfer Settlements-diagnostic (25 scripts + 2 swf's "missing") kwam doordat Proton aparte `Data/scripts` en `Data/Data/../Interface`-mappen naast de hoofdlettervarianten had; na purge/redeploy staan alle 26 scripts in `Data/Scripts` en beide swf's in `Data/Interface`.
- xSE PluginPreloader: collectie-bundelconfig (`OnThreadAttach`) crashte de preloader (0.3 kent die modus niet); bundelmod uitgezet zodat de originele `ImportAddressHook`-config van mod 33946 actief is.
- Fix plugins.txt: game schrijft/leest `Plugins.txt` (hoofdletter P); onze sync schreef `plugins.txt` en werd op Linux genegeerd, waardoor de game bij nieuwe start alleen officiële plugins laadde (SKK Fast Start en alle andere mods inactief). `plugins sync` gebruikt nu exact `Plugins.txt`, migreert een lowercase bestaand bestand en back-upt naar `Plugins.txt.modsmith.bak`.
- Creation Club: Roy heeft 42 CC-items gedownload (UserDownloadedContent.txt, `Data/cc*`); ModSmith laten staan als onbeheerd. Het in-game Mod-menu herstelde daarnaast 27 oude Bethesda.net-mods en herschreef `Plugins.txt` (46 sterren); deze staan als onbeheerd en worden bij volgende sync bewaard.
- Open: in-game test door Roy; ReShade-installer in `Data/Tools/ReShade_Setup_6.7.1.exe` moet eenmalig handmatig (F4SE-lancering via Steam-launchoptie). FOMOD-configuratie voor mods zonder settingsmenu blijft via `mods configure`.

### Algemene regels
Vastgelegd in `AGENTS.md`: case-insensitief werken (incl. CP2077-canonicalisatie), agent-CLI-contract, FOMOD-defaultbeleid, laadvolgordes, DLL-parkeren, deploy/manifest-regels, collecties, keybeheer en testvereisten.

### Fase 3 — resultaten (deel 1: plugins.txt)
- `plugins sync --profile P [--game-path] [--prefix-path] [--dry-run]` voor Fallout 4: herschrijft `plugins.txt` in de Proton-prefix (`AppData/Local/Fallout4/plugins.txt`).
- Beheerde plugins (`.esp`/`.esm`/`.esl` in de Data-root uit het actieve deploy-manifest) worden verwijderd en opnieuw toegevoegd met `*` in categorie-laadvolgorde (FOUNDATION → OVERWRITE, uncategorized eerst, binnen categorie enable-volgorde, binnen mod alfabetisch case-insensitive). Onbeheerde regels en commentaar blijven in bestaande volgorde/VLAGGEN staan; bestaande plugins.txt wordt geback-upt als `plugins.txt.modsmith.bak`.
- Vorige beheerde plugins worden uit `state/plugins/<profiel>.json` gehaald, zodat plugins van uitgezette mods verdwijnen in plaats van als onbeheerd te blijven staan.
- Nog niet: masters/LOOT-regels, ESL-flag-detectie, `Fallout4Custom.ini` loose files, Starfield.

### Fase 3 — resultaten (deel 2: CC/Bethesda-content en UDC)
- CC-content is een eigen store-mod (`Creation Club Content`, 123 bestanden / 41 actieve CC-items) en is via `profiles enable/disable` + `deploy` + `plugins sync` te schakelen. `plugins sync` schrijft naast `Plugins.txt` ook `UserDownloadedContent.txt` (DLC behouden, CC aanwezig zolang de CC-mod gedeployd is, overige plugins gespiegeld aan `Plugins.txt`), met `.modsmith.bak`-back-ups.
- 27 Bethesda.net-mods zijn elk een eigen store-mod, ge-enabled in de oorspronkelijke volgorde; collectie-plugins blijven ervoor in `Plugins.txt`.
- Duplicate `mso_sms` (Bethesda-download overschreef de collectieversie) is apart gezet in `duplicates/mso_sms-bethesda/`; de collectieversie (losse scripts + `mso_sms.esp`) is leidend en opnieuw gedeployd.
- Runtime-gewijzigde bestanden (zoals `BetterConsole.mem`) blokkeren een deploy niet zolang de mod zelf ongewijzigd is.
- Handleiding na installatie: `docs/MANUAL.md`.
- Tests: 5 CLI + 12 unit + 22 integratie groen; clippy schoon.

### Fase 3 — resultaten (deel 3: tweede downloadronde)
- 19 nieuwe Bethesda.net-mods als eigen store-mods geadopteerd en in volgorde ge-enabled; 4 nieuwe CC-items (BFG + 3 VR-workshops) aan de CC-mod toegevoegd (nu 135 bestanden / 45 CC-items). `cclub - slocum joe's.esl` wordt herkend als Bethesda-mod, niet als CC (patroon `cc<org>f[o0]<cijfer>`).
- Eindstand fallout4-profiel: 83 enabled mods, 939 gedeployde bestanden, `Plugins.txt` 65 plugins, `UserDownloadedContent.txt` 6 DLC + 45 CC + 65 plugins. 40 tests groen.

### Fase 4 — resultaten (deel 1: BodySlide-core)
- Native Rust-parsers in `modsmith-studio`: `.osd` shape data v1 (diff-lijsten per data-naam), `.osp` SliderSetInfo (meerdere sets, `<Shape>`, `<Slider>` met invert/zap/hidden/clamp/uv/default, `<Data>` lokale OSD-verwijzingen), SliderPresets en SliderGroups.
- Morph-engine: laadt de bron-NIF via `nifly`, past per-slider vertex-offsets toe (percent 0..100, `invert` -> 1-percent, zap/uv gemarkeerd), rapport per shape (vertices, triangles, toegepaste sliders, max displacement, ontbrekende data).
- CLI: `modsmith --json studio slidersets --dir <BodySlide-dir>`, `studio show --dir ... --set ... [--filter]`, `studio presets`, `studio morph --dir ... --set ... [--preset] [--value Name=Percent] [--screenshot out.png] [--width/--height]` (agent-contract, JSON).
- Offscreen wgpu-renderer in de studio-lib; werkt zonder DISPLAY/XWayland.
- Live geverifieerd met echte CBBE 2.7.2-fixture (`CBBE.osp`, `CBBEBody.nif`, `CBBEBody.osd`): 5 sets / 84-87 sliders / 19 presets geparsed; preset `CBBE Curvy` + `--value Breasts=100` op `CBBE Body` -> 22.708 vertices, 26 sliders toegepast, max displacement 2.23, 0 ontbrekende data; preview-PNG gerenderd zonder DISPLAY.
- Nog niet: interactieve Wayland-GUI met slider-panel, zap-vertexverwijdering, UV-diffs, normaal-herberekening, NIF/TRIA-opslag, outfit-projecten (`.osp` opslaan, conforming/weight paint), Outfit Studio-bewerkingen.

### Fase 4 — resultaten (deel 2: MorphSession, build en GUI)
- `MorphSession`: laadt bron-NIF + alle benodigde OSD-data eenmalig, houdt sliderwaarden/effectieve percent bij en herberekent posities + smooth normals snel per wijziging.
- NIF-opslag via uitgebreide `nifly`-FFI (`SetVertsForShape`, `SetNormalsForShape`, `Save`); `modsmith --json studio build --dir ... --set ... [--preset] [--value] --out out.nif` bouwt een gemorpte NIF. Live: CBBE 2.7.2 `CBBE Body` + `CBBE Curvy` -> `CBBE_Curvy_FemaleBody.nif` (996.874 bytes), herladen met nifly: 1 shape, 22.708 vertices, 43.150 triangles.
- `studio-gui` (winit Wayland + wgpu, geen XWayland): venster met 3D-preview, scrollbare sliderlijst (muis-drag, pijltjes, PgUp/PgDn, muiswiel), `R` reset, `P` preset-cyclus, muis-drag rechts om te roteren; eigen 5x7 pixelfont voor labels (geen GTK/egui-dependency). Smoke-test met `--max-frames 20` en `DISPLAY`/`XAUTHORITY` leeg: exit 0, 0 X11-socketverbindingen, alleen Wayland.
- Nog niet: zaps/vertexverwijdering, UV-diffs, preset-opslaan, NIF-output naar game/TRIA, Outfit Studio-bewerkingen (conforming/weight paint), texturen/materials in preview.

### Fase 4 — resultaten (deel 3: Studio-build als mod)
- `studio build` kan het gebouwde NIF direct als store-mod verpakken (`--install-mod <naam> [--profile <profiel>]`): bestand op `Data/<OutputPath>/<OutputFile>.nif` (of `_1.nif` bij GenWeights), categorie automatisch `OUTFITS & APPEARANCE`, optioneel ge-enabled in het profiel. Daarna gewoon `deploy` + (voor FO4) `plugins sync`.
- Live getest met CBBE Curvy: mod `39315e4fe32143e1` (1 bestand `Meshes/Actors/Character/CharacterAssets/FemaleBody.nif`, 996.874 bytes) geïnstalleerd in teststore, gedeployd als hardlink naar een fake FO4-install en weer te purgeren.
- Nog niet: zaps/vertexverwijdering (vereist skin-partition-bewuste vertex deletion), UV-diffs, TRIA/morph-export, kleine-weight `_0.nif` bij GenWeights, Outfit Studio-bewerkingen.

### Fase 4 — resultaten (deel 4: outfits en GenWeights)
- Outfit-OSP's worden ondersteund via dezelfde SliderSet-parser/morph-engine (meerdere shapes/targets per set). Live geverifieerd met echte CBBE Automatron-outfits (`19 Outfits BodySlide - Automatron`): 16 sets geparsed; `CBBE Automatron - Mechanist` gemorpht met `--value Breasts=80` -> shape `MechanistBody:0`, 12.706 vertices, 19.201 triangles, 0 ontbrekende OSD-data, 0 warnings; preview-PNG gerenderd.
- GenWeights-ondersteuning: `big`/`small` defaults uit `<Slider>` worden gelezen; `MorphSession` houdt aparte big/small-waarden bij; presets met `size="small"` vullen de small-variant; `studio build` schrijft bij `GenWeights="true"` zowel `<OutputFile>_1.nif` (big) als `<OutputFile>_0.nif` (small), en `--install-mod` verpakt beide. Getest met een gewogen testset: big max displacement 1.679, small 0.420, twee verschillende NIF's.
- `studio morph` (enkelvoudig morphen/preview) gebruikt de big-variant; presets worden uit `<dir>/SliderPresets` geladen (bij een volledige BodySlide-map).

### Fase 4 — resultaten (deel 5: TRIA/morph-export)
- Nieuwe `TriFile`-parser/writer (`tri.rs`): BodySlide/RaceMenu `.tri` (`PIRT`-magic), positie- en UV-secties, 16-bit gekwantiseerde offsets, round-trip getest.
- `MorphSession::tri_file()` bouwt per shape een morph per niet-clamp/niet-zap/niet-UV slider uit de OSD-diffs.
- `studio build` schrijft automatisch `<OutputFile>.tri` naast de NIF(s) (tenzij `PreventMorphFile="true"` in de OSP) en neemt de TRI mee in `--install-mod` (entry `Data/<OutputPath>/<OutputFile>.tri`). `--out x.nif` schrijft `x.tri` (bij GenWeights `OutBody_1.nif` -> `OutBody.tri`, zonder weight-suffix).
- Live met CBBE Body + Curvy: `CurvyBody.tri` 2.543.989 bytes, shape `CBBE`, 84 morphs; install-mod bevat `FemaleBody.nif` + `FemaleBody.tri`.
- Nog niet: UV-morphs in TRI (alleen positie), zap-vertexverwijdering, NIF `SetTriData` dynamic/TRI-pad en small-weight preset-selectie in GUI, Outfit Studio-bewerkingen.

### Fase 4 — resultaten (deel 6: mashup)
- `studio mashup --name <naam> --out-dir <dir> --part "<BodySlide-dir>::<set>::<shape1,shape2>" ...`: kopieert geselecteerde shapes uit meerdere NIF's naar een nieuw samengesteld NIF (eerste NIF als basis, shapes behouden, overige shapes gekloond via `nifly::CloneShape`), maakt unieke shape-/target-namen, voegt slider-unie samen, kopieert alleen de benodigde OSD-bestanden onder unieke namen en schrijft een zelfstandige projectmap (`SliderSets/`, `ShapeData/<Naam>/`, `SliderPresets/`). De bron-sets zijn daarna niet meer nodig voor Studio/BodySlide.
- Live getest: `CBBE Automatron - Mechanist::MechanistBody:0` + `CBBE Automatron - Robo Armor - Arm Heavy L::ArmLF:0` -> NIF met 2 shapes (618.811 bytes), 66 sliders, 2 OSD-bestanden gekopieerd; standalone map gemorpht (Breasts=75 -> MechanistBody 12.706 verts, max disp 1.609; ArmLF 1.898 verts, 0 missing) en gebouwd naar NIF (618.811 bytes) + TRI (1.156.198 bytes).
- Beperking: dit maakt de *BodySlide/Studio-set* zelfstandig (NIF/OSD/OSP/TRI en te deployen built-mod). In-game itemrecords (ESP) en textures/materials van de bronmods worden nog niet meegekopieerd; zonder die assets/pluginBestaat het kledingstuk in-game nog niet als los item. Volgende stap daarvoor: asset-/recordbundeling.

### Fase 4 — resultaten (deel 7: UV-TRI, BODYTRI/dynamic en assetbundeling)
- UV-morphs: OSD-diffs van `uv="true"`-sliders worden toegepast op vertex-UV's (NIF `Get/SetUvsForShape`, `Mesh.uvs`), en `tri_file()` schrijft ze in de UV-sectie van de TRI; positie- en UV-morphs gescheiden per shape. (CBBE-fixtures hebben geen UV-sliders; round-trip van de UV-sectie is unittested.)
- `write_morphed_nif` schrijft posities, normals en UVs en zet bij een TRI-pad de `BODYTRI` string-extra-data op de root (`SetTriData`-equivalent, FO4) plus alle shapes dynamic/mutable (`SetShapeDynamic`). In de gebouwde NIF staat `BODYTRI` met het Data-relatieve pad (zonder `Meshes\`).
- Assetbundeling: `studio build --install-mod ... --asset-dir <map>` leest de textuurpaden uit de shaders van de gebouwde NIF, zoekt ze case-insensitief in de opgegeven mappen en kopieert ze naar `Data/<relpad>` in de mod-zip; ontbrekende textures worden gerapporteerd (`assets.copied`/`assets.missing`). Live getest met CBBE Body: 3 textures gerefereerd, dummy-asset gevonden en als `Textures/actors/character/basehumanfemale/femalebody_d.dds` in de mod opgenomen.
- Nog niet: zaps/vertexverwijdering (nifly `DeleteVertsForShape` is beschikbaar, maar skin-partition/TRI-remapping en GUI-indexbuffers moeten nog), Outfit Studio-conforming/weight painting/projecten opslaan, en ESP-recordbundeling (textures/materials kopiëren maakt de mod nog niet los speelbaar zonder pluginrecords).

### Fase 4 — resultaten (deel 8: zaps/vertexverwijdering)
- `zap="true"`-sliders: OSD-diffs worden nu ook voor zaps geladen; actieve zaps (value > 0, met `zaptoggles`-flip van defaultwaarden) verwijderen de gemarkeerde vertices uit de morphed meshes (posities/normals/UVs + triangle-remap), met `zapped_sliders` en `zapped_vertices` in het rapport.
- NIF-build: `nifly::DeleteVertsForShape` (+ `UpdateSkinPartitions`) via nieuwe FFI `ms_nif_delete_verts`, vóór posities/normals/UVs worden geschreven; TRI-offsets worden na vertexverwijdering opnieuw geïndexeerd. `zaptoggles` wordt in mashup-OSP's weggeschreven.
- Live getest met CBBE NeverNude: `BaseFemaleBody:0` 2.809 vertices ge-zapt door `BodyZap`/`TopZap` (13.538 over), `Undies` 9.427; gebouwde NIF (20.156 vertices, 34.349 triangles) herlaadt correct in nifview; `studio-gui` laat zaps bewust nog buiten de vaste vertexbuffer (preview toont volledige mesh).
- Nog open: Outfit Studio-conforming/weight painting/projecten opslaan en ESP-recordbundeling voor volledig los speelbare items.

### Fase 4 — resultaten (deel 9: conforming en projectopslag)
- OSD-writer (`OsdFile::write`, round-trip getest) en OSP-writer (`slider_sets_to_xml`, `write_slider_set_file`) toegevoegd; bestaande multi-set OSP's worden herschreven met alle overige sets intact.
- `conform_set`: voor elke outfit-shape zonder eigen data voor een body-positieslider worden de k dichtstbijzijnde body-vertices (inverse-afstandsweging, max 10, dichtstbijzijnde zonder diff breekt af) gebruikt om per-vertex offsets af te leiden; optionele sparse Laplacian-smoothing; nieuwe slider (indien afwezig) wordt uit de body-set gekloond; resultaten gaan als nieuw `<Naam>_conform.osd` naast de bestaande ShapeData.
- CLI `studio conform --dir <outfit-project> --set <outfit-set> --body-set <body-set> [--body-dir <body-project>] (--out-dir <kopie> | --in-place) [--max-results 10] [--smooth N]`: kopieert het project (SliderSets/ShapeData/SliderPresets/SliderGroups/Categories), schrijft de conform-OSD en herschrijft de OSP.
- Live getest: CBBE Automatron - Mechanist gekonformeerd naar CBBE Body: 18 ontbrekende body-sliders toegevoegd (o.a. NipBGone, Nipple*, BreastsCleavage), 5.757 offset-punten, nieuwe OSD; 16 sets in de gekopieerde OSP bleven intact; daarna `studio morph` op de kopie met `NipBGone=100 Breasts=50` -> 2 sliders toegepast, max displacement 1.021, 0 ontbrekende data. Debug-runtime ~4,6 s voor 12.706 x 22.708 kNN (release sneller).
- Nog open: weight painting (interactieve brush + botgewichten schrijven), GUI-indexbuffer-verversing voor live zaps/small weights, en ESP-recordbundeling voor volledig los speelbare items.

### Fase 4 — resultaten (deel 10: weight painting-core)
- `nifly`-FFI voor FO4 `BSTriShape`-gewichten: bone-lijst lezen (`GetShapeBoneList`), ruwe 4-slot weights per vertex lezen/schrijven via `SetShapeVertWeights` (genormaliseerd, max 4 invloeden).
- `weights_info` en `paint_weights` in `modsmith-studio`: selectie via vertex-indexen/ranges of bol (`--center x,y,z --radius r`), modi `set`/`add`/`subtract`, optionele Laplacian-smoothing over mesh-adjacentie, normalisatie en top-4; schrijft nieuwe NIF.
- CLI: `studio weights-info --nif <file> [--shape]` en `studio weights-paint --nif <in> --out <out> --shape <shape> --bone <bone> (--vertices 0-9 | --center x,y,z --radius r) --weight W [--mode set|add|subtract] [--smooth N]`.
- Live getest op de gebouwde CBBE-body: 58 bones, 22.708/22.708 vertices gewogen; `LBreast_skin` (bone-index 17) op vertices 0-9 gezet met gewicht 0,75; uitvoer-NIF herlaadt in nifview (22.708 vertices, 43.150 triangles), 0 unweighted.
- Nog niet: interactieve weight-paint brush in `studio-gui` (core/CLI staat), GUI live buffers voor zaps/small weights, en ESP-recordbundeling.

### Fase 4 — resultaten (deel 11: weight-paint brush in de GUI)
- `studio-gui` heeft nu twee modi (Tab): Sliders en Weights. In Weights-modus toont het linkerpaneel de bones van de gekozen shape; pijltjes/PgUp/PgDn of klik selecteert de bone; `[`/`]` = brush-radius, Left/Right = sterkte, `M` = add/subtract/set, `S` slaat de gewichten op (`--weights-out`, default `studio_painted.nif`).
- Brush werkt screen-space: bij links-slepen in de 3D-view worden alle vertices van de paint-shape binnen de brush-cirkel geselecteerd (projectie met dezelfde MVP als de renderer) en via `WeightEditor::paint_indices` aangepast; vertexbuffer krijgt een weight-attribuut en de shader kleurt de mesh rood/oranje op basis van de bone-weight (heatmap). Rechts-slepen roteert zoals voorheen.
- `WeightEditor` (in-memory weights, open/paint/save) in `modsmith-studio`; GUI start met de bron-NIF en eerste shape (of `--paint-shape`), `--paint-bone` niet nodig (selectie in GUI).
- Smoke-test Wayland (`DISPLAY`/`XAUTHORITY` leeg, CBBE Body + Curvy, 20 frames): exit 0 in ~0,7 s; weight-editor laadt op de bron-NIF (geen waarschuwing).
- Nog niet: gecombineerd opslaan van morph-resultaat + painted weights in één build (painter schrijft de bron-NIF met gewichten; build schrijft morph-NIF), undo in de GUI, GUI-indexbuffer voor live zaps/small-weights, en ESP-recordbundeling.

### Fase 4 — resultaten (deel 12: typewriter-font in de GUI)
- De 5x7-pixelfont is vervangen door een echte monospace/typewriter-font: **Courier Prime Regular** (SIL OFL, embedded in `crates/studio/assets/fonts/` met `OFL.txt`).
- `font.rs` rastert ASCII 32-126 met `ab_glyph` in een R8Unorm-atlas (32 px basis, lineair gefilterd, witte texel voor rechthoeken); de UI-pipeline gebruikt nu een texture+sampler en per-glyph UV-quads, zodat tekst op elke grootte scherp en typesetter-achtig leest.
- GUI-tekstgroottes: headers ~19 px, labels ~17 px, sub/footer ~14 px; monospace-uitlijning van sliderlijsten blijft behouden.
- Unittest controleert rasterisatie, monospace-advance en witruimte-glyph; Wayland-smoke 20 frames exit 0.

### Fase 4 — resultaten (deel 13: weights in build + live zaps in GUI)
- `studio build --weights-nif <geschilderde.nif>` kopieert bone-weights (shape-naam + gelijk vertexaantal) in de gebouwde NIF(s), inclusief GenWeights-varianten en `--install-mod`; shapes met afwijkend vertexaantal (bijv. actieve zaps) worden gerapporteerd in `weights.shapes_skipped`. Live: CBBE Curvy + painted NIF -> 22.708 gewichten gekopieerd, NIF herlaadt.
- `studio-gui` gebruikt nu dynamische vertex-/indexbuffers (capaciteit = onge-zapte basis): `refresh_meshes` schrijft posities/normals/weights én indices opnieuw en werkt `index_count` bij, zodat zaps live in de preview verwijderd/teruggezet worden bij sliderwijzigingen. `MorphSession::max_mesh_counts()` levert de buffer-capaciteit.
- Wayland-smoke `CBBE NeverNude` (zaps actief) en `CBBE Body`: beide 20 frames, exit 0, geen foutlog.
- Nog open: ESP-recordbundeling voor een los speelbaar item, undo in de GUI, small-weight-variant in de GUI, en het koppelen van projectopslag aan de GUI.

### Fase 4 — resultaten (deel 14: camera-besturing in de GUI)
- 3D-preview in `studio-gui` heeft nu orbit, pan en zoom: links-slepen roteert (X/Y-as), rechts-slepen pant in Sliders-modus (in Weights-modus roteert rechts en pant de middelste muisknop), muiswiel in de 3D-view zoomt (0.25x-6x), muiswiel op het linkerpaneel scrollt de lijst, `F` reset de camera (yaw/pitch/pan/zoom).
- Pan werkt in cameraruimte (pan_x/pan_y) en zoom via afstand (eye z = 2.6/zoom); dezelfde MVP wordt gebruikt voor renderen en voor de screen-space weight-paint brush, dus schilderen blijft kloppen na roteren/pannen/zoomen.
- Wayland-smoke (NeverNude + Curvy, 20 frames): exit 0.

### Fase 4 — resultaten (deel 15: GenWeights-variant en undo/redo in de GUI)
- `V` wisselt in de GUI tussen big- en small-weight-variant (`_1`/`_0`) voor sets met `GenWeights`; sliderwaarden worden dan op de small-set bewerkt en presets vullen zowel big- als small-waarden (`size="small"`), net als BodySlide. De titel toont `[big]`/`[small]`.
- `Z`/`Y` = undo/redo van slider/preset-wijzigingen (snapshot van big- en small-waarden, max 100 stappen); `R` reset defaults en is zelf ook ongedaan te maken.
- Wayland-smoke op CBBE NeverNude en op de synthetic GenWeights-testset (`weighted-bs`): beide 20 frames, exit 0.

### Fase 4 — resultaten (deel 16: BA2-bronnen voor assetbundeling)
- `assets.rs` kan textures nu ook uit FO4 BA2-archieven halen (`--asset-ba2 <file.ba2>`, herhaalbaar) via de `ba2`-crate (GNRL/DX10): BA2's worden eenmalig gemapt/geïndexeerd, keys case-insensitief gematcht (met directe hash-fallback), en gevonden bestanden worden naar `Data/<relpad>` geëxtraheerd. `assets.copied_from_ba2` in het rapport toont welke uit BA2 kwamen.
- Loose `--asset-dir` heeft voorrang; ontbrekende textures worden in `assets.missing` gemeld. Unittest maakt een BA2, extraheert een DDS-entry en controleert de bytes.
- Nog niet: ESP-recordbundeling (pluginrecords/FormIDs) voor een volledig los speelbaar item.

### Fase 4 — resultaten (deel 17: plugin-inspectie en carrier-ESL)
- Nieuwe `plugin.rs`: read-only TES4-plugininspector (ESP/ESM/ESL) die flags (master/light), masters (MAST) en recordaantallen per signature (GRUP/record-recursie) leest; live getest op `unofficial fallout 4 patch.esp` (master=true, 16 masters, 31.748 records, o.a. ACHR/ACTI/ARMA).
- Carrier-ESL-writer via `esl-writer` (MIT/Apache): `studio plugin-carrier --out <naam.esl> [--author] [--description]` schrijft een minimale Fallout 4 light-master zonder records (57 bytes); `studio build --install-mod ... --carrier-esl <naam>` neemt `Data/<naam>.esl` op in de mod-zip.
- CLI: `studio plugin-info --file <plugin>` en `studio plugin-carrier ...`.
- Nog niet: echte recordgeneratie (ARMO/ARMA/constructible) voor een volledig nieuw mashup-item; dat vereist pluginrecord-serialisatie met FormIDs/masters en is de volgende bouwsteen. Carrier-ESL is de eerste stap (plugin-slot/BA2-carrier).

### Fase 4 — resultaten (deel 18: plugin-record inspectie + kleding/setdressing-eis)
- `studio plugin-records --file <esp> --sig <ARMO|ARMA|COBJ|...> [--limit N]` dumpt ruwe subrecords (signature, size, hex, tekst) uit echte plugins; getest op `2lm_slocums_camping4cc.esp` (ARMO met EDID/OBTN/FULL/MOD2/BOD2/RNAM/KSIZ/KWDA/MODL/...) en COBJ (EDID/YNAM/ZNAM/FVPA/CNAM/BNAM/FNAM/INTV).
- Vastgelegde eis (zie `AGENTS.md`): kleding is géén setdressing. Kleding-mashup als aparte mod = `ARMO` + `ARMA` + `COBJ` (chemie-station, door gebruiker gekozen craftnaam); setdressing gebruikt `STAT`/`MISC`/`FLST` + workshop-COBJ. De recordgenerator (ARMO/ARMA/COBJ) staat in deel 19; zonder `--craft-name` is een mashup nog steeds alleen een asset/mod-override.

### Fase 4 — resultaten (deel 19: kleding-recordgenerator ARMO/ARMA/COBJ)
- `modsmith-studio::plugin::write_clothing_plugin` schrijft een complete Fallout 4-kledingplugin met master `Fallout4.esm`: `ARMA` (EDID, BOD2, RNAM HumanRace, DNAM, MOD2/MO2T + MOD3/MO3T met NIF-pad), `ARMO` (EDID, OBND, PTRN, FULL = gebruikersnaam, MOD2/MO2T, BOD2 slotmask, RNAM, KSIZ/KWDA, DESC, INRD, INDX, MODL = ARMA-FormID, DATA value/weight, FNAM, APPR) en `COBJ` (EDID, FVPA-ingrediënten, DESC, CNAM = ARMO, BNAM = `WorkbenchChemlab` `00102158` (chemie-station), FNAM = recept-categorie-`KYWD`, INTV=1). Light ESL: eigen FormIDs `01000800+`, flags ESM|light; `.esp`-variant zonder light/ESM-vlag.
- CLI: `studio plugin-clothing --out <file.esl|.esp> --name "<naam>" --model <pad-onder-Meshes> [--model-female] [--component <hex>:<n>] [--value] [--weight] [--slot-mask] [--category] [--editor-id]`.
- `studio build ... --install-mod <mod> --craft-name "<naam>"` genereert en verpakt de plugin automatisch in de mod (`Data/<naam>.esl` of `--craft-plugin <naam>.esp`), met het gebouwde NIF-pad (relatief t.o.v. `Data/Meshes`) in ARMA/ARMO; JSON-rapport `craft` met FormIDs/station/ingrediënten. Getest met mashup CBBE Body + Automatron Mechanist in geïsoleerde store: mod bevat `FemaleBody.nif`, `FemaleBody.tri`, `Mijn_Outfit.esl`; plugin-info: master/light, 1× ARMA/ARMO/COBJ/KYWD; `plugin-records` toont `FULL="Mijn Outfit"`, `CNAM` naar ARMO, `BNAM=00102158`, `FNAM` naar eigen KYWD.
- Nog niet: BGSM-materialen, in-game craft/test door Roy; setdressing-generator (STAT/MISC + workshop-COBJ).

### Fase 4 — resultaten (deel 20: first-person modellen in kleding-records)
- ARMA-generator schrijft nu optioneel `MOD4`/`MO4T` (male/default first-person) en `MOD5`/`MO5T` (female first-person), met dezelfde 20-byte `MOxT`-blokken als de third-person modellen. Zonder first-person model blijft het record geldig, maar bevat `ClothingPluginReport.warnings` een expliciete waarschuwing.
- `studio plugin-clothing`: `--first-person-model <pad-onder-Meshes>` en optioneel `--first-person-female-model <pad>`; female zonder male wordt geweigerd.
- `studio build --craft-name`: `--first-person-nif <bestand>` en optioneel `--first-person-female-nif <bestand>` kopiëren de NIF('s) als `<OutputFile>_1st.nif` (en `_1st_f.nif`) naar `Data/Meshes/<OutputPath>` in de mod-zip en vullen ARMA `MOD4`/`MOD5`; beide vereisen `--craft-name`, en een ontbrekend bestand geeft een not-found-fout.
- Getest met mashup CBBE Body + Automatron Mechanist + CBBE `1stPersonFemaleBody.nif` in geïsoleerde store: mod bevat `FemaleBody.nif`, `FemaleBody.tri`, `FemaleBody_1st.nif` en `Mijn_Outfit.esl`; ARMA-record bevat `MOD2/MOD3` naar `FemaleBody.nif` en `MOD4/MOD5` naar `FemaleBody_1st.nif`, `warnings` leeg. Zonder first-person NIF: 1 warning.
- Nog niet: automatische first-person mesh-generatie uit BodySlide-shapes (BodySlide-sets leveren die doorgaans niet), aparte male/female third-person varianten in `studio build` (zelfde NIF voor `MOD2`/`MOD3`), BGSM-materialen, in-game test.

### Fase 4 — resultaten (deel 21: automatische first-person morph op preset)
- `MorphSession::base_meshes()` + `morphed_meshes_unzapped()` en `morph_first_person_nif`: brengt de preset-deltas van de gemorpte referentie-shape (naam-match, of enige shape) via inverse-distance kNN (k=4) over op de first-person bron-NIF; UV's/normals/weights blijven behouden, normals worden herberekend. Live getest met CBBE Body + preset `CBBE Curvy` + `1stPersonFemaleBody.nif`: 1470 vertices gemorpht, max displacement 1.22; `studio build --first-person-nif` levert `first_person`-rapport met `morphed=true`. `--first-person-raw` kopieert zonder morph; zonder match blijft het NIF staan met warning.
- Batch-build: `studio batch` (alias `build-all`) in `studio/src/batch.rs` + CLI; preset + `--value`, `--set`, `--exclude`, `--filter`, `--out-dir` (Data-relatief) en `--install-mod`/`--profile`. Detecteert OutputPath+OutputFile-conflicten case-insensitief; beleid `skip` (default: alle conflicterende sets overslaan en rapporteren), `first`, `last`, `error`. Live getest: Automatron 16 sets -> 16 NIF + 16 TRI in ~0.9 s, als mod met 32 bestanden; CBBE-map 5 sets delen `FemaleBody.nif` -> 1 conflictgroep, default 0 gebouwd/5 geskipped, `first` bouwt `CBBE Body`.
- Presets: `preset-save` (base/defaults/values/small-values, conflict zonder `--yes`), `preset-import`, `--preset-file` in build/batch, GUI `S` slaat huidige waarden op onder `--preset-save-name`; presetcompatibiliteit: set-mismatch warning + ontbrekende slidernamen ignored met warning. `load_presets_with_files` valideert extra XML. Live getest: `Essie` opgeslagen vanuit `CBBE Curvy` + override; preset met 3BA-sliders op CBBE geeft 2 warnings voor ontbrekende sliders.
- Nog niet: automatische batch-first-person per outfit (batch heeft geen per-set bron-NIF; `--first-person-nif` werkt in single build), preset-mapping voor hernoemde sliders, en in-game test van kleding/first-person.

### Fase 4 — resultaten (deel 23: live in-game test kledingplugin)
- Live in Fallout 4 (`fallout4`-profiel) getest met mod `ModSmith Test Outfit` (`9cf0895dad6f398a`): mashup CBBE Body + Automatron Mechanist, preset `CBBE Curvy` met `Breasts=50`, automatisch gemorphte first-person NIF, plugin `ModSmith_Test_Outfit.esl` (ARMO/ARMA/COBJ/KYWD) met recept bij `WorkbenchChemlab` (4× cloth).
- Resultaat van Roy: item verschijnt in inventory, recept staat/craft in het chemie-station, first-person en default controls werken. Enige visuele aandachtspunt: lichte clipping bij de heupen.
- Oorzaak clipping (testopzet, geen recordfout): de mashup bevat zowel de naakte CBBE-body-shape (`CBBE`) als de Mechanist-armor-shape (`MechanistBody:0`) in één outfit-NIF; de body onder de armor beweegt met een andere preset/weights en steekt bij de heupen door de armor. Voor echte outfits: alleen buitenste kleding/outershapes selecteren of verborgen body weg-zappen; het record/deploypad is hiermee in-game bevestigd.
- De testmod staat nog gedeployed in `fallout4`; uitzetten/opruimen via `profiles disable fallout4 9cf0895dad6f398a` + `deploy` + `plugins sync`.

### Fase 4 — resultaten (deel 24: GUI-rotatie gefixt + texturen in preview)
- Rotatievolgorde in `studio-gui` gecorrigeerd: de NIF Z-up→Y-up basisrotatie (`Rx(-90°)`) wordt eerst toegepast, daarna pas `Ry(yaw)` (turntable om verticale as) en `Rx(pitch)` (tilt). Voorheen zaten yaw/pitch vóór de basisconversie, waardoor horizontaal slepen om de kijkas rolde; nu gedraagt links-slepen zich als een normale turntable.
- Texturen in de GUI-preview: nieuwe DDS-decoder (`dds.rs`, DXT1/DXT3/DXT5/BC1/BC2/BC3 + uncompressed 24/32-bit), `AssetResolver` in `assets.rs` (losse mappen case-insensitief + BA2 zonder extract naar schijf), en per-shape diffuse `_d.dds` loading uit het bron-NIF. `studio-gui` krijgt `--texture-dir` en `--texture-ba2` (herhaalbaar; ancestor-mappen van `--dir` worden automatisch meegenomen). Mesh-shader heeft UV + texture-bindings per draw-range; shapes zonder texture vallen terug op de oude teal-shading; weight-heatmap blijft werken. Live smoke: demo-set met 2 shapes, 2 textures geladen uit gedeployde `Data`, 20 frames exit 0 (<1 s).
- Nog niet: BC7/BC5-diffuse (BC5 is normals; niet nodig voor diffuse), normale/specular maps, alpha-cutout discard, en de fantoom/paspopin-body in de GUI.

### Fase 4 — resultaten (deel 25: frontview-start + fantoom/paspopin in GUI; body niet in outfits)
- `studio-gui` start nu in frontview (`DEFAULT_YAW = π`, `DEFAULT_PITCH = 0`; NIF-front is +Y, na Z-up→Y-up conversie en 180° yaw kijkt het model recht naar de camera); `F` reset naar dezelfde frontview.
- Fantoom/paspopin: `--mannequin-set "<body-set>" [--mannequin-dir <map>] [--mannequin-hidden]` laadt een tweede `MorphSession` (bijv. `CBBE Body`) als preview-referentie. Dezelfde preset/values worden op beide toegepast; `sync_mannequin` kopieert gedeelde sliderwaarden vanuit de outfit, bodiesliders die alleen in de body-set zitten houden hun presetwaarde. **B** toggelt de paspop aan/uit; de camera-inklijsting (`compute_model`) neemt de body altijd mee zodat in-/uitschakelen niet zoomt. De mannequin krijgt eigen texturen uit zijn bron-NIF en heeft `weight=0` (niet in de weight-editor); de mannequin-sessie wordt nergens geëxporteerd.
- `studio mashup` sluit bodysets (`FemaleBody`/`MaleBody`/1st-person bodies) uit van export: shapes worden overgeslagen en gerapporteerd in `excluded_body_shapes` + warnings; `first_set` (OutputPath/OutputFile) komt pas van de eerste echte outfitshape. Live GUI-smoke met gesplitste demo (Mechanist-only outfit + CBBE-only paspop): 2 textures geladen, 20 frames exit 0; met `--mannequin-hidden` ook exit 0.
- Nog niet: mannequin-body sliders los in de GUI bedienen (nu preset/gedeelde sliders), en de in-game hip-clipping-testmod vervangen door een outfit-only build.

### Fase 4 — resultaten (deel 26: Studio-GUI File-menu + project open/save/export)
- GUI-shell: bovenbalk met klikbaar `File`-menu en sneltoetsen: Open (Ctrl+O), Save Project (Ctrl+S), Save Project As (Ctrl+Shift+S), Export NIF (Ctrl+E), Save Preset, Save Preset As, Quit; pad/naam-prompt met typen/Backspace/Enter/Esc; titel toont projectpad + dirty-markering `*`.
- Projectacties: `open_project` laadt een andere BodySlide-map/set, neemt passende sliderwaarden over, herlaadt textures/mannequin/editor en herbouwt GPU-buffers (met Device/Queue-clone); Save Project schrijft de bewerkte basis-NIF atomair terug met `.nif.modsmith.bak`; Save Project As kopieert de projectmap, schrijft de edits in de kopie en schakelt daarheen; Export NIF schrijft de huidige gemorpte/bewerkte NIF via `write_morphed_nif_from_source` (met tijdelijke bewerkte bron-NIF, nooit de paspop). `MorphSession::write_base_nif` schrijft posities/normals/UVs terug in een NIF-kopie met behoud van skinning/shader-blokken.
- `--start-mode sliders|weights|edit` en `--start-tool select|move|inflate|smooth` voor smoke-tests; alle drie de modi renderen in de demo (exit 0).

### Fase 4 — resultaten (deel 27: Outfit-Studio Edit-modus in de GUI)
- Nieuwe modus `Edit` (Tab-cyclus Sliders → Weights → Edit): shape-selectie in het linkerpaneel (klik of pijltjes), tools Select/Move/Inflate/Smooth (`1`-`4`), select-all/clear (`A`/`C`), undo/redo (`Z`/`Y`) met `EditAction`-offsetstack.
- Selectie: links slepen trekt een rechthoek in de viewport; vertices worden via dezelfde MVP geprojecteerd en geselecteerd (rode/oranje highlight via het weight-vertexattribuut), selectiebox wordt als overlay getekend. Move/Inflate werken met gesleepte muis-deltas omgezet via de inverse modelrotatie en scene-radius; Smooth doet één Laplacian-pass over de geselecteerde vertices; alle wijzigingen gaan als basis-offsets naar `MorphSession::add_base_offsets`, zodat sliders/presets er bovenop blijven werken. In Edit-modus staan zaps uit (stabiele indices).
- Nog niet: vertex/face-delete als GUI-tool, lasso/brush-selectie, conform-knop in de GUI, texture-alpha cutout, en het direct in de GUI bouwen van een mod/plugin (daarvoor blijft `studio build`/`batch` of de CLI).

### Fase 4 — resultaten (deel 28: Deflate-tool en subtiele selectie-highlight)
- Edit-modus heeft nu een expliciete **Deflate**-tool (toets `4`, `--start-tool deflate`): duwt geselecteerde vertices langs hun normalen naar binnen; Inflate blijft `3`, Smooth is nu `5`. Selectie-highlight gebruikt weight `0.18` i.p.v. `0.85`, zodat de oranje waas de texture/mesh niet meer overheerst. Docs/MANUAL bijgewerkt.

### Fase 4 — resultaten (deel 29: selectie als cyaan randlijn i.p.v. oranje waas)
- Selectie-tint volledig verwijderd uit het weight-heatmapkanaal; in Edit-modus wordt de selectie nu als 2D-overlay van cyaan randlijnen (grens tussen geselecterde en niet-geselecteerde vertices, of wireframe bij alles-geselecteerd, max 6000 lijnen) geprojecteerd via dezelfde MVP. Hierdoor blijven texture, vorm en clipping volledig zichtbaar tijdens Select/Move/Inflate/Deflate/Smooth; weight-heatmap in Weights-modus is ongewijzigd.

### Fase 4 — resultaten (deel 30: Inflate/Deflate responsiever + +/- nudge)
- Inflate/Deflate gebruiken nu de dominante sleepas (omhoog of rechts = toolrichting, omlaag/links = omgekeerd), factor verhoogd van 0.8 naar 1.8, en tonen live in de statusregel hoeveel geselecteerde vertices worden geïnflateerd/gedeflateerd. `+`/`=` en `-`/`_` geven direct een inflate/deflate-stap van 2% van de scene-radius op de selectie (met undo). Core-offsetpad geverifieerd met probe: 100 vertices 3.0 langs normalen verplaatsen wijzigt `morphed_meshes` exact 3.000 en herberekent normals.

### Fase 4 — resultaten (deel 31: fijnere stappen + klikbare Edit-tools)
- Inflate/Deflate sleepfactor terug van 1.8 naar 1.0 (model-pixel per schermpixel), Smooth-factor 0.5 → 0.25, camerarotatie 0.01 → 0.008 rad/px, undo-stack gecapt op 120 acties. `+`/`-` nudge gebruikt nu exact `one_pixel_step` (2·afstand·tan(22.5°)/hoogte·radius, meeschalend met zoom/radius) = één schermpixel per druk.
- Edit-modus heeft een klikbare toolknoppenrij (`SEL MOV INF DEF SMO`) boven de shapelijst; shapelijst start op `EDIT_LIST_TOP=106`. Muurklikken op de knoppen kiezen de tool, pijltjes/klik kiezen de shape.

### Fase 4 — resultaten (deel 32: Tab-volgorde, wiel-nudge en instelbare bediening)
- Tab-cyclus gewijzigd naar Sliders → Edit → Weights → Sliders.
- Edit-modus: gewoon muiswiel = nudge op de selectie (`nudge_pixels_per_wheel_notch`, default 1 pixel per klik; omhoog = inflate, omlaag = deflate), Alt+muiswiel = zoom; paneel-scroll en andere modi houden zoom/scroll zoals voorheen.
- Settings: `File → Settings...` modal (↑↓ rij, Enter rebind-toets, ←→ numerieke waarde, Esc sluit/opslaat); keybindings voor 17 acties (paspop, frontview, variant, undo/redo, preset save/next/reset, edit-tools, select all/clear, nudge +/-) en 4 gevoeligheden (wiel-nudge, rotatiesnelheid, smooth-sterkte, inflate/deflate drag-schaal). JSON-persistentie op `$XDG_CONFIG_HOME/modsmith/studio-gui.json` of `~/.config/modsmith/studio-gui.json`, override met `--settings <pad>`. Serde-roundtrip unittested.

### Fase 4 — resultaten (deel 33: expliciete modus-aanduiding in Sliders)
- Sliders-paneel toont nu linksboven `SLIDER MODE  <set>  <n>/<totaal>` (analoog aan `EDIT ...` en `WEIGHTS ...`); windowtitel bevat eveneens `— Sliders —`. Duidelijkere scheiding van de drie werkmodi.

### Fase 4 — resultaten (deel 34: lagenpaneel in de GUI)
- Rechtsboven de 3D-view staat een klikbaar LAYERS-paneel: per outfitshape een `[x]`-toggle (`hidden_shapes`), de paspop (`[x] Mannequin (...)`, zelfde state als `B`) en `[x] Textures` (flat shading als uit). Verborgen lagen worden uit `mesh_data` gefilterd maar blijven in de camera-inkadering; statusregel meldt de toggle. Bedoeld om textuurmapping/clipping per laag te inspecteren en makkelijk screenshots te maken.

### Fase 4 — resultaten (deel 35: LAYERS onder rechtermuisklik + vanilla body in demo)
- LAYERS-paneel verborgen als default; rechtermuisklik in de viewport zonder drag (>4 px = camera-drag) toggelt het paneel; topbalk toont hint `RMB: layers` / `RMB: hide layers`. Klikken op layer-rijen blijven links; camera rechterdrag blijft werken.
- Demo-mannequin vervangen door vanille `FemaleBody.nif` uit `Fallout4 - Meshes.ba2` (met bijbehorende vanilla `femalebody_d.dds`) i.p.v. CBBE-mesh + vanilla texture, omdat de screenshot een UV/textuur-mismatch toonde (CBBE-shape met vanilla atlas). Voor echte CBBE-projecten moet de CBBE-bodytextuur in de texture-dir zitten.

### Fase 4 — resultaten (deel 36: schone live Fallout 4-testmod + first-person texturebundeling)
- `studio build` bundelt bij `--asset-dir`/`--asset-ba2` nu ook textures van first-person NIF's (`extra_files` in de build -> zelfde `assets_data`-map en mod-zip; rapport `assets` samengevoegd).
- Live `fallout4`-profiel: nieuwe mod `ModSmith Clean Test Outfit` (`ad196e304e69f5ea`) gebouwd zonder body-shape: `CleanTestOutfit.nif` bevat alleen `MechanistBody:0` (CBBE-vorm verwijderd), plus `CleanTestOutfit_1st.nif`, `CleanTestOutfit.tri`, `ModSmith_Clean_Outfit.esl` (ARMA/ARMO/COBJ/KYWD, recept 4× cloth bij `WorkbenchChemlab`, itemnaam `ModSmith Clean Outfit`) en gebundelde femalebody/Mechanist-textures. Oude testmod `ModSmith Test Outfit` (`9cf0895dad6f398a`) is uit het profiel gezet; deploy (4 nieuwe hardlinks, 945 unchanged, 4 oude bestanden verwijderd) en `plugins sync` zijn uitgevoerd; `Plugins.txt` bevat nu `*ModSmith_Clean_Outfit.esl`. In-game test door Roy: **helemaal goed** (inventory, recept bij chemie-station, craften, derde/first-person en geen hip-clipping meer).

### Fase 4 — resultaten (deel 37: vertex-delete, conform-knop en quit-bevestiging)
- Core: `MorphSession::delete_vertices` verwijdert vertices uit een shape, dropt bijbehorende triangles, remapt alle OSD-sliderdiffs en houdt `original_indices` bij; `write_base_nif` past de vertex-delete via nifly toe (skinning/partitions behouden) en schrijft posities/normals/UVs; `reset_original_indices` na in-place save. Probe op demo: 12706→12699 vertices, 7 verwijderd, NIF herladen met 12699 verts/12699 UVs en geldige weights.
- GUI Edit-modus: knoppenrij uitgebreid naar `SEL MOV INF DEF SMO DEL CONF`; `Del`/`Backspace` en `DEL` verwijderen de selectie (niet undo-baar, dirty-markering, weight-editor uit tot heropenen); `CONF` en File → Conform to Mannequin Body roepen `conform_set` aan, schrijven `<set>_conform.osd`, werken de OSP bij en herladen het project.
- Quit-bevestiging: Settings-optie `confirm_on_quit` (default `on`) met eigen rij in het Settings-paneel; `Esc`, `Q`, `Ctrl+Q`, File → Quit en window-close tonen een bevestigingsmodal (`Enter`/`Y` stoppen, `Esc`/`N` annuleren) met waarschuwing bij onopgeslagen mesh-edits. Uitzetten in Settings sluit direct.

### Fase 4 — resultaten (deel 38: F1 Controls/Help-popup i.p.v. lange footer)
- Alle lange bedieningsregels onderaan zijn verwijderd; footer toont alleen status of korte hint `F1: CONTROLS / HELP  TAB: MODE  ESC: QUIT`, afgekapt op vensterbreedte.
- `F1` en `File → Controls / Help... (F1)` openen een responsieve modal (`clamp` op venstermaat) met alle bediening per modus (algemeen/Sliders/Edit/Weights/File), dynamisch gevoed door de ingestelde keybindings en gevoeligheden; scroll met ↑↓/PgUp/PgDn/wiel, sluiten met F1/Esc. Mouse/keyboard-input elders wordt geblokkeerd zolang de popup open is.

### Fase 4 — resultaten (deel 39: Build Mod-dialoog in de GUI)
- `File → Build Mod... (Ctrl+B)` opent een modale build-dialoog: modnaam, optionele craftnaam (plugin ARMO/ARMA/COBJ bij chemie-station), optioneel first-person NIF-pad (automatisch gemorpht met huidige preset), optioneel profiel om te enablen, en `Bundle textures` toggle. `↑↓` veld, typen bewerkt, Enter volgende/toggle/build, Esc cancel.
- Buildflow in de GUI hergebruikt de core: schrijft bewerkte basis-NIF (inclusief vertex-deletes) naar temp, bouwt NIF/TRI (+`_1`/`_0` bij GenWeights), first-person NIF, textures via `bundle_nif_textures` (incl. first-person), plugin via `write_clothing_plugin`, zipt alles als `Data/...` en voegt toe aan de store via `Store::open_default()` in categorie `OUTFITS & APPEARANCE`, met optionele `enable_mod`. Studio crate heeft daarvoor `modsmith-core` en `zip` als dependency.
- Nog niet: batch-build dialoog in de GUI (blijft CLI `studio batch`) en profielkeuze als dropdown (nu tekstveld).

### Fase 4 — resultaten (deel 40: Mods & Profiles-workspace in de GUI)
- Nieuwe werkbladen bovenin: **Studio** en **Mods** (topbar-tabs; `--start-workspace studio|mods`). Mods-workspace gebruikt `modsmith_core::store/loadorder/deploy/plugins`: profielenlijst links, modlijst rechts (enabled mods in effectieve laadvolgorde via `sort_mod_ids`, daarna disabled alfabetisch) met `[x]`-status; klik togglet enable/disable (disable + `deactivate_mod_dlls`), knoppen Refresh/Deploy/Purge/Sync Plugins, purge-bevestigingsmodal, F5 refresh, wielscroll, statusregel.
- `do_build_mod` en overige modals schakelen waar nodig naar Studio; quit-bevestiging en purge-confirm worden in beide werkbladen getekend. Mods-smoke tegen de live store (alleen lezen): exit 0.
- Nog niet: mods installeren/verwijderen, collecties, downloads en drag-and-drop load-order in de GUI (CLI blijft volledig).

### Fase 4 — resultaten (deel 41: Mods voor Studio, 10px mod/profielen-letter en Ctrl +/-/0)
- Werkbladtabs omgedraaid: **Mods** staat vóór Studio en is de standaard startup (`--start-workspace mods` default, `studio` override). Modus-tabs kloppen in topbar, klikgebieden en hulp.
- Mods-workspace: profiel- en modnamen standaard 10 px (`mods_font_px`, Settings-rij `Mods/profiles font size (px)`, bereik 7-24); rijhoogtes (`mod_row_height`/`profile_row_height`) schalen dynamisch mee met fontgrootte. `Ctrl +`/`=` en `Ctrl -`/`_` passen 1 px aan, `Ctrl+0` reset naar 10 px; direct opgeslagen in settings en statusregel toont de nieuwe grootte. Metateksten schalen 2 px kleiner; namen worden afgekapt op vensterbreedte.

### Fase 4 — resultaten (deel 42: Ctrl+/-/0 fix in Mods + 12px default met migratie)
- Bug: de Mods-workspace-keyhandler stond vóór de Ctrl-sneltoetsen en retourneerde altijd, waardoor Ctrl+O/S/B/E en Ctrl +/-/0 in Mods niet werkten. Ctrl-blok vóór de Mods-keyhandler geplaatst; Ctrl +/-/0 is bewust beperkt tot het Mods-werkblad (Studio-font zoomt niet mee).
- Standaard lettergrootte voor profielen/mods verhoogd van 10 naar 12 px (meta 10 px, rijhoogte schaalt dynamisch); Ctrl+0 reset naar 12 px. Settings krijgen `settings_version`; bij laden van een oude config (geen versie) met de oude 10px-default wordt die automatisch naar 12 px gemigreerd zonder overige gebruikersinstellingen aan te tasten. Unittest voor legacy-migratie toegevoegd.

### Fase 4 — resultaten (deel 43: standaard Mods-lettergrootte 14 px)
- Default `mods_font_px` verhoogd naar 14 px (meta 12 px); Ctrl+0 reset naar 14 px. `settings_version` 3; oude configs zonder versie of met oude 10/12px-default worden naar 14 px gemigreerd (14 px expliciet blijft staan). Docs/help/tests bijgewerkt.

### Fase 4 — resultaten (deel 44: inklapbare/pinbare zijbalken in Mods en Studio)
- Beide werkbladen hebben een pin-knop (`P`) rechtsboven in de zijbalk; default `pinned = true`. Losgepind (`pinned=false`) klapt de zijbalk in tot `SIDEBAR_COLLAPSED_W=16px`-strook; hover over de linkerrand zet `peek=true` en laat de zijbalk (en in Mods de modlijst) weer volledig verschijnen; muis voorbij de paneelbreedte klapt weer in. Pin-klik togglet en reset peek; statusregel meldt pinned/unpinned.
- Studio: paneelbreedte, viewport-aspect/MVP, paint-/selectie-hit-tests, toolbuttons, slider/weights/edit-lijsten en pin-hit gebruiken nu dynamische `studio_sidebar_width()`; inhoud wordt alleen getekend wanneer expanded, anders een subtiele randstrook. Mods: dynamische `mods_sidebar_width()` voor profielpaneel, toolbar- en lijstposities, plus collapsed strook; pin-/profiel-hitboxes respecteren expanded state. Controls/help en docs bijgewerkt.

### Fase 4 — resultaten (deel 45: Mods-GUI — mods toevoegen en profielen aanmaken)
- Mods-toolbar uitgebreid met `Add Mod...` en `New Profile...` (6 knoppen). `Add Mod...` opent een padprompt en roept `Store::add_archive` aan (bestaande mod hergebruikt; FOMOD-defaults worden gemeld); daarna `refresh_mods`. `New Profile...` parset `<naam> [game]` (default fo4), roept `Store::create_profile` aan en selecteert het nieuwe profiel.
- PromptAction/Prompt-modal uitgebreid met InstallMod/NewProfile; foutmeldingen in `mods_status`. Nog niet: mods verwijderen, collecties/downloads en volgorde/categorie in GUI.

### Fase 4 — resultaten (deel 46: Nexus API-key in Settings + hourly/daily usage-counter)
- Core (`nexus.rs`): `NexusUsage` + persistent `nexus_usage.json` in configdir; `record_usage_headers` leest `X-RL-Hourly/Daily-Limit/Remaining/Reset` bij elke v1- en GraphQL-respons en werkt cache+busy bij; `write_api_key` schrijft naar `<config>/nexus_api_key` met mode 0600 (weigert lege/whitespace/control keys), `clear_api_key` verwijdert; `NexusClient` timeout 15s. Unittest voor header-parsing. Live `nexus status` gevuld: hourly 2000/2000, daily 20000/20000.
- GUI: Settings-rij `Nexus API key` opent gemaskeerde prompt (`secret`); Enter slaat op, valideert via `validate_user` en meldt naam/Premium; lege Enter verwijdert sleutel; API-key-status (`set (naam)`/`not set`) in Settings. Nexus usage-counter rechtsonder in zowel Mods als Studio (`hourly r/l  daily r/l`, `not connected`, of `key set (no usage yet)`); Mods `F5` herlaadt uit bestand. Controls/help en docs bijgewerkt.

### Fase 4 — resultaten (deel 47: responsieve Mods-knoppen, Nexus-teller alleen Mods, game-filter)
- Mods-toolbar: `mods_button_rects()` layoutt 6 knoppen responsief (beschikbare breedte, kolommen 1-6, knoppen 86-118px, wrapping naar meerdere rijen); `mods_list_top()` schuift de lijst omlaag; muis-hit-test gebruikt dezelfde rects; knoppen korten labels/afkappen bij smalle breedte. Nexus usage-counter alleen in Mods (niet meer in Studio); bij vensterbreedte <720px stapelt de teller boven de statusregel en de statusregel wordt op resterende breedte afgekapt.
- Game-filter: `infer_mod_game` classificeert mods via `nexus.game` of bestandslayout (cp2077: archive/bin/r6/red4ext/redmod/.archive; fo4: data/meshes/textures/scripts/plugins/ba2/nif/dds/dll/...); `mods_display_list` filtert op game van geselecteerd profiel (onbekend alleen onder fo4). `cyberpunk2077` toont daardoor geen Fallout-mods meer; lege lijst toont game-specifieke melding.
- Fix: unused `mods_panel`/constanten verwijderd.

### Fase 4 — resultaten (deel 48: expliciet game-eigendom per mod i.p.v. GUI-layoutheuristiek)
- `ModRecord` heeft `game: Option<String>` (fo4/cp2077/starfield), geserialiseerd in `meta.json`. `canonical_game()` normaliseert aliassen; `Store::set_mod_game`; `add_archive*` neemt Nexus-game over; `enable_mod` vult game uit profiel of weigert mismatches (`Invalid`); `Store::open` doet eenmalige backfill (`state/mod_games_v1`) via profiel-lidmaatschap, Nexus en legacy-fallback (alleen voor oude records zonder game; deploy_root=game telt als fo4). GUI `Add Mod...` zet game van geselecteerd profiel voor nieuwe mods zonder game; GUI-filters gebruiken uitsluitend `record.game == profile.game` (heuristiek uit GUI verwijderd). Live store: 85/86 → fo4, preloader-bundle na deploy_root-fix ook fo4; unit-tests voor canonical names en enable/verkeerde game.
- Docs bijgewerkt: game-filter gebaseerd op expliciete metadata.

### Fase 4 — resultaten (deel 49: Mods-lijst met categoriegroepen, laadvolgordenummers en weergaveschakelaar)
- `mods_display_rows()` vervangt `mods_display_list`: enabled mods krijgen een 1-based laadvolgnummer via `loadorder::sort_mod_ids`; standaard `mods_group_by_category=true` toont categoriekoppen in volgorde `UNCATEGORIZED` + `DEFAULT_CATEGORIES`, met per categorie enabled mods (op laadvolgorde, genummerd) en disabled mods (alfabetisch, `--`). `View: Cat` / `View: Order`-knop (7e knop, responsieve layout) en Settings-rij `Mods list: group by category` schakelen naar vlakke laadvolgorde-weergave (enabled genummerd, `DISABLED`-kop voor rest, categorietag rechts). Hash/ID-kolom verwijderd; `#n | [x] | naam` layout. Klikken op koppen negeren; op mods togglen zoals voorheen. Title toont aantal mods + actieve sortering.

### Fase 4 — resultaten (deel 50: Nexus-categorie-mapping en MO2-stijl rechtermuis-menu op mods)
- `category_from_nexus()` in loadorder (token-gebaseerde mapping van Nexus-collection `details.category` → laadvolgorde-categorie; voorkomt substring-valkuilen zoals Miscellaneous→cell); `ModRecord.nexus_category` bewaart bronlabel; `Store::set_nexus_category`; collections-install roept dit aan voor nexus- en bundle-mods; eenmalige migratie `mod_categories_v2` vult bestaande mods uit `state/collections/*.json` (live: 35 Nexus-categorieën, o.a. Bug Fixes→PATCHES & FIXES, Utilities→FRAMEWORKS, UI→UI / HUD, Gameplay→GAMEPLAY, Armour→WEAPONS & ARMOR, Textures→VISUALS, Player Settlement→WORLD CHANGES; Miscellaneous/Performance-fix). `mods add --game` toegevoegd.
- GUI: rechtermuisklik op een modregel opent contextmenu (`ModContextMenu`): modnaam, Enable/Disable, Set category > submenu met 13 categorieën (actief gemarkeerd), buiten klikken/Esc sluit; `Store::set_category` + refresh; submenu kiest category. Gemporteerd testbestand `~/Downloads/Improved Skin Texture 3.0-9810-3-0.zip` als `Improved Skin Texture` (id 59555d7a8b504bf8, game fo4, UNCATEGORIZED; zip bevat alleen Data/textures, geen metadata-bestand).

### Fase 4 — resultaten (deel 51: laatst actieve profiel onthouden)
- `Settings.last_profile: Option<String>`; bij profielkeuze (klik in profielenlijst of `New Profile...`) wordt het profiel direct opgeslagen via `remember_selected_profile()`. Bij eerste `refresh_mods` na start wordt `last_profile` (case-insensitive) gekozen; zonder geschiedenis valt hij terug op het profiel met de meeste mods (praktisch fallout4 i.p.v. alfabetisch eerste cyberpunk2077). Documentatie bijgewerkt.

### Fase 4 — resultaten (deel 52: inklapbare categoriekoppen in Mods-lijst)
- `App.collapsed_categories: BTreeSet<String>`; `mods_display_rows()` slaat leden van ingeklapte categorieën over (ook `DISABLED`-kop in laadvolgorde-weergave); koppen tonen `[-]` uitgeklapt / `[+]` ingeklapt met totaal aantal mods; klikken op een kop togglet de categorie en meldt dit in de statusregel. Klikken op modregels/contextmenu blijven ongewijzigd; staat blijft behouden bij refresh.

### Fase 4 — resultaten (deel 53: categorie in-/uitklapstatus persistent)
- `Settings.collapsed_categories: Vec<String>` (serde default) in `studio-gui.json`; `category_collapsed()`/`toggle_category_collapsed()` gebruiken deze lijst en slaan direct op bij klikken. Herstart laadt dezelfde ingeklapte categorieën. Settings-roundtrip-test uitgebreid.

### Fase 4 — resultaten (deel 54: contextmenu verplaatsen/verwijderen + veilige Store-removal)
- Core: `Store::remove_mod` (validatie, verwijdert modmap) en `Store::remove_profile` toegevoegd. GUI contextmenu uitgebreid met `Move earlier in load order` / `Move later in load order` (wisselt positie met buur binnen dezelfde categorie in het profiel en meldt fout aan randen/andere categorie) en `Remove mod from store...` (bevestigingsmodal; weigert als mod nog in een profiel is enabled of in een deploy-manifest voorkomt; daarna store-removal + refresh). `ModsConfirm` uitgebreid met `RemoveMod(String)`.

### Fase 4 — resultaten (deel 55: profiel verwijderen via rechtermuis-menu)
- `ProfileContextMenu` op de profielenlijst (rechtermuisklik): `Delete profile...` → bevestigingsmodal `ModsConfirm::DeleteProfile(name)`; `delete_profile_confirmed` weigert als deploy-manifest entries heeft (`purge first`), roept `Store::remove_profile` aan, ververst lijsten en werkt `last_profile`/selectie bij. Esc sluit profiel-/modcontextmenu. Docs bijgewerkt.

### Fase 4 — resultaten (deel 56: Play-knop per profiel)
- Mods-workspace: groene **Play**-knop per profielrij. `play_profile()` selecteert/onthoudt profiel en start een achtergrondthread die `deploy::deploy` (zonder force) + voor FO4 `plugins::sync_plugins` uitvoert en daarna het spel start via `steam -applaunch <appid>` (FO4 377160, CP2077 1091500, Starfield 1716740), fallback `~/.local/share/Steam/steam.sh` en `xdg-open steam://rungameid/<appid>`. `play_in_progress` voorkomt dubbele starts (knop toont `...`); `about_to_wait` pollt `play_result` via Arc<Mutex<...>>, ververst mods en zet status (`Play failed: ...` bij conflict/sync-fout vóór launch). GUI blijft responsief tijdens deploy.

### Fase 4 — resultaten (deel 57: logo en applicatie-icoon)
- Bronlogo toegevoegd als `assets/modsmith-logo.png` (1254x1254 RGBA) plus geschaalde PNG's (512/256/128/64/32/16) en Windows `modsmith.ico`; `assets/README.md` documenteert de bestanden.
- GUI: `studio-gui` embedt `modsmith-logo-128.png`, decodeert die via de bestaande `png`-crate, tekent het logo 24x24 in de topbar (UI-shader uitgebreid met logo-textuur/bindings en `kind`-vertexveld voor RGBA-quads) en zet hetzelfde beeld als venstericoon (`winit::window::Icon::from_rgba`). Werkbladtitel x verschoven naar 240px; overbodige em-dash in Mods-titel vervangen door ASCII-hyphen (font heeft geen U+2014).
- Core download-voorbereiding voor de volgende GUI-stap: `download::list_downloads` en `download::delete_download_file` (weigert paden buiten `<data>/downloads`, ruimt lege mappen op) met unittest.

### Fase 4 — resultaten (deel 58: Collections & Downloads-dialoog in Mods)
- Nieuwe 8e toolbar-knop `Collections...` (responsieve wrapping 8 knoppen) opent een modale Collections & Downloads-dialoog (`collections_open`, ook via `--open-collections` voor screenshots/agents). Bovenaan toont hij de geïnstalleerde `CollectionState` van het geselecteerde profiel (naam/slug/revisie/manifest-modcount/leeftijd/domein); daaronder een invoerveld voor slug of Nexus-URL (parser `collection_slug_from_input` ondersteunt `https://.../collections/<slug>`, `nxm://.../collections/...` en losse slugs), `[ ] Optional`-toggle (`Tab`) en `Install` (`Enter`).
- Collectie-install draait in een achtergrondthread (`collections::install_collection` met Nexus-client, `include_optional`, geen dry-run), GUI blijft responsief; `about_to_wait` pollt `collections_result`, ververst mods/collectiestatus en meldt aantallen + FOMOD-defaults/first error. Tijdens de installatie blokkeren Mods-muis/key-acties en Play met een statusmelding; dialoog mag met Esc dicht en het eindresultaat komt in de footer.
- Downloads-sectie toont `download::list_downloads` (grootte + relatief pad), selectie per klik, wiel/↑↓ scroll, `[Refresh]`, `[Import selected]` (bestaande `install_mod_archive`-flow) en `[Delete selected...]` met bevestigingsmodal (`ModsConfirm`-stijl in de dialoog, Enter/Y vs Esc/N) via veilige `download::delete_download_file`.
- Helper-tests toegevoegd voor slug-parsing, byte-format en dialog-layout (groot/klein venster); live visuele screenshot met echte store toont bestaande collectie (`is2qjo` r6) en downloads-lijst. Docs bijgewerkt.

### Fase 4 — resultaten (deel 59: FOMOD Configure-dialoog in de GUI)
- Rechtermuis-menu uitgebreid (7 rijen) met `Configure FOMOD...` (dim als de mod geen geparseerde `fomod.config` heeft; klik geeft uitleg). `--open-fomod <mod-id>` opent de dialoog direct voor screenshots/agents.
- `FomodDialog` toont stappen/groepen/opties uit `record.fomod.config` met huidige selectie uit `record.fomod.selected` (defaults als fallback), cursor, scroll en foutmelding. Selectie-semantiek: SelectExactlyOne (radio), SelectAny (vrij togglen), SelectAtLeastOne (minimaal 1), SelectAll (vast/dim). `↑↓` cursor, `Space`/klik toggelt, wiel scrollt, `Enter`/Apply bouwt collection-format JSON (`{"type":"fomod","options":[...]}`) en roept `Store::configure_fomod` aan; daarna refresh + melding `deploy profile to apply`; core-fallback (`auto_selected`/reason) wordt gemeld. `Esc`/Cancel sluit.
- Live visuele check op bestaande FOMOD-mod (`d7401a582442d49e`, Armor Cheat Map) toont 1 stap/1 groep/6 opties en huidige selectie; toggle-semantiek en layout met unittests gedekt. Docs/help bijgewerkt.

### Fase 4 — resultaten (deel 60: modrij selecteren i.p.v. togglen, checkbox-hit en hover-tooltip)
- Modlijst: linkermuisklik op een modrij selecteert alleen (`selected_mod: Option<String>`, rij-highlight + accentbalk, naam goud; status meldt selectie). Alleen een klik op het `[x]`-vakje (`mod_checkbox_hit`: x binnen `mods_panel+48..86`) roept `toggle_mod` aan; disablen parkeert nog steeds DLL's. Rechtermuisklik selecteert de mod ook; selectie wordt gewist bij profielwissel en gevalideerd na `refresh_mods`.
- Hintregel boven de Mods-knoppen verwijderd; hover-tooltip verschijnt 2 seconden zodra de cursor de modlijst binnengaat (`about_to_wait` houdt `mods_tooltip_hovering`/`mods_tooltip_until` bij, verdwijnt bij verlaten en reset bij opnieuw binnengaan, niet tijdens modals/contextmenu's). Tooltip volgt de cursor, clamped binnen het venster, en toont selecteren/toggelen/rechtermuismenu + Ctrl +/-/0 font.
- Branding: logo verplaatst van naast de werkbladnaam naar links in de topbar vóór `File` (20x20 op x=4, `File` op x=29, werkbladtitel terug op x=212). Docs/help en test voor checkbox-hit toegevoegd.

### Fase 4 — resultaten (deel 61: Studio File > New (lege mannequin) + kleding importeren uit mods)
- `MorphSession::empty(base_dir, name)` toegevoegd (geen shapes/sliders, geen NIF op schijf); `apply_values_from_session`/sidebar/export/build/save-as/conform zijn veilig voor een lege of statische outfit.
- File-menu uitgebreid: **New (empty mannequin) (Ctrl+N)** maakt een leeg project (`New Outfit`, `<data>/studio/new-outfit-<timestamp>`) met behoud van de preview-mannequin en reset van edit/state/textures; **Import Clothing... (Ctrl+I)** opent een modale dialoog met alle `.nif`-bestanden uit de ModSmith-storemods (`discover_store_nifs`), met live filter, scroll/selectie, Import/Cancel, direct .nif-pad in het filterveld, en Enter/Esc/Backspace-typen. `--new-empty` en `--open-import` starten respectievelijk leeg of met de importdialoog (screenshots/agents).
- Nieuwe core-module `modsmith_studio::import`: `create_static_project` (NIF -> zelfstandig BodySlide-formaat project met statische shapes, leeg .osp, ShapeData-kopie) en `append_nif_to_project` (shapes clonen met `_2`-unieke namen, bron-NIF atomair vervangen, `.osp` bijwerken, bestaande shapes/sliders behouden). GUI-import voegt bron-ancestors toe aan textuurzoekpaden; eerste import opent het project, latere imports appenden alleen in projecten zonder sliders; bij een slider-project volgt een veilige melding om File > New te gebruiken. Lege/statische Sliders-sidebar toont duidelijke NEW/IMPORT-hints en `STATIC - no sliders; TAB: Edit`.
- CLI: `studio import-clothing --out-dir <map> --name <naam> --nif <nif> [--append]` roept dezelfde core aan (headless/agent-controle). Live getest: import van demo-outfit NIF + append van CleanTestOutfit (`_2`) -> GUI toont beide shapes op de mannequin (preview textures 3 geladen) zonder crashes; File-New/importdialoog visueel gecontroleerd. Unit-tests voor import-validatie, filter/layout en lege veiligheden; docs/help bijgewerkt.

### Fase 4 — resultaten (deel 62: lege mannequin start met game/body-preset; geen uitgerekte testpreset meer)
- Oorzaak van het “uit elkaar gerekte” testlichaam: de mannequin kreeg dezelfde `--preset` als de outfit, ongeacht of die preset bij de body-set hoorde; de demo-testpreset (`Demo Preset`, set `Demo Armor`) paste daardoor `Demo Width 40%`/`Demo Body Depth 25%` toe op de synthetische demo-mannequin. In echte CBBE (set `CBBE Body` + `CBBE Curvy`) was het beeld normaal; visueel bevestigd.
- `choose_mannequin_preset()` toegevoegd: expliciete `--mannequin-preset <naam>` (`none`/`defaults` = ruwe body), anders compatibele outfit-`--preset` (zelfde set of ≥5 gedeelde slidernamen), anders automatisch de best passende body/game-preset uit de geladen presets (set-match zwaar gewogen, voorkeuren voor `CustomPreset`/`CBBE Curvy`, straf voor `(Outfit)`/`Zeroed`/`Vanilla`; minimale overlap 5). `apply_setup` gebruikt deze preset voor de mannequin; logregel `mannequin preset: ...`; ongeldige expliciete preset exit 3. `Mannequin` bewaart presetnaam + big/small snapshot; File → New herstelt die snapshot (`restore_values`) zodat een lege mannequin altijd met de game/body-preset start. Docs/help/unit-test (demo-testpreset genegeerd, Ess/CBBE Curvy gekozen, expliciet/none) bijgewerkt.

### Fase 4 — resultaten (deel 63: File → Load Preset...-dialoog)
- File-menu uitgebreid (14 items) met **Load Preset... (Ctrl+L)**; `--open-preset` opent de dialoog direct. `PresetDialog` toont alle geladen presets (`[set] naam (N value(s))`, actieve met `*`), met live filter op naam/set, `↑↓`, `Enter`/Load, `Esc`/Cancel, muisklik/wiel. Bovenaan staat het doel: outfit met sliders of lege/statische mannequin; compatibele presets (set-match of ≥5 gedeelde slidernamen) staan bovenaan en de huidige doelpreset is voorgeselecteerd.
- `apply_preset_index`: outfitproject -> undo-baar defaults resetten + presetwaarden toepassen + `sync_mannequin`; leeg/statisch project -> preset op mannequin toepassen (defaults resetten, waarden toepassen, snapshot `preset_name`/`preset_big`/`preset_small` bijwerken zodat File → New hem onthoudt). Status meldt toegepaste/onbekende waarden en set-verschil; veilige fout als geen mannequin/outfit. Help/docs + filter/layout-unittest toegevoegd.

### Fase 4 — resultaten (deel 64: Browse...-knop in Load Preset voor preset-XML-import)
- `Load Preset`-dialoog heeft nu drie knoppen `[Browse...] [Load] [Cancel]` (responsief gelijke breedte). `Browse...` sluit de picker en opent de bestaande padprompt (`PromptAction::ImportPreset`, default `~/Downloads/`), hint voor BodySlide-preset-XML.
- `import_preset_file`: valideert bestand + `slider::parse_presets` (minstens één `<Preset>`), kopieert naar `<project>/SliderPresets/` met botsingsveilige naam via `unique_preset_destination` (`_2`, `_3`, ...; nooit overschrijven; bestand in dezelfde map wordt niet gekopieerd), herlaadt en merget presets (project + startup/body + huidige), heropent de presetkiezer met de eerste geïmporteerde preset geselecteerd en scroll naar de juiste rij; melding in dialoog/status. Fouten bij import worden in de heropende dialoog + status getoond. `Esc` in de padprompt annuleert.
- Help/docs/PLAN bijgewerkt; unittests uitgebreid (drie-knoppen-layout + `unique_preset_destination`), visuele check van de dialoog met Browse-knop.

### Fase 4 — resultaten (deel 65: --preset-file voor game-/mod-presets; Ess geladen)
- GUI-arg `--preset-file <bestand.xml>` (repeatable) toegevoegd: leest en valideert preset-XML via `slider::parse_presets` (fout/leeg -> exit 3), merget met `merge_presets` in de geladen presets én `startup_presets` (beschikbaar in Load Preset en voor `--mannequin-preset`, blijft behouden na Open/New/Save Preset). `--mannequin-preset`-validatie ziet deze presets nu ook.
- Live gecontroleerd met de game-preset `Ess` uit `CBBE EXPORT/Tools/BodySlide/SliderPresets/Ess.xml`: GUI gestart met CBBE Body + `--preset-file Ess.xml --mannequin-preset Ess --new-empty`; log `mannequin preset: Ess`, screenshot toont CBBE-body met Ess-vorm. Unittest voor merge-dedupe toegevoegd; docs/help bijgewerkt.

### Fase 4 — resultaten (deel 66: bugfix 3D-aspect bij uitgeklapte sidebar)
- Oorzaak van “model vervormd als het panel zichtbaar is”: `compute_mvp` gebruikte `(window_width - sidebar_width) / height` als perspectief-aspect, terwijl NDC over de volle vensterbreedte loopt en het beeld alleen met `sidebar_width/window_width` in NDC naar rechts verschoven werd. Daardoor werd horizontaal effectief twee keer door de resterende viewport-aspect gedeeld: bij een 340px-paneel op 798px venster was het model ~1.74x horizontaal uitgerekt; met ingeklapte zijbalk (16px) viel het nauwelijks op.
- Fix: `camera_aspect = state.width / state.height` (volle venster, gelijke pixel-schaal x/y), `panel_shift_ndc = sidebar_width / width` (clamped) voor de verschuiving naar het midden van het rechter viewport. `paint_at_cursor`, selectie-outline en box-select gebruiken dezelfde MVP en blijven dus uitgelijnd.
- Live geverifieerd met CBBE Body + Ess en uitgeklapte zijbalk: verhoudingen kloppen; screenshot gecontroleerd. Docs/PLAN bijgewerkt; tests/clippy groen; GUI PID 123356.

### Fase 4 — resultaten (deel 67: Mods drag-and-drop load order + collectie Check/dry-run)
- Mods-lijst: drag-and-drop voor ingeschakelde mods binnen dezelfde categorie. `ModDragState` start bij muisindruk op een modregel (niet op `[x]`), activeert na >5px verticale beweging, toont bij het slepen een groene insertielijn vóór/ná de doelmod en een ghost-label; bij loslaten herordent `finish_mod_drag` de same-category volgorde in `profile.mods` via `reorder_in_category` (pure helper met unittest) en slaat het profiel op; ongeldige drop (andere categorie/disabled/buiten lijst) of `Esc` annuleert met statusmelding. `about_to_wait`-tooltip wordt tijdens slepen onderdrukt.
- Collections-dialoog: knoppenrij uitgebreid naar 4 (`Check (dry-run)`, `Import selected`, `Delete selected...`, `Refresh`, responsief/afgekapt). `Check (dry-run)` start `start_collection_preview`: achtergrondthread roept `collections::inspect_collection` (geen downloads/install) via Nexus-client met game-domein van het geselecteerde profiel; meldt naam/slug/revisie, required/optional mod-bestanden en hoeveel er met Optional aan/uit verwerkt zouden worden. Foutmelding in poll veralgemeend naar `collection task failed`.
- Help/docs bijgewerkt. Backlog-item genoteerd: **Material swap voor beginners** (eenvoudige GUI voor materiaal-/swap-wissels met previews en 1-klik toepassen, plus headless CLI-equivalent) — gepland na afronden Mods/Studio.

### Fase 4 — resultaten (deel 68: Nexus Download-dialoog in Mods)
- 9e toolbar-knop `Nexus...` (responsieve wrapping 9 knoppen) + `--open-nexus` opent een modale Nexus Download-dialoog. Invoerveld accepteert `nxm://...` links, Nexus mod-URL's (`https://www.nexusmods.com/<domain>/mods/<id>?file_id=...`) en shorthand `domain:mod_id[:file_id]` (`parse_nexus_mod_input`, unittest).
- `Fetch`/`Tab` haalt via achtergrondthread `NexusClient::mod_files` de bestandenlijst op (file-id, naam, categorie, grootte); lijst met selectie/scroll (↑↓, klik, wiel). `Download`/`Enter` roept `nxm::handle_nxm` aan met het geselecteerde profiel: directe nxm-link of geconstrueerde `nxm://domain/mods/id/files/fileid`; importeert in de store, koppelt game via core en enablét in het profiel, meldt FOMOD-defaults; collection-nxm-links worden als collectie geïnstalleerd. Taken draaien op de achtergrond (`nexus_result` Arc/Mutex, `poll_nexus_result` in `about_to_wait`); fouten/voortgang in dialoog+status; `Esc` sluit terwijl taak doorloopt. Zonder API-key toont de dialoog een duidelijke waarschuwing.
- Help/docs/PLAN bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 69: startup-workspace bugfix — altijd Mods tenzij expliciet Studio)
- Oorzaak: `new_empty_outfit()` zette `workspace = Studio`, waardoor onze startcommando's met `--new-empty` (en een eventuele toekomstige launcher) altijd in Studio openden ondanks dat `--start-workspace` default `mods` is. `new_empty_outfit` zet de workspace niet meer; de menu-actie File → New en Ctrl+N zetten zelf Studio, terwijl de startup-flag `--new-empty` de gekozen `--start-workspace` respecteert (default **Mods**). De lege Ess-mannequin staat klaar in Studio zodra je de tab opent.
- Live geverifieerd: start met CBBE Body + Ess + `--new-empty` toont Mods actief in de topbar (screenshot), log `mannequin preset: Ess`; `--start-workspace studio`, `--open-import`, `--open-preset` schakelen nog steeds naar Studio. Docs/PLAN bijgewerkt; tests/clippy groen; GUI PID 128370.

### Fase 4 — resultaten (deel 70: Mods-weergaveknop duidelijk maken — View: Load Order / View: Category)
- Verwarring: de knop toonde de huidige stand (`View: Cat` / `View: Order`, bij smal venster `Cat`/`Order`), waardoor niet duidelijk was dat je kon wisselen naar platte laadvolgorde. Knop toont nu de actie/bestemming: `View: Load Order` (bij categoriegroepering) / `View: Category` (bij platte weergave), smal `Load Order` / `Category`; titel boven de lijst blijft de huidige sortering tonen (`sorted by category` / `sorted by load order`). Hover-tooltip noemt de View-knop. Docs bijgewerkt met uitleg dat categorieweergave ook laadvolgorde is (categorieën in vaste laadvolgorde, binnen categorie effectieve `#n`-volgorde).

### Fase 4 — resultaten (deel 71: automatische Nexus-categorie bij downloads — Mods-workspace compleet)
- Core: `games::nexus_game_id` (FO4 1151, CP2077 3333, Starfield 4187) + `NexusClient::mod_category(game_id, mod_id)` via GraphQL `mod(modId, gameId) { name category }`. `nxm::handle_nxm` haalt na het importeren van een Nexus-mod best-effort de mod-categorie op, slaat die op via `Store::set_nexus_category` (vult `nexus_category` en mapt naar laadvolgorde-categorie als `category` nog leeg is) en laat de download nooit falen als dit mislukt. GUI-Nexus-downloadmelding toont de categorie. Unit-test voor game-id-mapping; live GraphQL-query gecontroleerd (CBBE mod 15 -> "Body, Face, and Hair").
- Hiermee is de Mods-workspace functioneel af: profielen/mods beheren, game-filter, categorie/laadvolgorde (drag-and-drop + menu), select/toggle `[x]`, FOMOD-configuratie, Play/deploy/sync, collecties (inspect/dry-run + install), downloads import/delete, Nexus API-key/usage, Nexus Download-dialoog (nxm/URL) en automatische Nexus-categorie. Volgende stap: Studio afwerken (o.a. batch-build-dialoog, sculpting, texturen) en daarna de material-swap-feature voor beginners.

### Fase 4 — resultaten (deel 72: Mods-zoekfunctie Ctrl+F + collectie-instellingen zichtbaar/gedocumenteerd)
- Mods-zoekfunctie: `Ctrl+F` focust een zoekveld boven de toolbar (ook altijd zichtbaar/klikbaar, `Search mods (Ctrl+F)`). Live filter via `mod_search_matches` op naam, id, categorie, nexus-categorie en nexus-bestandsnaam (AND over woorden, case-insensitive); titel toont `X match(es) of Y`, status toont matchcount; `Enter` selecteert eerste match en scrollt, `Backspace` wist teken, `Esc` wist zoekopdracht en sluit veld; klikken op lijst laat veld los maar houdt filter; zoeken negeert categorie-collapse zodat treffers zichtbaar zijn; lege lijst toont `no mods match search ...`. Hulp/tooltip/docs/unittest bijgewerkt.
- Collectie-instellingen: GUI-collectiemelding toont nu toegepaste INI-tweakbestanden + keys (`ini_tweaks_applied`) en de collectiestatus toont aantal INI-tweaks. Docs expliciet: INI Tweaks (FO4), FOMOD-keuzes, fasevolgorde, categorieën, dinput-root en pluginvolgorde/enabled-vlaggen worden toegepast; `modRules`/`loadOrder`/`fbLoadOrders`/`tools`/`pluginRules`/`collectionConfig` worden bewaard maar nog niet afgedwongen; CP2077/Starfield INI-tweaks nog niet toegepast. Als open punt/backlog genoteerd.

### Fase 4 — resultaten (deel 73: Batch Build-dialoog in de Studio-GUI)
- File-menu uitgebreid (15 items) met **Batch Build... (Ctrl+Shift+B)**; `--open-batch` opent direct. `BatchDialog` met velden preset (leeg=defaults; default args/current/mannequin preset), set-filter, modnaam (default `Studio Batch`), output-dir, profiel-enable en conflict-policy (`skip/first/last/error`, cyclebaar); `↑↓` veld, typen, Enter volgende/cycle/build, ←/→ policy, Esc cancel.
- `execute_batch_dialog` hergebruikt `modsmith_studio::batch::batch_build` met Data-relatieve output; preset uit `self.presets` (incl. `--preset-file`/geïmporteerde presets) wordt als tijdelijk preset-XML meegegeven; optioneel zip naar store-mod (`OUTFITS & APPEARANCE`) en `enable_mod` in FO4/CP2077-profiel. 0 gebouwde sets geeft duidelijke fout in de dialoog (conflict-policy/filter-hint); succes sluit de dialoog, ververst Mods en meldt aantallen/conflicten/installatie in de statusregel. Help/docs/unittest bijgewerkt; live GUI-screenshot gecontroleerd.

### Fase 4 — resultaten (deel 74: groter dialoogfont + laptop-/lage-resolutie-ondersteuning)
- `UiBuilder.font_scale` + `DIALOG_FONT_SCALE = 1.18`: alle modale vensters (ModsConfirm, Collections/Downloads, FOMOD, Nexus, Prompt, Settings, Controls/Help, Batch Build, Build Mod, Import Clothing, Load Preset, quit-confirm) tekenen bodytekst ~14 px i.p.v. ~12 px, met grotere titels/waarden/knoppen. `text_chars`-closures en vaste `.take(N)`-afkappingen zijn dynamisch gemaakt (inclusief Build/Batch/Prompt/Settings/Controls/confirm/Collections-delete-confirm) zodat grotere tekst niet over de randen loopt; dialooghoogtes/breedtes klemmen op de venstermaat (o.a. Build/Batch/Prompt/Settings/Controls/confirm).
- Laptopvriendelijke startgrootte: zonder `--window-size` kiest `resumed` 86% van de primaire monitor (logisch, via `scale_factor`), geklemd 640×480..1280×800; `--window-size WxH` overschrijft dit (parser + unittest). Screenshots van Batch- en Collections-dialogen op 798 px breed gecontroleerd: groter font leesbaar en binnen het venster; tests/clippy groen.

### Fase 4 — resultaten (deel 75: profielkeuze als Left/Right drop-down in Build Mod en Batch Build)
- `BuildDialog`-veld 3 en `BatchDialog`-veld 4 zijn nu profiel-dropdowns: `←`/`→` cycled door `<none>` + geladen profielen (`cycle_dialog_profile`), weergave `< profiel >` of `< (none) >`; profielen worden bij openen van de dialogen en bij Studio-start geladen (`ensure_profiles_loaded`). Velden blijven ook typbaar; labels/hints vermelden Left/Right. Help/docs/unittest bijgewerkt.

### Fase 4 — resultaten (deel 76: Edit-mode lasso- en brush-selectie + selectie-modifiers)
- `EditTool` uitgebreid met `Lasso` (toets 6, knop LAS) en `Brush` (toets 7, knop BRU); toolbar heeft nu 9 compacte knoppen (`SEL MOV INF DEF SMO LAS BRU DEL CONF`, 0.82 font). Lasso sleept een polygoon (gele lus + sluitlijn) en selecteert via `point_in_polygon` (unittest) alle geprojecteerde vertices in de lus; Brush sleept een cirkel (`brush_radius`, standaard 40px, `[`/`]` ±5px, cirkel-overlay) en voegt/verwijdert vertices binnen de radius. Box/lasso/brush ondersteunen **Shift** = toevoegen en **Ctrl** = aftrekken (brush: Shift/Ctrl = aftrekken); `selection_box`, lasso- en brush-drag-state netjes gereset bij mode-switch/open/new/release. `projected_mesh_points` hergebruikt de MVP-projectie; `--start-tool lasso|brush` ondersteund; help/docs bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 77: alpha-cutout preview voor texturen)
- `LoadedTexture.has_alpha` (pixels met alpha < 128) + mesh-shader ondersteunt cutout: `MeshVertex.textured` wordt 2.0 voor cutout-texturen; fragment-shader discardt samples met `sampled.a < 0.5` wanneer `textured > 1.5`. `App.alpha_cutout` (default uit) schakelt dit in de LAYERS-popup (`[ ] Alpha cutout` na Textures; `layer_count`/`layer_click`/tekenen bijgewerkt) of via `--alpha-cutout`; alleen preview, NIF/textures blijven onaangeroerd. Unit-test voor alpha-detectie; shader-smoke met `--alpha-cutout` exit 0. Docs/help bijgewerkt; normal/specular/BC7 staan nog op de lijst.

### Fase 4 — resultaten (deel 78: normal/specular texturen + BC4/BC5-decoder)
- DDS-decoder uitgebreid met BC4 (`ATI1`/`BC4 `/DX10 80/81) en BC5 (`ATI2`/`BC5U`/`BC5 `/DX10 83/84): BC4 grayscale, BC5 twee-kanalen met gereconstrueerde Z als tangent-space normaal; unittests voor BC4/BC5-blokken.
- Textuurpipeline: `LoadedTexture` heeft optionele `normal`/`specular` (`TexturePixels`); `load_textures_from_nif` laadt `_n.dds` en `_s.dds` uit het NIF via dezelfde resolver. Mesh-bindgroep uitgebreid naar diffuse+normaal+specular texturen + gedeelde sampler (bindings 0..4); mesh-shader berekent een tangent/bitangent-basis uit `dpdx/dpdy` van wereldpositie en UV, samplet de normal map en past die toe op de belichting; specular map voegt een hooglicht toe. Fallbacks: neutrale 1×1 normaal / zwarte specular; alpha-cutout blijft werken. Shader-smoke met texturen/`--alpha-cutout` exit 0. Docs/PLAY bijgewerkt; BC7 blijft nog open.

### Fase 4 — resultaten (deel 79: first-person per set in batch + Flatten/Pinch-sculpttools)
- Batch: `batch_build`/`studio batch`/GUI Batch Build hebben nu een optionele first-person bron-NIF (`--first-person-nif`, GUI-veld 4) en raw-copy toggle (`--first-person-raw`, GUI-veld 5). Per gebouwde set wordt de bron met de preset/waarden van die set gemorpht (kNN-delta's via `morph_first_person_nif`) en als `<OutputFile>_1st.nif` naast de hoofd-NIF geschreven, meegenomen in de zip/mod en per set gerapporteerd in `report.items[].first_person`; ontbrekende bron wordt vóór het bouwen geweigerd. `--first-person-raw` kopieert de bron ongewijzigd met waarschuwing. Live CLI-check op CBBE Body + preset Ess: `FemaleBody.nif`, `.tri` en `FemaleBody_1st.nif` (1470 vertices gemorpht, max displacement 1.036) gebouwd. Unittests voor ontbrekende bron en raw/precheck; GUI-dialoogvelden/keys/labels bijgewerkt.
- Sculpttools: `EditTool::Flatten` (toets 8, `FLT`) en `EditTool::Pinch` (toets 9, `PIN`) toegevoegd als klikbare bewerkingen op de selectie. Flatten projecteert de selectie naar het gemiddelde vlak (centroid + gemiddelde normaal, factor 0.5); Pinch trekt de selectie tangentiaal naar het middelpunt (factor 0.25, zonder normaalcomponent). Beide gebruiken `apply_edit_offsets` (undo-baar), toolbar uitgebreid naar 11 compacte knoppen, `--start-tool flatten|pinch`, help/docs bijgewerkt; smoke-tests met beide start-tools exit 0. Tests/clippy groen.

### Fase 4 — resultaten (deel 80: material swap voor beginners — bibliotheek, previews, GUI en CLI)
- Nieuwe core-module `modsmith_studio::materials`: scant `.bgsm`/`.bgem`-bibliotheken (binaire BGSM/BGEM + Material Editor JSON; diffuse/normal/smooth-spec en alle textures), normaliseert Data-paden case-insensitief, resolveert materiaalnamen/paden, inspecteert NIF-materials via nieuwe nifly-shim `ms_nif_get_shape_material`/`ms_nif_set_shape_material` (`BSLightingShaderProperty::rootMaterialName`), en maakt 4×4 kleurenswatches uit diffuse-DDS (BC1/2/3/4/5/uncompressed) met deterministische fallback (BC7/ontbrekend). `write_swapped_nif` kopieert de NIF en herschrijft geselecteerde shapes (selector `*`, shape of materiaalpad) naar het nieuwe materiaal; `build_material_swap_zip` verpakt swapped NIF + materiaal + (optioneel) textures op Data-layout; `bundle_material_assets` kopieert losse assets. Unittests voor binary/JSON-parsing, root-scan, normalisatie, mesh-pad en fallback-swatch.
- CLI: `modsmith --json studio materials scan|inspect|apply` met `--root` (herhaalbaar; default FO4-modstore + game Data), `--filter`, `--nif`, `--replace "<selector>=<spec>"` (ook zonder selector = alle shapes), `--out` (+`--yes`), `--mesh-path`, `--install-mod`/`--profile`/`--category`, `--ba2`, `--no-bundle-textures`, `--game-path`, `--dry-run`. Live getest: inspect van CBBE FemaleBody/1stPersonFemaleBody (`template/SkinTemplate_Wet.bgsm` + 3 textures); droog en echt swap van CBBE FemaleBody naar `Adonis.BGSM` (NIF-inspect toont nieuwe materiaalverwijzing); isolated-store install `Body Adonis Swap` met materiaal + 2 textures, 3 ontbrekende textures gerapporteerd. `--json` audit/help output behouden.
- GUI: modale **Material Swap**-dialoog via Studio `File → Material Swap... (Ctrl+M)`, Mods-toolbar `Materials...` (na selectie van een mod) en `--open-materials` (+ `--material-root`). Doel: huidige Studio-outfit (mesh-pad uit OSP) of hoofd-NIF van geselecteerde mod; links slots met swatch/huidig materiaal/vervanging, rechts doorzoekbare materiaalbibliotheek met live filter en swatches. Klik op materiaal = assign + live preview (diffuse/normal/specular via resolver; `rebuild_preview_textures` herbouwt GPU-bindgroepen); `Tab`/pijlen/Enter/Space/Esc, toggle `[x] Install & enable in profile`, `APPLY & INSTALL` bouwt zip + store-mod (categorie van bron of `OUTFITS & APPEARANCE`) en enabelt optioneel in FO4-profiel; annuleren/na succes herstelt de oorspronkelijke preview. Dialoog layout/getekst klemt op 640×480..1280×800; smoke met demo-outfit + 384-materialen-scan en screenshot gecontroleerd; layout-unittest. Help/docs bijgewerkt.
- Nog niet: dynamische `MSWP`/`OMOD`-skinrecords voor in-game Workbench-swaps; automatisch meenemen van aparte `_1st.nif`-varianten bij mods; live preview van BC7-textures. Backlog-item is hiermee voor de statische beginnersflow afgerond.

### Fase 4 — resultaten (deel 81: Material Swap naar eigen Materials-tab + matte Studio-preview)
- Material Swap is uit de modale Studio-dialoog gehaald en verhuisd naar een eigen topbar-werkblad **Materials** (`Mods | Studio | Materials`). `File → Material Swap... (Ctrl+M)` en Mods-toolbar `Materials...` schakelen naar de tab; `--start-workspace materials` en `--open-materials` starten er direct. De tab rendert dezelfde slots/materialenbibliotheek full-window zonder overlay; slotrijen tonen nu originele swatch `>` vervangings-swatch; `APPLY & INSTALL` blijft in de tab met groene succesmelding en wist de toewijzingen; `CLEAR`/`Esc` wissen toewijzingen. De live 3D-preview/het herschrijven van Studio-texturen is verwijderd, zodat de swap-tab de Studio-mannequin/outfit nooit meer beïnvloedt; `material_dialog` is alleen nog workspace-state. Topbar-tabs/klikken, muis/wiel, toetsen (incl. Ctrl+1/2/3, Ctrl+M, Ctrl+Q), `--start-workspace materials`, tooltip-guard, help en layout-unittest bijgewerkt.
- Studio-preview glans gefixt: de mesh-shader gebruikte de FO4 smooth-spec-map via `max(r,g,b)` met sterke highlight (0.35) en volle normal-map, waardoor CBBE-huid en kleding als nat plastic glommen. Nu wordt de normal map verzwakt (0.6×) toegepast en geeft de specular map alleen een zeer subtiele sheen via het roodkanaal (clamp 0.35, power 64, factor 0.10); CBBE Body + Ess-mannequin screenshot gecontroleerd: matte huid zonder glans. Docs/PLAN bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 82: live 3D-preview in de Materials-tab)
- De Materials-tab heeft nu een eigen **live 3D-preview** linksboven: bij een Studio-doel worden de huidige (gemorpte/bewerkte) outfit-shapes + zichtbare paspop getoond, bij een Mods-doel de shapes uit het hoofd-NIF (statisch geladen via `NifFile::shape_mesh`). De preview heeft eigen vertex/index-buffers en eigen texture-bindgroepen (`preview_*` in `WindowState`), gebruikt voor originelen de bestaande Studio-textures (`Base`) of bij Mods-doelen geladen NIF-textures (`Extra`), en laadt bij het toewijzen van een materiaal het BGSM/BGEM (diffuse/normal/specular) als extra previewtexture; een revision-teller uploadt alleen bij wijziging. De mesh-pass rendert via een viewport-remap + scissor in het preview-rect; de UI laat daar een gat (achtergrond rondom, rand eromheen) zodat het 3D-beeld zichtbaar blijft. Bij Studio-wissel blijft de eigenlijke Studio-preview/textures onaangeroerd; `rebuild_gpu` reset de preview-bindgroepen. Layout: preview linksboven, slots eronder, bibliotheek rechts; live 3D-preview + dual swatches, korte labels, footer-samenvatting; `ensure_material_dialog_swatches` berekent ook swatches van gekozen vervangingen. Headless + visueel gecontroleerd met Demo Armor (preview zichtbaar) en CBBE Automatron Mechanist + CBBE Body/Ess-mannequin (outfit+body in preview, matte shading). Docs/help/PLAN/test bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 83: FO4-collectieregels + material-swap sibling-NIF's)
- **Collecties – modRules**: nieuwe `collections::apply_collection_mod_rules` past `before`/`after`-regels toe op `profile.mods` via stabiele topologische sortering (alleen binnen dezelfde categorie; cross-category regels geven een duidelijke warning omdat de vaste categorievolgorde wint), detecteert cycli, en rapporteert `conflicts` als waarschuwing wanneer beide mods aanwezig zijn (zelfde-mod versie-constraints zoals F4SE `<0.7.9 || >0.7.9` veroorzaken geen valse zelfconflict meer). References matchen op `fileMD5`, `logicalFilename`, `fileExpression`, naam of `idHint`; niet-geïnstalleerde doelen en niet-ondersteunde types worden in `mod_rule_warnings` gemeld. `CollectionInstallReport` heeft `mod_rules_applied`/`mod_rule_conflicts`/`mod_rule_warnings`; nieuwe CLI `collections rules --profile P [--dry-run]` hertoepast opgeslagen regels. Live dry-run op `fallout4` (is2qjo): 1 duidelijke warning (NAC X niet aanwezig), geen valse conflict; unittests voor topsort/cycliciteit/referentiematching en echte profiel-reorder.
- **Collecties – pluginRules**: `plugins sync` parseert nu `pluginRules` (`plugins[].after/req/requires`, `group`, `groups[].after` transitief; string- en `{name}`-referenties) en herordent managed plugins met een stabiele topsort; `inc`/`incompatible`, condities en cycli worden warnings zonder sync-falen; `collectionConfig.excludePluginRules` wordt gerespecteerd. `PluginsSyncReport` uitgebreid met `plugin_rules_applied`/`plugin_rule_warnings`; CLI-human toont ze; live `plugins sync --dry-run` op `fallout4` blijft 66 managed plugins/0 warnings (huidige collectie heeft lege pluginRules), unittests voor after/groups/cycle/incompatible.
- **Material swap – sibling-NIF's**: core `materials::find_material_sibling_nifs` scant dezelfde map als het hoofd-NIF en selecteert NIF's die dezelfde te vervangen materialen gebruiken (bijv. `_1st.nif`, `1stPersonFemaleBody.nif`). `build_material_swap_zip_multi` verwerkt meerdere targets in één mod-zip en `MaterialSwapBuildReport` bevat nu `mesh_paths` + `swaps` (backwards-compatible `mesh_path`/`swap` voor de hoofd-NIF). GUI neemt siblings automatisch mee (header toont `+ N sibling NIF(s)`), CLI heeft `--include-siblings`; live getest op `FemaleBody.nif` + `FemaleBody_1st.nif`: één mod met beide geswapte NIF's en 2 swap-reports in JSON.
- Docs (MANUAL 7j/7m + commando-overzicht) en GUI-collectiemelding/statusregel bijgewerkt. Tests/clippy groen.

### Fase 4 — resultaten (deel 84: collectie-warnings isoleren per mod + visuele warnings)
- Regelengine aangepast aan Roy's voorkeur: warnings blokkeren de rest van de regels/loadorder niet meer. `apply_collection_mod_rules` houdt per mod bij welke mods een warning gaven (ontbrekende tegenpartij, cross-category, conflict, cyclus) en negeert alleen de `before`/`after`-regels die zo'n mod betreffen; overige regels worden via stabiele topsort toegepast. Cycli worden partieel opgelost: alleen regels van mods in de cyclus vervallen (duidelijke warning), de rest wordt gesorteerd; lukt dat onverwacht niet, dan blijft de volgorde staan met warning. `apply_plugin_rules` doet hetzelfde per plugin: geconditioneerde regels worden nu overgeslagen (niet meer onvoorwaardelijk toegepast), `inc`/`incompatible` en cycli markeren/isoleren alleen de betrokken plugins, en overige edges worden wel toegepast. Tests bijgewerkt voor partieel toepassen van geldige regels naast een cross-category warning en voor cycle-isolatie.
- Warnings persistent + visueel: `CollectionState` heeft `mod_rule_warnings`/`mod_rule_conflicts`/`plugin_rule_warnings` (default leeg voor oude states); `apply_collection_mod_rules` en `plugins sync` slaan ze op via `save_collection_state`. Collections-dialoog heeft een dynamisch oranje warning-paneel met header `! COLLECTION WARNINGS (N)` en de eerste regels (layout schuift downloads-lijst omlaag, max 3 regels); de Mods-toolbar-knop `Collections` kleurt oranje met `[!]`/`[!N]` zolang warnings bestaan. CLI-human toont collectie- en plugin-rule warnings al; JSON-reportvelden blijven gevuld. Docs/PLAN bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 85: modRules boven categorie + onbekende categorieën naar UNCATEGORIZED)
- Categorie-warnings zijn verwijderd: categorie is puur administratief. `before`/`after`-regels tussen verschillende categorieën worden nu altijd als harde laadvolgorde-constraint toegepast; opgeloste edges worden bewaard in `CollectionState.mod_order_edges` (`ModOrderEdge`). Nieuwe `loadorder::sort_mod_ids_with_edges`: edges eerst (harde constraints, ook cross-category), daarna categorie-rank voor vrije mods, daarna bestaande volgorde; cyclische edges worden lokaal genegeerd met behoud van de rest. Gebruikt in `deploy`, `plugins sync` (basisvolgorde van mods/plugins), `profiles order`, GUI-mods-lijst/verplaatsingen en `collections rules`. Live dry-run blijft werken; unittests voor cross-category edge, prioriteit category/rest, cycle-fallback en state-edges.
- Onbekende Nexus/collection-categorieën worden expliciet op `UNCATEGORIZED` gezet in `Store::set_nexus_category`/backfill (was `None`); `category_rank`/`category_label` behandelen dat als UNCATEGORIZED. Echte warnings (ontbrekende tegenpartij, conflict, cyclus) isoleren nog steeds alleen de betrokken mods/plugins en passen de rest toe; visuele warning-panelen/toolbar-badge blijven. Docs/PLAN bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 86: eigen Fallout 4-locatie — GUI/CLI/config + Wine-prefix-gebruikers)
- Core `config::GamePaths` (`fo4_game_path`, `fo4_prefix_path`, `fo4_launch_command`) in `<config>/game_paths.json` met `load_game_paths`/`save_game_paths`; `games::detect_fo4` volgt nu CLI-override > `MODSMITH_FO4_PATH` > config > Steam, en gebruikt voor de prefix `--prefix-path` (call sites) / `MODSMITH_FO4_PREFIX` > config > Steam-`compatdata/377160/pfx`. Nieuwe `games::fo4_local_appdata_dir`/`fo4_documents_dir` detecteren bestaande Wine-gebruikers onder `drive_c/users/*` (incl. custom usernames naast `steamuser`) met fallback `steamuser`; `plugins::sync_plugins` en `collections` INI-tweaks gebruiken deze helpers i.p.v. hardcoded `steamuser`.
- CLI: nieuw `modsmith config show` en `modsmith --json config set --fo4-game-path/--fo4-prefix-path/--fo4-launch-command` (+ `--clear-fo4-*`), valideert mappen en canonicaliseert; bestaande `--game-path`/`--prefix-path` en env-overrides blijven werken.
- GUI: `Settings` heeft drie nieuwe rijen (Fallout 4 install path, Proton/Wine prefix, launch command) met pad-/commandprompt (`PromptAction::SetFo4*`), toont paden afgekapt vanaf de staart, slaat op in `game_paths.json`; lege Enter wist naar auto. De Play-knop gebruikt, wanneer ingesteld, de custom launch command via `sh -c` in plaats van Steam; deploy/sync/collections gebruiken de config automatisch via `detect_fo4`.
- Tests: unittests voor Wine-user-dir-resolutie (custom username + fallback); `games`/core/CLI-build groen. Docs: uitgebreide MANUAL-sectie 7n (GOG/custom/Proton-uitleg, GUI-stappen, CLI-voorbeelden, voorrang, verificatie) + Settings/commando-overzicht/PLAN bijgewerkt.

### Fase 4 — resultaten (deel 87: Data-folder-keuze voor rommelige mod-archieven)
- Core: `ModRecord.data_root` (default) + `store::ArchiveDataRoot`/`ArchiveLayoutReport`; `store::inspect_archive_layout` extraheert naar temp en scoort kandidaat-roots op data-indicatoren (datafolders, FOMOD, root-plugins/BA2/INI, mixed Data+game-root). Pure wrappers rond alleen `Data/` worden niet als losse kandidaat getoond; `needs_choice` is waar bij onafhankelijke kandidaten (bijv. `Variant A/Data` vs `Variant B/Data`). `add_archive_with_data_root` valideert `--data-root` (traversal/absoluut geweigerd), gebruikt de gekozen map als startpunt met dezelfde normalisatie/FOMOD/mixed-root-logica en slaat `data_root` op. Automatische import kiest bij ontbrekende root-indicatoren de best scorende kandidaat; bestaande wrapper/Data/FOMOD-archieven blijven werken. Unit-test voor variantarchief + handmatige root + traversal.
- CLI: `mods roots <archief>` (JSON + human met `[recommended]`, files/score/indicators) en `mods add --data-root <map>`.
- GUI: `ArchiveLayoutDialog` **Select Data folder in archive** met kandidatenlijst (recommended, pad, files, indicatoren, fomod/mixed), Up/Down/klik/Enter/Install/Esc; wordt automatisch geopend door `Add Mod`/download-import bij `needs_choice`, en via `--open-archive <archief>` voor screenshots/agents. Modale key/mouse/wheel-afhandeling en rendering visueel gecontroleerd op `variants.zip` (2 kandidaten, recommendation zichtbaar).
- Docs: MANUAL-sectie 7o (automatische heuristiek, GUI-dialoog, CLI, voorbeelden, beveiliging) + commando-overzicht/help; PLAN bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 88: Convert to Body voor CBBE Physics/3BBB)
- Nieuwe Studio-coremodule `modsmith_studio::convert`: `ConversionPlan`/`ConvertedSlider`/`TargetDefault`, `plan_conversion` (aliassen `Source=Target` → exact hoofdletterongevoelig → conservatieve genormaliseerde unieke match; invert-omzetting `100-v` bij verschillende invert-vlag; GenWeights big/small; warnings voor bron-sliders met niet-default waarde zonder doel, doel-defaults, ongeldige/dubbele aliases, lage overlap, GenWeights-mismatch en Fusion Girl/Atomic Girl-waarschuwing; lege overlap = fout). `write_converted_nif` (losse NIF + `_0`-sibling + `.tri`) en `write_converted_data_files` (Data-layout volgens doel-set `OutputPath`/`OutputFile`, `.tri`, GenWeights-varianten); 4 unittests voor exact/invert, aliases/normalized/defaults, unsupported target/lege overlap, aliasparser.
- CLI `studio convert`: body-mode met `--dir/--set/--preset/--preset-file/--value`, `--target-dir`, `--target-set`, `--map`, `--out`, `--install-mod`/`--profile`/`--asset-dir`/`--asset-ba2`, `--dry-run`; outfit-mode (`--mode outfit`) hergebruikt conform-logica met `--out-dir` of `--in-place` en `--dry-run`; `studio conform` arm hergebruikt nu dezelfde `run_conform_project`-helper. Live geverifieerd op CBBE Body + Ess → CBBE Body Physics: 84/84 gemapt, 0 warnings; NIF+TRI geschreven; isolated-store install `CBBE Physics Converted` met FemaleBody.nif/.tri + 3 textures en enabled in profiel; outfit dry-run op Milk Apron → CBBE Body Physics: 84 OSD-records.
- GUI: `ConvertDialog` via Studio `File → Convert to Body... (Ctrl+Shift+C)` en `--open-convert`; bron = huidige sliders of mannequin-body; live preview van mapping-samenvatting + warnings; velden target dir (leeg = project+mannequin; Enter/F5 herlaadt sets), target body set (←/→ fietst door 370 CBBE-sets; physics/3BBB bovenaan), actie `Build target body` / `Conform current outfit`, modnaam (default `<target> Converted`; leeg = NIF-only), output NIF, profiel, textures bundelen; body-mode installeert asset-only mod of schrijft NIF; conform-mode hergebruikt `apply_conform_to_body` (bestaande Conform-knop refactored) en herlaadt het project. Modale key/mouse/wheel-guards, helpregels en visuele screenshot-check (CBBE Body/Ess → CBBE Body Physics, 84/84, 0 warnings) uitgevoerd. Fusion Girl/Atomic Girl blijven expliciet buiten scope met waarschuwing.
- Docs: MANUAL-sectie 7p (werking, mappingregels, GUI-velden, CLI-voorbeelden, outfit-conform, eerlijke beperkingen) + commando-overzicht/help; PLAN bijgewerkt; tests/clippy groen. 3BBB/TWB niet lokaal geïnstalleerd: generieke mapping/aliases getest, niet in-game geverifieerd.

### Fase 4 — resultaten (deel 89: Material Swap afgemaakt — BC7-preview + dynamische Workbench skin)
- **BC7 DDS-preview**: `dds::decode_dds` ondersteunt nu DX10 DXGI 98/99 (`BC7_UNORM`/`BC7_UNORM_SRGB`) via een volledige BC7-decoder (modi 0–7, 64 2-subset/3-subset-partitietabellen, p-bits, rotatie, index-selectie, shared/unique P-bits, 2/3/4-bit indexen); werkt automatisch voor Studio-preview, Materials-tab preview en swatches. Unittest met synthetische mode-6 DX10-block + optionele echte BC7-DDS-smoke; tijdens ontwikkeling geverifieerd tegen bcdec-referentie op 5000 random blocks (0 mismatches). `materials::fallback_swatch` alleen nog voor ontbrekende/onbekende formaten.
- **Dynamische Workbench skin (MSWP/OMOD)**: `plugin::WorkbenchSkinSpec`/`MaterialSwapSubstitution`/`WorkbenchSkinReport`; `write_clothing_plugin` schrijft optioneel `MSWP` (BNAM/SNAM-paren zonder Materials-prefix), attach-point (`TNAM=2`) + mod-association (`TNAM=5`) `KYWD`, armor-`OMOD` (`FormType ARMO`, `DATA` 52 bytes met FormID,Int/ADD/property 13 MaterialSwaps → MSWP, `MNAM` = mod-assoc keyword, Value2 unused) en `COBJ` voor de OMOD (leeg = gratis, of componenten); `ARMO` krijgt `ma` in `KWDA`, `ap` in `APPR` en `FID`-allocatie 0x01000800–0x01000808. `materials::build_material_swap_workbench_zip` leidt MSWP-substituties af uit de originele NIF-shapes/assignments, maakt een nieuw craftbaar ARMO/ARMA/COBJ-item dat naar de originele NIF verwijst (NIF wordt niet gekopieerd/gewijzigd), bundelt materialen + textures + plugin in de Data-zip. Unittests voor pluginstructuren/bytes en ongeldige substituties.
- **CLI**: `studio materials apply --workbench` met `--workbench-item/--workbench-skin/--workbench-label/--workbench-plugin/--workbench-component` (vereist `--install-mod`, niet met `--out`); JSON bevat `workbench`, `mod_build.plugin.workbench_skin` en substituties. Live dry-run + isolated-store install getest op CBBE FemaleBody + Adonis.BGSM: plugin `ModSmith_Adonis_Workbench_Body.esl` met ARMO 1/ARMA 1/COBJ 2/KYWD 3/MSWP 1/OMOD 1, 2 textures gebundeld, enabled in profiel; plugin-recordbytes gecontroleerd tegen vanilla/`[JO] Milk Apron`-conventies.
- **GUI**: Materials-tab heeft tweede toggle `Workbench skin` naast profiel-toggle (focus/key/muis/Tab/Space/klik; layout-test); mode schakelt dynamische build; succesmelding toont plugin, item, skin, slot en in-game stappen. Helpregels/docs bijgewerkt.
- **Docs**: MANUAL 7m uitgebreid (twee modi, plugininhoud, in-game stappen, CLI-flags, eerlijke beperkingen: nieuw craftbaar item i.p.v. override, geen first-person in dynamisch item, niet in-game getest), 7e BC7-tekst bijgewerkt en commando-overzicht; PLAN bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 90: geavanceerde collecties — file-based load orders + CP2077 modlist.txt)
- **Collectie-model**: `CollectionManifest.load_order` is nu flexibel (`serde_json::Value`, array of keyed object) en `resolve_collection_load_orders` zet `loadOrder`/`fbLoadOrders` om naar `CollectionLoadOrderEntry`/`CollectionFileLoadOrder` in `CollectionState.file_load_orders`; `load_order_warnings` en `collection_tools` worden bewaard. `cyberpunk2077-archive` en legacy CP2077-`loadOrder` zijn ondersteund; `cyberpunk2077-redmod`/overige non-empty orders en `tools` geven duidelijke warnings zonder install te breken; lege orders (zoals lege `cyberpunk2077-redmod`) geven geen ruis. Echte CP2077-manifesten (`qcikzt` r31) gecontroleerd.
- **Deploy**: `DeployManifest.generated_files` + `OperationReport.generated_files`/`load_order_warnings`; bij CP2077 schrijft deploy `archive/pc/mod/modlist.txt` (enabled entries die gedeployed zijn eerst in collectievolgorde, overige profielarchieven ASCII erachter; mod-eigen modlist wordt niet overschreven; bestaande modlist wordt geback-upt en bij purge hersteld; dry-run toont actie). Herhaalde deploy is `unchanged`; purge ruimt gegenereerde bestanden op/herstelt backup; verwijderen van order herstelt backup/ruimt op. Unittests voor resolve/warnings/keyed loadOrder en deploy/dry-run/idempotent/purge/restore.
- **CLI/GUI**: `collections install` JSON bevat `file_load_orders`/`load_order_warnings`/`collection_tools` en human toont ze; GUI-melding toont file load orders/warnings, Collections-warningpaneel bevat `load_order_warnings`, geïnstalleerde-collectieregel toont aantal file load orders. Docs/PLAN bijgewerkt; tests/clippy groen.

### Fase 4 — resultaten (deel 91: zelfstandig ModSmith-profielarchief — export/import voor Steam Deck)
- **Core `portability`**: `export_profile` schrijft atomisch een `.zip` met `modsmith-profile.json` (schema/kind, profiel incl. exacte modvolgorde/categorieën, volledige `ModRecord`-metadata en optionele `CollectionState` met regels/load orders/INI-tweaks) + `mods/<id>/root/...` van alle ingeschakelde mods (incl. mixed-layout `source_path`); bestaand uitvoerpad vereist `overwrite`; ontbrekende mod/bestand is een fout; `.part` wordt bij fout opgeruimd. `import_profile` valideert vooraf schema/kind, veilige paden (geen traversal/symlinks), volledigheid en SHA-256/size van alle bestanden in een temp-map; hergebruikt identieke mods, weigert conflicten zonder `overwrite` (`Error::Conflict`), kan hernoemen (`--name`, collectiestate volgt), herstelt profiel + collectiestate en past FO4-collectie-INI-tweaks opnieuw toe op de doelmachine (prefix override/detectie; `--skip-ini-tweaks`). Rapporten `ExportProfileReport`/`ImportProfileReport`.
- **CLI**: `modsmith --json profiles export <profiel> --out <zip> [--yes]` en `profiles import <zip> [--name N] [--dry-run] [--yes] [--prefix-path P] [--skip-ini-tweaks]` met human samenvatting, warnings, conflict-exitcode en JSON-rapporten.
- **GUI**: Mods-toolbar uitgebreid met **Export...** en **Import...** (12 responsieve knoppen, warning-index Collections verschoven); prompt + bevestigingsdialoog voor overschrijven/conflicten (`ModsConfirm::ExportProfileOverwrite`/`ImportProfileOverwrite`), ververst profielen/mods/collectiestatus en selecteert geïmporteerd profiel; `--open-profile-export`/`--open-profile-import` voor tests. Helpregel bijgewerkt.
- **Tests/docs**: `crates/core/tests/portability_flow.rs` (roundtrip met mixed-layout mod, categorieën/volgorde, collectiestate incl. file load orders/tools/warnings, INI-tweak-toepassing; dry-run; export-overwrite; conflict/--yes; rename; foreign archive-validatie). MANUAL 7q + commando-overzicht; clippy/tests groen. Nog niet op fysieke Deck gedraaid; MO2/Vortex-import volgt.

### Fase 4 — resultaten (deel 92: import van complete MO2- en Vortex-profielen)
- **Store `plan_loose_mod_dir`**: plant losse modmappen (MO2 `mods/<naam>`, Vortex staging) met MO2 RootBuilder `root/`-merge, uitsluiting van `meta.ini`/`fomod/`/`__pycache__`, wrapper/`Data/`/mixed-layout-normalisatie en dezelfde root-heuristieken als archiefimport; levert fysieke en deploypaden per bestand.
- **Core `migration`**: `import_mo2_profile` en `import_vortex_profile` met `ManagerImportOptions` (game/naam/bronsprofiel, dry-run, overwrite, enabled-only, INI-toepassen, prefix, staging) en `ManagerImportReport` (aantallen, enabled/imported/reused/overwritten/missing/skipped, bytes, plugins, file load orders, warnings). Mods worden één keer naar temp gekopieerd en gehasht, krijgen een deterministische id (naam+inhoud), metadata/Nexus-info uit MO2 `meta.ini` of Vortex `attributes`; bestaande identieke mods worden hergebruikt, conflicten vereisen `--yes`.
  - **MO2**: `modlist.txt` (+/-; MO2 boven = hoogste prioriteit → omgekeerd naar ModSmith laag→hoog), `*Unmanaged`/CC/DLC en ontbrekende mappen met samenvattende warnings, `meta.ini`/`fomod` uitgesloten, disabled mods standaard ook geïmporteerd (store, niet enabled). FO4: `loadorder.txt` + `plugins.txt` (`*`) → synthetische collectiestate (`slug: mo2-import`) `manifest.plugins`; `fallout4*.ini` → `ini_tweaks` + toepassen. CP2077: archiefvolgorde afgeleid uit MO2-prioriteit (`cyberpunk2077-archive`, hoogste eerst) voor deploy `modlist.txt`. Echte MO2-dry-runs: FO4 258 mods/~43GB/21k files/323 plugins, CP2077 44 mods/557 files.
  - **Vortex**: JSON-state-export (bestand of map; `state.v2` DuckDB geeft duidelijke uitleg), profielkeuze op naam/id/Default/`--game`, staging uit `settings.mods.installPath` of `--staging`, mods uit `persistent.mods[gameId]` + enabled uit `profile.modState`, collectie-installer entries overgeslagen, Nexus-attributen, FO4 plugin-loadOrder uit top-level `loadOrder` (gesorteerd op `loadOrder`, enabled-vlaggen), CP2077 file load orders uit `persistent.loadOrder`/`loadOrders` of afgeleid uit modvolgorde, `enabledINITweaks` → `ini_tweaks`; warning voor niet-geïmporteerde Vortex mod-rules/ontbrekende pluginstate. Synthetische collectiestate (`slug: vortex-import`).
- **CLI**: `profiles import-mo2` en `profiles import-vortex` met human samenvatting + JSON; `manager_import_human` toont aantallen/warnings/plugins/file load orders/INI.
- **GUI**: bestaande **Import...**-prompt accepteert nu naast ModSmith-archief ook `mo2:<instance>::<profiel>` en `vortex:<state.json>::<profiel>`, met `ModsConfirm::ImportMo2Overwrite`/`ImportVortexOverwrite`, profielselectie en statusmelding; helpregel bijgewerkt.
- **Tests/docs**: `crates/core/tests/migration_flow.rs` (MO2 roundtrip incl. mixed/RootBuilder, disabled mod, plugins, INI tweaks, conflicts/enabled-only, CP2077 archive order; Vortex JSON CP2077 file load order/disabled/reuse/staging en FO4 plugins+INI tweaks). MANUAL 7q/7r + commando-overzicht; clippy/tests groen. Nog niet grootschalig op schone Deck getest.

### Fase 4 — resultaten (deel 93: MO2/Vortex Fallout-import met ModSmith-categorie-aliassen + dry-run rapport)
- **Aliaslijst**: `loadorder::CATEGORY_ALIASES`/`category_from_alias` met expliciete aliassen voor MO2-categorieën (`categories.dat`) en Nexus-categorieën (`nexuscatmap.dat`) naar de 12 ModSmith-categorieën (o.a. Home/Settlement, Crafting - Home/Settlement, Player Settlement → WORLD CHANGES; Body/Face/Hair, Clothing, Tattoos, Character Presets → OUTFITS & APPEARANCE; User Interface, Pip-Boy → UI / HUD; Audio/Radio/Voice → AUDIO; Weather/Lighting/Models/Textures/ENB/ReShade → VISUALS; Bug Fixes/Performance → PATCHES & FIXES; Patches → PATCHES; Utilities/Modders Resources → FRAMEWORKS; Weapons/Armour/Ammo/Equipment → WEAPONS & ARMOR; etc.); `category_from_nexus` gebruikt de aliaslijst eerst en valt anders terug op de bestaande trefwoordheuristiek.
- **MO2-import**: leest `categories.dat` (id→naam) en `nexuscatmap.dat` (id→naam) uit de MO2-instance en `category`/`nexusCategory` uit elke `meta.ini`. Per mod: Nexus-categorie eerst (naam betrouwbaarder dan de soms verschoven MO2-id's), dan MO2-categorie(ën), anders `UNCATEGORIZED`. `ModRecord.category` en `nexus_category` worden gezet (ook bij hergebruik van bestaande mods worden categorieën bijgewerkt). Vortex gebruikt `attributes.category` indien aanwezig.
- **Rapportage**: `ManagerImportReport` uitgebreid met `categories_assigned`/`categories_uncategorized`, `category_aliases` (`source` nexus/mo2/vortex/unmapped, `alias`, `target`, `mods`, `examples`) en `category_assignments` (per mod). CLI-human dry-run print de aliaslijst met aantallen en voorbeelden; GUI-status toont assigned/uncategorized. `--json` bevat de volledige lijst.
- **Dry-run op echte MO2 FO4-instance**: 258 mods, 193 toegewezen / 65 uncategorized (3× `Miscellaneous` unmapped + 62 zonder categorie-metadata); aliassen o.a. Nexus `Crafting - Home/Settlement` 32× → WORLD CHANGES, `Clothing` 22× → OUTFITS & APPEARANCE, `User Interface` 16× → UI / HUD, `Player Settlement` 15× → WORLD CHANGES, `Gameplay` 11× → GAMEPLAY. Tests voor aliasmapping en MO2-categorieën (Nexus-prioriteit + MO2-fallback); docs 7r bijgewerkt.

### Fase 4 — resultaten (deel 94: Material Swap afgerond — first-person in dynamisch item + bestaande ARMO-override)
- **First-person in dynamisch Workbench-item**: `WorkbenchSwapSpec` heeft `first_person_male/female`, `auto_first_person` (default aan) en `armor_override`; `materials::detect_first_person_sibling_models` scant NIF-siblings in dezelfde map die dezelfde originele materialen gebruiken en herkent `_1st.nif`/`1stPerson...`/`F...1st...` (female-classificatie voor `female`, `_f.nif`, `F...1st`, `...1stPersonF`); `build_material_swap_workbench_zip` zet ze in `ARMA` `MOD4`/`MOD5` en rapporteert `first_person_male/female`. CLI: `--workbench-first-person`, `--workbench-first-person-female`, `--no-auto-first-person`; GUI gebruikt automatische detectie. Live dry-run op CBBE `FemaleBody.nif` vond automatisch `1stPersonFemaleBody.nif`.
- **Bestaande ARMO-override**: `plugin::ArmorOverrideSpec`/`ArmorOverrideReport`, `read_armor_source` leest bronplugin (TES4 masters/flags), zoekt `ARMO` op FormID, editor-ID of unieke ARMO, en `patch_armor_override_fields` kopieert alle bestaande velden en voegt eigen `ma` toe aan `KWDA`/werkt `KSIZ` bij en eigen `ap` aan `APPR`; `write_clothing_plugin` schrijft in override-modus geen nieuw `ARMO`/`ARMA`/item-recept, neemt de masters van de bronplugin + de bronplugin zelf over (eigen FormID-basis `own_index<<24 | 0x800`) en hergebruikt de MSWP/OMOD/KYWD/COBJ-OMOD-generatie; bronplugin-master warning bij reguliere ESP. CLI: `--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]` met zoeken in pad, FO4 Data en store; GUI: `E` in Materials-tab opent prompt, leeg wist override, samenvatting/melding tonen bestaande ARMO. Unittest voor override-record/KSIZ/KWDA/APPR/OMOD op gegenereerde bronplugin; live dry-run op `ModSmith_Clean_Outfit.esl` (ARMO `0x01000802`, 17 velden behouden, masters `Fallout4.esm` + bron-ESL, alleen ARMO 1/COBJ 1/KYWD 2/MSWP 1/OMOD 1).
- **Docs/rapportage**: MANUAL 7m bijgewerkt (twee Workbench-modi, first-person, override, CLI-flags, GUI `E`, beperkingen); CLI/GUI-meldingen tonen first-person en override. Tests/clippy groen; nog niet in-game getest.

### Fase 4 — resultaten (deel 95: Studio/Materials-tabs verbergen voor niet-Fallout-profielen)
- GUI: `studio_available_for_profile_game`/`studio_tools_available`/`enforce_workspace_for_profile`: bij geselecteerd Cyberpunk 2077- of Starfield-profiel worden de topbar-tabs **Studio** en **Materials** niet getekend en blijft alleen **Mods** zichtbaar. `refresh_mods`, `ensure_profiles_loaded`, startup en `render` forceren terug naar Mods als een verborgen werkblad actief was (inclusief sluiten material-dialog en melding welke game geselecteerd is). `Tab`, `Ctrl+2`, `Ctrl+M`, topbar-klikken en Studio/Materials File-menu-acties zijn geblokkeerd voor niet-FO4-profielen; Settings/Controls/Quit blijven via het File-menu bereikbaar. Mods-hint toont dan alleen `F5: refresh`. Unit-test voor de beschikbaarheidsregel; docs/PLAN bijgewerkt; clippy/tests groen.

### Fase 4 — resultaten (deel 96: CP2077 afgerond — collection n0nymh, REDmod-volgorde en CP2077 INI-tweaks)
- **Collectie `n0nymh` (CET+Essentials r49)**: live geïnstalleerd in profiel `cyberpunk2077`: 11/11 mods (Codeware, Virtual Atelier, RED4ext, TweakXL, Equipment-EX, ArchiveXL, BrowserExtensionFramework, mod_settings, redscript, Cyber Engine Tweaks 1.37.1, No Intro Videos), 41,6 MB downloads, 138 bestanden, 0 fouten; live gedeployd naar de CP2077-install (138 hardlinks, 0 conflicten/backups). CP2077-categorieën zijn de Nexus-labels zelf (`Modders Resources`, `User Interface`, `Characters`, `Appearance`).
- **REDmod-volgorde**: `CollectionLoadOrderEntry.redmod_path` parseert `data.redmodInfo.relativePath` uit fbLoadOrders; `resolve_collection_load_orders` accepteert nu `cyberpunk2077-redmod` zonder warning; `deploy::cp2077_redmod_plan` schrijft `V2077/modlist.txt` (CRLF, gedeployde `mods/<folder>`-mappen, collectievolgorde eerste-wint, overige ASCII, disabled/ontbrekend gewaarschuwd, backup/restore via generated-files, mod-eigen bestand niet overschreven). Unittest `cp2077_collection_redmod_order_writes_v2077_modlist_and_restores_on_purge`.
- **CP2077 INI-tweaks**: `ini::apply_cp2077_tweaks`/`resolve_cp2077_config_target` (platform/pc → base → r6/config → bin/x64 → veilige relatieve paden; `.modsmith.bak`; ontbrekende doelen als warnings); `CollectionInstallReport.ini_tweak_warnings`; toegepast in collectie-installatie, portable profielimport en MO2/Vortex-import. Unittest `cp2077_tweaks_target_platform_config_and_report_missing`.
- Docs/PLAN bijgewerkt; tests/clippy groen. Nog open: Starfield en REDmod-compilatie via `redMod.exe deploy` (volgordebestand wordt geschreven; lokale game heeft geen REDmod-tool).

### Fase 4 — resultaten (deel 97: CP2077 hanteert Nexus-categorieën)
- `Store::set_nexus_category` en `backfill_nexus_categories` (marker `mod_categories_v3`) zetten voor `cp2077` `category` en `nexus_category` direct op het Nexus-label (bijv. `User Interface`, `Characters`, `Appearance`) i.p.v. de Fallout-mapping; FO4 blijft mappen zoals voorheen. `loadorder::category_label_for_game`/`category_rank_for_game`: CP toont Nexus-labels verbatim en geeft rank 0, zodat CP-profielvolgorde niet door labels wordt herordend; deploy, `profiles order`, GUI-lijst/grouping/drag/contextmenu en MO2/Vortex-import (CP: Nexus/MO2-label ruw overnemen) gebruiken de game-bewuste helpers. Unittests voor `set_nexus_category` (CP vs FO4) en CP-label/rank; docs/PLAN bijgewerkt.

### Fase 4 — resultaten (deel 98: REDmod daadwerkelijk deployen via Proton)
- `deploy::run_cp2077_redmod_deploy`: detecteert `tools/redmod/bin/redMod.exe` + `metadata.json` en draait via Proton (`STEAM_COMPAT_DATA_PATH=<compatdata/1091500>`, `STEAM_COMPAT_CLIENT_INSTALL_PATH`, automatische Proton-scriptdetectie via `games::steam_libraries` of `MODSMITH_PROTON`) `run redMod.exe deploy -reportProgress -root ... -rttiSchemaPath=... -modlist=V2077/modlist.txt`; `RedmodDeployReport` (`attempted`,`success`,`tool_installed`,`runner`,`exit_code`,`modlist`,`output`,`warnings`) in `OperationReport.redmod_deploy`. `cp2077_redmod_plan` schrijft nu `V2077/modlist.txt` zodra REDmods gedeployed zijn (collectievolgorde of ASCII-default). Deploy roept REDmod automatisch aan na het schrijven als er REDmod-mappen in het profiel zitten; GUI-Deploy toont resultaat, GUI-Play stopt bij REDmod-fout; ontbrekende tool/Proton = duidelijke warning en verder geen blokkade.
- Tests: fake-Proton unittests voor succes/failure/missing tool in `deploy_flow`; bestaande REDmod-order test blijft groen; clippy/tests groen. Echte `redMod.exe`-deploy is nog niet met een echte REDmod uitgevoerd (n0nymh bevat geen REDmods; Proton-run zelf werkte zonder args).

### Fase 4 — resultaten (deel 99: CP2077 afgerond — modded launch, headless play en REDmod-cache)
- **Core `launch`**: `LaunchPlan`/`PlayOptions`/`PlayReport`, `build_launch_plan`, `resolve_game_root`, `redmod_tooling_installed` en `launch::play` combineren deploy + Fallout 4 plugin-sync + launch. CP2077 krijgt `-modded` zodra `REDprelauncher.exe` + `tools/redmod/bin/redMod.exe` aanwezig zijn of REDmods gedeployed zijn: `steam -applaunch 1091500 -modded`, fallback `steam://run/1091500//-modded`; FO4 honours de custom launch command. GUI-Play gebruikt `launch::play` en meldt deployed/synced/launched incl. modded/REDmod-status.
- **Headless CLI**: `modsmith --json play --profile <profiel> [--game-path <map>] [--prefix-path <prefix>] [--dry-run]` (dry-run schrijft/start niets en toont deploy-, plugin- en launchplan). Live dry-run op `cyberpunk2077`: 138 bestanden unchanged, launch `steam -applaunch 1091500 -modded`.
- **REDmod-hardening**: Windows `Z:\`-paden voor `redMod.exe`; leest `tools/redmod/bin/REDmodLog.txt` in `report.output` en markeert `[REDMod][Error]`/failed/ongeldige root als fout ook bij exitcode 0; pure herordening van dezelfde REDmods wist `r6/cache/modded` vóór deploy (`generated_files` actie `reset`); purge verwijdert `r6/cache/modded` (`remove`/`would_remove`). Fake-Proton unittests uitgebreid; reorder/purge-cache integratietest toegevoegd.
- **Echte REDmod-probe**: tijdelijke REDmod (`mods/ModSmithProbe`) via geïsoleerde store op de live CP2077-install gedeployed: Proton `redMod.exe deploy` logde `Found mod`, stages 2/3/9/10 en `Commandlet deploy has succeeded`, schreef `r6/cache/modded/mods.json`; purge verwijderde modbestanden, `V2077/modlist.txt` en de cache. Probe opgeruimd; live `n0nymh`-profiel blijft 11 mods/138 bestanden (bevat geen REDmods). In-game start van `n0nymh` is niet door de agent uitgevoerd.

### Fase 4 — resultaten (deel 100: collection tools — parser, lijst en expliciete runner)
- **Model/parser**: `CollectionTool` normaliseert manifest-`tools` (`name`/`exe`, `args`, `cwd`, `env`, `shell`, `detach`, `onStart`; string-/numeric args en env worden ondersteund). Ongeldige, dubbele of exe-loze entries worden overgeslagen met duidelijke warnings; `resolve_collection_load_orders` levert alleen nog echte tool-probleemwarnings (geldige tools geven geen warning meer) en `CollectionInstallReport.collection_tool_defs` bevat de definities. Ruwe manifest blijft in de collectiestate bewaard.
- **Core `collections::list_collection_tools` / `run_collection_tool`**: lost relatieve `exe`/`cwd` op tegen de game-root, detecteert runner (`native`/`shell`/`proton`), enumereert bestaan; start nooit automatisch. Native tools direct of via `sh -c` (`shell`), Windows `.exe`/`.com`/`.bat`/`.cmd` via Proton (`proton run ...`; batch via `cmd.exe /c` met Wine-pad, `STEAM_COMPAT_DATA_PATH` uit prefix of `compatdata/<appid>`, Proton via `MODSMITH_PROTON` of automatische detectie). `env` en `cwd` worden toegepast; wachten is default tenzij `detach: true` of `--detach`, `--wait` forceert; `dry_run` start niets en echte run vereist `yes`/`--yes`. `CollectionToolRunReport` bevat runner/pad/args/cwd/env/dry_run/launched/detached/pid/exit_code/success/display/output.
- **CLI**: `collections tools --profile P [--game-path]` en `collections run-tool --profile P "<naam>" [--game-path] [--prefix-path] [--dry-run] [--yes] [--wait|--detach]`; non-nul exit van de tool geeft CLI-exitcode 1 met tool-output in de foutmelding. GUI toont toolaantal en namen in de collectieregel/installatiemelding (uitvoeren via CLI).
- **Tests**: core unittests voor parser, native tool (dry-run/blokkeren zonder yes/uitvoeren met env+cwd), Windows `.exe` en `.bat` via fake Proton; CLI end-to-end test voor tools-lijst, dry-run, ontbrekende `--yes`, succesvolle run, ontbrekende exe en falende tool (exitcode 1). Docs/PLAN bijgewerkt; clippy/tests groen.

### Open fase-0-punten
- Release-build tegen oude glibc / CI-workflow.

### Backlog — geplande features
- **Material swap**: statische NIF-swap (incl. automatische same-folder sibling-NIF's), Materials-tab met live 3D-preview, BC7-preview, dynamische Workbench skin (`MSWP`/`OMOD`/keywords/recipe) met nieuw craftbaar item + automatisch/expliciet first-person model en bestaande ARMO-override zijn afgerond; nog open: in-game verificatie van de dynamische plugin (nieuw en override) en de bestaande-ARMO-override op echte mod-outfits.
- **Collecties**: `modRules`, `pluginRules`, `loadOrder`/`fbLoadOrders` (CP2077 archive `modlist.txt` + REDmod `V2077/modlist.txt` + automatische `redMod.exe deploy` via Proton, cache-reset en purge), CP2077 INI-tweaks, collection-tools (parse/lijst/expliciete runner), Steam Deck-export/import en MO2-/Vortex-import zijn afgerond; nog open: Starfield (incl. INI-tweaks), GUI-knop voor tooluitvoering en in-game verificatie van de live collecties.

## 6. Risico's

- **Fase 4 is het grootst en minst voorspelbaar**, vooral weight painting, conforming en physics-preview (Bullet/HDT-SMP).
- **Nexus API**: app-registratie en één-klik downloads voor free accounts lopen via `nxm://`; Premium voor directe downloads. Beide stromen bouwen.
- **Collecties**: formaat is niet stabiel gedocumenteerd; testen tegen echte collecties.
- **FBX**: SDK niet vrij te bundelen; optioneel of vervallen.
- **SteamOS**: hoofdlettergevoeligheid, hardlinks over mountpoints, wisselende Proton-prefixpaden.
