/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Text in other languages. The journal stores every event's text as it was written, in
//! any script, and full-text search finds it. The embedding model reads English only, so a
//! chunk mostly in another script gets no vector, and one with a few such words is embedded
//! without them (`for_vectors`). Journals written before 0.10.3 replaced such text with the
//! markers below at write time; those events keep the markers.

use serde_json::Value;

pub const WORD: &str = "[non-English]";
pub const TEXT: &str = "[non-English text]";

fn foreign(c: char) -> bool {
    c.is_alphabetic() && crate::model::non_english(c.encode_utf8(&mut [0; 4])).is_some()
}

/// `text` with every non-English word replaced, or the whole of it when most of its
/// letters are in another script; and whether anything changed.
pub fn clean(text: &str) -> (String, bool) {
    let (mut letters, mut other) = (0usize, 0usize);
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        letters += 1;
        other += usize::from(foreign(c));
    }
    if other == 0 {
        return (text.to_string(), false);
    }
    if other * 2 > letters {
        return (TEXT.to_string(), true);
    }
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.chars().any(foreign) {
            out.push_str(WORD);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    (out, true)
}

/// What the English embedding model is given for a chunk: nothing when most of its letters
/// are in another script (full-text search still finds it), else the chunk without the words
/// in another script.
pub fn for_vectors(text: &str) -> Option<String> {
    let (out, changed) = clean(text);
    if !changed {
        return Some(out);
    }
    if out == TEXT {
        return None;
    }
    // letters in another script become spaces: `deploy,σφάλμα` keeps `deploy`
    Some(text.chars().map(|c| if foreign(c) { ' ' } else { c }).collect())
}

/// Whether `text` has a letter in another script. A search query with one is answered by
/// full-text search alone: a vector of its English part would rank events without the other
/// words above the one that has them.
pub fn has_foreign(text: &str) -> bool {
    text.chars().any(foreign)
}

/// Clean every string in a JSON value (object keys too); returns how many changed. Only
/// for matching what journals before 0.10.3 stored; new events keep their text.
pub fn clean_value(v: &mut Value) -> usize {
    match v {
        Value::String(s) => {
            let (out, changed) = clean(s);
            if changed {
                *s = out;
            }
            usize::from(changed)
        }
        Value::Array(a) => a.iter_mut().map(clean_value).sum(),
        Value::Object(o) => {
            let mut n = 0;
            let keys: Vec<String> = o.keys().filter(|k| clean(k).1).cloned().collect();
            for k in keys {
                if let Some(x) = o.remove(&k) {
                    // a key stands for itself: an id, never a marker two keys could share
                    let mut new = id(&k);
                    // a key that already is that id stays apart: the two values both stay
                    while o.contains_key(&new) {
                        new.push('#');
                    }
                    o.insert(new, x);
                    n += 1;
                }
            }
            n + o.values_mut().map(clean_value).sum::<usize>()
        }
        _ => 0,
    }
}

/// A name that identifies something (a session, a branch, a key) as the journal stores it:
/// as it is when it has no word in another script, else `nonlatin-` and a hash of it, the
/// same for the same name and apart for different ones.
pub fn id(name: &str) -> String {
    use sha2::{Digest, Sha256};
    // a name that only looks like such an id (or like a masked one) is hashed as well, so
    // no literal name can take the id of another
    if !name.chars().any(foreign) && !name.starts_with("nonlatin-") && !name.starts_with("masked-") {
        return name.to_string();
    }
    let h = Sha256::digest(name.as_bytes());
    format!("nonlatin-{}", h.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_script_never_stays() {
        assert_eq!(clean("plain English text").0, "plain English text");
        assert_eq!(clean("café Müller naïve").0, "café Müller naïve");
        // the Greek words below are test data standing for any other script
        assert_eq!(clean("καλημέρα κόσμε σήμερα").0, TEXT);
        assert_eq!(clean("fix the bug in deploy.sh, παρακαλώ").0, "fix the bug in deploy.sh, [non-English]");
        let mut v = serde_json::json!({"prompt": "διόρθωσέ το", "input": {"content": "value = 1  # σχόλιο\nother = 2\n"}, "κλειδί": 1});
        assert!(clean_value(&mut v) >= 3);
        assert!(!v.to_string().chars().any(foreign), "{v}");
        assert_eq!(v["input"]["content"], "value = 1  # [non-English]\nother = 2\n");
    }

    #[test]
    fn the_embedding_model_gets_english_only() {
        assert_eq!(for_vectors("plain English text").as_deref(), Some("plain English text"));
        // the Greek words below are test data standing for any other script
        assert_eq!(for_vectors("καλημέρα κόσμε σήμερα"), None);
        let mixed = for_vectors("fix the bug in deploy.sh παρακαλώ now,σήμερα").unwrap();
        assert_eq!(mixed.split_whitespace().collect::<Vec<_>>(), ["fix", "the", "bug", "in", "deploy.sh", "now,"]);
        assert_eq!(for_vectors("deploy διόρθωση σφάλματος"), None);
        assert!(has_foreign("deploy σφάλμα") && !has_foreign("deploy fix ?"));
    }

    #[test]
    fn a_name_in_another_script_becomes_a_stable_id_of_its_own() {
        assert_eq!(id("feature/login"), "feature/login");
        let (a, b) = (id("feature/δοκιμή"), id("feature/άλλο"));
        assert!(a.starts_with("nonlatin-") && a != b && a == id("feature/δοκιμή"), "{a} {b}");
        let mut v = serde_json::json!({"α": 1, "β": 2});
        clean_value(&mut v);
        assert_eq!(v.as_object().unwrap().len(), 2, "two keys stay two");
        // a literal name shaped like an id never takes that id
        assert_ne!(id(&a), a);
        assert!(id(&a).starts_with("nonlatin-"));
        let mut v = serde_json::json!({"α": 1});
        v[id("α")] = serde_json::json!(2);
        clean_value(&mut v);
        assert_eq!(v.as_object().unwrap().len(), 2, "{v}");
    }
}
