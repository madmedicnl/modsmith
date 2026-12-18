use serde::{Deserialize, Serialize};

/// Default category order from lowest to highest deploy priority (later wins).
pub const DEFAULT_CATEGORIES: [&str; 12] = [
    "FOUNDATION",
    "PATCHES & FIXES",
    "FRAMEWORKS",
    "UI / HUD",
    "AUDIO",
    "VISUALS",
    "GAMEPLAY",
    "WEAPONS & ARMOR",
    "OUTFITS & APPEARANCE",
    "WORLD CHANGES",
    "PATCHES",
    "OVERWRITE",
];

pub const UNCATEGORIZED: &str = "UNCATEGORIZED";

/// Normalise a user-supplied category to its canonical spelling. Accepts any
/// casing and collapsed whitespace around '&'.
pub fn canonical_category(input: &str) -> Option<&'static str> {
    let normalized = normalize(input);
    DEFAULT_CATEGORIES
        .iter()
        .copied()
        .find(|category| normalize(category) == normalized)
}

fn normalize(input: &str) -> String {
    input
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase()
}

/// Rank used for sorting: `UNCATEGORIZED` is lowest (0), then FOUNDATION (1)
/// through OVERWRITE (12). Custom categories sort after the built-ins (13),
/// matching their position at the end of the category view.
pub fn category_rank(category: Option<&str>) -> usize {
    match category {
        None => 0,
        Some(value) => canonical_category(value)
            .and_then(|category| DEFAULT_CATEGORIES.iter().position(|c| *c == category))
            .map(|index| index + 1)
            .unwrap_or(DEFAULT_CATEGORIES.len() + 1),
    }
}

/// Keep known load-order categories canonical; custom user categories are
/// preserved verbatim so they can own their own group in the Mods list.
pub fn category_label(category: Option<&str>) -> &str {
    match category.map(str::trim).filter(|value| !value.is_empty()) {
        None => UNCATEGORIZED,
        Some(value) => canonical_category(value).unwrap_or(value),
    }
}

/// Category label shown for a record of `game`. Cyberpunk 2077 uses Nexus
/// category labels verbatim (e.g. "User Interface", "Characters") instead of
/// the Fallout 4 deploy-order buckets.
pub fn category_label_for_game<'a>(category: Option<&'a str>, game: &str) -> &'a str {
    if game.eq_ignore_ascii_case("cp2077") {
        category
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(UNCATEGORIZED)
    } else {
        category_label(category)
    }
}

/// Category rank for sorting. Cyberpunk categories are informational Nexus
/// labels, so they never reorder a CP2077 profile.
pub fn category_rank_for_game(category: Option<&str>, game: &str) -> usize {
    if game.eq_ignore_ascii_case("cp2077") {
        0
    } else {
        category_rank(category)
    }
}

