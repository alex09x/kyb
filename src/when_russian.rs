/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Questions about the past in Russian.
//!
//! A date and what is asked of it are said in the same order as in English, in other forms of
//! the words. So each word of time gets its English one, which `when.rs` reads, and stays where
//! it is in the question. The other words are left alone: they say what the entry is about.

use super::dates::{COUNTS, MONTHS, TIMES};
use super::Word;

/// Words with one form, and those whose forms mean different things. "In the environment" and
/// "on Wednesday" differ by one letter, so only the second is here.
const WORDS: &[(&str, &str)] = &[
    ("в", "in"), ("во", "in"), ("на", "on"), ("до", "before"), ("к", "by"), ("ко", "by"), ("после", "after"), ("между", "between"),
    ("около", "around"), ("примерно", "about"), ("за", "in"), ("и", "and"), ("назад", "ago"), ("вчера", "yesterday"),
    ("позавчера", "day before yesterday"), ("несколько", "several"), ("пару", "a couple"), ("летом", "in summer"), ("осенью", "in autumn"),
    ("зимой", "in winter"), ("весной", "in spring"), ("лето", "summer"), ("лета", "summer"), ("осень", "autumn"), ("осени", "autumn"),
    ("зиму", "winter"), ("зимы", "winter"), ("весну", "spring"), ("весны", "spring"), ("начале", "early"), ("началу", "beginning"),
    ("начала", "beginning"), ("конце", "late"), ("концу", "end"), ("конца", "end"), ("середине", "mid"), ("прежде", "previously"),
    ("изначально", "originally"), ("первоначально", "originally"), ("май", "may"), ("мая", "may"), ("мае", "may"), ("маю", "may"),
    ("среду", "wednesday"), ("день", "day"), ("дня", "day"), ("дней", "day"), ("дни", "day"), ("лет", "year"), ("год", "year"),
    ("года", "year"), ("году", "year"), ("один", "one"), ("одну", "one"), ("два", "two"), ("две", "two"), ("три", "three"),
    ("четыре", "four"), ("пять", "five"), ("шесть", "six"), ("семь", "seven"), ("восемь", "eight"), ("девять", "nine"),
    ("десять", "ten"), ("двух", "two"), ("трех", "three"), ("четырех", "four"), ("пяти", "five"), ("шести", "six"), ("семи", "seven"),
    ("восьми", "eight"), ("девяти", "nine"), ("десяти", "ten"), ("нескольких", "several"), ("изменения", "changes"), ("изменений", "changes"), ("история", "history of"), ("историю", "history of"),
    ("истории", "history of"), ("перенес", "moved"), ("перешел", "moved"),
];

const NOUNS: &[&str] = &["", "а", "у", "е", "ы", "и", "ь", "я", "ю", "ей", "ов", "ев", "ом", "ем"];
const ADJECTIVES: &[&str] = &[
    "ый", "ий", "ой", "ая", "яя", "ое", "ее", "ого", "его", "ому", "ему", "ом", "ем", "ую", "юю", "ей", "ые", "ие", "ых", "их", "ым",
    "им", "ье", "ья", "ьей", "ью", "ьем", "ьего",
];
const PAST: &[&str] = &["л", "ла", "ло", "ли", "лся", "лась", "лось", "лись"];

