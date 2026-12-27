//! What a day was about: the words said more on it than on other days.

use std::collections::HashMap;

use crate::history::{Day, History};

/// With fewer days than this, every word is news.
const DAYS: usize = 7;
const MOST: usize = 3;
/// A word said on more of the days than this belongs to none of them.
const COMMON: f32 = 0.35;

#[derive(Clone, Default)]
struct Use {
    /// As it was last written inside a sentence.
    form: String,
    sentences: u32,
    /// Inside sentences, with and without a capital.
    names: u32,
    plain: u32,
}

type Words = HashMap<String, Use>;

/// The words of every day, counted once.
#[derive(Default)]
pub struct Topics(HashMap<String, (usize, Words)>);

impl Topics {
    /// Reads the days that changed, and names them all.
    pub fn name(&mut self, history: &History, days: &mut [Day]) -> rusqlite::Result<()> {
        for day in days.iter() {
            if self
                .0
                .get(&day.date)
                .is_none_or(|(count, _)| *count != day.count)
            {
                let mut words = Words::new();
                for sentence in history.day(&day.date)? {
                    count(&mut words, &sentence.text);
                }
                self.0.insert(day.date.clone(), (day.count, words));
            }
        }
        self.0
            .retain(|date, _| days.iter().any(|d| d.date == *date));
        if days.len() < DAYS {
            return Ok(());
        }
        let mut all: HashMap<&str, (f32, Use)> = HashMap::new();
        for (word, u) in self.0.values().flat_map(|(_, words)| words) {
            let (on, sum) = all.entry(word).or_default();
            *on += 1.0;
            sum.names += u.names;
            sum.plain += u.plain;
            if u.names > 0 {
                sum.form.clone_from(&u.form);
            }
        }
        let total = days.len() as f32;
        for day in days {
            let Some((_, words)) = self.0.get(&day.date) else {
                continue;
            };
            let mut best: Vec<(f32, &str)> = words
                .iter()
                .filter(|(_, u)| u.sentences > 1)
                .filter_map(|(word, u)| {
                    let (on, sum) = all.get(word.as_str())?;
                    let name = sum.names > 2 * sum.plain;
                    let weight =
                        u.sentences as f32 * (total / on).ln() * if name { 2.2 } else { 1.0 };
                    (*on <= total * COMMON).then_some((
                        weight,
                        if name {
                            sum.form.as_str()
                        } else {
                            word.as_str()
                        },
                    ))
                })
                .collect();
            best.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
            let shown: Vec<&str> = best.iter().take(MOST).map(|(_, word)| *word).collect();
            day.about = shown.join(", ");
        }
        Ok(())
    }
}

fn count(words: &mut Words, text: &str) {
    let mut here: Vec<String> = Vec::new();
    let mut opening = true;
    for piece in text.split_whitespace() {
        let word = piece.trim_matches(|c: char| !c.is_alphanumeric());
        if word.chars().count() > 2 && word.chars().all(|c| c.is_alphabetic() || c == '-') {
            let lower = word.to_lowercase();
            let u = words.entry(lower.clone()).or_default();
            if !opening {
                let name = word.chars().next().is_some_and(char::is_uppercase);
                u.names += u32::from(name);
                u.plain += u32::from(!name);
                if name {
                    u.form = word.to_string();
                }
            }
            if !here.contains(&lower) {
                u.sentences += 1;
                here.push(lower);
            }
        }
        opening = piece.ends_with(['.', '!', '?']);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_count_once_a_sentence_and_names_are_noticed() {
        let mut words = Words::new();
        count(
            &mut words,
            "Cabins near Oslo, nice cabins. Book it's cabins",
        );
        let get = |w: &str| words.get(w).cloned().unwrap_or_default();
        assert_eq!(
            (
                get("cabins").sentences,
                get("oslo").names,
                get("book").names,
                get("it's").sentences
            ),
            (1, 1, 0, 0)
        );
    }
}
