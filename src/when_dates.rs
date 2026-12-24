/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Dates in the words of a question: 2026-07-04, July 4, early 2026, last week, two months ago.

use super::Word;
use chrono::{DateTime, Datelike, Days, Duration, Months, NaiveDate, NaiveTime, Utc, Weekday};

#[derive(Default)]
pub struct Date {
    /// How many words it takes.
    pub words: usize,
    /// Its first and its last second.
    pub from: i64,
    pub to: i64,
    /// It is a date whatever stands before it.
    pub alone: bool,
    /// After an article it is part of a name.
    pub names: bool,
    /// A year and nothing else.
    pub year: bool,
    /// A month of a year: a date at the end of a question whatever stands before it.
    pub full: bool,
    /// A weekday or a month alone, which may as well be a value: "moved from Friday to Monday".
    pub bare: bool,
    /// Counted from now: yesterday, two weeks ago.
    counted: bool,
    /// So long before it there was another one of the name: a week before a Monday, twelve
    /// months before a July.
    pub every: Option<Every>,
}

#[derive(Clone, Copy)]
pub enum Every {
    Week,
    Year,
}

impl Date {
    /// When it starts as the beginning of a time that ends at `end`: "between December and
    /// January" crosses the new year. None when it comes after the end.
    pub fn starts_before(&self, end: i64) -> Option<i64> {
        if self.from <= end {
            return Some(self.from);
        }
        let from = DateTime::from_timestamp(self.from, 0)?;
        let last = match self.every? {
            Every::Week => from.checked_sub_days(Days::new(7)),
            Every::Year => from.checked_sub_months(Months::new(12)),
        };
        last.map(|from| from.timestamp()).filter(|from| *from <= end)
    }
}

type Seconds = (i64, i64);
/// How many words name it, its first day and how many months it takes.
type Stretch = (usize, NaiveDate, u32);

pub const MONTHS: [&str; 12] = [
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december",
];
/// Words after which "may", "march" and "fall" are a time, and "this May" is one too.
pub const TIMES: [&str; 18] = [
    "in", "since", "until", "till", "before", "after", "by", "during", "of", "last", "this", "early", "mid", "late", "around", "about",
    "circa", "still",
];
pub const COUNTS: [&str; 12] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
const UNITS: [&str; 7] = ["minute", "hour", "day", "week", "month", "quarter", "year"];

fn days(first: NaiveDate, last: NaiveDate) -> Seconds {
    let start = |day: NaiveDate| day.and_time(NaiveTime::MIN).and_utc().timestamp();
    (start(first), start(last) + 86_399)
}

fn day(of: NaiveDate) -> Seconds {
    days(of, of)
}

/// So many months from the first of one of them.
fn months(first: NaiveDate, count: u32) -> Option<Seconds> {
    Some(days(first, first.checked_add_months(Months::new(count))?.pred_opt()?))
}

/// The date that starts at word `i`.
pub fn at(words: &[Word], i: usize, now: DateTime<Utc>) -> Option<Date> {
    let date = said(words, i, now)?;
    let has = |is: fn(&str) -> bool| words[i..i + date.words].iter().any(|w| is(&w.low));
    let every = if has(|w| weekday(w).is_some()) {
        Some(Every::Week)
    } else if date.counted || has(|w| w == "year" || w.split(['-', '/', '.']).any(number)) {
        None
    } else {
        Some(Every::Year)
    };
    Some(Date { every, ..date })
}

fn said(words: &[Word], i: usize, now: DateTime<Utc>) -> Option<Date> {
    let low = |k: usize| words.get(i + k).map_or("", |w| w.low.as_str());
    let today = now.date_naive();
    let date = |words: usize, (from, to): Seconds| Date { words, from, to, names: true, ..Date::default() };
    if let Some(span) = figures(words[i].text) {
        return Some(Date { alone: true, ..date(1, span) });
    }
    if let Some((taken, span)) = part(words, i, today) {
        return Some(Date { names: false, ..date(taken, span) });
    }
    if let (Some(month), Some(d)) = (month(words, i), day_of_month(low(1))) {
        return Some(match year_at(words, i + 2, today) {
            // a day of 1728
            None if number(low(2)) => return None,
            Some((more, y)) => date(2 + more, day(NaiveDate::from_ymd_opt(y, month, d)?)),
            None => date(2, day(latest(month, d, today)?)),
        });
    }
    if let Some(d) = day_of_month(low(0)) {
        let of = 1 + usize::from(low(1) == "of");
        if let Some(month) = month(words, i + of) {
            let (taken, on) = match year_at(words, i + of + 1, today) {
                None if number(low(of + 1)) => return None,
                Some((more, y)) => (of + 1 + more, NaiveDate::from_ymd_opt(y, month, d)?),
                None => (of + 1, latest(month, d, today)?),
            };
            return Some(Date { names: false, ..date(taken, day(on)) });
        }
    }
    if let Some((taken, first, count)) = stretch(words, i, today) {
        let span = months(first, count)?;
        // "last July" and "last year" are over, whatever today is
        let relative = ["last", "this"].contains(&low(0));
        let year = count == 12 && !relative;
        // "the summer of 2026", but "the summer release"
        let names = !relative && low(1) != "of";
        return Some(Date { year, alone: relative, names, full: taken > 1 && count < 12, bare: taken == 1, ..date(taken, span) });
    }
    relative(words, i, now)
}

