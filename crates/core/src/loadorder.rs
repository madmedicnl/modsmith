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
/// through OVERWRITE (12).
pub fn category_rank(category: Option<&str>) -> usize {
    match category {
        None => 0,
        Some(value) => canonical_category(value)
            .and_then(|category| DEFAULT_CATEGORIES.iter().position(|c| *c == category))
            .map(|index| index + 1)
            .unwrap_or(0),
    }
}

pub fn category_label(category: Option<&str>) -> &str {
    match category {
        None => UNCATEGORIZED,
        Some(value) => canonical_category(value).unwrap_or(UNCATEGORIZED),
    }
}

/// Map common Nexus Mods category labels (e.g. from a collection metadata
/// file's `details.category`) onto ModSmith's deploy-order categories.
pub fn category_from_nexus(raw: &str) -> Option<&'static str> {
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
        assert_eq!(category_rank(Some("unknown")), 0);
        assert_eq!(category_label(None), "UNCATEGORIZED");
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
}
