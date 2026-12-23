/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! How else a code may be written: an order number, a part, a version, a commit.
//!
//! The index cuts text at everything that is not a letter or a digit, so "AX-3343-C",
//! "AX 3343-C" and "ax3343c" are different words to it, and a question that leaves a dash
//! out would find nothing. `index_names.rs` asks the base which of these ways it has.

/// Beyond so many places to cut or join a code only a few ways of all are tried.
const PLACES: usize = 4;
/// The shortest beginning of a commit that people write.
const HASH: usize = 7;

fn digit(c: char) -> bool {
    c.is_ascii_digit()
}

/// The ways as good as the asked one, for the words of a code in lower case: side by side,
/// and joined. Numbers are never joined: 4.6.11 is not 4611.
pub fn same(words: &[String]) -> Vec<Vec<String>> {
    let mut out = vec![words.to_vec()];
    if words.len() > 1 && !words.windows(2).any(numbers_meet) {
        out.push(vec![words.concat()]);
    }
    out
}

fn numbers_meet(pair: &[String]) -> bool {
    pair[0].ends_with(digit) && pair[1].starts_with(digit)
}

/// The other ways: joined at some joints only, cut where letters meet digits, and a version
/// with its `v` or without it.
pub fn others(words: &[String]) -> Vec<Vec<String>> {
    let pieces: Vec<String> = words.iter().flat_map(|word| cut(word)).collect();
    // before which pieces it may be cut or joined
    let free: Vec<usize> = (1..pieces.len()).filter(|i| !numbers_meet(&pieces[i - 1..=*i])).collect();
    let row = |cut: &dyn Fn(usize) -> bool| {
        let mut row: Vec<String> = vec![];
        for (i, piece) in pieces.iter().enumerate() {
            let joined = free.iter().position(|f| *f == i).is_some_and(|nth| !cut(nth));
            match row.last_mut() {
                Some(word) if joined => word.push_str(piece),
                _ => row.push(piece.clone()),
            }
        }
        row
    };
    let mut out: Vec<Vec<String>> = if free.len() <= PLACES {
        (0..1usize << free.len()).map(|way| row(&|nth| way >> nth & 1 == 1)).collect()
    } else {
        vec![row(&|_| false), row(&|_| true)]
    };
    out.extend(version(words));
    let first = same(words);
    // "a 100 MB file" is not about the A100
    let article = |row: &[String]| row.len() == 2 && row[0] == "a";
    out.retain(|row| !first.contains(row) && !article(row));
    out
}

/// "v4.6.11" for "4.6.11" and the other way round. Two numbers are too few to be sure.
fn version(words: &[String]) -> Option<Vec<String>> {
    let number = |w: &str| !w.is_empty() && w.chars().all(digit);
    let (first, rest) = words.split_first()?;
    if rest.len() < 2 || !rest.iter().all(|w| number(w)) {
        return None;
    }
    let first = match first.strip_prefix('v') {
        Some(bare) if number(bare) => bare.to_string(),
        None if number(first) => format!("v{first}"),
        _ => return None,
    };
    Some([vec![first], rest.to_vec()].concat())
}

/// A word taken apart where letters meet digits.
fn cut(word: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for c in word.chars() {
        match out.last_mut() {
            Some(piece) if piece.ends_with(digit) == digit(c) => piece.push(c),
            _ => out.push(c.to_string()),
        }
    }
    out
}

/// The hash of a commit, or its beginning. It has letters and digits: "defaced" is a word
/// and 1700000 a number.
pub fn hash(words: &[String]) -> Option<&str> {
    let [word] = words else { return None };
    (word.len() >= HASH && hex(word) && word.contains(digit) && word.contains(|c| !digit(c))).then_some(word)
}

pub fn hex(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_hexdigit())
}

/// The beginnings of `hash` that may stand for it, the longest first.
pub fn beginnings(hash: &str) -> impl Iterator<Item = &str> {
    (HASH..hash.len()).rev().map(|end| &hash[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(code: &str, ways: fn(&[String]) -> Vec<Vec<String>>) -> Vec<String> {
        let words: Vec<String> = code.split(['-', '.', '_']).map(str::to_string).collect();
        ways(&words).into_iter().map(|row| row.join(" ")).collect()
    }

    #[test]
    fn a_code_is_joined_only_where_no_number_grows() {
        assert_eq!(rows("inv-00595", same), ["inv 00595", "inv00595"]);
        assert_eq!(rows("max_retry_count", same), ["max retry count", "maxretrycount"]);
        assert_eq!(rows("4.6.11", same), ["4 6 11"]);
        assert_eq!(rows("e4009", same), ["e4009"]);
    }

    #[test]
    fn a_code_is_cut_where_letters_meet_digits() {
        assert_eq!(rows("e4009", others), ["e 4009"]);
        assert_eq!(rows("ax3343c", others), ["ax 3343c", "ax3343 c", "ax 3343 c"]);
        assert_eq!(rows("ax3343-c", others), ["ax 3343c", "ax 3343 c"]);
        assert_eq!(rows("a100", others), Vec::<String>::new(), "an article before a number");
        // too many places: only all together and all apart
        assert_eq!(rows("a1b2c3d", others), ["a 1 b 2 c 3 d"]);
        assert_eq!(rows(&"a1".repeat(80), others), [["a 1"; 80].join(" ")]);
    }

    #[test]
    fn a_version_has_its_v_or_not() {
        assert!(rows("v4.6.11", others).contains(&"4 6 11".to_string()));
        assert_eq!(rows("4.6.11", others), ["v4 6 11"]);
        assert_eq!(rows("10.0", others), Vec::<String>::new());
    }

    #[test]
    fn a_hash_has_letters_and_digits() {
        let one = |word: &str| hash(&[word.to_string()]).map(str::to_string);
        assert_eq!(one("1d9f0f5"), Some("1d9f0f5".into()));
        for word in ["1d9f0f", "defaced", "1700000", "1d9f0g5"] {
            assert_eq!(one(word), None, "{word}");
        }
        assert_eq!(beginnings("1d9f0f5a1").collect::<Vec<_>>(), ["1d9f0f5a", "1d9f0f5"]);
    }
}