/// A month, a season, a quarter or a year: July 2026, last summer, Q3, March of last year.
fn stretch(words: &[Word], i: usize, today: NaiveDate) -> Option<Stretch> {
    let which = words.get(i)?.low.as_str();
    if let Some((taken, y)) = year_at(words, i, today).filter(|_| which != "of") {
        return Some((taken, NaiveDate::from_ymd_opt(y, 1, 1)?, 12));
    }
    let named = i + usize::from(["last", "this"].contains(&which));
    let word = words.get(named)?;
    let quarter = || word.low.strip_prefix('q').and_then(|q| q.parse::<u32>().ok()).filter(|q| (1..=4).contains(q));
    let season = || match word.low.as_str() {
        "spring" => Some(3),
        "summer" => Some(6),
        "autumn" => Some(9),
        "fall" if named > 0 && TIMES.contains(&words[named - 1].low.as_str()) => Some(9),
        "winter" => Some(12),
        _ => None,
    };
    let (first, count) = match (month(words, named), quarter()) {
        (Some(month), _) => (month, 1),
        (_, Some(quarter)) => (3 * quarter - 2, 3),
        _ => (season()?, 3),
    };
    let on = |y: i32| NaiveDate::from_ymd_opt(y, first, 1);
    if let Some((more, y)) = year_at(words, named + 1, today) {
        // the winter of 2026 is the one it began with or the one it ended with
        return (first != 12 || count == 1).then_some((named + 1 + more - i, on(y)?, count));
    }
    // "Spring" is a product, unless a year says otherwise
    if count == 3 && !word.time && word.text.starts_with(char::is_uppercase) && !word.text.starts_with('Q') && named > 0 {
        return None;
    }
    let mut start = latest(first, 1, today)?;
    let end = start.checked_add_months(Months::new(count))?;
    if which == "last" && end > today {
        start = on(start.year() - 1)?;
    }
    // in January "this July" is still to come
    if which == "this" && end.pred_opt()?.year() < today.year() {
        return None;
    }
    Some((named + 1 - i, start, count))
}

/// A part of such a stretch: early 2026, mid-July, the first half of last year, the last week of May.
fn part(words: &[Word], i: usize, today: NaiveDate) -> Option<(usize, Seconds)> {
    let low = |k: usize| words.get(i + k).map_or("", |w| w.low.as_str());
    let (taken, parts, nth) = match (low(0), low(1)) {
        ("early", _) => (1, 3, 0),
        ("mid" | "middle", _) => (1, 3, 1),
        ("late", _) => (1, 3, 2),
        (word, unit) => {
            let parts = ["half", "third", "quarter", "week"].iter().position(|u| *u == unit)? as u32 + 2;
            let nth = ["first", "second", "third", "fourth", "fifth"].iter().position(|n| *n == word).map(|n| n as u32);
            (2, parts, nth.or((word == "last").then_some(parts - 1)).filter(|n| *n < parts)?)
        }
    };
    let of = usize::from(["of", "in"].contains(&low(taken)));
    let (more, first, count) = stretch(words, i + taken + of, today)?;
    let taken = taken + of + more;
    if count % parts == 0 {
        let size = count / parts;
        return Some((taken, months(first.checked_add_months(Months::new(nth * size))?, size)?));
    }
    let last = first.checked_add_months(Months::new(count))?.pred_opt()?;
    let all = (last - first).num_days() as u32 + 1;
    let on = |day: u32| first.checked_add_days(Days::new(day.into()));
    Some((taken, match (parts, low(0)) {
        // five weeks touch a month, and each but the last has seven days
        (5, "last") => days(on(all - 7)?, last),
        (5, _) => days(on(7 * nth)?, on((7 * nth + 6).min(all - 1))?),
        _ => days(on(all * nth / parts)?, on(all * (nth + 1) / parts - 1)?),
    }))
}