/// The beginnings of words that have many forms, with the endings these take.
type Forms = (&'static [&'static str], &'static [(&'static str, &'static str)]);
const FORMS: &[Forms] = &[
    (NOUNS, &[
        ("январ", "january"), ("феврал", "february"), ("март", "march"), ("апрел", "april"), ("июн", "june"), ("июл", "july"),
        ("август", "august"), ("сентябр", "september"), ("октябр", "october"), ("ноябр", "november"), ("декабр", "december"),
        ("понедельник", "monday"), ("вторник", "tuesday"), ("четверг", "thursday"), ("пятниц", "friday"), ("суббот", "saturday"),
        ("воскресень", "sunday"), ("минут", "minute"), ("час", "hour"), ("недел", "week"), ("месяц", "month"), ("квартал", "quarter"),
        ("половин", "half"),
    ]),
    (ADJECTIVES, &[
        ("прошл", "last"), ("последн", "the last"), ("перв", "first"), ("втор", "second"), ("трет", "third"), ("четверт", "fourth"),
        ("прежн", "the previous"), ("бывш", "the former"),
    ]),
    (PAST, &[
        ("бы", "was"), ("измени", "changed"), ("изменя", "changed"), ("меня", "changed"), ("поменя", "changed"), ("смени", "changed"),
        ("обнови", "updated"), ("обновля", "updated"), ("перенес", "moved"), ("переноси", "moved"), ("переш", "moved"),
        ("переходи", "moved"), ("переве", "moved"), ("переводи", "moved"), ("перееха", "moved"), ("переезжа", "moved"),
        ("добави", "added"), ("удали", "removed"), ("убра", "removed"), ("подня", "raised"), ("повыси", "raised"),
        ("увеличи", "increased"), ("снизи", "lowered"), ("понизи", "lowered"), ("уменьши", "reduced"), ("замени", "replaced"),
        ("переименова", "renamed"), ("ста", "became"),
    ]),
];
/// Other verbs of the past end in one of these letters, "л" and an ending of [`PAST`].
const BEFORE_L: &str = "аеиоуыя";
const SHORT: &[&str] = &["жил", "шел", "шла", "шли", "вел", "дал", "мог", "могла", "могли", "нес", "несла", "несли"];
/// And these nouns look like them: "каналы", "модели", "правила".
const LIKE_THEM: &[&str] = &[
    "вокзал", "дел", "детал", "дол", "зал", "интервал", "кабел", "канал", "журнал", "материал", "модел", "модул", "начал", "недел", "оригинал",
    "отдел", "парол", "персонал", "показател", "пользовател", "портал", "правил", "предел", "профил", "раздел", "рол", "сигнал", "сил",
    "терминал", "узел", "филиал", "финал", "цел",
];

/// One of these, "a week ago". The other forms come after a number.
const SINGLE: &[&str] = &["минуту", "час", "день", "неделю", "месяц", "квартал", "год"];
/// What a date may begin with, besides a month, a day of the week and a figure.
const BEGINS: &[&str] = &["last", "the last", "first", "second", "third", "fourth", "early", "late", "mid", "beginning", "end", "summer", "autumn", "winter", "spring"];

/// What several words say together.
const PHRASES: &[(&[&str], &str)] =
    &[(&["с", "каких", "пор"], "since when"), (&["как", "давно"], "how long ago"), (&["больше", "не"], "no longer"), (&["со", "временем"], "over time")];

fn one(word: &str) -> Option<&'static str> {
    if let Some((_, english)) = WORDS.iter().find(|(russian, _)| *russian == word) {
        return Some(english);
    }
    let form = |(endings, words): &Forms| {
        words.iter().find(|(stem, _)| word.strip_prefix(stem).is_some_and(|end| endings.contains(&end))).map(|(_, english)| *english)
    };
    FORMS.iter().find_map(form)
}

fn did(word: &str) -> bool {
    let of = |stem: &str| word.strip_prefix(stem).is_some_and(|end| PAST.contains(&end));
    let noun = || LIKE_THEM.iter().any(|noun| word.strip_prefix(noun).is_some_and(|end| ["", "а", "о", "и"].contains(&end)));
    let verb = || PAST.iter().any(|end| word.strip_suffix(end).is_some_and(|stem| stem.chars().count() >= 2 && stem.ends_with(|c| BEFORE_L.contains(c))));
    SHORT.contains(&word) || word == "перенес" || FORMS[2].1.iter().any(|(stem, _)| of(stem)) || verb() && !noun()
}

/// Whether an English word says how many: "two weeks ago".
fn counts(word: &str) -> bool {
    COUNTS.contains(&word) || ["several", "a couple"].contains(&word)
}

/// "4-го", "2025-м".
fn figure(word: &str) -> Option<&str> {
    let (digits, end) = word.split_at(word.find(|c: char| !c.is_ascii_digit())?);
    (!digits.is_empty() && ["го", "м", "е", "й", "ом", "ое", "ого"].contains(&end.trim_start_matches('-'))).then_some(digits)
}

