# ModSmith — regels voor ontwikkelaars en agents

Deze regels gelden voor alle code en elk commando in deze repo. Bij twijfel: eerst deze lijst, dan `PLAN.md`.

## Case-insensitief werken (verplicht)

Linux is case-sensitive, de games en modarchieven zijn dat niet. Vrijwel elke mod-issue komt hieruit voort; behandel paden daarom standaard case-insensitief.

- **Map-lookup en merge**: match bestaande mapnamen case-insensitief (exacte casing eerst) en hergebruik de bestaande map. Maak nooit twee zustermappen die alleen in hoofdletters verschillen (`scripts/` naast `Scripts/`, `interface/` naast `Interface/`). Zie `deploy::entry_path`.
- **Bestanden die de game zelf schrijft/leest**: gebruik exact de Windows-spelling, ook al is die niet lowercase, en migreer een bestaand bestand dat alleen in casing afwijkt: `Plugins.txt` (capital P; Fallout 4 negeert lowercase `plugins.txt`), `Fallout4.ini`, `Fallout4Custom.ini`, `Fallout4Prefs.ini`, `DLCList.txt`, `UserDownloadedContent.txt`. `plugins sync` schrijft daarom altijd `Plugins.txt`.
- **Formaten**: detectie van `Data`, `fomod/ModuleConfig.xml`, `INI Tweaks`, `bundled/`, archieftypes, plugin-extensies (`.esp/.esm/.esl/.dll`) en plugin-namen gaat altijd case-insensitief.
- **CP2077 (native Linux)**: bekende game-root-mappen zijn exact lowercase: `archive/`, `bin/`, `r6/`, `mods/`, `red4ext/`, `engine/`, `tools/`, `redmod/` (incl. submappen zoals `archive/pc/mod`, `bin/x64/plugins/red4ext/plugins`). Ook als een archief `Archive/PC/Mod` gebruikt, landt het daar. Namen ónder zo'n bekende prefix (bijv. REDmod-mapnamen) blijven in hun originele casing. Zie `canonical_cp2077_target`.
- **FO4 (Proton/Wine)**: de game is Windows-case-insensitief; één map per naam is genoeg, en bestandsnamen van plugins blijven zoals de auteur ze noemde.
- **Nieuwe code**: elke functie die een pad opbouwt of opzoekt krijgt een test met afwijkende casing.

## Vaste ontwerpregels

- **Licentie**: GPL-3.0-or-later. Hergebruik van `nifly`/BodySlide-core alleen onder deze licentie.
- **Agent-CLI**: alles is headless aanstuurbaar zonder prompts/TTY; `--json` geeft één envelope (`schema`, `ok`, `data` of `error{code,message}`); exitcodes 0 ok, 1 fout, 2 ongeldige invoer/config, 3 niet gevonden, 4 conflict. Destructief alleen met expliciete vlag (`--yes`), plus `--dry-run`.
- **FOMOD**: een FOMOD laat een automatische installatie nooit falen. Bij ontbrekende/ongeldige keuzes de default-optie per group gebruiken (`SelectExactlyOne`/`SelectAtLeastOne`: eerste; `SelectAny`: Required/Recommended; `SelectAll`: alles behalve NotUsable) en dit rapporteren (`auto_selected`, `reason`, `fomod_defaulted`) met de hint `mods configure <id> --fomod-choices <file.json>` voor mods zonder in-game settingsmenu. Onparseerbare config: databoom zonder `fomod/` installeren en melden.
- **Laadvolgorde** (laag → hoog, latere mod wint): UNCATEGORIZED, FOUNDATION, PATCHES & FIXES, FRAMEWORKS, UI / HUD, AUDIO, VISUALS, GAMEPLAY, WEAPONS & ARMOR, OUTFITS & APPEARANCE, WORLD CHANGES, PATCHES, OVERWRITE. Binnen een categorie geldt enable-volgorde. Collectie-`plugins`-volgorde en `enabled`-vlaggen gaan bij `plugins sync` vóór deze categorievolgorde.
- **DLL's**: een DLL van een uitgezette/verwijderde/gepurgede mod blijft nooit actief in de game-map. Direct bij `profiles disable` parkeren als `<data>/parked-dlls/<profiel>/<sleutel>.off` en uit het manifest halen; `deploy`/`purge` doen hetzelfde voor stale DLL's. Oude parked `.off` eerst verwijderen (kan hardlink naar dezelfde inode zijn).
- **Creation Club & Bethesda.net-content**: `Data/cc*` (BA2/ESL/ESM), `UserDownloadedContent.txt`, `ContentCatalog.txt`, `DLCList.txt` en mods die de in-game Mod-menu zelf plaatst zijn onbeheerd. Nooit verwijderen of herschrijven; `plugins sync` bewaart onbeheerde `Plugins.txt`-regels (en hun `*`-vlag) en beheert alleen store-mods.
- **Deploy**: hardlinks vanuit de content-addressed store, anders kopiëren; manifest per profiel; nooit bestanden buiten het manifest aanraken; conflicten preflighten en met exit 4 afbreken zonder wijzigingen, tenzij `--force --yes` (dan back-up + vervangen, purge herstelt).
- **Gemengde archieven**: `Data/**` gaat naar de data-root (zonder `Data/`-prefix), loader-DLL/EXE/INI/XML in de root naar de game-root, docs/`src/` overslaan. Zie `ModFile.root`/`source_path`.
- **Kleding vs. setdressing (FO4)**: dit zijn verschillende recordtypen en workflows. Kleding/outfits = `ARMO` (item) + `ARMA` (addon/model) records, en voor crafting een `COBJ`-recept dat het `ARMO`-item maakt bij de **chemie-station**-workbench-keyword, met de door de gebruiker opgegeven naam (FULL/EDID). Setdressing/settlement-objecten = `STAT`/`MISC`/`FLST` met workshop-COBJ's (workshop-workbench keywords), nooit als kleding modelleren. Een kleding-mashupmod zonder deze records is alleen een asset-override, geen nieuw craftbaar item. Gebruik voor kleding `studio build --craft-name <naam>` of `studio plugin-clothing` (ARMO/ARMA/COBJ bij `WorkbenchChemlab`); setdressing krijgt nooit deze recordtypen. Een nette outfit-plugin heeft first-person modellen in ARMA `MOD4`/`MOD5` (`--first-person-nif`/`--first-person-model`); ontbreken die, dan meldt het rapport een warning.
- **Collecties**: pinned `modId`/`fileId` downloaden met md5-check, bundled mods als zip importeren (zonder layout-normalisatie), `details.type: dinput` → game-root, INI-tweaks samenvoegen met `.modsmith.bak`-backup.
- **Nexus-key**: nooit in de repo of output; uit `MODSMITH_NEXUS_KEY` of `~/.config/modsmith/nexus_api_key` (0600).
- **Testen**: wijzigingen alleen afronden met `cargo test --workspace` en `cargo clippy --workspace --all-targets` groen.