/// The date a stretch of time ends with, linked to its start at word `at`: "to 2026-08-01",
/// "and July 3".
pub fn end(words: &[Word], at: usize, now: DateTime<Utc>) -> Option<Date> {
    let link = ["to", "and", "until", "till", "through"].contains(&words.get(at)?.low.as_str()) && at + 1 < words.len();
    if link { self::at(words, at + 1, now) } else { None }
}

/// 2026-07-04, 2026-07, 2026/07/04, 4.7.2026, 7/14/2026, or a time with its zone.
fn figures(text: &str) -> Option<Seconds> {
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return Some((at.timestamp(), at.timestamp()));
    }
    let parts: Vec<&str> = text.split(['-', '/', '.']).collect();
    let number = |at: usize| parts.get(at).filter(|p| p.len() <= 2).and_then(|p| p.parse::<u32>().ok());
    let whole = |at: usize| parts.get(at).and_then(|p| year(p));
    let one = text.chars().filter(|c| !c.is_ascii_digit()).collect::<Vec<char>>();
    match (&one[..], parts.len()) {
        (['-', '-'] | ['/', '/'], 3) if whole(0).is_some() => Some(day(NaiveDate::from_ymd_opt(whole(0)?, number(1)?, number(2)?)?)),
        (['-'], 2) if whole(0).is_some() => months(NaiveDate::from_ymd_opt(whole(0)?, number(1)?, 1)?, 1),
        (['.', '.'], 3) => Some(day(NaiveDate::from_ymd_opt(whole(2)?, number(1)?, number(0)?)?)),
        // which one is the month shows only when the other cannot be one
        (['/', '/'], 3) => match (number(0)?, number(1)?) {
            (d, m) if d > 12 || d == m => Some(day(NaiveDate::from_ymd_opt(whole(2)?, m, d)?)),
            (m, d) if d > 12 => Some(day(NaiveDate::from_ymd_opt(whole(2)?, m, d)?)),
            _ => None,
        },
        _ => None,
    }
}

fn number(word: &str) -> bool {
    word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit())
}

fn year(word: &str) -> Option<i32> {
    word.parse().ok().filter(|y| word.len() == 4 && (1970..2100).contains(y))
}

/// The year named at word `i`: 2026, of 2026, last year, of this year.
fn year_at(words: &[Word], i: usize, today: NaiveDate) -> Option<(usize, i32)> {
    let low = |k: usize| words.get(i + k).map_or("", |w| w.low.as_str());
    let of = usize::from(low(0) == "of");
    match (low(of), low(of + 1)) {
        ("last", "year") => Some((of + 2, today.year() - 1)),
        ("this", "year") => Some((of + 2, today.year())),
        (word, _) => Some((of + 1, year(word)?)),
    }
}

/// A month by its name or the first letters of it. "May" and "March" are words of their own
/// without a capital, a year after them or a word like "in" before them.
fn month(words: &[Word], i: usize) -> Option<u32> {
    let word = words.get(i)?;
    let low = word.low.as_str();
    let nth = MONTHS.iter().position(|m| *m == low || (3..=4).contains(&low.len()) && m.starts_with(low))?;
    let time = || {
        word.time
            || word.text.starts_with(char::is_uppercase)
            || words.get(i + 1).is_some_and(|w| year(&w.low).is_some())
            || i > 0 && TIMES.contains(&words[i - 1].low.as_str())
    };
    (!["may", "march", "mar"].contains(&low) || time()).then_some(nth as u32 + 1)
}

fn day_of_month(word: &str) -> Option<u32> {
    let digits = ["st", "nd", "rd", "th"].iter().find_map(|end| word.strip_suffix(end)).unwrap_or(word);
    digits.parse().ok().filter(|d| digits.len() <= 2 && (1..=31).contains(d))
}

/// The last such day that is not after `today`; February 29 may be eight years back.
fn latest(month: u32, day: u32, today: NaiveDate) -> Option<NaiveDate> {
    (0..=8).find_map(|back| NaiveDate::from_ymd_opt(today.year() - back, month, day).filter(|d| *d <= today))
}

/// Counts that name no number: a few, several.
const VAGUE: [&str; 3] = ["few", "several", "some"];