/// Explicit aliases for MO2 internal category names and Nexus Mods category
/// labels (Fallout 4 / common Bethesda categories). Values are canonical
/// ModSmith load-order categories; matched case-/punctuation-insensitively.
pub const CATEGORY_ALIASES: &[(&str, &str)] = &[
    // FOUNDATION
    ("Fallout 4", "FOUNDATION"),
    ("Foundation", "FOUNDATION"),
    ("Essential", "FOUNDATION"),
    ("Core", "FOUNDATION"),
    // PATCHES & FIXES
    ("Bug Fixes", "PATCHES & FIXES"),
    ("Bugfixes", "PATCHES & FIXES"),
    ("Fixes", "PATCHES & FIXES"),
    ("Performance", "PATCHES & FIXES"),
    // PATCHES
    ("Patches", "PATCHES"),
    ("Patch", "PATCHES"),
    // FRAMEWORKS
    ("Utilities", "FRAMEWORKS"),
    ("Utility", "FRAMEWORKS"),
    ("Frameworks", "FRAMEWORKS"),
    ("Framework", "FRAMEWORKS"),
    ("Libraries", "FRAMEWORKS"),
    ("Library", "FRAMEWORKS"),
    ("Tools", "FRAMEWORKS"),
    ("Tool", "FRAMEWORKS"),
    ("Script Extenders", "FRAMEWORKS"),
    ("Modders resources", "FRAMEWORKS"),
    ("Modders Resources", "FRAMEWORKS"),
    ("Modders Resources and Tutorials", "FRAMEWORKS"),
    // UI / HUD
    ("UI", "UI / HUD"),
    ("User Interface", "UI / HUD"),
    ("Interface", "UI / HUD"),
    ("HUD", "UI / HUD"),
    ("Pip-Boy", "UI / HUD"),
    ("Pip Boy", "UI / HUD"),
    ("Menus", "UI / HUD"),
    ("Fonts", "UI / HUD"),
    // AUDIO
    ("Audio", "AUDIO"),
    ("Audio - SFX", "AUDIO"),
    ("Audio - Music", "AUDIO"),
    ("Audio - Misc", "AUDIO"),
    ("Audio - Voice", "AUDIO"),
    ("Music", "AUDIO"),
    ("Voice", "AUDIO"),
    ("Radio", "AUDIO"),
    ("Sounds", "AUDIO"),
    ("Sound", "AUDIO"),
    // VISUALS
    ("Visuals", "VISUALS"),
    ("Visuals and Graphics", "VISUALS"),
    ("Models & Textures", "VISUALS"),
    ("Models and Textures", "VISUALS"),
    ("Textures", "VISUALS"),
    ("Graphics", "VISUALS"),
    ("Lighting", "VISUALS"),
    ("Weather & Lighting", "VISUALS"),
    ("Weather and Lighting", "VISUALS"),
    ("ENB Presets", "VISUALS"),
    ("ReShade Presets", "VISUALS"),
    ("Shader Presets", "VISUALS"),
    ("Visual Effects", "VISUALS"),
    ("Videos and Trailers", "VISUALS"),
    // GAMEPLAY
    ("Gameplay", "GAMEPLAY"),
    ("Animation", "GAMEPLAY"),
    ("Animations", "GAMEPLAY"),
    ("Poses", "GAMEPLAY"),
    ("Combat", "GAMEPLAY"),
    ("Crafting", "GAMEPLAY"),
    ("Crafting - Other", "GAMEPLAY"),
    ("Overhauls", "GAMEPLAY"),
    ("Perks", "GAMEPLAY"),
    ("Skills & Levelling", "GAMEPLAY"),
    ("Skills and Leveling", "GAMEPLAY"),
    ("Quests", "GAMEPLAY"),
    ("Quests and Adventures", "GAMEPLAY"),
    ("Companions", "GAMEPLAY"),
    ("Creatures", "GAMEPLAY"),
    ("Creatures, Mounts, & Vehicles", "GAMEPLAY"),
    ("Creatures, Mounts, and Vehicles", "GAMEPLAY"),
    ("Vehicles", "GAMEPLAY"),
    ("Factions", "GAMEPLAY"),
    ("Immersion", "GAMEPLAY"),
    ("Cheats", "GAMEPLAY"),
    ("Cheats and God items", "GAMEPLAY"),
    ("Stealth", "GAMEPLAY"),
    ("Races & Classes", "GAMEPLAY"),
    ("Races and Classes", "GAMEPLAY"),
    ("Magic", "GAMEPLAY"),
    ("Shouts", "GAMEPLAY"),
    ("Items", "GAMEPLAY"),
    ("Items (Food, Drinks, Chems, etc)", "GAMEPLAY"),
    ("Mercantile", "GAMEPLAY"),
    ("NPC", "GAMEPLAY"),
    ("NPCs", "GAMEPLAY"),
    ("NPC - Vendors", "GAMEPLAY"),
    ("Collectables", "GAMEPLAY"),
    ("Collectibles, Treasure Hunts, and Puzzles", "GAMEPLAY"),
    ("VR", "GAMEPLAY"),
    // WEAPONS & ARMOR
    ("Armour", "WEAPONS & ARMOR"),
    ("Armor", "WEAPONS & ARMOR"),
    ("Power Armor", "WEAPONS & ARMOR"),
    ("Power Armour", "WEAPONS & ARMOR"),
    ("Weapons", "WEAPONS & ARMOR"),
    ("Weapons and Armour", "WEAPONS & ARMOR"),
    ("Weapons and Armor", "WEAPONS & ARMOR"),
    ("Weapon & Armour Sets", "WEAPONS & ARMOR"),
    ("Weapon & Armor Sets", "WEAPONS & ARMOR"),
    ("Ammo", "WEAPONS & ARMOR"),
    ("Equipment", "WEAPONS & ARMOR"),
    ("Crafting - Equipment", "WEAPONS & ARMOR"),
    // OUTFITS & APPEARANCE
    ("Clothing", "OUTFITS & APPEARANCE"),
    ("Outfits", "OUTFITS & APPEARANCE"),
    ("Apparel", "OUTFITS & APPEARANCE"),
    ("Vanity", "OUTFITS & APPEARANCE"),
    ("Jewelry", "OUTFITS & APPEARANCE"),
    ("Backpacks", "OUTFITS & APPEARANCE"),
    ("Body, Face, & Hair", "OUTFITS & APPEARANCE"),
    ("Body, Face, and Hair", "OUTFITS & APPEARANCE"),
    ("Characters", "OUTFITS & APPEARANCE"),
    ("Appearance", "OUTFITS & APPEARANCE"),
    ("Tattoos", "OUTFITS & APPEARANCE"),
    ("Character Presets", "OUTFITS & APPEARANCE"),
    ("Makeup", "OUTFITS & APPEARANCE"),
    // WORLD CHANGES
    ("Home/Settlement", "WORLD CHANGES"),
    ("Crafting - Home/Settlement", "WORLD CHANGES"),
    ("Player Settlement", "WORLD CHANGES"),
    ("Player Homes", "WORLD CHANGES"),
    ("Castles & Mansions", "WORLD CHANGES"),
    ("Castles and Mansions", "WORLD CHANGES"),
    ("Settlements", "WORLD CHANGES"),
    ("Sim Settlements", "WORLD CHANGES"),
    ("Sim Settlements 2", "WORLD CHANGES"),
    ("Transfer Settlement Blueprints", "WORLD CHANGES"),
    ("Cities", "WORLD CHANGES"),
    ("Locations", "WORLD CHANGES"),
    ("Locations - New", "WORLD CHANGES"),
    ("Locations - Vanilla", "WORLD CHANGES"),
    ("Environment", "WORLD CHANGES"),
    ("Landscape Changes", "WORLD CHANGES"),
    ("Buildings", "WORLD CHANGES"),
    ("New Lands", "WORLD CHANGES"),
    ("Cells", "WORLD CHANGES"),
    ("Interiors", "WORLD CHANGES"),
];

