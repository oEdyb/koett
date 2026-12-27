//! The words Koett should spell his way, as settings.json keeps them.

use serde_json::{Map, Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub term: String,
    pub heard: String,
}

pub fn list(settings: &Map<String, Value>) -> Vec<Word> {
    entries(settings)
        .iter()
        .filter_map(|e| {
            let heard: Vec<&str> = e["sounds_like"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            Some(Word {
                term: e["term"].as_str()?.to_string(),
                heard: heard.join(", "),
            })
        })
        .collect()
}

/// Adds the word first in the list, or gives an old one new spellings where it stands.
pub fn put(settings: &mut Map<String, Value>, replaces: Option<&str>, term: &str, heard: &str) {
    let term = clean(term);
    if term.is_empty() {
        return;
    }
    let forms: Vec<String> = heard
        .split(',')
        .map(clean)
        .filter(|f| !f.is_empty() && *f != term)
        .collect();
    let entry = json!({ "term": term, "sounds_like": forms });
    let mut all = entries(settings).to_vec();
    let place = all
        .iter()
        .position(|e| e["term"].as_str() == replaces.or(Some(&term)))
        .unwrap_or(usize::MAX);
    if place == usize::MAX {
        all.insert(0, entry);
    } else {
        all[place] = entry;
    }
    settings.insert("dictionary".into(), Value::Array(all));
}

pub fn remove(settings: &mut Map<String, Value>, term: &str) {
    let left = entries(settings)
        .iter()
        .filter(|e| e["term"].as_str() != Some(term))
        .cloned()
        .collect();
    settings.insert("dictionary".into(), Value::Array(left));
}

fn entries(settings: &Map<String, Value>) -> &[Value] {
    settings
        .get("dictionary")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_should_add_first_and_edit_in_place_and_keep_other_settings() {
        let mut all = Map::new();
        all.insert("shortcut".into(), "Ctrl+Shift+Space".into());
        put(&mut all, None, "niri", "neary");
        put(&mut all, None, " Koett ", "coet,  coats ,");
        put(&mut all, Some("niri"), "Niri", "near he");
        let word = |t: &str, h: &str| Word {
            term: t.into(),
            heard: h.into(),
        };
        assert_eq!(
            list(&all),
            [word("Koett", "coet, coats"), word("Niri", "near he")]
        );
        remove(&mut all, "Koett");
        assert_eq!((list(&all).len(), all.len()), (1, 2));
    }
}