fn count(word: &str) -> Option<u32> {
    let named = || COUNTS.iter().position(|c| *c == word).map(|n| n as u32 + 1);
    match word {
        "a" | "an" => Some(1),
        _ => word.parse().ok().filter(|n| (1..1000).contains(n)).or_else(named),
    }
}

fn unit(word: &str) -> Option<&'static str> {
    UNITS.into_iter().find(|u| word.strip_suffix('s').unwrap_or(word) == *u)
}

fn weekday(word: &str) -> Option<Weekday> {
    word.parse().ok().filter(|_| word.ends_with("day"))
}

fn back(now: DateTime<Utc>, count: u32, unit: &str) -> Option<DateTime<Utc>> {
    match unit {
        "minute" => now.checked_sub_signed(Duration::minutes(count.into())),
        "hour" => now.checked_sub_signed(Duration::hours(count.into())),
        "day" => now.checked_sub_days(Days::new(count.into())),
        "week" => now.checked_sub_days(Days::new(7 * u64::from(count))),
        "month" => now.checked_sub_months(Months::new(count)),
        "quarter" => now.checked_sub_months(Months::new(3 * count)),
        _ => now.checked_sub_months(Months::new(12 * count)),
    }
}

/// The first day of the week, month, quarter or year that `of` is in.
fn starts(of: NaiveDate, unit: &str) -> Option<NaiveDate> {
    match unit {
        "week" => of.checked_sub_days(Days::new(of.weekday().num_days_from_monday().into())),
        "month" => of.with_day(1),
        "quarter" => of.with_day(1)?.with_month(of.month0() / 3 * 3 + 1),
        "year" => NaiveDate::from_ymd_opt(of.year(), 1, 1),
        _ => Some(of),
    }
}

/// A date counted from today: yesterday, two weeks ago, last month, on Monday.
fn relative(words: &[Word], i: usize, now: DateTime<Utc>) -> Option<Date> {
    let low = |k: usize| words.get(i + k).map_or("", |w| w.low.as_str());
    let (today, clock) = (now.date_naive(), now.timestamp());
    let date = |words: usize, (from, to): Seconds| Some(Date { words, from, to, alone: true, counted: true, ..Date::default() });
    let ago = |count: u32| Some(day(today.checked_sub_days(Days::new(count.into()))?));
    let since = |day: Weekday| match (7 + today.weekday().num_days_from_monday() - day.num_days_from_monday()) % 7 {
        0 => 7,
        days => days,
    };
    match low(0) {
        "yesterday" => return date(1, ago(1)?),
        "day" if (low(1), low(2)) == ("before", "yesterday") => return date(3, ago(2)?),
        "last" if low(1) == "night" => return date(2, ago(1)?),
        "last" if weekday(low(1)).is_some() => return date(2, ago(since(weekday(low(1))?))?),
        "last" | "past" => {
            // "the past few months" may be five
            let counted = count(low(1)).or_else(|| VAGUE.contains(&low(1)).then_some(5));
            let more = usize::from(counted.is_some());
            let unit = unit(low(1 + more))?;
            // "the last week" and "the last 3 days" reach to now, "last week" is the one before this
            let rolling = counted.is_some() || low(0) == "past" || i > 0 && words[i - 1].low == "the" || UNITS[..3].contains(&unit);
            let last = starts(today, unit)?.pred_opt()?;
            let span = if rolling { (back(now, counted.unwrap_or(1), unit)?.timestamp(), clock) } else { days(starts(last, unit)?, last) };
            return date(2 + more, span);
        }
        "this" => return date(2, (days(starts(today, unit(low(1))?)?, today).0, clock)),
        word => {
            if let Some(day) = weekday(word) {
                return Some(Date { alone: false, bare: true, ..date(1, ago(since(day))?)? });
            }
        }
    }
    // "a couple of weeks ago", "a few weeks ago"
    let start = usize::from(low(0) == "a" && ["couple", "few"].contains(&low(1)));
    let vague = VAGUE.contains(&low(start));
    let (words, count) = match low(start) {
        "couple" => (start + 1 + usize::from(low(start + 1) == "of"), 2),
        _ if vague => (start + 1, 2),
        word => (1, count(word)?),
    };
    let unit = unit(low(words)).filter(|_| ["ago", "back"].contains(&low(words + 1)))?;
    let then = back(now, count, unit)?;
    date(words + 2, match unit {
        _ if vague => (back(now, 5, unit)?.timestamp(), then.timestamp()),
        "minute" | "hour" => (then.timestamp(), then.timestamp()),
        _ => day(then.date_naive()),
    })
}
