use std::sync::OnceLock;

const CATALOG: &str = include_str!("../catalog.md");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndicatorEntry {
    pub name: String,
    pub aliases: Vec<String>,
    pub category: String,
    pub definition: String,
    pub formula: String,
    pub standard_defaults: String,
    pub reference: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookupResult {
    Found(IndicatorEntry),
    Ambiguous(Vec<IndicatorEntry>),
    NotFound,
}

/// Look up a canonical indicator name or alias using an exact normalized match.
pub fn lookup(query: &str) -> LookupResult {
    let normalized_query = normalize(query);
    if normalized_query.is_empty() {
        return LookupResult::NotFound;
    }

    let matches = entries()
        .iter()
        .filter(|entry| {
            std::iter::once(entry.name.as_str())
                .chain(entry.aliases.iter().map(String::as_str))
                .any(|candidate| normalize(candidate) == normalized_query)
        })
        .cloned()
        .collect::<Vec<_>>();

    match matches.len() {
        0 => LookupResult::NotFound,
        1 => LookupResult::Found(matches.into_iter().next().expect("one match exists")),
        _ => LookupResult::Ambiguous(matches),
    }
}

/// Find catalog names and aliases that occur as whole phrases in a text.
///
/// Matching is case-insensitive, ignores punctuation, and does not match an
/// alias as a substring of a longer word.
pub fn find_in_text(text: &str) -> Vec<IndicatorEntry> {
    let words = normalize(text);
    if words.is_empty() {
        return Vec::new();
    }

    entries()
        .iter()
        .filter(|entry| {
            std::iter::once(entry.name.as_str())
                .chain(entry.aliases.iter().map(String::as_str))
                .any(|alias| contains_phrase(&words, &normalize(alias)))
        })
        .cloned()
        .collect()
}

fn entries() -> &'static [IndicatorEntry] {
    static ENTRIES: OnceLock<Vec<IndicatorEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| parse_catalog(CATALOG).expect("indicator catalog must be well-formed"))
}

fn parse_catalog(catalog: &str) -> Result<Vec<IndicatorEntry>, String> {
    let mut entries = Vec::new();
    let mut current: Option<IndicatorEntry> = None;

    for (line_number, line) in catalog.lines().enumerate() {
        if let Some(name) = line.strip_prefix("## ") {
            if let Some(entry) = current.take() {
                validate_entry(&entry, entries.len() + 1)?;
                entries.push(entry);
            }
            current = Some(IndicatorEntry {
                name: name.trim().to_owned(),
                aliases: Vec::new(),
                category: String::new(),
                definition: String::new(),
                formula: String::new(),
                standard_defaults: String::new(),
                reference: String::new(),
            });
            continue;
        }

        let Some(entry) = current.as_mut() else {
            continue;
        };
        let Some(field) = line.strip_prefix("- ") else {
            continue;
        };
        let Some((label, value)) = field.split_once(':') else {
            return Err(format!(
                "line {} has a malformed catalog field",
                line_number + 1
            ));
        };
        let value = value.trim();

        match label.trim() {
            "Aliases" => {
                entry.aliases = value
                    .split(';')
                    .map(clean_value)
                    .filter(|alias| !alias.is_empty())
                    .collect();
            }
            "Category" => entry.category = clean_value(value),
            "Definition" => entry.definition = clean_value(value),
            "Formula" => entry.formula = clean_value(value),
            "Standard defaults" => entry.standard_defaults = clean_value(value),
            "Reference" => entry.reference = clean_value(value),
            other => {
                return Err(format!(
                    "line {} has unknown catalog field {other:?}",
                    line_number + 1
                ));
            }
        }
    }

    if let Some(entry) = current {
        validate_entry(&entry, entries.len() + 1)?;
        entries.push(entry);
    }

    if entries.is_empty() {
        return Err("catalog contains no indicator entries".to_owned());
    }
    Ok(entries)
}

fn validate_entry(entry: &IndicatorEntry, entry_number: usize) -> Result<(), String> {
    if entry.name.trim().is_empty()
        || entry.aliases.is_empty()
        || entry.category.trim().is_empty()
        || entry.definition.trim().is_empty()
        || entry.formula.trim().is_empty()
        || entry.standard_defaults.trim().is_empty()
        || entry.reference.trim().is_empty()
    {
        return Err(format!(
            "catalog entry {entry_number} is missing a required field"
        ));
    }
    Ok(())
}

fn clean_value(value: &str) -> String {
    value.trim().replace('`', "")
}

fn normalize(value: &str) -> String {
    let mut normalized = String::new();
    let mut needs_space = false;

    for character in value.chars() {
        if character.is_alphanumeric() {
            if needs_space && !normalized.is_empty() {
                normalized.push(' ');
            }
            normalized.extend(character.to_lowercase());
            needs_space = false;
        } else {
            needs_space = true;
        }
    }

    normalized
}

fn contains_phrase(text: &str, phrase: &str) -> bool {
    let text_words = text.split_whitespace().collect::<Vec<_>>();
    let phrase_words = phrase.split_whitespace().collect::<Vec<_>>();
    !phrase_words.is_empty()
        && text_words
            .windows(phrase_words.len())
            .any(|window| window == phrase_words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_matches_canonical_names_and_aliases_case_insensitively() {
        let canonical = lookup("Relative Strength Index");
        let alias = lookup("rsi");

        assert!(matches!(
            canonical,
            LookupResult::Found(IndicatorEntry { ref name, .. })
                if name == "Relative Strength Index"
        ));
        assert_eq!(alias, canonical);
    }

    #[test]
    fn lookup_ignores_punctuation_but_requires_the_full_alias() {
        assert!(matches!(lookup("RSI!"), LookupResult::Found(_)));
        assert_eq!(lookup("surprisingly"), LookupResult::NotFound);
    }

    #[test]
    fn find_in_text_matches_a_name_in_a_user_request() {
        let matches = find_in_text("Create an RSI 14 indicator using closing prices.");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "Relative Strength Index");
    }

    #[test]
    fn unknown_terms_do_not_receive_an_invented_match() {
        assert_eq!(lookup("custom trend oscillator"), LookupResult::NotFound);
        assert!(find_in_text("Create the custom trend oscillator").is_empty());
    }

    #[test]
    fn catalog_entries_have_all_required_fields() {
        assert!(parse_catalog(CATALOG).is_ok());
        assert!(parse_catalog("# Empty catalog\n").is_err());
    }
}
