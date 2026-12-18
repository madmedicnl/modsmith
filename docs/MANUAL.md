# ModSmith — handleiding (Fallout 4 workflow na installatie)

Deze handleiding beschrijft wat je doet ná de eerste installatie: mods toevoegen, keuzes maken, deployen, plugins synchroniseren en de game starten. Alles kan met de CLI; `--json` geeft machine-leesbare output voor agents.

## 1. Eenmalig: Steam-launchoptie voor Fallout 4

Fallout 4 moet via F4SE starten (en gebruikt de xSE PluginPreloader via `WinHTTP.dll`). Zet in Steam → Fallout 4 → Eigenschappen → Launchopties:

```
WINEDLLOVERRIDES="winhttp=n,b" bash -c 'args=("$@"); for i in "${!args[@]}"; do case "${args[$i]}" in *Fallout4Launcher.exe|*Fallout4.exe) args[$i]="${args[$i]%/*}/f4se_loader.exe";; esac; done; exec "${args[@]}"' -- %command%
```

- Het startvenster (`Fallout4Launcher.exe`) hoort te verdwijnen; F4SE start direct.
- Controle: `~/.local/share/Steam/steamapps/compatdata/377160/pfx/drive_c/users/steamuser/Documents/My Games/Fallout4/F4SE/f4se.log` moet bestaan en gevuld zijn.

## 2. Wat waar staat

| Pad | Inhoud |
|---|---|
| `~/.local/share/modsmith/store` | gedeelde mods (`mods/<id>/root`), downloads, profielen, deploy-manifests, collectiestate, backups, parked-dlls, duplicates |
| `~/.config/modsmith/nexus_api_key` | Nexus API-key (0600, nooit in git) |
| `~/.local/share/Steam/steamapps/common/Fallout 4/Data` | gedeployde data-bestanden (hardlinks naar de store) |
| `.../common/Fallout 4/` (game-root) | F4SE-loader, `f4se_*.dll`, `WinHTTP.dll`, `xSE PluginPreloader.xml`, e.d. |
| `compatdata/377160/pfx/.../Documents/My Games/Fallout4` | `Fallout4Custom.ini`, `Fallout4.ini`, saves, F4SE-logs |
| `compatdata/377160/pfx/.../AppData/Local/Fallout4` | `Plugins.txt`, `UserDownloadedContent.txt` |
| `/mnt/Reserve/modsmith-reinstall-...` | volledige back-up van vóór de schone herinstallatie |

## 3. Standaardworkflow na elke wijziging

1. **Status bekijken**
   ```sh
   modsmith --json status
   modsmith --json profiles order fallout4
   ```
2. **Mod toevoegen**
   - Lokaal archief: `modsmith --json mods add /pad/mod.zip --name "Naam"`
   - Nexus-link: `modsmith --json nxm handle "nxm://..." --profile fallout4`
   - Collectie: `modsmith --json collections install <slug> --profile <profiel> [--include-optional] [--dry-run]`
3. **FOMOD controleren**
   - Bij automatische installatie wordt nooit een mod overgeslagen: ongeldige/ontbrekende keuzes vallen terug op de default-optie en dat staat in `fomod.auto_selected` / `fomod.reason`, of in `fomod_defaulted` bij collecties.
   - Keuzes bekijken: `modsmith --json mods show <mod-id>`
   - Opnieuw kiezen (alleen nodig als de mod géén in-game settingsmenu heeft):
     ```sh
     modsmith --json mods configure <mod-id> --fomod-choices keuzes.json
     ```
     `keuzes.json` mag het Nexus-collectieformaat hebben (`{"options":[{"name":"Step","groups":[{"name":"Group","choices":[{"name":"Option","idx":0}]}]}]}`) of `{"Step/Group":["Option"]}`. Ongeldige opties vallen terug op default met melding.
4. **Categorie / laadvolgorde instellen** (laag → hoog, latere mod wint bestandsconflicten):
   `UNCATEGORIZED`, `FOUNDATION`, `PATCHES & FIXES`, `FRAMEWORKS`, `UI / HUD`, `AUDIO`, `VISUALS`, `GAMEPLAY`, `WEAPONS & ARMOR`, `OUTFITS & APPEARANCE`, `WORLD CHANGES`, `PATCHES`, `OVERWRITE`.
   ```sh
   modsmith --json mods categorize <mod-id> "OUTFITS & APPEARANCE"
   modsmith --json mods add-category "My Favorites"
   modsmith --json mods categories
   modsmith --json mods categorize <mod-id> "My Favorites"
   modsmith --json mods categorize <mod-id> --clear
   ```
   Binnen dezelfde categorie geldt de enable-volgorde (`profiles enable` voegt achteraan toe). Bij collecties gaan de expliciete pluginvolgorde en `enabled`-vlaggen van de collectie vóór.
5. **Aan/uit zetten**
   ```sh
   modsmith --json profiles enable fallout4 <mod-id>
   modsmith --json profiles disable fallout4 <mod-id>
   ```
   DLL's van een uitgezette mod worden direct uit de game-map verplaatst naar `<data>/parked-dlls/fallout4/<pad>.off` en blijven dus nooit actief.
6. **Deployen** (altijd na wijzigingen):
   ```sh
   modsmith --json deploy --profile fallout4 --dry-run
   modsmith --json deploy --profile fallout4
   ```
   - 0 conflicten = klaar. Exitcode 4 betekent dat een bestand buiten het deploy-manifest overschreven zou worden; alleen met `--force --yes` (maakt eerst een back-up in de store; purge herstelt die).
   - Door de game aangepaste runtime-bestanden (bijv. `F4SE/Plugins/BetterConsole.mem`) blokkeren een deploy niet zolang de mod zelf ongewijzigd is.
   - Mapnamen worden case-insensitief samengevoegd (`scripts` + `Scripts` → één map).
7. **Plugins synchroniseren (FO4)**
   ```sh
   modsmith --json plugins sync --profile fallout4 --dry-run
   modsmith --json plugins sync --profile fallout4
   ```
   - Schrijft `Plugins.txt` (exact die spelling; de game negeert lowercase op Linux). Alleen mods uit het deploy-manifest van dit profiel worden beheerd; onbeheerde regels en commentaar blijven staan. Back-up: `Plugins.txt.modsmith.bak`.
   - Schrijft ook `UserDownloadedContent.txt`: DLC-regels blijven staan, Creation Club-regels zijn aanwezig met `*` zolang de CC-mod gedeployd is, en de overige plugins weerspiegelen `Plugins.txt`. Back-up: `UserDownloadedContent.txt.modsmith.bak`.
8. **Spelen** via de F4SE-launchoptie. Na een wijziging in de game (bijv. het in-game Mod-menu dat `Plugins.txt` herschrijft) gewoon opnieuw `deploy` en `plugins sync` draaien.

## 4. Creation Club en Bethesda.net-downloads

Beide zijn nu gewone ModSmith-mods, zodat je ze via het profiel aan/uit zet:

