//! Categories: the lookup that the reports use, the built-in rule map and the suggestion for a recently seen known
//! app. Port of `ReportService.BuildCategoryLookup` and `CategoryRuleService` (2.6.0).

use std::collections::HashMap;

use pulse_types::model::{Category, CategorySource};

use super::apps::AppDay;
use super::names::{eq_ignore_case, upper_one};
use crate::identity::normalize_key;

/// The built-in rules of 2.x (`CategoryRuleService.Rules`): the normalized key of a known app and its category.
/// 33 entries: 23 work, 10 entertainment. Browsers are left out on purpose. The user cannot edit this map and it is
/// not stored.
pub const CATEGORY_RULES: &[(&str, Category)] = &[
    // Work - office and productivity
    ("winword", Category::Work),
    ("excel", Category::Work),
    ("powerpnt", Category::Work),
    ("outlook", Category::Work),
    ("onenote", Category::Work),
    ("msteams", Category::Work),
    ("teams", Category::Work),
    ("slack", Category::Work),
    ("zoom", Category::Work),
    ("notion", Category::Work),
    ("obsidian", Category::Work),
    ("todoist", Category::Work),
    ("trello", Category::Work),
    // Work - development
    ("code", Category::Work),
    ("cursor", Category::Work),
    ("devenv", Category::Work),
    ("rider", Category::Work),
    ("idea64", Category::Work),
    ("pycharm64", Category::Work),
    ("webstorm64", Category::Work),
    ("phpstorm64", Category::Work),
    ("githubdesktop", Category::Work),
    ("sourcetree", Category::Work),
    // Entertainment
    ("spotify", Category::Entertainment),
    ("vlc", Category::Entertainment),
    ("netflix", Category::Entertainment),
    ("steam", Category::Entertainment),
    ("epicgameslauncher", Category::Entertainment),
    ("discord", Category::Entertainment),
    ("minecraft", Category::Entertainment),
    ("valorant", Category::Entertainment),
    ("fortnite", Category::Entertainment),
    ("leagueclient", Category::Entertainment),
];

/// `CategoryRuleService.TryGetSuggestedCategory`: the suggested category of an already normalized key (any case),
/// or `None`. Browsers and unknown apps give `None`.
pub fn suggested_category(normalized_key: &str) -> Option<Category> {
    CATEGORY_RULES.iter().find(|(key, _)| eq_ignore_case(key, normalized_key)).map(|(_, category)| *category)
}

/// One row of `app_category`, as the reports see it: the identifier (the app key, or a legacy path or name) and the
/// category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryRow {
    pub identifier: String,
    pub category: Category,
}

/// `BuildCategoryLookup`: the key of each row is `NormalizeKey(identifier)`, compared ignoring case; a row whose key
/// is empty is left out; when two rows give the same key the LATER row wins (the rows are given in the order of the
/// table).
///
/// Known 2.x quirk, kept: the identifier goes through `NormalizeKey` a second time, so an app key that holds a dot
/// (`my.app` for `my.app.exe`) is cut again to `my` and then never matches the group key `my.app` of the reports
/// (the app shows as uncategorized). `NormalizeKey` is not idempotent for such names, although its comment says so.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CategoryLookup {
    map: HashMap<String, Category>,
}

fn fold(text: &str) -> String {
    text.chars().map(upper_one).collect()
}

impl CategoryLookup {
    pub fn new(rows: &[CategoryRow]) -> CategoryLookup {
        let mut map = HashMap::new();
        for row in rows {
            let key = normalize_key(Some(&row.identifier));
            if !key.is_empty() {
                map.insert(fold(&key), row.category);
            }
        }
        CategoryLookup { map }
    }

    /// The category of the group key `key`, or `Uncategorized` when there is no row.
    pub fn get(&self, key: &str) -> Category {
        self.map.get(&fold(key)).copied().unwrap_or(Category::Uncategorized)
    }

    /// The category of the group key, if there is a row.
    pub fn find(&self, key: &str) -> Option<Category> {
        self.map.get(&fold(key)).copied()
    }
}

/// An `AutoSuggested` row that `ApplyRulesToUncategorized` would insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategorySuggestion {
    /// The normalized key (`AppIdentifier`).
    pub key: String,
    /// `AppName` and `ExecutablePath` of the first row of the group.
    pub name: String,
    pub path: String,
    pub category: Category,
    /// Always `AutoSuggested`: a suggestion is never a choice of the person.
    pub source: CategorySource,
}

/// How far back the startup backfill looks: 30 days.
pub const LOOKBACK_DAYS: i64 = 30;

/// The pure part of `CategoryRuleService.ApplyRulesToUncategorized`: which rows to insert.
///
/// - Only the rows of the days `today - 30..= today` count (2.x asks for `Now - 30 days` to now, by whole days).
/// - Group by key, in the order of first appearance; drop the empty key; name and path of the first row.
/// - A group whose key is in the rule map, and whose key is not yet the exact `AppIdentifier` of a row in
///   `existing_identifiers`, gives a suggestion. An existing row (manual or suggested) is never touched.
/// - It is idempotent: after the suggestions are stored, the same call gives none.
pub fn apply_rules_to_uncategorized(
    today: i64,
    recent: &[AppDay],
    existing_identifiers: &[&str],
) -> Vec<CategorySuggestion> {
    let since = today - LOOKBACK_DAYS;
    let mut seen: Vec<&AppDay> = Vec::new();
    for row in recent.iter().filter(|r| r.day >= since && r.day <= today) {
        let Some(key) = &row.key else { continue };
        if !seen.iter().any(|s| s.key.as_ref().is_some_and(|k| k.as_str() == key.as_str())) {
            seen.push(row);
        }
    }
    let mut out = Vec::new();
    for app in seen {
        let Some(key) = &app.key else { continue };
        let Some(category) = suggested_category(key.as_str()) else { continue };
        if existing_identifiers.contains(&key.as_str()) {
            continue;
        }
        out.push(CategorySuggestion {
            key: key.as_str().to_string(),
            name: app.name.clone(),
            path: app.path.clone(),
            category,
            source: CategorySource::AutoSuggested,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule_map_has_33_entries() {
        assert_eq!(CATEGORY_RULES.len(), 33);
        assert_eq!(CATEGORY_RULES.iter().filter(|(_, c)| *c == Category::Work).count(), 23);
        assert_eq!(CATEGORY_RULES.iter().filter(|(_, c)| *c == Category::Entertainment).count(), 10);
        for (i, (a, _)) in CATEGORY_RULES.iter().enumerate() {
            for (b, _) in &CATEGORY_RULES[i + 1..] {
                assert!(!eq_ignore_case(a, b), "key {a} is there twice");
            }
        }
    }

    #[test]
    fn the_later_row_wins_and_the_key_is_cut_twice() {
        let lookup = CategoryLookup::new(&[
            CategoryRow { identifier: "devenv".into(), category: Category::Entertainment },
            CategoryRow { identifier: r"C:\VS\devenv.exe".into(), category: Category::Work },
            CategoryRow { identifier: "my.app".into(), category: Category::Work },
            CategoryRow { identifier: "   ".into(), category: Category::Work },
        ]);
        assert_eq!(lookup.get("devenv"), Category::Work);
        assert_eq!(lookup.get("DevEnv"), Category::Work);
        assert_eq!(lookup.get("my"), Category::Work, "the row `my.app` is stored under `my`");
        assert_eq!(lookup.get("my.app"), Category::Uncategorized);
        assert_eq!(lookup.find("nothing"), None);
        assert_eq!(lookup.get(""), Category::Uncategorized);
    }
}