/// The words of a question with the English ones for those of time, each of them in the place of
/// the Russian one. A question without a Russian letter stays as it is.
pub fn read<'a>(words: Vec<Word<'a>>) -> Vec<Word<'a>> {
    let low: Vec<String> = words.iter().map(|word| word.low.replace('ё', "е")).collect();
    if !low.iter().any(|word| word.chars().any(|c| ('а'..='я').contains(&c))) {
        return words;
    }
    let is = |at: usize, of: &[&str]| low.get(at).is_some_and(|word| of.contains(&word.as_str()));
    let english = |at: usize| low.get(at).and_then(|word| one(word)).unwrap_or_default();
    let year = |at: usize| low.get(at).is_some_and(|word| word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit()));
    let (mut out, mut at): (Vec<Word>, usize) = (vec![], 0);
    let mut push = |text: &'a str, said: &str| out.extend(said.split(' ').map(|low| Word { text, low: low.to_string(), time: true }));
    while at < words.len() {
        let text = words[at].text;
        if let Some((phrase, said)) = PHRASES.iter().find(|(phrase, _)| (0..phrase.len()).all(|i| is(at + i, &phrase[i..=i]))) {
            let (said, last): (Vec<&str>, usize) = (said.split(' ').collect(), phrase.len() - 1);
            for (nth, word) in said.iter().enumerate() {
                push(words[at + if nth + 1 == said.len() { last } else { nth.min(last) }].text, word);
            }
            at += phrase.len();
            continue;
        }
        let dated = |at: usize| {
            let said = english(at);
            low.get(at).is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit())) || MONTHS.contains(&said) || said.ends_with("day") && said.len() > 3 || BEGINS.contains(&said)
        };
        // "с" is "with" as well
        let from = |at: usize| is(at, &["с", "со"]) && dated(at + 1);
        let later = |of: &[&str]| (at + 1..low.len().min(at + 6)).any(|i| is(i, of));
        let begun = (at.saturating_sub(5)..at).any(from);
        let last = english(at.wrapping_sub(1));
        // "on July 4" is said without a word for "on"
        let day = figure(&low[at]).unwrap_or(&low[at]).parse().is_ok_and(|day: u32| (1..=31).contains(&day));
        if day && MONTHS.contains(&english(at + 1)) && !(TIMES.contains(&last) || is(at.wrapping_sub(1), &["с", "со", "по", "раньше", "на", "между", "и"])) {
            push(text, "on");
        }
        let said = match low[at].as_str() {
            // "from July 1 to August 1", and "since July 1" when no end follows
            "с" | "со" if dated(at + 1) => if later(&["по", "до", "на"]) { "from" } else { "since" },
            "по" | "до" if begun => "to",
            "на" if begun && low.iter().any(|word| did(word)) => "to",
            "раньше" => if dated(at + 1) { "before" } else { "previously" },
            "предыдущий" | "предыдущая" | "предыдущее" | "предыдущего" | "предыдущей" if low.iter().any(|word| did(word)) => "the previous",
            // "when did it change", but not "what to do when it fell"
            "когда" => if at == 0 && (1..low.len()).any(|i| did(&low[i])) { "when did" } else { "when" },
            "скажи" | "подскажи" | "знаешь" | "помнишь" | "известно" => "know",
            "этот" | "эта" | "эту" | "этой" | "этом" | "этого" | "этим" if !english(at + 1).is_empty() => "this",
            // the word "year" after its number
            "год" | "года" | "году" if at > 0 && (year(at - 1) || figure(&low[at - 1]).is_some_and(|y| y.len() == 4)) => {
                at += 1;
                continue;
            }
            // "last summer", not "last in summer"
            "летом" | "осенью" | "зимой" | "весной" if last == "last" || is(at.wrapping_sub(1), &["этим", "этой"]) => &one(&low[at]).unwrap_or_default()[3..],
            // "a week ago" has no article
            word if is(at + 1, &["назад"]) && SINGLE.contains(&word) && !(at > 0 && (counts(last) || low[at - 1].parse::<u32>().is_ok())) => {
                push(text, "a");
                english(at)
            }
            word if did(word) && one(word).is_none() => "worked",
            word => one(word).or(figure(word)).unwrap_or_default(),
        };
        if said.is_empty() {
            push(text, &low[at]);
        } else {
            push(text, said);
        }
        at += 1;
    }
    out
}
