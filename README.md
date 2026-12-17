# ModSmith

Linux-native modmanager en BodySlide/Outfit Studio-vervanger voor Fallout 4, Cyberpunk 2077 en Starfield.
Rust, Wayland-native, portable naar Steam Deck. GPL-3.0-or-later.

Zie [docs/MANUAL.md](docs/MANUAL.md) voor de workflow na installatie, [PLAN.md](PLAN.md) voor het plan van aanpak en [AGENTS.md](AGENTS.md) voor de vaste ontwikkelregels.

## Status

Fallout 4 is volledig gemod (collectie + Creation Club + Bethesda.net-content) en beheerd via de CLI. Studio-core (BodySlide-formaten + morph-engine + wgpu-preview) is gestart.

```sh
modsmith --json studio slidersets --dir <BodySlide-dir>
modsmith --json studio morph --dir <BodySlide-dir> --set "CBBE Body" --preset "CBBE Curvy" --screenshot preview.png
modsmith --json studio build --dir <BodySlide-dir> --set "CBBE Body" --preset "CBBE Curvy" --out FemaleBody.nif
studio-gui --dir <BodySlide-dir> --set "CBBE Body" --preset "CBBE Curvy"
```

```sh
modsmith --json games detect
modsmith --json mods add /pad/mod.zip --name "Mijn Mod"
modsmith --json profiles create main --game fo4
modsmith --json profiles enable main <mod-id>
modsmith --json deploy --profile main
modsmith --json purge --profile main --yes
modsmith --json status
modsmith --json nxm handle "nxm://cyberpunk2077/mods/36600/files/171246" --profile cp
modsmith --json collections inspect iszwwe --domain cyberpunk2077
modsmith --json collections install iszwwe --profile cp --dry-run
modsmith --json mods show <mod-id>
modsmith --json mods configure <mod-id> --fomod-choices choices.json
```

Standaard laadvolgorde (laag → hoog, latere mod wint): UNCATEGORIZED, FOUNDATION, PATCHES & FIXES, FRAMEWORKS, UI / HUD, AUDIO, VISUALS, GAMEPLAY, WEAPONS & ARMOR, OUTFITS & APPEARANCE, WORLD CHANGES, PATCHES, OVERWRITE. Zie `modsmith profiles order <profiel>` en `modsmith mods categorize <mod-id> <categorie>`.

DLL's van een uitgezette mod blijven nooit actief: `profiles disable` verplaatst ze direct naar `parked-dlls/<profiel>/<pad>.off`; `deploy` en `purge` doen hetzelfde voor stale DLL's.

FOMODs worden bij automatische installatie altijd met de default-optie geïnstalleerd; de output meldt welke mods je achteraf met `mods configure` kunt aanpassen als de mod geen eigen settingsmenu heeft.

## Branding

Het logo en applicatie-icoon staan in `assets/` (`modsmith-logo.png` als bron, geschaalde PNG-iconen en `modsmith.ico`). De GUI toont het logo in de topbar en gebruikt het als venstericoon; zie `assets/README.md`.

## Agent-gebruik

Alle functionaliteit is headless via de CLI aan te sturen met `--json`-output en zonder prompts. Zie sectie 3 van [PLAN.md](PLAN.md).

## API-key

Niet in de repo. Zet de Nexus API-key in `~/.config/modsmith/nexus_api_key` met `chmod 600`,
of in env `MODSMITH_NEXUS_KEY`.
