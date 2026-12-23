/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use super::*;

fn hit(body: &str) -> Hit {
    Hit { title: "The relay".into(), body: body.into(), ..Default::default() }
}

fn numbered(n: usize) -> String {
    (0..n).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ")
}

#[test]
fn words_are_numbered_the_way_the_index_does() {
    let text = "Порт 7001: the relay's «ящик», v2.10";
    let found: Vec<&str> = words(text).into_iter().map(|(a, z)| &text[a..z]).collect();
    assert_eq!(found, ["Порт", "7001", "the", "relay", "s", "ящик", "v2", "10"]);
    assert!(words(" — ").is_empty());
}

#[test]
fn a_hundred_words_of_a_long_entry_are_read() {
    assert_eq!(passage(&hit("Port 7001."), (0, 1)), "Port 7001.");
    let long = hit(&numbered(1000));
    let start = passage(&long, (0, 0));
    assert!(start.starts_with("w0 w1 ") && start.ends_with(" w99 …"), "{start}");
    let middle = passage(&long, (0, 467));
    assert!(middle.starts_with("… w467 ") && middle.ends_with(" w566 …"), "{middle}");
    let end = passage(&long, (0, 999));
    assert!(end.starts_with("… w900 ") && end.ends_with(" w999"), "{end}");
}

/// The words of the question lead when enough of them stand together, else the piece nearest
/// by meaning, and in a long piece the words again.
#[test]
fn where_a_long_entry_is_read() {
    let body = numbered(1000);
    let at = |word, share| Some(Place { text: 0, word, share });
    let piece = |from: usize, to: usize| Some(body.find(&format!("w{from} ")).unwrap()..body.find(&format!("w{to} ")).unwrap());
    let (none, late) = (|_: &str| None, |_: &str| Some(120));
    assert_eq!(begin(&body, at(500, 0.9), piece(200, 280), none), (0, 467), "sure of the words");
    assert_eq!(begin(&body, at(500, 0.1), piece(200, 280), late), (0, 200), "a short piece from its beginning");
    assert_eq!(begin(&body, at(500, 0.1), piece(200, 350), late), (0, 200 + 87), "a long one around the words in it");
    assert_eq!(begin(&body, None, piece(200, 350), none), (0, 200), "or from its beginning");
    assert_eq!(begin(&body, at(500, 0.1), None, none), (0, 467), "a stray word is better than nothing");
    assert_eq!(begin(&body, None, None, none), (0, 0));
}

/// What closed an incident stands in its resolution.
#[test]
fn the_text_with_the_place_is_the_one_read() {
    let mut closed = hit("Requests time out.");
    closed.resolution = "Restarted the relay.".into();
    assert_eq!(passage(&closed, (1, 0)), "Restarted the relay.");
    assert_eq!(passage(&closed, (0, 0)), "Requests time out.");
}
