# ModSmith

Linux-native modmanager en BodySlide/Outfit Studio-vervanger voor Fallout 4, Cyberpunk 2077 en Starfield.
Rust, Wayland-native, portable naar Steam Deck. GPL-3.0-or-later.

Zie [PLAN.md](PLAN.md) voor het plan van aanpak.

## Status

Fase 0 nog niet gestart; alleen plan en repo-skelet.

## Agent-gebruik

Alle functionaliteit is headless via de CLI aan te sturen met `--json`-output en zonder prompts. Zie sectie 3 van [PLAN.md](PLAN.md).

## API-key

Niet in de repo. Zet de Nexus API-key in `~/.config/modsmith/nexus_api_key` met `chmod 600`,
of in env `MODSMITH_NEXUS_KEY`.