- **Creation Club Content** (`682b6e6fd1813b0e`): 135 bestanden voor de 45 actieve CC-items (plugins + eigen BA2's). Uitzetten: `profiles disable fallout4 682b6e6fd1813b0e` → `deploy` → `plugins sync`. De CC-bestanden verdwijnen uit `Data/` en de CC-regels uit `UserDownloadedContent.txt`; weer aanzetten draait alles terug.
- **46 Bethesda.net-mods** zijn elk een eigen store-mod (`<naam>`, o.a. `2lmcamping`, `3dscopes`, `broadwaydiner`, `dinoshelf`, `msf`, `v111canteen_s4vc02`, `wastelandresources`, enz.), ge-enabled in de volgorde zoals de game ze had. Ze staan na de collectie-plugins in `Plugins.txt`. Individueel uit te zetten met `profiles disable fallout4 <mod-id>`; daarna `deploy` + `plugins sync`.
- **Dubbel**: de Bethesda-download van Settlement Management Software overschreef `mso_sms.esp`. De collectie levert `mso_sms.esp` + losse scripts; die versie is leidend. De Bethesda-bestanden (`mso_sms.esp`, `mso_sms - main.ba2`) staan veilig in `~/.local/share/modsmith/duplicates/mso_sms-bethesda/` en worden niet gedeployd.
- Let op: `cclub - slocum joe's.esl` begint met `cc` maar is een Bethesda.net-mod, geen Creation Club; hij hoort bij de Bethesda-mods en staat in `Plugins.txt`.
- **Onbeheerd gelaten**: 25 CC-BA2's uit de basisinstallatie die niet bij de actieve CC-items horen en `Scripts/TS_Diagnostics/Fallback.pex` (runtime-bestand van Transfer Settlements). ModSmith raakt die niet aan.

## 5. Huidige Fallout 4-profielstand

- Profiel `fallout4`: 83 enabled mods = collectie `is2qjo` revisie 6 (36 mods na uitzetten van de bundel-PluginPreloader-config) + Creation Club Content + 46 Bethesda.net-mods.
- 939 gedeployde bestanden (hardlinks), 0 conflicten.
- `Plugins.txt`: 65 plugins met `*` (collectie eerst, daarna de Bethesda-mods in hun oorspronkelijke volgorde; `SKKFastStartNewGame.esp` actief).
- `UserDownloadedContent.txt`: 6 DLC + 45 CC + 65 plugins.
- xSE PluginPreloader gebruikt de `ImportAddressHook`-config van mod 33946; de collectie-bundel `[Module 01 - Settings] PluginPreloader.zip` staat uit omdat de `OnThreadAttach`-variant de preloader liet crashen.
- ReShade is nog niet actief; de installer staat in `Data/Tools/ReShade_Setup_6.7.1.exe` en moet eenmalig handmatig.

## 6. Opruimen, terugdraaien en back-ups

- **Purge** (alles van een profiel uit de game halen; DLL's worden geparkeerd als `.off`):
  ```sh
  modsmith --json purge --profile fallout4 --dry-run
  modsmith --json purge --profile fallout4 --yes
  ```
  Gewijzigde bestanden worden niet verwijderd maar gerapporteerd in `skipped_modified` en blijven in het manifest staan.
- **Back-ups** in de store: `backups/<profiel>/...` (overschreven gamebestanden), `parked-dlls/<profiel>/...`, `duplicates/...`.
- **Schone herinstallatie**: back-up saves (of gebruik `/mnt/Reserve/...`), Steam afsluiten, game-map + `compatdata/377160` verwijderen, opnieuw installeren, `mods add`/collectie opnieuw, `deploy`, `plugins sync`.
- **Nexus-key roteren** na gebruik; nooit in git of logs.

## 7. Problemen oplossen

| Symptoom | Oorzaak / oplossing |
|---|---|
| Fallout-startvenster verschijnt | Launchoptie vervangt alleen `Fallout4.exe`; gebruik de versie hierboven die ook `Fallout4Launcher.exe` vervangt. |
| F4SE start en stopt direct | `F4SE/xSE PluginPreloader.log` bekijken; bij `Unknown initialization method` gebruikt de XML `OnThreadAttach` i.p.v. `ImportAddressHook`. |
| Mods/plugins niet actief, Fast Start werkt niet | `Plugins.txt` (hoofdletter P) ontbreekt of heeft geen `*`; `plugins sync` draaien. |
| Scripts/SWF's "missing" terwijl ze bestaan | Case-split tussen `scripts/` en `Scripts/`; deploy lost dit op (case-insensitieve maptoewijzing). Niet handmatig mappen hernoemen. |
| Collectie-bundel gedownload maar niet geïnstalleerd | `collections install ... --include-optional`; bundels en INI-tweaks worden dan meegenomen. |
| Game heeft `Plugins.txt`/`UserDownloadedContent.txt` herschreven | Opnieuw `deploy` en `plugins sync`; onbeheerde regels blijven behouden. |
| In-game settingsmenu ontbreekt na FOMOD-install | `mods configure <id> --fomod-choices keuzes.json`; defaults zijn altijd geïnstalleerd. |

## 7a. BodySlide-builds als mod (Studio)

Een gemorpte body/outfit bouw je als een gewone ModSmith-mod:

```sh
modsmith --json studio build --dir <BodySlide-map> --set "CBBE Body" \
    --preset "CBBE Curvy" --install-mod "CBBE Curvy Body" --profile fallout4
modsmith --json deploy --profile fallout4
modsmith --json plugins sync --profile fallout4   # alleen nodig als de mod plugins heeft
```

- Het NIF komt op `Data/<OutputPath>/<OutputFile>.nif`; bij `GenWeights` worden zowel `_1.nif` (big weights) als `_0.nif` (small weights) gebouwd en samen in de mod gezet. De mod krijgt automatisch categorie `OUTFITS & APPEARANCE` (laatste in die groep, dus overschrijft outfit-mods).
- Outfit-OSP's (CBBE Automatron e.d.) werken met dezelfde commando's; `--dir` moet de BodySlide-map zijn met `SliderSets/`, `ShapeData/` en `SliderPresets/`.
- Zonder `--install-mod` schrijft `--out <pad>.nif` het bestand naar een los pad; `--screenshot preview.png` rendert een preview.
- Interactief aanpassen: `studio-gui --dir <BodySlide-map> --set "CBBE Body" --preset "CBBE Curvy"` (Wayland, pijltjes/muis, `R` reset, `P` preset, Esc sluit).
- Zaps (`zap="true"`-sliders, inclusief `zaptoggles`) verwijderen vertices uit de gebouwde NIF/TRI; UV-morphs gaan mee in de TRI. `studio-gui` toont zaps nog niet in de preview (en gebruikt de big-variant). Outfit Studio-bewerkingen (conforming/weight paint) en kleding-records (ARMO/ARMA/COBJ) zijn beschikbaar via de commando's in 7b/7c/7d/7f; een `--craft-name` bij `studio build` maakt een mashup craftbaar in de chemie-station.

## 7b. Mashup maken van kledingstukken (Studio)

Combineer losse shapes uit meerdere BodySlide-sets tot één zelfstandig project:

```sh
modsmith --json studio mashup --name "Mechanist Arm Mashup" \
    --out-dir ~/Projects/modsmith-studio/MechanistArm \
    --part "/pad/BodySlide::CBBE Automatron - Mechanist::MechanistBody:0" \
    --part "/pad/BodySlide::CBBE Automatron - Robo Armor - Arm Heavy L::ArmLF:0"

modsmith --json studio morph --dir ~/Projects/modsmith-studio/MechanistArm \
    --set "Mechanist Arm Mashup" --value Breasts=75 --screenshot preview.png
modsmith --json studio build --dir ~/Projects/modsmith-studio/MechanistArm \
    --set "Mechanist Arm Mashup" --value Breasts=75 \
    --install-mod "Mechanist Arm Mashup" --profile fallout4
```

- `--part` is `<BodySlide-map>::<set-naam>::<shape1,shape2>`; laat het shapes-deel weg voor alle shapes van de set. Body-sets (met `OutputFile` `FemaleBody`/`MaleBody`) leveren alleen een referentie; hun shapes worden **niet** in de outfit-NIF gezet maar gemeld in `excluded_body_shapes`/warnings. Gebruik de body-set in de GUI als paspop (`--mannequin-set`).
- De uitvoermap bevat een zelfstandige `SliderSets/`, `ShapeData/` (samengesteld NIF + alleen de benodigde OSD-bestanden) en `SliderPresets/`; de oorspronkelijke sets zijn niet meer nodig voor Studio/BodySlide.
- `--weights-nif <geschilderde.nif>` neemt de bone-weights uit een met de GUI/`weights-paint` bewerkte NIF over in de build (shape-naam + gelijk vertexaantal; anders gemeld in `weights.shapes_skipped`).
- `--install-mod` maakt een mod in OUTFITS & APPEARANCE met het gebouwde NIF + TRI op `Data/<OutputPath>/<OutputFile>.nif/.tri`. De NIF krijgt `BODYTRI`-extra-data en dynamic-vlaggen; UV-morphs gaan mee in de TRI. Met `--asset-dir <map>` (herhaalbaar, bijv. de bronmod-map of game-`Data`) worden de texturen die de NIF noemt case-insensitief opgezocht en mee in de mod gezet; met `--asset-ba2 <bestand.ba2>` (herhaalbaar) worden ze ook uit FO4 BA2-archieven geëxtraheerd (`assets.copied_from_ba2`). Ontbrekende textures staan in `assets.missing`.
- **Craftbare kleding (chemie-station)**: voeg `--craft-name "<naam>"` toe aan `studio build` (met `--install-mod`) om naast het NIF/TRI ook een Fallout 4-plugin (`<naam>.esl` of `--craft-plugin <naam>.esp`) te genereren. Die bevat een `ARMO`-item met `FULL` = de opgegeven naam, een `ARMA`-record voor het gebouwde NIF en een `COBJ`-recept bij `WorkbenchChemlab` (chemie-station) dat het item maakt. Standaard kost het recept 4× cloth (`--craft-component 001223C7:4`; herhaalbaar, hex-FormID: aantal); `--craft-value`, `--craft-weight`, `--craft-category` en `--craft-editor-id` zijn optioneel. De plugin wordt automatisch als master `Fallout4.esm` geschreven (light ESL of gewone ESP) en in `Data/` van de mod gezet; na `deploy` + `plugins sync` staat hij in `Plugins.txt`.
- **First-person (automatisch op basis van de preset)**: Fallout 4 rendert first-person armen/lijf apart; een nette outfit hoort daarom first-person modellen te hebben. Bij `--asset-dir`/`--asset-ba2` worden ook de textures van de meegestuurde first-person NIF('s) gebundeld, niet alleen die van de hoofd-NIF. Geef een first-person bron-NIF mee met `--first-person-nif <bestand>` (ARMA `MOD4`, ook gebruikt voor `MOD5` als er geen aparte female-variant is) en optioneel `--first-person-female-nif <bestand>` (ARMA `MOD5`). `studio build` past automatisch dezelfde preset/waarden toe als op de body/outfit: de positie-deltas van de gemorpte referentie-shape worden via dichtstbijzijnde buren overgebracht op de first-person mesh, die als `<OutputFile>_1st.nif` / `<OutputFile>_1st_f.nif` in `Data/Meshes/...` wordt gezet en in `MOD4`/`MO4T` + `MOD5`/`MO5T` komt. Het rapport `first_person` toont `morphed` en `max_displacement`; zonder overeenkomende referentie-shape blijft het NIF ongewijzigd met een waarschuwing. Gebruik `--first-person-raw` als de bron-NIF al gemorpht is en alleen gekopieerd moet worden. Zonder first-person NIF staat er een waarschuwing in `craft.warnings` (en in de human-output). BodySlide genereert zelf meestal geen first-person mesh; gebruik bijvoorbeeld de `1stPerson...nif` van de body/outfit-bron.
- Nog niet: BGSM-materialen en geavanceerde armor-mods; de plugin-records zijn gevalideerd tegen echte FO4-records maar de crafting en first-person weergave in-game moeten nog worden getest. Zonder `--craft-name` is `--install-mod` nog steeds een asset-override (geen nieuw item).

## 7c. Conforming: outfit laten volgen op de body (Studio)

Als een outfit (of mashup-deel) geen data heeft voor bepaalde body-sliders, leid die af van de body:

```sh
modsmith --json studio conform --dir <outfit-BodySlide-map> \
    --set "CBBE Automatron - Mechanist" \
    --body-dir <body-BodySlide-map> --body-set "CBBE Body" \
    --out-dir <nieuwe-projectmap> [--smooth 1] [--max-results 10]
```

- Gebruikt de k dichtstbijzijnde body-vertices (inverse-afstandsweging) om de body-morph op elke outfit-vertex te projecteren; sliders die de outfit al heeft blijven ongemoeid.
- Schrijft een nieuw `<Naam>_conform.osd` in `ShapeData/<DataFolder>/` en herschrijft de OSP (overige sets in hetzelfde OSP-bestand blijven behouden). `--out-dir` maakt een kopie; `--in-place` past het bronproject aan.
- Daarna werkt `studio morph`/`studio build`/`studio-gui` op de gekopieerde map met de nieuwe sliders.

## 7d. Bone-weights bekijken en schilderen (Studio, CLI)

```sh
modsmith --json studio weights-info --nif FemaleBody.nif --shape CBBE
modsmith --json studio weights-paint --nif FemaleBody.nif --out FemaleBody_painted.nif \
    --shape CBBE --bone LBreast_skin --center 2.5,8.0,15.0 --radius 2.5 \
    --weight 0.75 --mode add --smooth 2
```

- Selectie via `--vertices 0-9,20,30-40` of een bol in modelruimte (`--center x,y,z --radius r`).
- `--mode set|add|subtract`, gewicht 0..1; daarna worden de gewichten per vertex genormaliseerd en tot de 4 sterkste invloeden beperkt (FO4 `BSTriShape`, via `nifly::SetShapeVertWeights`).
- Werkt op de gebouwde/gedeployde FO4-NIF's; de interactieve brush in `studio-gui` volgt later.

## 7e. Interactief gewichten schilderen (studio-gui)

Start de GUI zoals gewoonlijk en druk op **Tab** om naar de Weights-modus te gaan:

- Links: bone-lijst (klik of pijltjes/PgUp/PgDn om te kiezen).
- In de 3D-view: links-slepen schildert de gekozen bone; rechts-slepen roteert; middelste muisknop pant; muiswiel zoomt; `F` reset de camera. In Sliders-modus: links roteert, rechts pant, wiel zoomt.
- `[` / `]` brush-radius, Left/Right brush-sterkte, `M` wisselt add/subtract/set.
- `S` slaat de gewichten op naar `--weights-out <pad>` (standaard `studio_painted.nif`); Tab wisselt terug naar Sliders.
- In Sliders-modus: `V` wisselt bij GenWeights-sets tussen big (`_1`) en small (`_0`), `Z`/`Y` zijn undo/redo, `P` cyclust presets (big + small waarden; de actieve preset staat in de **PRESET**-balk boven de sliderlijst), `L` opent de presetkiezer (of klik op de PRESET-balk), `F` reset de camera.
- De mesh kleurt rood/oranje op basis van de gewichten van de gekozen bone; zaps werken live in de preview (indexbuffers worden dynamisch herbouwd).
- **Camera/rotatie**: de GUI start in **frontview** (personage kijkt recht naar de camera). Links slepen in de 3D-view is een turntable (yaw rond de verticale as) met tilt (pitch); rechts/middel slepen pant, het wiel zoomt, `F` reset naar frontview. De volgorde is zo vastgelegd dat horizontaal slepen niet rolt en verticaal slepen natuurlijk kantelt.
- **Lagen aan/uit**: het **LAYERS**-paneel is standaard verborgen; **rechtermuisklik** in de 3D-view (zonder te slepen) toggelt het paneel open/dicht (rechts slepen blijft camera roteren/pannen). Klik op een regel om die laag te toggelen: elke outfitshape afzonderlijk (`[x] MechanistBody:0`), de paspop (`[x] Mannequin (...)`) en alle texturen (`[x] Textures`; uit = effen shading). Verborgen lagen blijven buiten de render maar de camera-inkadering blijft stabiel; handig om UV-/textuurproblemen of clipping te isoleren. `B` blijft de sneltoets voor de paspop.
- **Alpha cutout (Layers)**: de LAYERS-popup (rechtermuisknop in de 3D-view) heeft naast shapes, mannequin en Textures nu een schakelaar **Alpha cutout**. Staat die aan, dan geeft de mesh-shader bij texturen met transparante pixels (alpha < 0.5) die fragmenten weg (`discard`), zodat haren, doorschijnende stoffen en cutout-details goed ogen; texturen zonder alpha blijven ongewijzigd. Standaard staat de optie **uit** (texturen worden dan opaque getoond); start met `--alpha-cutout` om hem direct aan te zetten. De optie is puur preview: NIF/textures worden niet gewijzigd. Normaal-/specular-maps zijn wel ondersteund (zie Texturen in de preview); BC7 (DX10 98/99) wordt ondersteund door de ingebouwde decoder.
- **Paspopin/fantoomlichaam (alleen preview)**: `--mannequin-set "CBBE Body"` laadt een body-set als referentie naast de outfit; `--mannequin-dir <map>` kiest een andere BodySlide-map, `--mannequin-preset <naam>` kiest expliciet de body-preset (`none` = ruwe defaults) en `--mannequin-hidden` start met de paspop verborgen. Met `--preset-file <preset.xml>` (herhaalbaar) laad je extra preset-XML-bestanden uit bijvoorbeeld een mod- of game-map (zoals `CBBE EXPORT/Tools/BodySlide/SliderPresets/Ess.xml`); die presets verschijnen in de Load Preset-lijst en kunnen met `--mannequin-preset Ess` direct als body-/game-preset gekozen worden. Zonder `--mannequin-preset` kiest de GUI automatisch een passende **game/body-preset** uit de geladen BodySlide-presets: eerst `--preset` als die bij de body past (zelfde set of ≥5 gedeelde slidernamen), anders de best passende preset van de body-set (bijv. `CBBE Curvy` uit `CBBE.xml`; liever geen `(Outfit)`/`Zeroed`-variant). Een kleine outfit-testpreset met andere set (zoals de demo-preset) wordt dus niet meer op de mannequin toegepast en kan het lichaam niet uitrekken. Wijzigingen in gedeelde sliders lopen tijdens het aanpassen mee; `--value` blijft op beide van toepassing. De gekozen preset staat in de logregel `mannequin preset: ...` en op de statusregel na File → New. Met **File → Load Preset... (Ctrl+L)** kies je in de GUI een andere body-/game-preset; die wordt de nieuwe mannequin-preset en blijft bij File → New behouden. **B** toggelt de paspop aan/uit; de camera-inkadering blijft gelijk. De paspop wordt nooit geëxporteerd: `studio build`, `batch`, `mashup` en plugins bevatten alleen outfitshapes; de GUI schrijft alleen de gekozen outfit/weights. Body/referentieshapes (`FemaleBody`/`MaleBody`-sets) worden bij `studio mashup` geweigerd en gemeld in `excluded_body_shapes`.
- **Texturen in de preview**: per shape worden de diffuse `_d.dds`, normale `_n.dds` en specular `_s.dds` uit het NIF geladen en op de mesh gesampled. Zoekpaden: `--texture-dir <map>` (herhaalbaar; losse `Data`/mod-root, automatisch ook de bovenliggende mappen van `--dir`) en `--texture-ba2 <archief.ba2>` (herhaalbaar). Ondersteunde DDS: DXT1/DXT3/DXT5 (BC1/BC2/BC3), BC4/BC5 (`ATI1`/`ATI2`/`BC4 `/`BC5 `/DX10), BC7 (`DX10` DXGI 98/99) en ongecomprimeerde 24/32-bit. Normale maps worden verzwakt (0.6×) tangent-space via schermafgeleiden (UV/wereldpositie) toegepast; specular maps geven alleen een zeer subtiele hooglicht op basis van het roodkanaal (FO4 smooth-spec-maps zijn geen PBR-glossiness; de vorige max-RGB-highlight maakte huid/stof glimmend als nat plastic). Ontbrekende aux-maps vallen terug op neutraal (normaal) of zwart (specular); ontbrekende of niet-ondersteunde textures (bijv. BC6H of oudere exotische formaten) geven een melding op stderr en vallen terug op effen kleur. Alpha-cutout staat apart in LAYERS (zie hierboven). Voorbeeld:
  ```sh
  ./target/debug/studio-gui --dir "/pad/BodySlide" --set "CBBE Body" --preset "CBBE Curvy" \
      --texture-dir "$HOME/.local/share/Steam/steamapps/common/Fallout 4/Data"
  ```
- De interface gebruikt de ingebedde monospace-font **Courier Prime** (SIL OFL) voor slider-/bone-labels en statusregels.
- `--paint-shape <naam>` kiest de shape (standaard de eerste shape van de set).

## 7f. Kleding vs. setdressing en plugins inspecteren (Studio)

- **Kleding/outfit** = `ARMO` (item) + `ARMA` (addon/model) records; craftbaar via een `COBJ`-recept bij het **chemie-station** met de door jou gekozen naam. Een kleding-mashup zonder deze records is een asset-override, geen nieuw craftbaar item.
- **Setdressing/settlement** = `STAT`/`MISC`/`FLST` + workshop-COBJ's; dat is een aparte workflow en wordt nooit als kleding gemodelleerd.

Een kleding-mashup craftbaar maken als aparte mod:

```sh
modsmith --json studio build --dir ~/Projects/modsmith-studio/MijnOutfit \
    --set "Mijn Outfit" --install-mod "Mijn Outfit" --profile fallout4 \
    --craft-name "Mijn Outfit" --craft-component 001223C7:4 \
    --first-person-nif "/pad/kleding/1stPersonFemaleBody.nif"
modsmith --json deploy --profile fallout4
modsmith --json plugins sync --profile fallout4
```

Losse plugin-generatie (zonder Studio-build):

```sh
modsmith --json studio plugin-clothing --out MijnOutfit.esl \
    --name "Mijn Outfit" --model "Armor/MyOutfit/outfit.nif" \
    --first-person-model "Armor/MyOutfit/outfit_1st.nif" \
    --value 60 --weight 1.5 --component 001223C7:4
```

- `ARMO` krijgt `FULL="<naam>"`, `ARMA` verwijst naar het NIF onder `Data\Meshes` (`MOD2`/`MOD3`) en eventueel first-person (`MOD4`/`MOD5`); het `COBJ`-recept gebruikt `BNAM=00102158` (`WorkbenchChemlab`, chemie-station) en maakt het zojuist aangemaakte `ARMO`-item. `.esl` schrijft een light master (eigen FormIDs `01000800+`), `.esp` een gewone plugin; master is alleen `Fallout4.esm`.
- Recept-ingrediënten zijn hex-FormIDs met aantal, bijvoorbeeld `--component 001223C7:4` (4× cloth); default is 4× cloth.
- Roep voor inspectie aan:

```sh
modsmith --json studio plugin-records --file Data/SomeMod.esp --sig ARMO --limit 3
modsmith --json studio plugin-records --file Data/SomeMod.esp --sig COBJ --limit 3
modsmith --json studio plugin-info --file Data/MijnOutfit.esl
```

## 7g. Plugins inspecteren en carrier-ESL (Studio)

```sh
modsmith --json studio plugin-info --file Data/SomeMod.esp
modsmith --json studio plugin-carrier --out MyMod.esl --author "ModSmith"
modsmith --json studio build ... --install-mod "My Mod" --carrier-esl MyMod
```

- `plugin-info` toont master/light-vlaggen, masters en recordaantallen per signature (read-only).
- `plugin-carrier` schrijft een minimale Fallout 4 light-master ESL zonder records (bv. voor een plugin-slot of BA2-carrier); `--carrier-esl <naam>` neemt `Data/<naam>.esl` mee in een gegenereerde mod. Voor kleding met records gebruik je `studio plugin-clothing` of `studio build --craft-name` (zie 7f); combineer die niet met dezelfde bestandsnaam als `--carrier-esl`.
- Nieuwe kledingrecords (`ARMA`/`ARMO`/`COBJ` + recept-categorie `KYWD`) worden gegenereerd door `plugin-clothing`/`--craft-name`; setdressing (`STAT`/`MISC`/workshop-COBJ) heeft nog geen generator.

## 7h. Batch-build (alle outfits in één keer) en presets beheren

Mass-build van alle (of geselecteerde) slider-sets met één preset, net als BodySlide's Batch Build:

```sh
modsmith --json studio batch --dir <BodySlide-map> --preset "CBBE Curvy" \
    --out-dir <uitvoermap> [--install-mod "Batch Outfits" --profile fallout4] \
    [--set "CBBE Body"] [--exclude "CBBE Body Physics"] [--filter "Automatron"] \
    [--on-conflict skip|first|last|error] \
    [--first-person-nif <1stPersonBron.nif>] [--first-person-raw]

modsmith --json studio build --dir <BodySlide-map> --set "CBBE Body" \
    --preset "CBBE Curvy" --preset-file /pad/mod/SliderPresets/Essie.xml --out body.nif
```

- `studio batch` (alias `build-all`) bouwt elke geselecteerde set naar `<OutputPath>/<OutputFile>.nif` (+ `.tri`, en `_1`/`_0` bij GenWeights) met Data-relatieve layout (`Meshes/...`) onder `--out-dir`; `--install-mod` verpakt de bestanden als store-mod in categorie `OUTFITS & APPEARANCE` en `--profile` enablet die. Het bouwt NIF/TRI-assets (vervangers/outfits), geen per-item craftbare pluginrecords; gebruik daarvoor `studio build --craft-name`.
- **First-person per set in batch**: geef `--first-person-nif <bron.nif>` mee (bijv. `1stPersonFemaleBody.nif` van de body-mod). Voor elke gebouwde set wordt dezelfde bron met de preset/waarden van díe set gemorpht (via dezelfde kNN-delta-methode als `studio build`) en als `<OutputFile>_1st.nif` naast de hoofd-NIF gezet; het bestand wordt meegenomen in de mod-zip en staat per set in `report.items[].first_person` (`morphed`, `max_displacement`, `warnings`). `--first-person-raw` kopieert de bron ongewijzigd. Zonder `--first-person-nif` worden geen first-person bestanden gebouwd.
- **Zelfde outfit-doel (`OutputPath`+`OutputFile`)**: sets worden gegroepeerd na case-insensitieve normalisatie. Standaard (`--on-conflict skip`) worden álle sets in zo'n conflictgroep overgeslagen en in `report.conflicts`/`report.items` gemeld; `first` of `last` kiest de alfabetisch eerste/laatste set als winnaar, `error` breekt vóór het bouwen af. Kies een specifieke variant met `--set`, `--exclude` of `--filter`. Losse mods met dezelfde outfit blijven gewoon aparte mods; bij deploy wint de latere mod volgens categorie/laadvolgorde.
- **Presets van mods / afwijkende sliders**: presets matchen op slidernaam (case-insensitief); waarden zijn 0..100 met `size="big"`/`"small"`. Een preset met een andere `set`-naam wordt toegepast op de matchende sliders met een waarschuwing; slidernamen die in de set ontbreken worden genegeerd en in `warnings` opgesomd (niets stil). Extra presetbestanden laad je direct met `--preset-file <xml>` (herhaalbaar) of importeer je in de BodySlide-map met `studio preset-import --dir <map> --file <xml> [--yes]`; bestaande `SliderPresets/*.xml` worden altijd geladen.
- **Preset opslaan**: `studio preset-save --dir <map> --name "Essie" [--set "CBBE Body"] [--base-preset "CBBE Curvy"] [--defaults] [--value Breasts=80 ...] [--small-value ...] [--yes]` schrijft `SliderPresets/Essie.xml`. In `studio-gui` slaat **S** in Sliders-modus de huidige big/small-waarden op onder `--preset-save-name <naam>` (default `SavedPreset`). Een oud presets-bestand (zoals `Essie` uit een vorige install) importeer je met `preset-import`.

## 7i. Studio-GUI: File-menu, projecten en Outfit-Edit-modus

De GUI heeft nu een bovenbalk met **File** (klik of sneltoets):
- `Open... (Ctrl+O)` — padprompt voor een BodySlide-map, optioneel `map::setnaam`; sets worden geladen en de huidige sliderwaarden worden waar mogelijk overgenomen.
- `Save Project (Ctrl+S)` — schrijft de bewerkte basis-NIF terug naar het project (`<naam>.nif`, met `.nif.modsmith.bak`-backup) en wist de dirty-markering (`*` in de titel).
- `Save Project As... (Ctrl+Shift+S)` — kopieert de projectmap naar een lege/nieuwe map, schrijft de bewerkingen daarin en schakelt over naar de kopie.
- `Build Mod... (Ctrl+B)` — opent een build-dialoog: modnaam, optionele craft-itemnaam (leeg = alleen asset-mod), optioneel first-person NIF-pad (wordt met de huidige preset gemorpht), optioneel profiel om de mod direct in te enablen (**←/→** cycled door `<none>` + beschikbare profielen, als dropdown), en `Bundle textures` aan/uit (gebruikt `--texture-dir`/`--texture-ba2` + projectmappen). De mod wordt als zip in de store gezet (categorie `OUTFITS & APPEARANCE`), inclusief NIF/TRI, first-person NIF, textures en — als craftnaam is ingevuld — een ESL/ESP met ARMO/ARMA/COBJ-recept bij de chemie-station. `↑`/`↓` kiest een veld, typen bewerkt, `Enter` gaat naar het volgende veld / togglet / bouwt, `Esc` annuleert.
- `Batch Build... (Ctrl+Shift+B of de **BATCH BUILD...**-knop rechtsonder in Sliders-modus)` — opent een dialoog om alle (of op naam gefilterde) BodySlide-sets in de huidige projectmap in één keer te bouwen via `batch::batch_build` (Data-relatieve layout `Meshes/...`). **Belangrijk:** laat je het presetveld leeg, dan gebruikt Batch Build de **huidige sliderwaarden uit Studio** (dus na het aanpassen van de body/het lichaam direct alle outfits met die waarden bouwen); typ `-` voor ruwe slider-defaults of typ de naam van een geladen preset. Velden: **Preset / values** (leeg = huidige Studio-sliderwaarden, `-` = slider-defaults, of een presetnaam uit `--preset-file`/Load Preset), **Set name filter** (substring, leeg = alle sets), **Mod name** (store-mod; leeg = niet verpakken), **Output dir** (optioneel losse output), **First-person source NIF** (optioneel; per set gemorpht naar `<OutputFile>_1st.nif`), **First-person copy raw** (Enter/Space of ←/→ togglet; anders dan morphen), **Profile to enable** (optioneel; vereist een modnaam; FO4/CP2077; **←/→** cycled door `<none>` + profielen), en **Conflict policy** (`skip`/`first`/`last`/`error`, cycle met Enter of ←/→). `↑`/`↓` kiest een veld, typen bewerkt, `Enter` gaat naar het volgende veld / togglet / cycled de policy / start **BUILD BATCH**, `Esc` annuleert. Bij succes worden de bestanden (NIF/TRI/GenWeights-varianten) gezipt als store-mod in categorie `OUTFITS & APPEARANCE` en eventueel ge-enablet in het profiel; de statusregel meldt `batch built X/Y set(s) ... installed mod ...`. Bij 0 gebouwde sets (bijv. alle sets overgeslagen door conflict-policy `skip`) blijft de dialoog open met uitleg; kies dan `first`/`last` of een filter. `--open-batch` start de dialoog direct (screenshots/agents).
- `Export NIF... (Ctrl+E)` — exporteert de huidige gemorpte/bewerkte outfit als NIF (zonder paspop); handig voor losse preview of eigen build.
- `Save Preset` / `Save Preset As...` — slaat de huidige sliderwaarden op in `SliderPresets/<naam>.xml`; `S` in Sliders-modus blijft de snelle preset-save.
- `Quit` — afsluiten (ook `Esc`/`Q`).
De padprompt werkt met typen, `Backspace`, `Enter` (OK) en `Esc` (annuleren).

**Modi** (Tab wisselt: Sliders → **Edit** → Weights → Sliders). De actieve modus staat links in de zijbalk (`SLIDER MODE 1/67`, `EDIT ...`, `WEIGHTS ...`), terwijl de outfitnaam gecentreerd boven het 3D-venster staat:
- **Standaardworkflow (body → aanpassen → batch build → preset → exit)**: start via de starter of kies bovenin **LOAD BODY / SET...**. Die dialoog toont de BodySlide-sets uit de projectmap met **bodysets bovenaan** (`CBBE Body`, `CBBE Body Physics`, `CBBE Body Reduced`, `CBBE NeverNude`, ...) en daaronder de outfits; typ om te filteren, `↑`/`↓` kiest, `Enter`/**Load** laadt. Pas daarna de body-sliders aan, klik rechtsonder op **BATCH BUILD...** (bouwt alle outfits met de huidige sliderwaarden), druk `S` om de preset op te slaan en sluit af met `Esc`. Individuele outfits open je alleen als je die apart wilt bewerken.
- **Slider MODE / Sliders** is het BodySlide-gedeelte: sliderlijst + 3D-preview; sleep een track of gebruik `←`/`→` om de gekozen slider te morphen, `P` volgende preset, `L` of klik op de **PRESET**-balk om een preset te kiezen, `R` reset, `S` preset opslaan.
- **Edit** is de Outfit-Studio-achtige werkmodus. De linkerpaneellijst toont de shapes van de set; klik of `↑`/`↓` kiest de actieve shape.
- Tools kunnen met de twee rijen knoppen boven de shapelijst (**SELECT / MOVE / INFLATE / DEFLATE / SMOOTH / LASSO** en **BRUSH / FLATTEN / PINCH / DELETE / CONFORM**) of met de toetsen gekozen worden: `1` **Select** (links slepen = rechthoek-selectie; cyaan randlijn-overlay zonder face-tint, zodat texture en clipping zichtbaar blijven), `2` **Move** (1:1 met de cursor in het schermvlak), `3` **Inflate** / `4` **Deflate** (langs de normals; dominante sleepas omhoog/rechts = toolrichting, factor 1.0 = ongeveer één model-pixel per muispixel), `5` **Smooth** (klik past een zachte Laplacian-pass toe, factor 0.25), `6` **Lasso** (sleep een gesloten lus rond vertices; de gele lus en het daaruit volgende selectiegebied worden direct getoond), `7` **Brush** (`BRU`; sleep een penseelcirkel over de shape om vertices binnen de radius te selecteren; de cirkel volgt de cursor; met `[`/`]` pas je de radius aan in stappen van 5 px, net als in Weights), `8` **Flatten** (klik: trekt de selectie naar het gemiddelde vlak van de selectie, factor 0.5) en `9` **Pinch** (klik: trekt de selectie tangentiaal naar het middelpunt, factor 0.25, zonder dunne stof naar binnen te klappen). Flatten/Pinch zijn herhaalbaar en undo-baar. Voor box-, lasso- en brush-selectie geldt: **Shift** = toevoegen aan de bestaande selectie, **Ctrl** = verwijderen (brush: Shift óf Ctrl = aftrekken). `+`/`=` en `-`/`_` nudgen de selectie met precies **één schermpixel** per druk (geschaald met zoom/radius; herhaalbaar, met undo). `A` = alles selecteren, `C` = selectie wissen. **DEL** (of `Delete`/`Backspace`) verwijdert de geselecteerde vertices uit de actieve shape: triangles erop verdwijnen, OSD-sliderdiffs worden op de overgebleven vertices geremapt en bij Save Project wordt dezelfde vertex-delete via nifly op de NIF toegepast (met behoud van skinning/partitions). Dit is niet undo-baar; de undo-stack wordt geleegd, de wijziging krijgt `*` en de weight-editor moet na opslaan/heropenen opnieuw geladen worden. **CONF** (of File → Conform to Mannequin Body) lijnt de outfit-sliderdata af op de geladen paspop-body: ontbrekende body-sliders worden via conforming toegevoegd als nieuw `<set>_conform.osd` en de OSP wordt bijgewerkt; daarna herlaadt het project. Tijdens slepen toont de statusregel hoeveel vertices worden bewerkt. Vanaf frontview is inflate langs de normals vooral diepte; draai rechts om het silhouet te zien.
- `Z`/`Y` zijn undo/redo van bewerkingen; rechts slepen roteert de camera, middelste muisknop pant, `F` reset naar frontview, `B` toggelt de paspop. In Edit-modus **nudged het gewone muiswiel** de selectie (omhoog = naar buiten, omlaag = naar binnen; aantal pixels per klik instelbaar) en **Alt + muiswiel zoomt** de camera.
- Bewerkingen worden als basis-offsets op de shapes opgeslagen, zodat sliders/presets en conforming blijven werken; in Edit-modus staan zaps tijdelijk uit zodat vertexindices stabiel blijven. Opslaan gebeurt via File → Save Project (of Ctrl+S); exporteren via Export NIF.
- Startopties voor agents/smoke-tests: `--start-mode sliders|weights|edit` en `--start-tool select|move|inflate|deflate|smooth|lasso|brush|flatten|pinch`.
- **Zijbalk inklappen/pinnen**: ook de Studio-zijbalk (sliders/weights/edit) heeft rechtsboven een **P**-knop. Standaard is hij gepind open; klik P om los te pinnen, waarna hij inklapt tot een smalle randstrook en op hover aan de linkerrand weer openschuift (viewport gebruikt dan de volle breedte). F1 noemt de sneltoets/uitleg.
- **Controls / Help (F1)**: de footer-hint is kort (`F1: HELP  TAB: MODE  ESC: QUIT`). **F1** of `File → Controls / Help... (F1)` opent een brede leesbare popup met een grote **header** (H1: `Controls / Help`), aparte sectiekoppen (GENERAL, SLIDERS MODE, EDIT MODE, ...) en gewone, goed leesbare hoofdtekst die op de vensterbreedte wordt gewrapt in plaats van afgekapt. Alle bediening per modus (Sliders/Edit/Weights), de actuele (eventueel aangepaste) toetsen uit Settings en muisgedrag staan erin; `Esc`/`F1` sluit, `↑`/`↓`/`PgUp`/`PgDn` of het wiel scrollt bij kleine vensters. De footer toont verder alleen tijdelijke statusmeldingen, afgekapt op de vensterbreedte.
- **Nexus API-sleutel & usage-counter**: `File → Settings...` heeft onderaan de rij **Nexus API key**. Druk erop (`Enter`) voor een gemaskeerde invoerprompt; `Enter` slaat de sleutel op in `<config>/nexus_api_key` (chmod 0600) en valideert deze direct bij Nexus (naam/Premium worden gemeld). Lege `Enter` verwijdert de opgeslagen sleutel. De sleutel komt nooit in logs/JSON/settings. Alleen in het **Mods**-werkblad staat rechtsonder de Nexus API-usage: `Nexus API: hourly remaining/limit  daily remaining/limit` (of `not connected` / `key set (no usage yet)`); bij smalle vensters (<720px) komt de teller op een eigen regel boven de statusregel. De core leest de `X-RL-Hourly-*`/`X-RL-Daily-*` response-headers van iedere Nexus-aanroep en bewaart ze in `<config>/nexus_usage.json`; `F5` in Mods ververst de teller uit dat bestand.
- **Dialoogvensters op laptop-resoluties**: alle modale vensters (File-menu-dialogen, Collections/Downloads, FOMOD, Load Preset, Import Clothing, Nexus, Prompt, Settings, Controls/Help, bevestigingen) gebruiken een **1,18× groter dialoogfont** (bodytekst ≈ 14 px in plaats van ≈ 12 px) met grotere titels en knoppen. Dialoogformaten worden op de venstermaat geklemd (`clamp`/`min(venster - 12)`), lange titels/hints/waarden worden dynamisch op de beschikbare breedte afgekapt en lijsten scrollen; opbouw en knoppen blijven binnen het venster bij smalle vensters (bijv. 798 px breed of 1024×600). De GUI kiest bij het starten automatisch een venstergrootte die op de primaire monitor past (max. 1280×800, 86% van de monitormaat, minimaal 640×480); `--window-size 1024x600` (of `WxH`) forceert een logische startmaat.
- **Settings**: `File → Settings...` opent een instellingenpaneel (↑/↓ rij kiezen, Enter = toetsenbordbinding opnemen of boolean togglen, ←/→ = waarde aanpassen, Esc = sluiten/opslaan). Onderaan staan **Fallout 4 install path**, **Fallout 4 Proton/Wine prefix path**, **Fallout 4 launch command** (Enter opent een pad-/commandoprompt; leeg Enter wist naar auto-detectie; zie 7n) en **Games: add/manage installed games** (Enter opent de Games-manager). Alle actietoetsen zijn om te binden (paspop, camera-reset, variant, undo/redo, preset save/next/reset, select/move/inflate/deflate/smooth, select-all/clear, nudge +/-) plus gevoeligheden: wiel-nudge pixels per klik, camerarotatiesnelheid, smooth-sterkte, inflate/deflate drag-schaal en **Confirm before quitting** (standaard `on`). Staat die aan, dan vragen `Esc`, `Q`, `Ctrl+Q`, File → Quit en het sluiten van het venster eerst om bevestiging (`Enter`/`Y` = stoppen, `Esc`/`N` = annuleren; bij onopgeslagen mesh-edits staat een duidelijke waarschuwing). Zet je hem in Settings op `off`, dan sluit alles direct zoals voorheen. Instellingen worden bewaard in `$XDG_CONFIG_HOME/modsmith/studio-gui.json` (of `~/.config/modsmith/studio-gui.json`), met `--settings <bestand>` te overschrijven; de modusvolgorde met Tab blijft vast (Sliders → Edit → Weights).

## 7j. Mods & Profiles-workspace in de GUI

Bovenin de GUI staan nu drie werkbladen: **Mods** (standaard bij openen), **Studio** en **Materials** (material swap; klik op de tab, `--start-workspace materials` start er direct in; `Tab` schakelt vanuit Mods terug naar Studio, `--start-workspace studio` start direct in Studio). **Bij een Cyberpunk 2077- of Starfield-profiel zijn Studio en Materials verborgen**: die tools werken op Fallout 4 NIF/plugin-formaten, niet op de CP2077-engine. Alleen de **Mods**-tab blijft dan zichtbaar; `Tab`, `Ctrl+2`, `Ctrl+M`, de Materials-knop en File-menu-acties voor Studio geven een duidelijke melding in plaats van naar Studio te schakelen. Bij een Fallout 4-profiel (of zonder geselecteerd profiel) blijven alle drie de tabs zichtbaar. Ook met `--new-empty` start de GUI standaard in **Mods**; de lege mannequin (met game/body-preset) staat klaar zodra je naar Studio gaat. Alleen expliciete Studio-acties (`--start-workspace studio`, `--open-import`, `--open-preset`, File → New of Ctrl+I/N in Mods) schakelen naar Studio.
- **Studio-kop**: de actieve modus staat links in de zijbalk (`SLIDER MODE`, `EDIT`, `WEIGHTS`, `STATIC OUTFIT`, `EMPTY OUTFIT`); de outfitnaam staat gecentreerd boven het 3D-venster (met `*` bij onopgeslagen mesh-edits). De zijbalkteksten blijven binnen de kolom en de PRESET-balk toont de actieve preset en `P next / L load`.
- **Dialoogvensters sluiten met X**: elk modaal venster (Prompt, Settings, Controls/Help, Build Mod, Batch Build, Convert to Body, Import Clothing, FOMOD, Load Preset, Nexus Download, Collections, Collection Tools, Archive layout, Games, bevestigingen en Quit-bevestiging) heeft rechtsboven een rode **X**-knop. Een muisklik daarop sluit of annuleert het venster precies zoals `Esc` (bij een bevestiging: annuleren; bij Collection Tools tijdens bevestiging: bevestiging afbreken). Gedeelde vensters (Prompt/Settings/Controls/Games) worden nu ook boven de Mods- en Materials-werkbladen getekend.
- **Games beheren en toevoegen**: `File → Settings → Games: add/manage installed games` of rechtsklik op een profiel → **Manage games...** opent de modale **Games & managed libraries**-dialoog. Die toont Fallout 4, Cyberpunk 2077 en Starfield met een `[x]` managed-vlag, het gededecteerde/geconfigureerde installpad en bron. `↑`/`↓` of klik kiest een spel; `Enter`/`Space` of **Toggle managed** schakelt het aan/uit; `P`/klik **Set path...** opent een prompt om een installatiemap (of `Data`-map) toe te voegen en zet managed automatisch aan; leeg Enter of **Clear path**/`Backspace` wist het handmatige pad (terug naar auto-detectie). `Esc`/**Close**/X sluit. Standaard staat ieder spel op managed (`true`, bestaand auto-detectiegedrag); een uitgeschakeld spel wordt niet automatisch gedetecteerd en **Deploy** weigert het zonder expliciete `--game-path` (profielen blijven bewaard). Handmatige paden voor CP2077/Starfield staan in `game_paths.json` onder `games.<id>.install_dir`/`prefix_dir`, FO4 gebruikt de bestaande `fo4_game_path`/`fo4_prefix_path` (plus `games.fo4.managed`). Starfield wordt wel gedetecteerd/configureerd maar deployen is nog niet ondersteund. Headless: `games add`, `games enable`, `games disable` en `config show`.
- **Categorieën uit Nexus-metadata**: collection-mods nemen bij installatie `details.category` over. Voor **Fallout 4** (bijv. `Bug Fixes`, `Utilities`, `Gameplay`, `Models and Textures`, `Armour`, `Player Settlement`) wordt die Nexus-categorie bewaard als `nexus_category` en via een mapping omgezet naar de Fallout-laadvolgorde-categorie als de mod nog geen eigen categorie heeft; onbekende categorieën vallen terug op `UNCATEGORIZED`. Voor **Cyberpunk 2077** hanteren we juist de **Nexus-categorieën zelf** (bijv. `User Interface`, `Characters`, `Appearance`, `Modders Resources`, `Visuals and Graphics`) als `category` en `nexus_category`; die labels worden ongewijzigd getoond en beïnvloeden de CP2077-laadvolgorde niet (de profielvolgorde blijft leidend). Bestaande mods zijn gemigreerd (`state/mod_categories_v3`); `mods add --game <fo4|cp2077|starfield>` kan de game expliciet meegeven.
- **Rechtermuisknop-menu op een mod** (MO2-stijl): rechtermuisklik op een modregel opent een contextmenu met de modnaam, **Enable/Disable mod**, **Set category... >** (submenu `UNCATEGORIZED` + 12 categorieën + eigen categorieën, actieve met `*`), **Move earlier/later in load order** (binnen dezelfde categorie; wisselt de enable-volgorde in het profiel), **Configure FOMOD...** en **Remove mod from store...** (bevestigingsmodal; alleen toegestaan als de mod in géén profiel is ingeschakeld én geen gedeployde bestanden in een manifest heeft — disable eerst en deploy/purge). Onderaan het categorie-submenu staat **`+ New category...`**: typ een naam en druk `Enter`; de categorie wordt bewaard in `state/mod_categories_custom.json`, verschijnt daarna in het submenu en in de categorieweergave, en de geselecteerde mod wordt er direct aan toegewezen. Dezelfde acties zijn headless beschikbaar via `modsmith --json mods add-category "<naam>"`, `modsmith --json mods categories` en `mods categorize <id> "<naam>"`. Een klik buiten het menu of `Esc` sluit het; wijzigingen worden direct opgeslagen en de lijst ververst. Klikken op categoriekoppen negeren; linkermuisklik op de modnaam/rij **selecteert** alleen (highlight + accentbalk), terwijl een klik op het **[x]-checkboxje** de mod aan/uit zet.
- **FOMOD-opties achteraf wijzigen**: `Configure FOMOD...` in het rechtermuis-menu (of `--open-fomod <mod-id>`) opent voor mods met een geparseerde FOMOD-config (`fomod.config`) een dialoog met alle stappen/groepen/opties en de huidige selectie. `↑`/`↓` kiest een optie, `Space` of klik toggelt (SelectExactlyOne kiest er één, SelectAny vrij, SelectAtLeastOne houdt minimaal één aan, SelectAll staat vast), wiel scrollt; `Enter` of **Apply** roept `Store::configure_fomod` aan met de gekozen opties en herbouwt de modbestanden (meldt fallback-defaults indien de core moest terugvallen); daarna moet je het profiel opnieuw deployen. `Esc`/**Cancel** sluit zonder wijziging; fouten blijven in de dialoog zichtbaar. De `mods configure` CLI blijft gelijkwaardig.
- **Game-eigendom van mods**: elke mod heeft nu een expliciete `game` in `meta.json` (`fo4`/`cp2077`/`starfield`). Bij `Add Mod...` krijgt een nieuwe mod de game van het geselecteerde profiel; `profiles enable`/`enable_mod` vult de game in als die nog leeg is en **weigert** een mod in een profiel van een andere game; Nexus-imports nemen de Nexus-game over. Bestaande records worden eenmalig gemigreerd via profiel-lidmaatschap/Nexus (en voor losse oude bestanden via een legacy-fallback). De Mods-lijst filtert uitsluitend op `record.game == profile.game`; het `cyberpunk2077`-profiel toont dus geen Fallout-mods en een lege lijst meldt `no mods for game '<game>' in the store`.
- **Knoppenrij**: de Mods-knoppen (`Refresh`, `Deploy`, `Purge`, `Sync Plugins`, `Add Mod...`, `New Profile...`, `View: Load Order/Category`, `Collections...`, `Nexus...`, `Materials...`) gebruiken een responsieve layout: de breedte schaalt mee en bij een smal venster wrappen ze naar meerdere rijen; de modlijst schuift dan automatisch omlaag. Korte labels/afkapping voorkomen overlap.
- **Zoeken (Ctrl+F)**: druk in het Mods-werkblad op `Ctrl+F` (of klik op het zoekveld boven de knoppen) om mods te zoeken. Typen filtert live op naam, mod-id, laadvolgorde-categorie, Nexus-categorie en Nexus-bestandsnaam; meerdere woorden moeten allemaal matchen (AND, hoofdletterongevoelig). De titel toont `(X match(es) of Y mod(s))` en de statusregel het aantal matches; `↑`/`↓`/wiel scrollen, `Enter`selecteert de eerste match en scrollt ernaartoe, `Backspace` wist een teken, `Esc` wist de zoekopdracht en sluit het zoekveld. Tijdens zoeken blijven categorieën uitgeklapt zodat alle treffers zichtbaar zijn; klikken op de modlijst laat het zoekveld los maar houdt het filter actief tot `Esc`. `Ctrl+F` opnieuw focust het zoekveld weer.
- **Drag-and-drop laadvolgorde**: sleep een ingeschakelde modregel omhoog of omlaag binnen dezelfde categorie. **Auto-scroll:** kom je tijdens het slepen in de bovenste strook van het venster (boven de lijst + 48 px) of in de onderste ~56 px van het venster, dan scrolt de modlijst automatisch verder (1 regel per ~45 ms) tot je de cursor terug in de lijst beweegt of de rand van de lijst bereikt. Een groene lijn toont of hij vóór of ná de mod onder de cursor komt; de ghost-tekst toont `Drag '<naam>' within <categorie>`. Alleen droppen op een ingeschakelde mod in dezelfde categorie werkt; de volgorde wordt direct in het profiel opgeslagen en de lijst ververst (`moved '<mod>' before/after '<doel>' in load order`). `Esc` of buiten de lijst loslaten annuleert. Tussen categorieën verplaatsen blijft via het rechtermuis-menu `Set category...` + `Move earlier/later`.
- **Nexus-downloads (`Nexus...`)**: de knop `Nexus...` in de Mods-toolbar (of `--open-nexus`) opent de Nexus Download-dialoog. Plak een `nxm://...` link of een Nexus mod-pagina-URL (`https://www.nexusmods.com/fallout4/mods/<id>...`) of kortweg `domain:mod_id[:file_id]`. `Fetch`/`Tab` haalt de bestandenlijst van de mod op via de Nexus API (API-key nodig; toont file-id, naam, categorie en grootte); kies een bestand met `↑`/`↓` of klik en druk `Enter`/`Download`. Bij een directe `nxm://` link downloadt `Enter`/`Download` meteen. De taak draait op de achtergrond; daarna wordt het archief in de store geïmporteerd, aan de geselecteerde profielgame gekoppeld en in het geselecteerde profiel ge-enabled (FOMOD-defaults worden gemeld; `nxm://.../collections/...` installeert de collectie). Bij een mod-download haalt ModSmith automatisch de echte Nexus mod-categorie op via GraphQL (`mod(gameId, modId)`), bewaart die als `nexus_category` en mapt hem via de categorietabel naar de laadvolgorde-categorie als de mod nog geen expliciete categorie heeft; de statusregel toont de categorie. Mislukt het ophalen, dan wordt de download niet afgebroken. Voor gratis Nexus-accounts is een geldige `nxm://` link met key/expires/user_id nodig; zonder credentials kan de Nexus API een download weigeren (Premium/API-key of nxm-link). Fouten en voortgang staan in de dialoog/statusregel; `Esc` sluit de dialoog terwijl een lopende taak op de achtergrond afrondt.
- **Collections & Downloads...**: de knop `Collections...` opent een modale dialoog (of start direct met `--open-collections`). Bovenaan staat de geïnstalleerde collectie van het geselecteerde profiel (naam, slug, revisie, aantal manifest-mods, installatietijd en domein) uit `state/collections/<profiel>.json`. Daaronder kun je een collectie-slug of Nexus-URL (`https://www.nexusmods.com/.../collections/<slug>` of `nxm://...`) typen; `Tab` schakelt **Optional** en `Enter` of **Install** start `collections::install_collection` met downloads (optioneel meenemen) in een achtergrondthread zodat de GUI responsief blijft. De statusregel en het dialoog melden aantallen geïnstalleerd/hergebruikt/overgeslagen/fouten en eventuele FOMOD-defaults; daarna worden mods en collectiestatus ververst. Terwijl de installatie loopt blokkeren Mods-acties (deploy/purge/toggle/Play) met een melding; het venster kan wel dicht (`Esc`) en de footer-status toont het eindresultaat.
- **Check (dry-run)**: de knop **Check (dry-run)** linksonder in de collectiedialoog inspecteert de ingevulde collectie via de Nexus API zonder iets te downloaden of te installeren (draait op de achtergrond; GUI blijft responsief). De melding toont naam, slug, revisie, aantal mod-bestanden (required/optional) en hoeveel er met de huidige Optional-schakelaar verwerkt zouden worden in het geselecteerde profiel; daarna kun je direct **Install** kiezen. Fouten/waarschuwingen komen in de dialoog- en statusregel.
- **Collectie-instellingen**: bij installatie worden de **INI Tweaks** van de collectie (`INI Tweaks/*.ini`, doelbestand uit de bestandsnaam zoals `... [Fallout4.ini]`) voor Fallout 4 automatisch toegepast op de Proton-prefix (`Documents/My Games/Fallout4`) met `.modsmith.bak`-back-ups; de toegepaste bestanden/keys staan in `ini_tweaks_applied` en worden in de GUI-melding en collectiestatus (`N INI tweak(s)`) getoond. Ook genomen: FOMOD-keuzes uit de collectie, mod-fasevolgorde, Nexus-categorieën, `dinput`-deploy-root en de pluginvolgorde + enabled/disabled-vlaggen (`Plugins.txt`-sync).
  - **modRules (FO4)**: `before`/`after`-regels zijn **harde laadvolgorde-constraints en gaan vóór de categorie**: ook regels tussen verschillende categorieën worden toegepast (regels eerst, daarna onze categorie voor vrije mods, daarna de bestaande volgorde). De opgeloste edges worden opgeslagen in `mod_order_edges` en gebruikt door deploy, `plugins sync`, `profiles order`, de GUI-lijst en `collections rules`. `conflicts` leveren een waarschuwing op als beide mods aanwezig zijn. **Waarschuwingen blokkeren de rest niet**: alleen regels die een mod betreffen die een echte warning gaf (niet-geïnstalleerde tegenpartij, conflict of cyclus) worden voor die mod genegeerd, terwijl alle overige regels en de normale laadvolgorde gewoon worden toegepast; bij een cyclus worden alleen de regels van de mods in de cyclus weggehaald en wordt de rest gesorteerd. Een categorie is puur administratief: een onbekende Nexus-categorie wordt op `UNCATEGORIZED` gezet en geeft géén warning. Alle meldingen staan in `mod_rule_warnings`/`mod_rule_conflicts`; toegepaste regels in `mod_rules_applied`. Bestaande collecties hertoepassen: `modsmith --json collections rules --profile <profiel> [--dry-run]` (slaat edges en warnings op in de collectiestate).
  - **pluginRules (FO4)**: tijdens `plugins sync` worden de LOOT-achtige `pluginRules` van de geïnstalleerde collectie toegepast op de managed plugins: per-plugin `after`/`req`/`requires`, `group`-lidmaatschap en `groups[].after` (transitief), met stabiele topologische sortering. Ook hier geldt isolatie per plugin: bij een condition, `inc`/`incompatible` of cyclus worden alleen de regels van de betrokken plugin(s) genegeerd (met melding), terwijl de overige regels en de basis-/laadvolgorde worden toegepast; de sync faalt nooit op rules. `collectionConfig.excludePluginRules: true` slaat de regels over. Aantallen/warnings staan in `PluginsSyncReport.plugin_rules_applied`/`plugin_rule_warnings` en worden in de collectiestate bewaard. De top-level `plugins`-lijst blijft de basisvolgorde en enabled/disabled-vlaggen leveren.
  - **Visuele warnings**: de Collections-dialoog toont een opvallend oranje warnings-paneel (`! COLLECTION WARNINGS (N) - regels van betrokken mods genegeerd; rest/loadorder toegepast`) met de eerste regels en past de downloads-lijst daarop aan; de toolbar-knop `Collections` kleurt oranje met `[!]` zolang er collectie-warnings openstaan. Warnings van `modRules` en `pluginRules` worden in `state/collections/<profiel>.json` bewaard (`mod_rule_warnings`, `mod_rule_conflicts`, `plugin_rule_warnings`) en zijn dus ook na heropenen van de GUI zichtbaar.
  - **File-based load orders (CP2077)**: `loadOrder` en `fbLoadOrders` worden bij installatie omgezet naar `CollectionState.file_load_orders`. Voor Cyberpunk 2077 wordt `cyberpunk2077-archive` (of een legacy `loadOrder`) bij **Deploy** geschreven naar `archive/pc/mod/modlist.txt`: ingeschakelde collectie-entries die in het profiel gedeployed zijn komen eerst in de opgegeven volgorde (eerste wint), daarna alle overige gedeployde `.archive`-bestanden in ASCII-volgorde. Een bestaande `modlist.txt` wordt vóór de eerste schrijf geback-upt en bij **Purge** teruggezet; deploy-manifest en JSON-rapport (`generated_files`, `load_order_warnings`) tonen `create`/`update`/`write+backup`/`unchanged`/`restore_backup`. Een door een mod meegeleverde `modlist.txt` wordt niet overschreven (warning). `cyberpunk2077-redmod` wordt toegepast als `V2077/modlist.txt`; overige niet-ondersteunde orders worden bewaard maar niet toegepast (duidelijke warning); `tools` worden genormaliseerd bewaard als `collection_tool_defs`/`collection_tools` en alleen expliciet uitgevoerd (zie hieronder). Ongeldige of dubbele tooldefinities komen in `load_order_warnings`; alle waarschuwingen worden getoond in het Collections-warningpaneel en zijn via `--json collections install`/`deploy` beschikbaar.
  - **Collection tools (expliciet uitvoeren)**: de `tools`-array van een collectie (`name`/`exe`/`args`/`cwd`/`env`/`shell`/`detach`/`onStart`) wordt geparsed en bewaard in de collectiestate (naast de ruwe manifest). Installatie en deploy starten nooit automatisch een tool. `modsmith --json collections tools --profile <profiel> [--game-path <map>]` toont de genormaliseerde definities met opgeloste `resolved_exe`/`resolved_cwd`, runner (`native`/`shell`/`proton`) en of het executable bestaat. `modsmith --json collections run-tool --profile <profiel> "<naam>" [--game-path <map>] [--prefix-path <prefix>] [--dry-run] [--yes] [--wait|--detach]` start één tool; echt uitvoeren vereist expliciet `--yes` (zonder `--yes` of met `--dry-run` wordt niets gestart). Relatieve `exe`/`cwd` worden tegen de game-installroot opgelost; `env` wordt meegegeven; `cwd` valt standaard terug op de executable-map. Windows-tools (`.exe`/`.com`/`.bat`/`.cmd`) draaien via Proton (`proton run <exe> ...`, batchbestanden via `cmd.exe /c`; Proton via `MODSMITH_PROTON` of automatische Steam-detectie; `STEAM_COMPAT_DATA_PATH` uit `--prefix-path` of `compatdata/<appid>`); native tools draaien direct of via `sh -c` bij `shell: true`. Standaard wacht ModSmith op afloop, tenzij de tool `detach: true` heeft of `--detach` is gegeven; `--wait` forceert wachten. Het rapport (`CollectionToolRunReport`) bevat `runner`, `dry_run`, `launched`, `detached`, `pid`, `exit_code`, `success`, `display`, `output`; een niet-nul exitcode laat de CLI met exitcode 1 en de tool-output in de foutmelding eindigen.
  - **GUI Collection Tools**: de Collections-dialoog heeft een vijfde knop **Tools...** (ook `studio-gui ... --open-collection-tools` opent deze direct). De modale Collection Tools-dialoog toont de tools van het geselecteerde profiel; `↑`/`↓`, muiswiel of klik kiest, **Run...**/`Enter` vraagt om bevestiging (tweede keer `Enter`/klik start de externe tool), `Esc` annuleert bevestiging of sluit. Ontbrekende executables worden geweigerd; tijdens een run toont de knop `...` en blokkeren sluiten/starten tot de taak klaar is. `onStart: "hide"`/`"hide_recover"` verbergt het ModSmith-venster terwijl de tool loopt en herstelt/focust het na afloop (ModSmith heeft geen systeemtray; beide herstellen na exit); `onStart: "close"` start de tool detached en sluit ModSmith daarna. `detach`/wachten en foutmeldingen volgen dezelfde core-runner als de CLI.
  - **CP2077 INI-tweaks**: collectie-INI-bestanden (`INI Tweaks/... [rendering.ini].ini`) worden voor Cyberpunk 2077 toegepast op de configuratiebestanden in de game-install (`engine/config/platform/pc/` heeft voorrang, daarna `engine/config/base/`, `r6/config/`, `bin/x64/`); bestaande bestanden krijgen een `.modsmith.bak`-back-up en ontbrekende doelen verschijnen als `ini_tweak_warnings` (installatie loopt door). Ook portability-import en MO2/Vortex-import hertoepassen CP2077-tweaks.
  - **CP2077 REDmod-volgorde en -deploy**: `fbLoadOrders` met id `cyberpunk2077-redmod` wordt opgeslagen en bij **Deploy** geschreven naar `V2077/modlist.txt` (CRLF; gedeployde REDmods in collectievolgorde, overige gedeployde `mods/<naam>`-mappen ASCII erachter; disabled/ontbrekende entries overgeslagen met warning). Zodra er REDmod-mappen in `mods/` gedeployed zijn, wordt `V2077/modlist.txt` altijd gegenereerd (ook zonder collectievolgorde, ASCII-default). Bestaande `V2077/modlist.txt` wordt geback-upt en bij **Purge** hersteld; een door een mod meegeleverd bestand wordt niet overschreven.
  - **REDmod-compilatie (Proton)**: als `tools/redmod/bin/redMod.exe` en `tools/redmod/metadata.json` aanwezig zijn, voert **Deploy** na het schrijven van de bestanden automatisch `proton run redMod.exe deploy -reportProgress -root <game> -rttiSchemaPath=<metadata> -modlist=<V2077/modlist.txt>` uit met `STEAM_COMPAT_DATA_PATH=<...>/compatdata/1091500` (Proton-script automatisch uit Steam-bibliotheken of `MODSMITH_PROTON`). De paden voor `redMod.exe` worden als Windows `Z:\...`-paden meegegeven. Het resultaat staat in `OperationReport.redmod_deploy` (`attempted`, `success`, `tool_installed`, `runner`, `exit_code`, `output`, `warnings`); ModSmith leest ook `tools/redmod/bin/REDmodLog.txt` in `output` en behandelt `[REDMod][Error]`/`failed`/ongeldige root als fout, ook als `redMod.exe` exitcode 0 geeft. De GUI toont `REDmod deploy done` of de fout en **Play** start het spel niet als de REDmod-deploy faalt. Ontbreekt de REDmod-tool of Proton, dan gaat Deploy verder met een duidelijke warning (de volgorde staat wel in `V2077/modlist.txt`). Bij een pure herordening van dezelfde REDmods wist Deploy eerst `r6/cache/modded` (redMod merkt alleen een volgorde-wissel niet zelf op; `generated_files` toont `reset`). **Purge** verwijdert de door REDmod gegenereerde `r6/cache/modded` (actie `remove`, of `would_remove` bij dry-run).
  - **Nog niet toegepast**: INI-tweaks voor Starfield.
- **Downloads**: de dialoog toont alle archieven onder `<data>/downloads` (grootte + relatief pad). Klik een rij om te selecteren; **Import selected** importeert het archief via dezelfde flow als `Add Mod...` (FOMOD-defaults worden gemeld); **Delete selected...** vraagt bevestiging (`Enter`/`Y` = verwijderen, `Esc`/`N` = annuleren) en verwijdert alleen bestanden binnen de downloads-map (lege submappen worden opgeruimd); **Refresh** herlaadt de lijst. Muiswiel en `↑`/`↓` scrollen de lijst; `Esc` sluit de dialoog.
- **Play-knop per profiel**: elke profielrij heeft rechts een groene **Play**-knop. Klik erop om in één keer: het profiel te deployen, voor Fallout 4 `Plugins.txt`/`UserDownloadedContent.txt` te synchroniseren, en daarna het spel via Steam te starten (`steam -applaunch 377160` voor FO4; `steam -applaunch 1091500 -modded` voor CP2077 wanneer REDmod-tooling (`REDprelauncher.exe` + `tools/redmod/bin/redMod.exe`) aanwezig is of er REDmods gedeployed zijn, anders `steam -applaunch 1091500`; fallback `steam.sh` of `steam://run/1091500//-modded` / `steam://rungameid/...`). Dezelfde flow is headless beschikbaar als `modsmith --json play --profile <profiel> [--game-path <map>] [--prefix-path <prefix>] [--dry-run]`. De taak draait op de achtergrond zodat de GUI niet vastloopt; de knop toont `...` en de statusregel meldt deploy-/sync-/startresultaten. Bij een deploy-conflict, REDmod-fout of sync-fout wordt het spel niet gestart en staat de fout in de statusregel.
- **Profiel verwijderen**: rechtermuisklik op een profiel in de lijst → **Delete profile...** (bevestigingsmodal `Enter`/`Y`; geweigerd zolang het profiel gedeployde bestanden heeft — purge eerst).
- **Links**: de profielen uit de store (`profiles`-lijst, met game en aantal mods). Klik een profiel om het te selecteren. Het laatst gekozen profiel wordt bewaard in `studio-gui.json` (`last_profile`) en bij de volgende start automatisch geselecteerd; als er nog geen geschiedenis is, kiest hij het profiel met de meeste mods (of anders het eerste). De zijbalk is standaard **gepind** open; klik op de **P-knop** rechtsboven in de zijbalk om los te pinnen. Losgepind klapt de zijbalk na gebruik in tot een smalle strook links; beweeg de muis naar de linkerrand om hem weer te laten verschijnen (hover-peek). De modlijst schuift dan mee zodat je gefocust kunt werken.
- **Rechtsboven**: knoppen `Refresh`, `Deploy`, `Purge`, `Sync Plugins`, `Add Mod...`, `New Profile...`, `View: Load Order/Category`, `Collections...`, `Nexus...`, `Materials...`.
  - `Add Mod...` opent een padprompt voor een `.zip`/`.7z`/`.rar` archief; de core importeert het in de store (FOMOD-valkuilen worden automatisch met defaults afgehandeld en gemeld). Daarna verschijnt de mod in de lijst.
  - `New Profile...` vraagt `<naam> [game]` (game default `fo4`) en maakt het profiel aan; het nieuwe profiel wordt direct geselecteerd.
  - `Deploy` draait `deploy::deploy` zonder force (conflicten melden zich als fout in de statusregel; er wordt niets overschreven).
  - `Purge` vraagt eerst om bevestiging (`Enter`/`Y` = purgen, `Esc`/`N` = annuleren) en draait daarna `deploy::purge`.
  - `Sync Plugins` draait `plugins::sync_plugins` voor Fallout 4-profielen.
- **Modlijst en weergave**: standaard gegroepeerd per laadvolgorde-categorie (`UNCATEGORIZED` t/m `OVERWRITE`), met een categoriekop (`> FOUNDATION (3)`) en per mod een **laad-volgnummer** (`#1`, `#2`, ...) voor ingeschakelde mods; uitgeschakelde mods staan onderaan hun categorie met `--`. De hash/ID-kolom is verwijderd. Met de knop **`View: Load Order`** (huidige weergave: categorieën) / **`View: Category`** (huidige weergave: platte laadvolgorde) — of Settings-rij `Mods list: group by category` — wissel je tussen categorieweergave en een vlakke laadvolgorde-weergave (ingeschakelde mods genummerd `#1`, `#2`, ... op effectieve volgorde, daaronder een `DISABLED`-kop met de rest; in die weergave staat de categorietag rechts). De categorieweergave is óók laadvolgorde: de categorieën staan in de vaste laadvolgorde (UNCATEGORIZED → FOUNDATION → ... → OVERWRITE) en binnen elke categorie staan de mods op effectieve volgorde; de `#n`-nummers lopen gewoon door over de categorieën. De knop toont dus waar je naartoe schakelt; de titel boven de lijst toont de huidige sortering (`sorted by category` / `sorted by load order`). Klik op een **categoriekop** (`[-] FOUNDATION (3)`) om die categorie in of uit te klappen; ingeklapt toont de kop `[+] ...` met het totale aantal mods. De in-/uitklapstatus wordt onthouden in `studio-gui.json` (`collapsed_categories`) en dus ook na herstart toegepast. Klik op een modregel om die mod te **selecteren** (highlight); klik op het **[x]**-vakje om de mod in het geselecteerde profiel te enablen/disablen. Disablen parkeert direct actieve DLL's via `deactivate_mod_dlls`. De vaste hintregel boven de knoppen is vervangen door een tooltip: zodra je met de muis de modlijst binnengaat verschijnt 2 seconden een hover-uitleg met selecteren/toggelen/rechtermuis-menu en de Ctrl +/-/0 fonttoetsen; de lijst verlaten en opnieuw binnengaan toont hem opnieuw.
- **Lettergrootte**: profielnamen en modnamen in dit werkblad staan standaard op **14 px** (meta-regels 12 px); met **Ctrl + / Ctrl -** (alleen in het Mods-werkblad, niet in Studio) wijzig je de grootte in stappen van 1 px (7-24 px), **Ctrl+0** zet terug naar 14 px. De rijhoogte schaalt mee, en de waarde wordt bewaard in Settings (`Mods/profiles font size (px)`).
- `F5` ververst de lijsten, het muiswiel scrollt de modlijst, de statusregel onderaan toont resultaten/fouten. `Ctrl+B` (Build Mod), `File → Open/...` en `File → Settings...` schakelen automatisch naar Studio waar hun dialogen wonen.
- Nog niet in dit werkblad: collectie-inspectie/dry-run vóór installatie, download-direct vanaf een mod-URL en drag-and-drop volgorde (blijven CLI).

## 7k. Logo en applicatie-icoon

Het logo staat in `assets/modsmith-logo.png` (1254 x 1254 RGBA, transparante achtergrond), met geschaalde iconen `modsmith-logo-512/256/128/64/32/16.png` en `assets/modsmith.ico` voor Windows. `studio-gui` embedt het 128px-icoon: het logo staat 20 x 20 px links in de topbar vóór het woord `File` en wordt via `winit::window::Icon` als venstericoon gezet (op Wayland bepaalt de desktop/.desktop-integratie het taakbalkicoon; de PNG's en het `.ico` staan klaar voor packaging).

## 7l. Studio: File > New (lege mannequin) en kleding importeren uit mods

- **File → New (empty mannequin) (Ctrl+N)**: start een nieuw leeg outfit-project met de geladen preview-mannequin en zet de mannequin terug op zijn **game/body-preset** (de preset die bij het starten automatisch is gekozen, of `--mannequin-preset <naam>`; zie 7e). Zo behoudt een lege mannequin de ingestelde spelbody-vorm in plaats van een outfit- of testpreset. (Start de GUI met `--mannequin-set <BodySlide-set>` om een body te zien; zonder mannequin blijft de viewport leeg met een melding.) De outfit heeft nul shapes/sliders; de titel toont `New Outfit` en de projectmap wordt pas aangemaakt bij de eerste import (`<data>/studio/new-outfit-<timestamp>`). `Export NIF`, `Build Mod...`, `Save Project As` en `Conform` weigeren netjes tot er kleding is geïmporteerd.
- **File → Import Clothing... (Ctrl+I)**: opent een modale importdialoog. Bovenaan staan alle `.nif`-bestanden uit de geïnstalleerde ModSmith-storemods (`[modnaam] Meshes/...nif`); typ om te filteren op mod/pad, `↑`/`↓` kiest, `Enter` of **Import** importeert, `Esc`/Cancel sluit. Je kunt in het filterveld ook direct een `.nif`-pad (of `~/...`) plakken en `Enter` geven; dat bestand wordt dan direct geïmporteerd. Muisklik op een rij selecteert; muiswiel scrollt.
- **Importgedrag**: de eerste import in een leeg project maakt een zelfstandig BodySlide-formaat project (`SliderSets/*.osp`, `ShapeData/.../<naam>.nif`, `SliderPresets/`) met alle shapes uit de gekozen NIF als **statische** shapes (geen sliderdata/OSD). Volgende imports in een project zonder sliders voegen shapes toe aan dezelfde bron-NIF en `.osp` (botsende shapenamen krijgen `_2`, `_3`, ...); een project met BodySlide-sliders vraagt eerst om File → New. De bronmap van de NIF wordt toegevoegd aan de textuurzoekpaden (naast `--texture-dir`/`--texture-ba2`), zodat textures uit dezelfde mod direct in de preview verschijnen. In Sliders-modus staat bij een statisch project `STATIC - no sliders; TAB: Edit`; met `Tab` ga je naar Edit (sculpten/verwijderen/conform), Weights en daarna Build Mod/Export NIF; de mannequin blijft altijd preview-only en wordt nooit geëxporteerd.
- **File → Load Preset... (Ctrl+L of `L`, of klik de PRESET-balk boven de sliderlijst)**: opent een presetkiezer met alle geladen presets uit de project-/BodySlide-mappen (`[set] naam (N waardes)`; de actieve preset heeft een `*`). Bovenaan staat het doel: bij een leeg/statisch project zonder sliderdata wordt de preset op de **mannequin** toegepast en geldt hij meteen als de game/body-preset (en wordt de File → New-snapshot bijgewerkt); bij een project met sliders wordt de preset op de **outfit** toegepast (eerst defaults, dan de presetwaarden; undo/redo blijft werken en gedeelde sliders lopen mee naar de mannequin). `↑`/`↓` kiest, typen filtert op presetnaam/set, `Enter` of **Load** laadt, `Esc`/Cancel sluit; muisklik/wiel werken ook. Presets die bij het doel passen staan bovenaan; ontbrekende slidernamen of een afwijkende preset-set worden in de statusregel gemeld. `--open-preset` start de dialoog direct (screenshots/agents).
  - **Browse... (preset importeren)**: de knop **Browse...** linksonder in de presetkiezer opent een padprompt (`~/Downloads/` voorgesteld). Vul het pad naar een BodySlide-preset `.xml` in (bijv. uit een mod of download) en druk `Enter`: de XML wordt gevalideerd (`<Preset>`-entries vereist), geïmporteerd als kopie in `<project>/SliderPresets/<naam>.xml` en de presetkiezer heropent met de eerste geïmporteerde preset geselecteerd zodat je direct op `Enter`/Load kunt drukken. Bestaande bestanden worden **nooit overschreven**: bij een naamconflict wordt `_2`, `_3`, ... toegevoegd. Fouten (bestand niet gevonden, ongeldige XML, geen presets) verschijnen in de dialoog/statusregel; `Esc` in de padprompt annuleert.
- **CLI (headless)**: `modsmith --json studio import-clothing --out-dir <projectmap> --name "New Outfit" --nif <bestand.nif>` maakt zo'n project; voeg `--append --name "New Outfit"` toe om nog een kledingstuk toe te voegen.

## 7m. Material Swap (beginnersvriendelijk, Fallout 4)

Materiaalwissel zonder NIF- of plugin-kennis: kies een outfit/weapon-NIF, bekijk de materiaalslots met preview-swatches, kies een `.bgsm`/`.bgem` uit de gescande materiaalbibliotheek en maak in één klik een nieuwe mod. Er zijn twee modi:
- **Static NIF swap** (standaard): Fallout 4-meshes verwijzen via `BSLightingShaderProperty` naar een materiaalbestand; de swap herschrijft die verwijzing in een kopie van de NIF en bundelt het materiaal + textures. Geen plugin nodig; het origineel blijft onaangeroerd.
- **Workbench skin (dynamisch)**: maakt een `MSWP` + `OMOD`-plugin (`pwMaterialSwaps` ADD) met attach-point/mod-association-keywords en een Armor Workbench-recept voor de skin. Standaard komt er een nieuw craftbaar kledingstuk (ARMO/ARMA + chemie-station-recept) bij dat naar de **originele** NIF verwijst (met automatisch gevonden first-person model); met een **bestaande ARMO-override** pas je de skin direct toe op een bestaand armor-record zonder nieuw item. De NIF zelf wordt niet gekopieerd/herschreven.

De swap heeft een **eigen tabblad Materials** in de topbar (`Mods | Studio | Materials`; alleen zichtbaar bij Fallout 4-profielen) met een eigen live 3D-preview, zodat de Studio-preview/mannequin niet wordt aangeraakt.

**GUI**
- **Materials-tab**: klik bovenin op **Materials** (of start met `--start-workspace materials`). Vanuit **Studio** schakelt `File → Material Swap... (Ctrl+M)` naar deze tab en gebruikt de huidige outfit-NIF van het project (mesh-pad uit `OutputPath`/`OutputFile` van de set). Vanuit **Mods** selecteer je eerst een modregel en klik je op de toolbar-knop **Materials...**; de tab pakt het eerste (hoofd-)NIF uit de mod (`_1st`-varianten worden overgeslagen als er een gewone NIF is) en gebruikt het relatieve pad onder `Meshes/` voor de nieuwe mod. **Verwante NIF's in dezelfde map** (bijv. `Outfit.nif` + `Outfit_1st.nif` of `1stPersonFemaleBody.nif`) die dezelfde te vervangen materialen gebruiken, worden automatisch als extra swap-doelen meegenomen en in dezelfde mod gezet; de header meldt `+ N sibling NIF(s)`. Zonder doel toont de tab een korte instructie.
- **Indeling**: linksboven een **live 3D-preview** (bij een Studio-doel: de huidige outfit + zichtbare paspop; bij een Mods-doel: de shapes uit het hoofd-NIF) waarop het gekozen vervangingsmateriaal direct wordt toegepast; daaronder **1. SLOT** (shape(s) + huidig materiaal + originele 4×4 swatch, pijl `>` en vervangings-swatch zodra je een materiaal koos). Rechts **2. MATERIALS** (gefilterde bibliotheek met swatch, naam, bronmod, diffuse-bestandsnaam en formaat). De bibliotheek scant standaard de Fallout 4 Data-map en de Fallout 4-mods in de ModSmith-store; extra mappen geef je mee met `--material-root <map>` (herhaalbaar). Onderaan staan twee toggles — **Enable in profiel** en **Static NIF / Workbench skin** — plus **APPLY & INSTALL** en **CLEAR**; de header toont het doel en resultaat/waarschuwingen. Staat de Workbench-toggle aan, dan toont de samenvatting `workbench skin (MSWP/OMOD plugin)` en bouwt `APPLY & INSTALL` de dynamische variant in plaats van een statische NIF-swap. In Workbench-modus opent **`E`** een prompt voor een bestaande armor-override (`<plugin>[:0xFormID|editor-id]`, leeg = wissen); de plugin-keuze wordt in de samenvatting getoond. Nieuwe craftbare items nemen automatisch een sibling first-person NIF (`_1st.nif`, `1stPerson...`, `F...1st...`) uit dezelfde map mee als die dezelfde originele materialen gebruikt; dit staat als `first-person '...'` in het succesbericht.
- **Bediening**: klik een slot, klik daarna een materiaal in de bibliotheek om het direct aan dat slot toe te wijzen; de swatches van origineel en vervanging staan naast elkaar in de slotrij en de **3D-preview** laat de outfit/het wapen direct met het nieuwe BGSM/BGEM zien (diffuse/normal/specular van het materiaal worden daarvoor geladen; de preview gebruikt eigen buffers/textures en raakt de Studio-scene niet aan). `Tab` wisselt tussen slotlijst → filter → bibliotheek → install-toggle → workbench-toggle → **APPLY & INSTALL** → **CLEAR**; `↑`/`↓` kiest (in de bibliotheek assignt `Enter` het gekozen materiaal), typen in het filterveld filtert live, `Backspace` wist een teken, `Esc` of **CLEAR** wist de toewijzingen. De toggle `[x] Install & enable in profile: <profiel>` (standaard aan als er een Fallout 4-profiel is) enabelt de nieuwe mod direct in het gekozen/FO4-profiel; de mod wordt altijd als zip in de store gezet.
- **Uitvoer**: één nieuwe store-mod met daarin de swapped NIF('s) op `Data/<mesh-pad>` (hoofd-NIF + automatisch gevonden sibling-NIF's), het gekozen `.bgsm`/`.bgem` op `Data/Materials/...`, en de textures waarnaar het materiaal verwijst op `Data/Textures/...` (voor zover die via de zoekpaden/BA2's gevonden worden). Ontbrekende textures staan in `missing_textures`; textures die al in de game/BA2's zitten hoeven niet gebundeld te worden. Na succes blijft de tab open met een groene succesmelding, worden de toewijzingen gewist en meldt de statusregel mod-id/naam, aantal shapes/materials/textures en eventuele ontbrekende textures; het bronproject/de bronmod en de Studio-preview blijven ongewijzigd (de nieuwe mod overschrijft via deploy). `--open-materials` start de Materials-tab direct (screenshots/agents).

**Workbench skin: wat de plugin bevat en hoe je het in-game gebruikt**
- In de mod-zip komen: `Data/<plugin>.esl` (of `.esp`), het/de vervangingsmateriaal(en) op `Data/Materials/...` en de textures op `Data/Textures/...`; de doel-NIF wordt **niet** meegestuurd of gewijzigd. De bronmod die de NIF levert moet dus geïnstalleerd, enabled en gedeployed blijven.
- De plugin bevat: `MSWP` (origineel materiaal → vervangingsmateriaal, paden relatief t.o.v. `Data\Materials`), `KYWD` attach point (`TNAM=2`, label bijv. `Appearance`) en mod association (`TNAM=5`), een armor-`OMOD` met `Form Type=ARMO`, attach point, `MNAM` = mod-association keyword en één `FormID,Int`-property `MaterialSwaps` (ADD, FormID = MSWP), en een `COBJ` voor de OMOD (Armor Workbench-recept; standaard gratis, of met `--workbench-component`).
- **Nieuw craftbaar item** (standaard): een `ARMO`/`ARMA`/`COBJ`-item voor het chemistry station (standaard 4× cloth) met de attach-point-keyword in `APPR`, de mod-association-keyword in `KWDA` en `ARMO`-naam/`FULL` gelijk aan `--workbench-item`. Het `ARMA`-record verwijst naar het bronmodel en eventueel automatisch gevonden first-person model(len) (`MOD4`/`MOD5`); expliciet instelbaar met `--workbench-first-person <mesh-pad>` en `--workbench-first-person-female <mesh-pad>`, automatische detectie uit met `--no-auto-first-person`. Zonder first-person model volgt alleen een warning (de plugin wordt wel geschreven).
- **Bestaande ARMO-override** (`--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]` of GUI `E`): in plaats van een nieuw item wordt het bestaande `ARMO`-record uit de bronplugin overgenomen (alle velden/subrecords en record-flags blijven behouden) en uitgebreid met de nieuwe `ma`-keyword in `KWDA` (met bijgewerkte `KSIZ`) en `ap`-keyword in `APPR`; de bronplugin (met diens eigen masters) wordt als master toegevoegd en de nieuwe eigen FormID's verschuiven mee (eigen mod-index = aantal masters; bv. `0x02000800` bij één extra master). Er wordt géén nieuw `ARMO`/`ARMA`/item-recept aangemaakt; de bestaande `ARMA`/first-person modellen van het doelitem blijven dus intact. De skin verschijnt direct bij de Armor Workbench van dat bestaande item. De bronplugin moet geïnstalleerd/enabled zijn (als master); voor een reguliere niet-ESM/ESL-ESP geeft de plugin een duidelijke warning (gebruik eventueel een `.esp`-uitvoer of ESM-flag). Zonder selector kiest ModSmith automatisch als de plugin precies één `ARMO` bevat; anders toont de fout de beschikbare FormID's/editor-ID's.
- In-game: na deploy + `plugins sync` (of via de GUI), craft bij een nieuw item eerst het item bij een chemistry station (naam = `--workbench-item`, default de `--install-mod`-naam) en ga naar de **Armor Workbench**; bij een bestaande ARMO-override ga je direct met dat bestaande item naar de **Armor Workbench**. Onder de slot `Appearance` (of je `--workbench-label`) zie je de skin (`--workbench-skin`, default de materiaalnaam) en kun je hem toepassen/verwijderen. De basislook blijft de originele NIF-materialen.
- De GUI gebruikt standaard namen: item `<bronmod> (<materiaal>)`, skin `<materiaal>`, label `Appearance`, plugin `ModSmith_<sanitized item>.esl`; de CLI geeft volledige controle via `--workbench-item`, `--workbench-skin`, `--workbench-label`, `--workbench-plugin`, `--workbench-component`.
- **Fusion/Complexiteit**: `--workbench` maakt standaard een nieuwe craftbare item-variant met dynamische skin-slot, of override een bestaande `ARMO` met `--workbench-existing-armor`. Een nieuwe ARMO kan een automatisch gevonden first-person model krijgen; een override behoudt het bestaande first-person model. `--workbench` kan niet samen met `--out` (er wordt geen NIF geschreven) en vereist `--install-mod`.

**CLI (headless/agents)**
```sh
modsmith --json studio materials scan [--root <mod/Data-map> ...] [--filter "coat"] [--game-path <FO4-map>]
modsmith --json studio materials inspect --nif <bestand.nif>
modsmith --json studio materials apply --nif <bron.nif> --replace "*=Adonis" \
    --root <mod-map> --mesh-path "Meshes/Armor/Coat.nif" --include-siblings \
    --install-mod "Coat Adonis Swap" --profile fallout4
modsmith --json studio materials apply --nif <bron.nif> --replace "Armor/Coat.bgsm=Coat_Red.bgsm" \
    --root <mod-map> --out gewijzigd.nif [--dry-run]
# Dynamische Workbench skin (MSWP/OMOD plugin + craftbaar item)
modsmith --json studio materials apply --nif <bron.nif> --replace "*=Adonis" \
    --root <mod-map> --mesh-path "Meshes/Armor/Coat.nif" --workbench \
    --install-mod "Coat Adonis Workbench" --workbench-item "Coat (Adonis)" \
    --workbench-skin "Adonis Skin" --workbench-label "Appearance" \
    --workbench-plugin "Coat_Adonis.esl" --workbench-component "001223C7:1" \
    --profile fallout4 [--dry-run]

# Bestaande outfit-ARMO overriden (geen nieuw item; plugin krijgt de bronplugin als master)
modsmith --json studio materials apply --nif <bron.nif> --replace "Armor/Coat.bgsm=Coat_Red.bgsm" \
    --root <mod-map> --mesh-path "Meshes/Armor/Coat.nif" --workbench \
    --workbench-existing-armor "ExistingOutfit.esl" \
    --install-mod "Coat ExistingOutfit Red" --profile fallout4 [--dry-run]
```
- `scan` parseert zowel binaire BGSM/BGEM (diffuse/normal/smooth-spec + overige textures) als Material Editor JSON (`.bgsm` met `sDiffuseTexture` e.d.) en toont per entry `data_path`, `name`, `format`, `source_label`, `diffuse`, `normal`, `specular` en alle `textures`.
- `inspect` toont per shape de ruwe materiaalverwijzing, de genormaliseerde `Materials/...`-vorm en de textuurpaden uit de NIF.
- `apply`: `--replace "<selector>=<vervanging>"` (herhaalbaar; selector `*`, een shape-naam of een materiaalpad; zonder `=` geldt de vervanging voor alle shapes). De vervanging mag een bestaand `.bgsm`/`.bgem`-pad, een `Materials/...`-pad uit de bibliotheek, of een eenduidige materiaalnaam zijn; bij meerdere matches met dezelfde naam volgt een ambiguous-fout met voorbeelden. `--out <bestand.nif>` schrijft alleen de swapped NIF (bestaand bestand overschrijven vereist `--yes`); `--install-mod <naam>` bouwt de Data-layout zip en zet die in de store (categorie via `--category`, standaard `OUTFITS & APPEARANCE`), met optionele `--profile` om te enabelen. `--mesh-path` is verplicht als het bronpad niet onder een `Meshes/`-map ligt; `--include-siblings` neemt bij `--install-mod` ook NIF's in dezelfde map mee die dezelfde te vervangen materialen gebruiken (bijv. `_1st.nif`); het JSON-rapport bevat dan `mesh_paths` en per NIF een entry in `swaps` (het oude `mesh_path`/`swap`-veld blijft de hoofd-NIF). `--no-bundle-textures` slaat texturen over (alleen materiaal + NIF); `--ba2 <bestand.ba2>` (herhaalbaar) laat textures uit archieven komen; `--dry-run` valideert en toont het plan (swap-report, mod_build-bestanden, library_size) zonder NIF/mod te schrijven. Met `--workbench` (alleen i.c.m. `--install-mod`, niet met `--out`) bouwt `apply` de dynamische Workbench skin: `--workbench-item <naam>`, `--workbench-skin <naam>`, `--workbench-label <label>`, `--workbench-plugin <bestand.esl|.esp>`, `--workbench-component <hex:count>` (herhaalbaar; leeg = gratis OMOD-recept), `--workbench-first-person <mesh-pad>`, `--workbench-first-person-female <mesh-pad>`, `--no-auto-first-person` en `--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]`; het JSON-resultaat bevat `workbench: true`, `mod_build.plugin_file`, `mod_build.first_person_male/female`, `mod_build.armor_override` (bij override), `mod_build.plugin.workbench_skin` (MSWP/OMOD/keyword/recipe-FormIDs + substituties), `mod_build.substitutions` en het pluginrapport met masters/record-signatures.
- **Beperkingen**: statische swap via NIF-verwijzing; dynamische swap via `MSWP`/`OMOD` in een nieuw craftbaar item (met automatisch first-person model indien een sibling-NIF met dezelfde materialen in dezelfde map staat) of als override van een bestaande `ARMO`. De dynamische plugin (nieuw en override) is met unittests, echte MO2/CBBE-dry-runs en structuurvalidatie gecontroleerd, maar nog niet in-game getest; voor een first-person outfit waarvan de first-person NIF in een andere map staat, geef het pad expliciet mee of gebruik de statische swap (GUI neemt same-folder sibling-NIF's automatisch mee, CLI met `--include-siblings`). De swatches en 3D-preview gebruiken dezelfde DDS-decoder (BC1/2/3/4/5, BC7 DX10 98/99 en uncompressed); ontbrekende of nog niet ondersteunde formaten (bijv. BC6H) tonen een fallback-swatch/effen kleur, maar het materiaal wordt altijd gewoon gebundeld.

## 7n. Eigen Fallout 4-locatie (GOG, custom install of Proton/Wine-prefix)

Standaard zoekt ModSmith Fallout 4 in Steam-bibliotheken (`~/.local/share/Steam`, `~/.steam/steam` en `steamapps/libraryfolders.vdf`) en gebruikt het de Proton-prefix `steamapps/compatdata/377160/pfx`. Heb je Fallout 4 via **GOG**, een eigen Wine/Proton-prefix of een afwijkende map geïnstalleerd, dan kun je de paden vastleggen. Dat werkt voor zowel de GUI als de CLI.

**Wat je nodig hebt**
- **Game-map**: de map met `Fallout4.exe` en `Data/` (of direct de `Data`-map). Bij GOG/Lutris is dit bijvoorbeeld `.../drive_c/Games/Fallout 4` of de Linux-map waar de game staat.
- **Proton/Wine-prefix**: de map die `drive_c` bevat (bij Steam: `.../steamapps/compatdata/377160/pfx`; bij Lutris/Wine: de prefix-map met `drive_c`). Hierin staan `Plugins.txt` (`drive_c/users/<gebruiker>/AppData/Local/Fallout4/Plugins.txt`) en de Fallout 4 INI's (`drive_c/users/<gebruiker>/Documents/My Games/Fallout4/`). ModSmith zoekt bestaande gebruikersmappen onder `drive_c/users/*` (dus ook een eigen Wine-gebruikersnaam naast `steamuser`); bestaan ze nog niet, dan valt hij terug op `steamuser`. Start de game eenmalig in die prefix zodat de mappen bestaan.
- **Launch-opdracht (optioneel)**: alleen nodig als je de **Play**-knop in de GUI wilt gebruiken zonder Steam. De opdracht wordt bij Play via `sh -c <commando>` uitgevoerd, nadat deploy en `plugins sync` klaar zijn. Leeg laten = standaard Steam-launch (`steam -applaunch 377160`). Voorbeeld: een eigen script dat Proton/Wine + F4SE start.

**GUI**
1. Open `File → Settings...`.
2. Scrol naar de drie rijen onderaan:
   - **Fallout 4 install path (Enter to set)**
   - **Fallout 4 Proton/Wine prefix path**
   - **Fallout 4 launch command (optional)**
3. Druk op `Enter` bij een rij, typ of plak het pad (of commando) en druk op `Enter`. Een leeg `Enter` wist de instelling en zet hem terug op auto-detectie; `Esc` annuleert.
4. De waarden worden direct bewaard in `<config>/game_paths.json` en gebruikt door **Deploy**, **Play**, **Sync Plugins**, Collections (INI Tweaks), materiaalbibliotheek en alle verdere acties. Het configpad staat onderaan het Settings-venster.

**CLI (headless/agents)**
```sh
# Bekijk huidige configuratie, env-overrides en de detectie-uitkomst
modsmith config show
modsmith --json config show

# Stel paden in (bestaan ze niet, dan geeft ModSmith een duidelijke fout)
modsmith --json config set \
    --fo4-game-path "/pad/naar/Fallout 4" \
    --fo4-prefix-path "/pad/naar/prefix" \
    --fo4-launch-command "/pad/naar/start-fallout4.sh"

# Eén of meer velden wissen (terug naar auto-detectie / Steam)
modsmith --json config set --clear-fo4-game-path
modsmith --json config set --clear-fo4-prefix-path --clear-fo4-launch-command
```
De configuratie staat in `<config>/game_paths.json` (`$MODSMITH_CONFIG_DIR/game_paths.json` of `~/.config/modsmith/game_paths.json`).

**Volgorde van voorrang**
- Game-map: `--game-path <map>` op een commando > `MODSMITH_FO4_PATH` > `game_paths.json` > Steam-auto-detectie.
- Prefix: `--prefix-path <prefix>` (bij `deploy`/`plugins sync`/`collections install`) > `MODSMITH_FO4_PREFIX` > `game_paths.json` > Steam-`compatdata/377160/pfx`.

`--game-path`/`--prefix-path` blijven dus handig voor een eenmalige override; `config set` is bedoeld voor blijvende instellingen (en is wat de GUI gebruikt). Controleer je instelling met `modsmith --json games detect` of `modsmith config show` (toont `install_dir`, `data_dir`, `prefix_dir` en `source`) en test daarna veilig met `deploy --dry-run` en `plugins sync --dry-run`.

## 7o. Mods met een onduidelijke archiefstructuur (Data-folder kiezen)

De meeste mods worden automatisch goed uitgepakt: één wrapper-map (`MyMod/Data/...`), losse `Data/`-bestanden en FOMOD-archieven worden herkend, en gemengde archieven zoals F4SE (`Data/...` plus loader-DLL/EXE in de root) worden gesplitst in data-root en game-root. Bij echt rommelige archieven — bijvoorbeeld meerdere varianten (`Variant A/Data`, `Variant B/Data`), een wrapper-map met README ernaast of een onbekende mapstructuur — vraagt ModSmith welke map de **Data-map** is, net als MO2.

**Wat ModSmith automatisch doet**
- Wrapper-mappen en `Data/`-mappen worden gestript tot de map met datafolders (`Meshes`, `Textures`, `Materials`, `Scripts`, `Interface`, `Sound`, `F4SE`, enz.) of plugins (`.esp`/`.esm`/`.esl`), `.ba2` en `fomod`.
- FOMOD-installaties blijven werken; de gekozen/automatische Data-root wordt als startpunt gebruikt.
- De gekozen root wordt opgeslagen in de modmetadata (`data_root` in `mods show`).

**GUI: Select Data folder**
- Bij `Add Mod...` (of import van een download) inspecteert ModSmith het archief. Heeft het één duidelijke root (of alleen verwante wrapper/Data-mappen), dan wordt direct geïmporteerd.
- Zijn er meerdere **onafhankelijke** kandidaten, dan opent de dialoog **Select Data folder in archive**:
  - bovenaan staan archiefnaam, formaat en een uitleg;
  - elke rij toont de map in het archief (bijv. `Variant A/Data`), of `(archive root)`, met het aantal bestanden, de herkende indicatoren (`.esp, meshes`, `fomod`, `mixed Data + game root`) en welke optie `[recommended]` is (de automatische keuze);
  - `↑`/`↓` of klikken selecteert, `Enter` of **Install** importeert met die Data-map, `Esc`/Cancel annuleert;
  - fouten (bijv. map verdwenen) blijven in de dialoog zichtbaar.
- Voor screenshots/agents: `studio-gui --open-archive <archief>` opent de dialoog direct (Mods-workspace).

**CLI (headless/agents)**
```sh
# Bekijk de kandidaten zonder te importeren
modsmith --json mods roots /pad/naar/variants.zip
modsmith mods roots /pad/naar/variants.zip

# Importeer met de gekozen Data-map ("" of "." = archief-root)
modsmith --json mods add /pad/naar/variants.zip --name "Variant B" --data-root "Variant B/Data"

# Zonder --data-root gebruikt ModSmith automatisch de aanbevolen root
modsmith --json mods add /pad/naar/variants.zip
```
- `mods roots` toont per kandidaat `path`, `files`, `score`, `indicators`, `recommended`, `has_fomod`, `mixed_data_root`, plus `auto_root` en `needs_choice`.
- `--data-root` accepteert een relatieve map binnen het archief (met `/` of `\`); paden met `..` of absoluut worden geweigerd. Een onbekende map geeft een duidelijke fout.
- Zonder `--data-root` kiest ModSmith de beste kandidaat als er geen directe data-indicatoren op de archief-root staan; bij twijfel is de GUI-dialoog de veilige route.

## 7p. Converteren naar CBBE Physics / 3BBB (Convert to Body)

Met **Convert to Body** zet je een body-preset of sliderstand over naar een andere CBBE-afgeleide body-set — bijvoorbeeld van `CBBE Body` met preset `Ess` naar `CBBE Body Physics`, of naar **3BBB/TWB** — en kun je een outfit aan die doelbody conformen. De flow is beschikbaar in de GUI (`File → Convert to Body...`, `Ctrl+Shift+C`) en volledig headless via `studio convert`.

**Wat het doet**
- **Slider-mapping**: elke bron-slider wordt op naam gemapt naar de doel-set:
  1. expliciete aliassen (`--map "Bron=Doel"`),
  2. exacte naam (hoofdletterongevoelig),
  3. conservatieve genormaliseerde naam (hoofdletters/leestekens genegeerd, alleen als die naam aan beide kanten uniek is).
- **Invert**: als bron- en doelslider een verschillende `invert`-vlag hebben, wordt de waarde omgezet met `100 - waarde`. GenWeights `big` én `small` gaan mee; heeft de doel-set geen GenWeights, dan worden small-waarden genegeerd; heeft de bron geen GenWeights en de doel-set wel, dan houdt de doel-set de default small-waarden.
- **Waarschuwingen** in plaats van stil data verliezen:
  - bron-sliders zonder doelequivalent die een **niet-default** waarde hadden worden met naam gemeld (overgeslagen);
  - doel-sliders die niet in de bron voorkomen houden hun default en worden met naam gemeld (bijv. extra 3BBB/TWB-sliders);
  - ongeldige/ dubbele alias-mappings, lage overlap, ontbrekende GenWeights, en sets die op Fusion Girl/Atomic Girl lijken geven duidelijke warnings.
- **CBBE Body → CBBE Body Physics** heeft dezelfde 84 sliders: 84/84 exact gemapt, 0 warnings (lokaal live geverifieerd met preset Ess). **3BBB/TWB** is CBBE-afgeleid; gelijke sliders lopen automatisch mee, extra sliders houden defaults of krijgen via `--map` een alias. **Fusion Girl / Atomic Girl** hebben een andere topologie en worden **niet** ondersteund; de tool waarschuwt en belooft geen correcte conversie.
- Het resultaat is een echt gemorpht doelbody-NIF (+ `.tri`, en `_0`-sibling bij GenWeights). Bij installatie als mod gebruikt het de `OutputPath`/`OutputFile` van de doel-set, categorie `OUTFITS & APPEARANCE`, en optioneel gebundelde textures (standaard via dezelfde texture-dir/BA2-resolver als Studio).

**GUI: Convert to Body**
Start met `File → Convert to Body...` (`Ctrl+Shift+C`) of direct met `studio-gui ... --open-convert`. De bron is de huidige sliderstand (of de mannequin-body als het project geen sliders heeft). De dialoog toont vóór het uitvoeren een live samenvatting: bron → doel, `X/Y slider(s) mapped`, aantal target-defaults, aantal overgeslagen bron-sliders en de eerste warnings.

Velden (met `↑`/`↓`, typen, `←`/`→` en `Enter`):
1. **Target BodySlide dir** — leeg = huidige projectmap + mannequin-map; voor een 3BBB/TWB-installatie in een andere mod vul je hier de BodySlide-map in (bijv. `<3BBB-mod>/Tools/BodySlide` of de gedeployde `Data/Tools/BodySlide`). Let op: 3BBB/TWB-sets verwijzen voor gedeelde sliders naar de `CBBE`-ShapeData van de CBBE-mod; die map moet in dezelfde BodySlide-map/`ShapeData` aanwezig zijn (of via de gedeployde Data-boom). Ontbrekende OSD-sliderdata wordt als warning in `output_report.warnings` gemeld in plaats van stil zonder morph verder te gaan; druk `Enter` (of `F5`) om sets opnieuw in te lezen.
2. **Target body set** — `←`/`→` fietst door de gevonden sets; physics/3BBB-sets en `CBBE Body Physics` staan bovenaan. De standaardkeuze is de eerst passende set.
3. **Action** — `Build target body` of `Conform current outfit`.
4. **Mod name** — standaard `<target> Converted`; bij body-mode wordt dit als store-mod geïnstalleerd (asset-only, geen plugin). Leeg maken schakelt over op alleen een NIF exporteren.
5. **Output NIF path** — gebruikt in body-mode wanneer Mod name leeg is (standaard `converted_<target>.nif` in de projectmap).
6. **Profile to enable** — optioneel; enablet de geïnstalleerde mod in dat profiel.
7. **Bundle textures** — `[x]` aan/uit; bundelt gerefereerde textures uit `--texture-dir`/`--texture-ba2` en de project-/doelmapbomen.
8. **CONVERT** — voert de actie uit; **CANCEL**/`Esc` sluit af.

- **Build target body**: mapt de huidige waarden en schrijft het geconverteerde doelbody-NIF/TRI; installeert optioneel de mod en toont daarna het resultaat op de statusregel. Het wijzigt de huidige Studio-preview/het bronproject niet.
- **Conform current outfit**: gebruikt de huidige outfit-set en de gekozen doelbody-set als referentie; ontbrekende sliderdata wordt als `<outfit>_conform.osd` toegevoegd en de OSP bijgewerkt (project wordt daarna opnieuw geladen). Daarna bouw je de outfit zoals gewoonlijk met **Build Mod.../Batch Build...**. Dit is dezelfde techniek als `File → Conform to Mannequin Body` en `studio conform`, nu met vrije doelbody-keuze.
- De dialoog is modaal (`↑`/`↓`, `←`/`→`, typen, `Enter`, `F5`, `Esc`); muiskliks eronder worden geblokkeerd.

**CLI (headless/agents)**
```sh
CBBE="$HOME/Games/.../Caliente's Beautiful Bodies Enhancer -CBBE-/Tools/BodySlide"
ESS="$HOME/Games/.../CBBE EXPORT/Tools/BodySlide/SliderPresets/Ess.xml"

# 1. Alleen het mappingsplan bekijken (niets schrijven)
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" \
    --preset Ess --preset-file "$ESS" \
    --target-set "CBBE Body Physics" --dry-run

# 2. Converteer en schrijf losse NIF/TRI
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" \
    --preset Ess --preset-file "$ESS" \
    --target-set "CBBE Body Physics" --out /tmp/FemaleBody_1.nif

# 3. Converteer en installeer als mod (met texture-bundeling) in een profiel
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" \
    --preset Ess --preset-file "$ESS" \
    --target-set "CBBE Body Physics" \
    --install-mod "CBBE Physics Converted" --profile fallout4 \
    --asset-dir "$(dirname "$(dirname "$CBBE")")" \
    --asset-ba2 "$HOME/.local/share/Steam/steamapps/common/Fallout 4/Data/Fallout4 - Textures1.ba2"

# 4. 3BBB/TWB in een andere mod-map, met handmatige aliassen
modsmith --json studio convert --dir "$CBBE" --set "CBBE Body" --preset Ess --preset-file "$ESS" \
    --target-dir "$HOME/Games/.../3BBB Physics (CBBE - TWB)/Tools/BodySlide" \
    --target-set "3BBB" --map "Breasts=Breasts" --map "Nipples=Nipples3BBB" \
    --out /tmp/3bbb_body.nif --dry-run

# 5. Outfit conformen naar de doelbody (kopie; of --in-place)
modsmith --json studio convert --mode outfit --dir <outfit-BodySlide-map> --set "JO_Milk_Apron" \
    --target-dir "$CBBE" --target-set "CBBE Body Physics" --out-dir <nieuwe-projectmap> [--dry-run]
```
- `--dry-run` toont het plan/de conform-berekening zonder bestanden of mods te schrijven.
- Body-mode: `--out <bestand.nif>` en/of `--install-mod <naam>` (met `--profile`, `--asset-dir`, `--asset-ba2`); zonder `--dry-run` is minstens één uitvoer vereist. `--install-mod` schrijft `Data/<OutputPath>/<OutputFile>` via de doel-set (met `.tri`).
- `--map Source=Target` is herhaalbaar; onbekende of dubbele mappings verschijnen als warnings in `plan.warnings`.
- Outfit-mode: `--out-dir <map>` maakt een kopie en conformeert die; `--in-place` wijzigt het bronproject; `--max-results`, `--smooth` sturen de conforming. `--out`/`--install-mod`/`--profile` zijn in outfit-mode niet toegestaan (gebruik daarna `studio build`/`studio batch`).
- JSON bevat in body-mode `plan` (`mapped`, `mapped_count`, `unmapped_source`, `target_defaults`, `warnings`, per slider `source`/`target`/`matched_by`/`invert_adjusted`/`source_value`/`target_value`/`target_small`), `output_report` en/of `installed_mod`; in outfit-mode `report`, `project_dir`, `osd_path`.

**Beperkingen (eerlijk)**
- Alleen body-sets met dezelfde CBBE-afgeleide topologie (CBBE, CBBE Physics, 3BBB/TWB en vergelijkbare sets) zijn bedoeld; Fusion Girl/Atomic Girl vallen buiten scope. Bij een onbekende set geeft de tool een waarschuwing, maar vervangt geen topologie.
- Conversie kopieert sliderwaarden en bouwt een nieuw lichaam; het aanpassen van bestaande outfits aan 3BBB/TWB gebeurt via **Conform current outfit** / `--mode outfit` gevolgd door Build/Batch. Fysica-bones/extra bones in 3BBB worden bepaald door de doel-set/NIF zelf.
- **3BBB/TWB lokaal geverifieerd** met de downloads `CBBE 3BBB Body` en `TWB 3BBB Body` naast de CBBE-`ShapeData`-afhankelijkheid: `CBBE Body` + `Ess` → `CBBE 3BBB Body` mapped 84/84 (0 target-defaults, 1 presetset-warning); → `TWB 3BBB Body` mapped 84/84 met 95 TWB-specifieke sliders op default (2 warnings). Beide builds schreven een geldige gemorpte NIF + volledige `.tri` (2,5 MB resp. 10,2 MB) en installeerden in een geïsoleerde store als `CBBE 3BBB Converted`/`TWB 3BBB Converted` (NIF, TRI, 3 textures, categorie `OUTFITS & APPEARANCE`; TWB hield de 2 plan-warnings voor 95 target-defaults en presetset). De TWB-OSP bleek trailing spaces in OSD-namen te gebruiken (`True Wasteland BodyShades `) en `local="true"`-sliderdata hoort volgens BodySlide onder de set-`DataFolder` te zoeken; beide parser/resolver-bugs zijn gefixt en met unittests afgedekt. In-game (Fallout 4 zelf) is de 3BBB/TWB-body nog niet gestart.

## 7q. Zelfstandig ModSmith-profielarchief (export/import voor Steam Deck)

Met **Export** maak je één zelfstandig `.zip`-archief van een compleet profiel, bedoeld om op een andere machine (bijvoorbeeld een Steam Deck) met **Import** terug te zetten. Het archief bevat:

- `modsmith-profile.json` met schema/kind, exporttijd, het profiel (naam, game, exacte modvolgorde), de volledige `ModRecord`-metadata van alle ingeschakelde mods (namen, categorieën, Nexus-referenties, FOMOD-keuzes, deploy-roots, bestandshashes) en de collectiestate indien aanwezig (collectie-manifest, `modRules`/`pluginRules`, `load_order`/`fbLoadOrders`, warnings, tools, INI-tweaks).
- `mods/<mod-id>/root/...` met de werkelijke bestandsinhoud van elke ingeschakelde mod, inclusief mixed-layout `source_path`-bestanden (bijv. F4SE `Data/` + game-root-bestanden). Alleen de gedeployde/geconfigureerde `root`-inhoud wordt meegenomen; `raw/` (FOMOD-bron) en downloads niet.

**CLI**

```sh
# Export (bestaand archief alleen overschrijven met --yes)
modsmith --json profiles export fallout4 --out ~/fallout4-modsmith.zip [--yes]

# Import (dry-run toont alleen het plan; bestaande profiel/mods overschrijven vereist --yes)
modsmith --json profiles import ~/fallout4-modsmith.zip [--name steamdeck] [--dry-run] [--yes] \
    [--prefix-path <Proton-prefix>] [--skip-ini-tweaks]
```

- `profiles export` schrijft atomisch (`.part`-bestand + rename), weigert een bestaand uitvoerpad zonder `--yes`, en meldt onvolledige of gewijzigde profielen (ontbrekende mod/bestand of bestandsinhoud die niet meer overeenkomt met de vastgelegde SHA-256) als fout. Het JSON-rapport bevat `profile`, `game`, `archive`, `mods`, `files`, `bytes`, `collection`, `collection_slug`/`collection_name` en `warnings`.
- `profiles import` valideert eerst het hele archief (schema/kind, veilige paden zonder traversal/symlinks, verwachte bestanden aanwezig, groottes en SHA-256-checksums tegen de metadata) in een tijdelijke map onder de store, vóórdat bestaande data wordt aangeraakt. Mods met exact dezelfde metadata + bestanden worden hergebruikt; afwijkende bestaande mods of een bestaand profiel geven een `conflict` (exitcode 4) tenzij `--yes`. Met `--name` importeer je onder een andere profielnaam (collectiestate verhuist mee). Het JSON-rapport bevat `profile`, `game`, `profile_replaced`, `mods_imported`, `mods_reused`, `mods_overwritten`, `mods_total`, `files`, `bytes`, `collection_restored`, `ini_tweaks_applied`, `warnings`.
- Collection INI-tweaks (FO4) worden na import opnieuw toegepast op de Proton-prefix van de doelmachine (`--prefix-path`, of automatisch via Settings/`game_paths.json`/Steam); zonder gevonden prefix blijven ze in de collectiestate staan met een warning. `--skip-ini-tweaks` slaat toepassen over.
- **Wat import niet doet**: deployen of `Plugins.txt` synchroniseren en gamepaden/prefixpaden overschrijven. Draai daarna op de Deck `modsmith deploy --profile <naam>` en voor Fallout 4 `modsmith plugins sync --profile <naam>` (of gebruik de knoppen **Deploy** en **Sync Plugins** in de GUI).

**GUI**

De Mods-werkbalk heeft nu **Export...** en **Import...** (12 responsieve knoppen). **Export...** opent een padprompt met standaard `~/<profiel>-modsmith.zip`; bestaat het bestand al, dan volgt een bevestigingsdialoog (`Y/Enter` = overschrijven). **Import...** vraagt een archiefpad (of `mo2:<MO2-instance>::<profiel>` / `vortex:<state.json>::<profiel>` voor de MO2-/Vortex-import hieronder); bij conflicten met bestaande profielen/mods volgt een bevestigingsdialoog (`Y/Enter` = importeren). Na import worden de profielen/mods/collectiestatus ververst en wordt het geïmporteerde profiel geselecteerd; de statusregel toont aantallen, herstelde collectie, toegepaste INI-tweaks en warnings. Voor agents/screenshots: `--open-profile-export` en `--open-profile-import` openen de bijbehorende prompt direct.

**Steam Deck-workflow**

1. Exporteer op de PC: `modsmith profiles export fallout4 --out /mnt/Deck/fallout4-modsmith.zip` (of GUI **Export...**).
2. Zet op de Deck ModSmith aan en importeer: `modsmith profiles import /pad/fallout4-modsmith.zip --name fallout4` (of GUI **Import...**).
3. Controleer de game-locatie in **Settings** (Steam Deck gebruikt doorgaans dezelfde Steam-bibliotheekstructuur; GOG/custom via `config set`).
4. Draai **Deploy** en voor Fallout 4 **Sync Plugins**; daarna kan de Deck het profiel direct gebruiken.

**Beperkingen (eerlijk)**
- Het archief is een ModSmith-formaat (geen MO2/Vortex-archief); MO2- en Vortex-profielimport volgen als aparte functie.
- Gamepaden, Proton-prefixpaden, downloads en FOMOD-`raw/`-mappen zitten niet in het archief. Een latere FOMOD-herconfiguratie op de Deck vereist het bronarchief opnieuw; de gekozen/geïnstalleerde inhoud en FOMOD-metadata staan wel in het archief.
- Animaties/scripts zijn niet uitgevoerd op een fysieke Deck; export/import is lokaal getest met geïsoleerde stores, inclusief mixed-layout mods, collectiestate, INI-tweaks, dry-run, conflicten en rename.

## 7r. Import van complete MO2- en Vortex-profielen

Naast het ModSmith-eigen profielarchief kunnen complete profielen uit **Mod Organizer 2** en **Vortex** worden geïmporteerd. Beide imports zijn headless via CLI (`--json`, `--dry-run`, `--yes`) en via de GUI (**Import...** met een `mo2:`- of `vortex:`-specificatie) beschikbaar.

### Mod Organizer 2

```sh
# Bekijk eerst het plan zonder bestanden te kopiëren of een profiel te schrijven
modsmith --json profiles import-mo2 /pad/naar/mo2-fallout4 --dry-run

# Importeer het Default-profiel (enabled + disabled mods) inclusief plugins/loadorder en FO4-INI's
modsmith --json profiles import-mo2 /pad/naar/mo2-fallout4 --mo2-profile Default \
    --name fallout4-mo2 [--prefix-path <Proton-prefix>] [--skip-ini-tweaks] [--dry-run] [--yes]

# Alleen ingeschakelde mods kopiëren (sneller, minder schijfruimte)
modsmith --json profiles import-mo2 /pad/naar/mo2-fallout4 --enabled-only

# Ook een losse MO2-profielmap (met modlist.txt) mag direct als pad worden gegeven
modsmith --json profiles import-mo2 /pad/naar/mo2-fallout4/profiles/Default --dry-run
```

- **Wat wordt meegenomen**: alle in `profiles/<naam>/modlist.txt` genoemde mods die in `mods/` bestaan. `+`-mods worden ingeschakeld in `profile.mods`, `-`-mods worden standaard ook in de store geïmporteerd maar niet ingeschakeld (met `--enabled-only` worden ze overgeslagen). MO2's volgorde (boven = hoogste prioriteit) wordt omgezet naar ModSmiths laag→hoog deployvolgorde (`profile.mods`, laatste wint); geïmporteerde mods krijgen bewust categorie `UNCATEGORIZED` zodat de MO2-volgorde exact behouden blijft. `*Unmanaged:`, `*Creation Club:` en `*DLC:`-regels en ontbrekende modmappen worden overgeslagen met een samenvattende warning.
- **Mod-inhoud**: de map `mods/<naam>` wordt één-op-één naar de store gekopieerd (hashes tijdens het kopiëren berekend; deterministische mod-id op naam+inhoud). `meta.ini` en `fomod/`-mappen worden uitgesloten (MO2 heeft FOMOD-keuzes al toegepast); MO2 RootBuilder `root/`-inhoud wordt samengevoegd met de modroot en dezelfde wrapper/`Data/`/mixed-layout-normalisatie als archiefimport wordt toegepast. Nexus-metadata (`modid`, eerste `fileid`, `installationFile`) wordt uit `meta.ini` overgenomen. Identieke mods worden hergebruikt; afwijkende bestaande mods of een bestaand doelprofiel vereisen `--yes`.
- **Categorieën (Fallout)**: zoveel mogelijk mods krijgen direct een ModSmith-categorie via de aliaslijst (`CATEGORY_ALIASES` in `loadorder.rs`, gebaseerd op MO2 `categories.dat` en Nexus `nexuscatmap.dat`). Per mod wordt eerst de Nexus-categorie (`nexusCategory` → naam via `nexuscatmap.dat`) gemapt, daarna de MO2-categorie(ën) (`category` ids via `categories.dat`); onbekende aliassen vallen terug op de bestaande naamheuristiek. Mods zonder bruikbare categorie-informatie blijven `UNCATEGORIZED`. De dry-run toont de toegepaste aliaslijst (`bron-alias -> ModSmith-categorie`, aantal mods en voorbeelden) en het JSON-rapport bevat `category_aliases` (geaggregeerd) en `category_assignments` (per mod, met `matched_by`: `nexus`/`mo2`/`unmapped`). Let op: deze categorieën bepalen zoals altijd de ModSmith-laadvolgorde (categorievolgorde); controleer na import de volgorde en pas aan waar nodig.
- **Plugins (FO4)**: `loadorder.txt` (volgorde) en `plugins.txt` (`*` = enabled) worden bewaard in een synthetische collectiestate (`slug: mo2-import`, naam `MO2 profile import: <profiel>`) als `manifest.plugins`; `modsmith plugins sync` gebruikt die als basisvolgorde en enabled/disabled-vlaggen. De GUI toont deze collectiestate ook in Collections; dat is alleen de plugin-/loadorder-drager, geen Nexus-collectie.
- **INI-instellingen (FO4)**: `fallout4.ini`, `fallout4prefs.ini` en `fallout4custom.ini` uit de MO2-profielmap worden bewaard als `ini_tweaks` en na import toegepast op de Proton-prefix van de doelmachine (`--prefix-path`, of automatisch; `--skip-ini-tweaks` slaat toepassen over; zonder prefix volgt een warning).
- **Cyberpunk 2077**: de MO2-prioriteitsvolgorde wordt omgezet naar de deployvolgorde en er wordt een `cyberpunk2077-archive` file load order afgeleid met daarin alle `.archive`-bestanden uit ingeschakelde mods, hoogste prioriteit eerst (gelijk aan MO2's bovenste mod die als eerste geladen/winnend bedoeld is). Bij **Deploy** wordt daarmee `archive/pc/mod/modlist.txt` geschreven.
- **Dry-run**: walkt de modmappen en telt bestanden/bytes, maar kopieert/hasht niets en schrijft niets. Getest op de echte MO2 FO4-instance (258 mods, ~43 GB, 323 plugins) en CP2077-instance (44 mods, 557 bestanden, file load order `cyberpunk2077-archive`).

### Vortex

Vortex 2.x bewaart zijn live state in `state.v2`: een DuckDB-database via de `level_pivot`-storage-extensie, die de ruwe `kv(key, value)`-tabel fysiek als LevelDB-map opslaat (`key` = Redux-pad gescheiden door `###`, `value` = JSON-string). ModSmith leest die **rechtstreeks**: de `state.v2`-map wordt naar een tijdelijke map gekopieerd en met een pure-Rust LevelDB-reader uitgelezen, waarna de geneste state wordt gereconstrueerd (de live database wordt nooit gelockt of gewijzigd). Sluit Vortex wel voor een consistente momentopname. Daarnaast blijven **JSON-state-exports** werken: een full state backup (`temp/state_backups_full/*.json`), een support-bundle `state/state.json`, of een via Vortex MCP / `fo4ctl` weggeschreven state-JSON. Je kunt een `state.v2`-map, de Vortex-userData-map met `state.v2` erin, of een JSON-bestand/map geven; een aanwezige `state.v2` krijgt voorrang boven `state.json`/back-ups.

```sh
# Bekijk het plan (staging wordt uit settings.mods.installPath gehaald of via --staging)
modsmith --json profiles import-vortex ~/.config/Vortex --vortex-profile Default --dry-run

# Importeer met expliciete stagingmap (bijv. als de Vortex-paden van Windows verschillen)
modsmith --json profiles import-vortex /pad/state.json --staging /pad/Vortex/fallout4/mods \
    --vortex-profile Default --name vortex-fo4 [--game fo4] [--enabled-only] \
    [--prefix-path <prefix>] [--skip-ini-tweaks] [--dry-run] [--yes]
```

- **Profielkeuze**: `--vortex-profile` matcht de profielnaam of het profiel-id. Zonder deze optie wordt het enige profiel (of `Default`, eventueel gefilterd op `--game`) gekozen; bij meerdere kandidaten volgt een lijst met beschikbare profielen. De game wordt uit `profile.gameId` afgeleid (`fallout4` → `fo4`, `cyberpunk2077` → `cp2077`, `starfield` → `starfield`) of via `--game` opgegeven.
- **Mods**: `persistent.mods[gameId]` levert de stagingmap per mod (`installationPath`), naam en Nexus-metadata (`attributes.modId`/`fileId`/`fileName`). Enabled/disabled komt uit `profile.modState[modId].enabled`; collection-installer-entries (`type: collection`) worden overgeslagen. Standaard worden ook disabled mods naar de store gekopieerd (`--enabled-only` slaat ze over). Dezelfde losse-map-normalisatie, RootBuilder-achtige `root/`-merge, metadata-uitsluiting en deterministische mod-id als bij MO2 worden gebruikt.
- **Volgorde**: ingeschakelde mods komen in de volgorde van `modState`/`mods` in `profile.mods` (laatste wint). Mods met Vortex dependency/conflict-`rules` geven een warning dat die regels niet zijn omgezet; controleer na import de modvolgorde. Voor **CP2077** worden `persistent.loadOrder[profileId]` (of `persistent.loadOrders[profileId]['cyberpunk2077-archive']`) overgenomen als file load order; ontbreekt die, dan wordt de archiefvolgorde afgeleid uit de modvolgorde (hoogste prioriteit eerst, zoals bij MO2).
- **Plugins (FO4)**: top-level `loadOrder` uit de state (object per plugin met `name`, `enabled`, `loadOrder`) wordt gesorteerd op `loadOrder` en als `manifest.plugins` in de synthetische collectiestate (`slug: vortex-import`) bewaard. Ontbreekt plugin-state in de JSON-export, dan volgt een warning en bepaalt ModSmith de pluginvolgorde bij `plugins sync`.
- **INI-tweaks**: `INI Tweaks/<naam> [<Target>].ini`-bestanden van ingeschakelde mods die in `enabledINITweaks` staan worden als `ini_tweaks` verzameld en (FO4) op de Proton-prefix toegepast, net als bij MO2.
- **Dry-run/conflicten**: identiek aan MO2: `--dry-run` toont aantallen/bytes/warnings zonder kopiëren; bestaande doelprofielen of afwijkende bestaande mods vereisen `--yes`.

**GUI**

De knop **Import...** in de Mods-toolbar opent één prompt die drie vormen accepteert:

- een pad naar een ModSmith-profielarchief (`.zip`, zie 7q);
- `mo2:<MO2-instance-map>::<MO2-profiel>` (het `::<profiel>`-deel mag weg als `Default` of het enige profiel gebruikt wordt);
- `vortex:<state.json-of-map>::<Vortex-profiel>` (profieldeel mag weg als er één/Default-profiel is).

Bij conflicten verschijnt dezelfde bevestigingsdialoog (`Y/Enter` = overschrijven), daarna worden mods/profielen/collectiestate ververst en wordt het geïmporteerde profiel geselecteerd. De statusregel toont aantallen, plugins/file load orders en warnings.

**Beperkingen (eerlijk)**
- MO2 FOMOD-keuzes zijn al door MO2 toegepast; de oorspronkelijke MO2-archieven/`raw/`-map worden niet meegenomen. MO2-categorieën worden niet gemapt (alles `UNCATEGORIZED`) om de exacte MO2-prioriteit te bewaren.
- Vortex live `state.v2` wordt direct gelezen via de onderliggende LevelDB-bestanden (DuckDB's `level_pivot`-extensie); een JSON-export blijft bruikbaar als alternatief. Vortex dependency/conflict-`rules` en collection-installer-entries worden niet geïmporteerd (warnings). Vortex profiel-specifieke saves/INI-back-ups buiten de state worden niet meegenomen.
- Geen deploy of `plugins sync` tijdens import; draai daarna **Deploy** en voor Fallout 4 **Sync Plugins**. Beide imports zijn lokaal getest met synthetische fixtures en dry-runs op de echte MO2-instances; volledige grootschalige MO2/Vortex-import op een schone Steam Deck is nog niet in de praktijk uitgevoerd.

## 8. Commando-overzicht

```sh
modsmith --json games detect
modsmith --json games add <fo4|cp2077|starfield> --path <map> [--prefix-path <map>]
modsmith --json games enable|disable <fo4|cp2077|starfield>
modsmith config show
modsmith --json config set --fo4-game-path <map> --fo4-prefix-path <prefix> [--fo4-launch-command <cmd>]
modsmith --json config set --clear-fo4-game-path --clear-fo4-prefix-path --clear-fo4-launch-command
modsmith --json status
modsmith --json mods add <archief> [--name N] [--fomod-choices keuzes.json] [--data-root <map>]
modsmith --json mods roots <archief>
modsmith --json mods list
modsmith --json mods show <mod-id>
modsmith --json mods configure <mod-id> [--fomod-choices keuzes.json]
modsmith --json mods categorize <mod-id> "<categorie>" | --clear
modsmith --json profiles create <naam> --game <fo4|cp2077|starfield>
modsmith --json profiles enable|disable <profiel> <mod-id>
modsmith --json profiles order <profiel>
modsmith --json profiles export <profiel> --out <archief.zip> [--yes]
modsmith --json profiles import <archief.zip> [--name <nieuw>] [--dry-run] [--yes] [--prefix-path <prefix>] [--skip-ini-tweaks]
modsmith --json profiles import-mo2 <MO2-instance|profielmap> [--mo2-profile <naam>] [--name <nieuw>] [--game <game>] \
    [--enabled-only] [--dry-run] [--yes] [--prefix-path <prefix>] [--skip-ini-tweaks]
modsmith --json profiles import-vortex <state.v2|Vortex-map|state.json> [--vortex-profile <naam|id>] [--staging <map>] [--name <nieuw>] \
    [--game <game>] [--enabled-only] [--dry-run] [--yes] [--prefix-path <prefix>] [--skip-ini-tweaks]
modsmith --json deploy --profile <profiel> [--dry-run] [--force --yes]
modsmith --json play --profile <profiel> [--game-path <map>] [--prefix-path <prefix>] [--dry-run]
modsmith --json purge --profile <profiel> [--dry-run] [--yes]
modsmith --json plugins sync --profile <profiel> [--dry-run]
modsmith --json collections inspect <slug> [--domain <domein>] [--revision N]
modsmith --json collections install <slug> --profile <profiel> [--include-optional] [--revision N] [--dry-run]
modsmith --json collections rules --profile <profiel> [--dry-run]
modsmith --json collections tools --profile <profiel> [--game-path <map>]
modsmith --json collections run-tool --profile <profiel> "<toolnaam>" [--game-path <map>] [--prefix-path <prefix>] [--dry-run] [--yes] [--wait|--detach]
modsmith --json nxm handle "<nxm-url>" [--profile <profiel>]
modsmith --json studio convert --dir <BodySlide-map> --set <bron-set> [--preset N] [--preset-file <xml>] \
    --target-set <doel-set> [--target-dir <map>] [--map Bron=Doel ...] [--dry-run] \
    [--out <bestand.nif>] [--install-mod <naam>] [--profile <profiel>] [--asset-dir <map> ...]
modsmith --json studio convert --mode outfit --dir <outfit-map> --set <outfit-set> \
    --target-dir <body-map> --target-set <body-set> [--out-dir <map> | --in-place] [--dry-run]
modsmith --json studio materials scan [--root <map> ...] [--filter <tekst>]
modsmith --json studio materials inspect --nif <bestand.nif>
modsmith --json studio materials apply --nif <bron.nif> --replace "*=<materiaal>" \
    --mesh-path "Meshes/..." --install-mod "<naam>" [--include-siblings] [--profile fallout4] [--root <map> ...] [--dry-run]
modsmith --json studio materials apply --nif <bron.nif> --replace "*=<materiaal>" --mesh-path "Meshes/..." \
    --workbench --install-mod "<naam>" [--workbench-item <item>] [--workbench-skin <skin>] \
    [--workbench-label <label>] [--workbench-plugin <file.esl|.esp>] [--workbench-component <hex:count> ...] \
    [--workbench-existing-armor <plugin>[:<0xFormID|editor-id>]] \
    [--workbench-first-person <mesh-pad>] [--workbench-first-person-female <mesh-pad>] [--no-auto-first-person] \
    [--profile fallout4] [--root <map> ...] [--dry-run]
```
