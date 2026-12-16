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