fn alias_key(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch == '&' {
            out.push_str(" and ");
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Map an MO2 or Nexus category alias explicitly onto a ModSmith category.
pub fn category_from_alias(raw: &str) -> Option<&'static str> {
    let key = alias_key(raw);
    if key.is_empty() {
        return None;
    }
    CATEGORY_ALIASES
        .iter()
        .find(|(alias, _)| alias_key(alias) == key)
        .map(|(_, category)| *category)
}

/// Map common Nexus Mods category labels (e.g. from a collection metadata
/// file's `details.category`) onto ModSmith's deploy-order categories.
pub fn category_from_nexus(raw: &str) -> Option<&'static str> {
    if let Some(mapped) = category_from_alias(raw) {
        return Some(mapped);
    }
    let value = raw.trim().to_ascii_lowercase();
    if value.is_empty() {
        return None;
    }
    let tokens: Vec<&str> = value
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    let has = |needle: &str| tokens.contains(&needle);
    let has_prefix = |prefix: &str| tokens.iter().any(|token| token.starts_with(prefix));
    if has("bug") || has("bugs") || has("fix") || has("fixes") || has("fixup")
        || value.contains("bug fix") || value.contains("performance")
    {
        Some("PATCHES & FIXES")
    } else if has("utilities") || has("utility") || has("framework") || has("frameworks")
        || has("library") || has("libraries") || has("tool") || has("tools")
        || value.contains("script extender") || value.contains("mod manager")
    {
        Some("FRAMEWORKS")
    } else if has("ui") || has("hud") || has("interface")
        || value.contains("user interface")
    {
        Some("UI / HUD")
    } else if has("audio") || has("sound") || has("sounds") || has("music") || has("voice")
    {
        Some("AUDIO")
    } else if has("texture") || has("textures") || has("visual") || has("visuals")
        || has("graphic") || has("graphics") || has("enb") || has("reshade")
        || has("weather") || has("lighting") || has("model") || has("models")
        || has("mesh") || has("meshes") || value.contains("enb preset") || value.contains("reshade preset")
    {
        Some("VISUALS")
    } else if has("weapon") || has("weapons") || has("armour") || has("armor")
        || has("ammo") || value.contains("power armor") || value.contains("power armour")
    {
        Some("WEAPONS & ARMOR")
    } else if has("clothing") || has("outfit") || has("outfits") || has("apparel")
        || has("vanity")
    {
        Some("OUTFITS & APPEARANCE")
    } else if has("settlement") || has("settlements") || has("location") || has("locations")
        || has("world") || has("environment") || has("landscape") || has("cell")
        || has("cells") || has("interior") || value.contains("transfer settlement")
    {
        Some("WORLD CHANGES")
    } else if has("gameplay") || has("animation") || has("animations")
        || has("companion") || has("companions") || has("npc") || has("npcs")
        || has("creature") || has("creatures") || has_prefix("cheat") || has("combat")
        || has("perk") || has("perks") || has("quest") || has("quests") || has("immersion")
    {
        Some("GAMEPLAY")
    } else if has("foundation") || has("base") || has("essential") || has("core") {
        Some("FOUNDATION")
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoadOrderEntry {
    /// 1-based position, lowest priority first (last = wins conflicts).
    pub position: usize,
    pub mod_id: String,
    pub name: String,
    pub category: String,
    pub rank: usize,
}

/// Stable-sort enabled mod ids by category rank; mods in the same bucket (or
/// without a category) keep their existing enable order. Uncategorised mods sort
/// before FOUNDATION so they never unexpectedly override a categorised mod.
pub fn sort_mod_ids<F>(mod_ids: &[String], category_of: F) -> Vec<String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut entries: Vec<(usize, usize, String)> = mod_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (category_rank(category_of(id).as_deref()), index, id.clone()))
        .collect();
    entries.sort_by_key(|(rank, index, _)| (*rank, *index));
    entries.into_iter().map(|(_, _, id)| id).collect()
}

/// Sort enabled mod ids by collection `modRules` edges first (hard
/// precedence constraints, regardless of category), then category rank, then
/// the existing enable order. If a malformed cycle is encountered its edges
/// are ignored while the remaining edges and category order are still applied.
pub fn sort_mod_ids_with_edges<F>(
    mod_ids: &[String],
    category_of: F,
    edges: &[(String, String)],
) -> Vec<String>
where
    F: Fn(&str) -> Option<String>,
{
    use std::collections::{BTreeSet, BinaryHeap, HashMap, HashSet};
    use std::cmp::Reverse;

    if edges.is_empty() {
        return sort_mod_ids(mod_ids, category_of);
    }
    let index_of: HashMap<&str, usize> = mod_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect();
    let ranks: Vec<usize> = mod_ids
        .iter()
        .map(|id| category_rank(category_of(id).as_deref()))
        .collect();
    let mut active_edges: BTreeSet<(usize, usize)> = edges
        .iter()
        .filter_map(|(before, after)| {
            let a = *index_of.get(before.as_str())?;
            let b = *index_of.get(after.as_str())?;
            (a != b).then_some((a, b))
        })
        .collect();
    let mut result: Option<Vec<String>> = None;
    for _ in 0..=mod_ids.len() {
        let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); mod_ids.len()];
        let mut indegree = vec![0usize; mod_ids.len()];
        for &(before, after) in &active_edges {
            adjacency[before].push(after);
            indegree[after] += 1;
        }
        let mut ready: BinaryHeap<Reverse<(usize, usize)>> = BinaryHeap::new();
        for (index, degree) in indegree.iter().enumerate() {
            if *degree == 0 {
                ready.push(Reverse((ranks[index], index)));
            }
        }
        let mut order = Vec::with_capacity(mod_ids.len());
        while let Some(Reverse((_, index))) = ready.pop() {
            order.push(index);
            for &next in &adjacency[index] {
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    ready.push(Reverse((ranks[next], next)));
                }
            }
        }
        if order.len() == mod_ids.len() {
            result = Some(order.into_iter().map(|index| mod_ids[index].clone()).collect());
            break;
        }
        // Find nodes participating in a cycle and drop only their edges.
        let reaches = |start: usize, current: usize, visited: &mut HashSet<usize>| -> bool {
            fn walk(
                adjacency: &[Vec<usize>],
                start: usize,
                current: usize,
                visited: &mut HashSet<usize>,
            ) -> bool {
                for &next in &adjacency[current] {
                    if next == start {
                        return true;
                    }
                    if visited.insert(next) && walk(adjacency, start, next, visited) {
                        return true;
                    }
                }
                false
            }
            walk(&adjacency, start, current, visited)
        };
        let cyclic: HashSet<usize> = (0..mod_ids.len())
            .filter(|&index| {
                let mut visited = HashSet::new();
                reaches(index, index, &mut visited)
            })
            .collect();
        if cyclic.is_empty() {
            break;
        }
        let before_len = active_edges.len();
        active_edges.retain(|(a, b)| !cyclic.contains(a) && !cyclic.contains(b));
        if active_edges.len() == before_len {
            break;
        }
        if active_edges.is_empty() {
            return sort_mod_ids(mod_ids, category_of);
        }
    }
    result.unwrap_or_else(|| sort_mod_ids(mod_ids, category_of))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_are_canonicalised_and_ranked() {
        assert_eq!(canonical_category("foundation"), Some("FOUNDATION"));
        assert_eq!(canonical_category("  ui / hud "), Some("UI / HUD"));
        assert_eq!(canonical_category("Patches & fixes"), Some("PATCHES & FIXES"));
        assert_eq!(canonical_category("weapons & armor"), Some("WEAPONS & ARMOR"));
        assert_eq!(canonical_category("outfits & appearance"), Some("OUTFITS & APPEARANCE"));
        assert_eq!(canonical_category("nonsense"), None);
        assert_eq!(category_rank(None), 0);
        assert_eq!(category_rank(Some("FOUNDATION")), 1);
        assert_eq!(category_rank(Some("PATCHES & FIXES")), 2);
        assert_eq!(category_rank(Some("WEAPONS & ARMOR")), 8);
        assert_eq!(category_rank(Some("OUTFITS & APPEARANCE")), 9);
        assert_eq!(category_rank(Some("WORLD CHANGES")), 10);
        assert_eq!(category_rank(Some("PATCHES")), 11);
        assert_eq!(category_rank(Some("OVERWRITE")), 12);
        assert_eq!(category_rank(Some("unknown")), 13);
        assert_eq!(category_label(None), "UNCATEGORIZED");
        assert_eq!(category_label(Some("My Favorites")), "My Favorites");
        assert_eq!(category_label_for_game(Some("My Favorites"), "fo4"), "My Favorites");
    }

    #[test]
    fn maps_nexus_categories_to_load_order_categories() {
        assert_eq!(category_from_nexus("Bug Fixes"), Some("PATCHES & FIXES"));
        assert_eq!(category_from_nexus("Utilities"), Some("FRAMEWORKS"));
        assert_eq!(category_from_nexus("User Interface"), Some("UI / HUD"));
        assert_eq!(category_from_nexus("Gameplay"), Some("GAMEPLAY"));
        assert_eq!(category_from_nexus("Armour"), Some("WEAPONS & ARMOR"));
        assert_eq!(category_from_nexus("Models and Textures"), Some("VISUALS"));
        assert_eq!(category_from_nexus("Player Settlement"), Some("WORLD CHANGES"));
        assert_eq!(category_from_nexus("Miscellaneous"), None);
        assert_eq!(category_from_alias("Home/Settlement"), Some("WORLD CHANGES"));
        assert_eq!(category_from_alias("Body, Face, & Hair"), Some("OUTFITS & APPEARANCE"));
        assert_eq!(category_from_alias("Body, Face, and Hair"), Some("OUTFITS & APPEARANCE"));
        assert_eq!(category_from_alias("Crafting - Home/Settlement"), Some("WORLD CHANGES"));
        assert_eq!(category_from_alias("Models & Textures"), Some("VISUALS"));
        assert_eq!(category_from_alias("Pip-Boy"), Some("UI / HUD"));
        assert_eq!(category_from_alias("Miscellaneous"), None);
    }

    #[test]
    fn cp2077_uses_nexus_categories_without_reordering() {
        assert_eq!(
            category_label_for_game(Some("User Interface"), "cp2077"),
            "User Interface"
        );
        assert_eq!(
            category_label_for_game(Some("Characters"), "cp2077"),
            "Characters"
        );
        assert_eq!(category_label_for_game(None, "cp2077"), "UNCATEGORIZED");
        assert_eq!(category_rank_for_game(Some("GAMEPLAY"), "cp2077"), 0);
        assert_eq!(category_rank_for_game(Some("Gameplay"), "cp2077"), 0);
        assert_eq!(category_label_for_game(Some("Gameplay"), "fo4"), "GAMEPLAY");
        assert_eq!(category_rank_for_game(Some("GAMEPLAY"), "fo4"), 7);
    }

    #[test]
    fn sort_is_by_category_then_enable_order() {
        let cats = [
            ("a", Some("GAMEPLAY")),
            ("b", Some("FOUNDATION")),
            ("c", Some("OVERWRITE")),
            ("d", None),
            ("e", Some("GAMEPLAY")),
            ("f", Some("UI / HUD")),
            ("g", Some("PATCHES")),
        ];
        let ids: Vec<String> = cats.iter().map(|(id, _)| (*id).to_owned()).collect();
        let sorted = sort_mod_ids(&ids, |id| {
            cats.iter()
                .find(|(candidate, _)| *candidate == id)
                .and_then(|(_, c)| c.map(str::to_owned))
        });
        // uncategorized first, then FOUNDATION, UI/HUD, GAMEPLAY (enable order), PATCHES, OVERWRITE
        assert_eq!(sorted, vec!["d", "b", "f", "a", "e", "g", "c"]);
    }

    #[test]
    fn mod_rule_edges_override_category_order_and_keep_category_for_rest() {
        let cats = [
            ("a", Some("GAMEPLAY")),
            ("b", Some("VISUALS")),
            ("c", Some("FOUNDATION")),
            ("d", Some("GAMEPLAY")),
        ];
        let ids: Vec<String> = cats.iter().map(|(id, _)| (*id).to_owned()).collect();
        let category_of = |id: &str| {
            cats.iter()
                .find(|(candidate, _)| *candidate == id)
                .and_then(|(_, c)| c.map(str::to_owned))
        };
        // b (VISUALS) must load before a (GAMEPLAY), overriding the category rank.
        let edges = vec![("b".to_owned(), "a".to_owned())];
        let sorted = sort_mod_ids_with_edges(&ids, category_of, &edges);
        // c is free -> FOUNDATION first; b is free -> VISUALS next; then a,
        // then d (both GAMEPLAY, original order a before d).
        assert_eq!(sorted, vec!["c", "b", "a", "d"]);
        // Cyclic edges are ignored locally; valid edges still apply.
        let edges = vec![
            ("a".to_owned(), "d".to_owned()),
            ("d".to_owned(), "a".to_owned()),
            ("b".to_owned(), "c".to_owned()),
        ];
        let sorted = sort_mod_ids_with_edges(&ids, category_of, &edges);
        let positions: std::collections::HashMap<&str, usize> = sorted
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index))
            .collect();
        assert!(positions["b"] < positions["c"]);
        assert_eq!(sorted.len(), ids.len());
    }
}
