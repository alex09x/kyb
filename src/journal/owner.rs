/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What the project file of a checkout says of KYB.
//!
//! An owner writes "KYB entries are edited by people only" into AGENTS.md. The model gets that
//! file among thousands of other words and overlooks the line before a write, most of all when it
//! states a fact and gives no order. The journal's server runs in the checkout, so it looks such
//! lines up and shows them where every session begins, in its instructions. It quotes them and
//! judges nothing: whether a line limits KYB is for the agent to read.

use super::redact;
use crate::edit_parts::{fence, heading, item};
use crate::statement::{plain, statements};
use std::path::Path;

/// The project files that agents read.
const FILES: [&str; 6] = ["AGENTS.md", "CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md", "GEMINI.md", "QWEN.md"];
/// A larger file is no instruction to an agent.
const LARGEST: u64 = 1 << 20;
/// So many characters are quoted of one paragraph, and so many in all: clients cut long
/// instructions.
const PARAGRAPH: usize = 400;
const QUOTED: usize = 1000;
/// What stands between these is not the owner's word: what the installer writes about KYB, where
/// its mark begins a line, and what a reader of the page does not see.
const SECTION: (&str, &str) = ("<!-- kyb:begin -->", "<!-- kyb:end -->");
const COMMENT: (&str, &str) = ("<!--", "-->");
/// Words that often stand in a limit. They only choose what is quoted when not everything fits.
const LIMITING: [&str; 24] = [
    "not", "no", "never", "only", "don't", "nobody", "without", "first", "ask", "read", "read-only", "local", "frozen", "freeze", "не", "нет",
    "нельзя", "только", "без", "сначала", "nicht", "nur", "solo", "pas",
];

/// What the project files under `top` say of KYB, as a sentence for an agent. Nothing when they
/// do not name it.
pub fn says(top: &Path) -> String {
    let mut found: Vec<(&str, String)> = vec![];
    for file in FILES {
        for said in read(top, file).map(|text| about_kyb(&text)).unwrap_or_default() {
            if !found.iter().any(|(_, known)| *known == said) {
                found.push((file, said));
            }
        }
    }
    let size = |said: &str| said.chars().count();
    if found.iter().map(|(_, said)| size(said)).sum::<usize>() > QUOTED {
        found.sort_by_key(|(_, said)| !limits(said));
    }
    let (mut files, mut quotes, mut left) = (Vec::<&str>::new(), vec![], QUOTED);
    for (file, said) in &found {
        if size(said) > left {
            continue;
        }
        left -= size(said);
        quotes.push(format!("\"{said}\""));
        if !files.contains(file) {
            files.push(file);
        }
    }
    if quotes.is_empty() {
        return String::new();
    }
    let more = match found.len() - quotes.len() {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let folder = top.file_name().unwrap_or_default().to_string_lossy();
    format!(
        "In the checkout {folder}, {} says of KYB: {}{more}. Where that limits KYB, as an order or as a plain fact, it holds for the tools \
         of the shared server too. ",
        files.join(" and "),
        quotes.join(" / "),
    )
}

/// The same for the checkout `top` that a client has turned to, when the instructions of the server
/// quote another one: they cannot be taken back, and a limit of that project is none of this one.
pub fn elsewhere(top: &Path, quoted: &str) -> String {
    let here = says(top);
    if here == quoted {
        return String::new();
    }
    if quoted.is_empty() {
        return here;
    }
    let folder = top.file_name().unwrap_or_default().to_string_lossy();
    format!("The client works in the checkout {folder} now. The lines on KYB that the instructions quote are of another one and do not hold here. {here}")
}

/// The text of a project file: a regular one inside the checkout, a link to another there included.
fn read(top: &Path, file: &str) -> Option<String> {
    let path = top.join(file).canonicalize().ok()?;
    let about = path.metadata().ok()?;
    if !path.starts_with(top.canonicalize().ok()?) || !about.is_file() || about.len() > LARGEST {
        return None;
    }
    Some(String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned())
}

/// What belongs to a line that names KYB without naming it again.
enum Below {
    Nothing,
    /// What is set in deeper than this item.
    Item(usize),
    /// The paragraph or the list that a line like "KYB:" introduces.
    Next,
    /// Such a list, with its items at this column.
    List(usize),
}

/// What a text says of KYB: the paragraphs and list items that name it, those under a heading that
/// does, and what an item or a line like "KYB:" goes on with.
fn about_kyb(text: &str) -> Vec<String> {
    let (mut out, mut section, mut below) = (vec![], None::<usize>, Below::Nothing);
    for (depth, paragraph) in paragraphs(text) {
        let (named, listed, title) = (names_kyb(&paragraph), item(&paragraph), heading(&paragraph));
        if let Some((rank, _)) = title {
            below = Below::Nothing;
            if section.is_none_or(|of| rank <= of) {
                section = named.then_some(rank);
            }
        }
        let (belongs, next) = match below {
            Below::Item(at) if depth > at => (true, Below::Item(at)),
            Below::Next if listed => (true, Below::List(depth)),
            Below::Next => (true, Below::Nothing),
            Below::List(at) if depth > at || listed && depth == at => (true, Below::List(at)),
            _ if named && listed => (false, Below::Item(depth)),
            _ if named && introduces(&paragraph) => (false, Below::Next),
            _ => (false, Below::Nothing),
        };
        below = next;
        let said = match title {
            Some((_, name)) => name,
            None if listed => paragraph.split_once(char::is_whitespace).map_or("", |(_, said)| said.trim()),
            None => &paragraph,
        };
        // the name alone says nothing, and a title without it is no rule
        let bare = said.trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("kyb");
        if bare || !named && (title.is_some() || !belongs && section.is_none()) {
            continue;
        }
        let said = if said.chars().count() > PARAGRAPH { shortened(said) } else { said.to_string() };
        if !said.is_empty() {
            out.push(redact::redact(&said).0);
        }
    }
    out
}

/// Of a long paragraph the sentences that name KYB, then those beside them, then such as may be a
/// limit, while there is room. None is cut, for half a rule may say the opposite of the whole.
fn shortened(said: &str) -> String {
    let says = statements(said);
    // to the letter, with the marks between the sentences: a question is no rule
    let from = |at: usize| says.get(at).map_or(said.len(), |next| next.as_ptr() as usize - said.as_ptr() as usize);
    let named: Vec<bool> = says.iter().map(|said| names_kyb(said)).collect();
    let beside = |at: usize| named[at.saturating_sub(1)..says.len().min(at + 2)].contains(&true);
    let mut order: Vec<usize> = (0..says.len()).filter(|at| beside(*at) || limits(says[*at])).collect();
    order.sort_by_key(|at| (!named[*at], !beside(*at)));
    let (mut quoted, mut left) = (vec![false; says.len()], PARAGRAPH);
    for at in &order {
        let size = said[from(*at)..from(at + 1)].chars().count() + 3;
        quoted[*at] = size <= left;
        left -= if quoted[*at] { size } else { 0 };
    }
    let mut parts = Vec::<std::ops::Range<usize>>::new();
    for at in (0..says.len()).filter(|at| quoted[*at]) {
        match parts.last_mut().filter(|part| part.end == from(at)) {
            Some(part) => part.end = from(at + 1),
            None => parts.push(from(at)..from(at + 1)),
        }
    }
    let mut parts: Vec<&str> = parts.into_iter().map(|part| said[part].trim()).collect();
    if order.iter().any(|at| !quoted[*at]) {
        parts.push("(too long to quote, read it there)");
    }
    parts.join(" … ")
}

/// Whether a line opens what comes after it: "KYB:", "**KYB**".
fn introduces(line: &str) -> bool {
    let bold = line.strip_prefix("**").and_then(|rest| rest.strip_suffix("**")).is_some_and(|name| !name.contains("**"));
    bold || line.trim_end_matches(['*', '_']).ends_with(':')
}

/// Whether a text has a word that often stands in a limit.
fn limits(text: &str) -> bool {
    text.split_whitespace().any(|word| LIMITING.contains(&plain(word).as_str()))
}

/// Whether KYB is named as a word of its own: "KYB's", but not "kyb-legal" or `KYB_URL`.
fn names_kyb(text: &str) -> bool {
    let lower = text.to_lowercase();
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '@');
    lower.match_indices("kyb").any(|(at, _)| {
        let mut after = lower[at + 3..].chars();
        let next = after.next();
        let inside = next.is_some_and(part) || matches!(next, Some('.' | ':')) && after.next().is_some_and(|c| c.is_alphanumeric() || c == '/');
        !inside && !lower[..at].chars().next_back().is_some_and(|c| part(c) || c == '.')
    })
}

/// Where a comment opens in a line. A mark that is written as code, `<!--`, opens none.
fn opens(line: &str) -> Option<usize> {
    let run = |at: usize| line[at..].bytes().take_while(|b| *b == b'`').count();
    let mut at = 0;
    while at < line.len() {
        let ticks = run(at);
        if ticks > 0 {
            at += ticks;
            // the next run of as many ends the code, and without one it was none
            let mut from = at;
            while let Some(found) = line[from..].find('`').map(|found| from + found) {
                from = found + run(found);
                if from - found == ticks {
                    at = from;
                    break;
                }
            }
        } else if line[at..].starts_with(COMMENT.0) {
            return Some(at);
        } else {
            at += line[at..].find(['`', '<']).map_or(line.len(), |next| next.max(1));
        }
    }
    None
}

/// Where the code block ends that opens at the beginning of `text` with so many of `mark`.
fn code_end(text: &str, mark: char, least: usize) -> Option<usize> {
    let mut at = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        at += line.len();
        if n > 0 && fence(line.trim_end()).is_some_and(|(same, count, rest)| same == mark && count >= least && rest.is_empty()) {
            return Some(at);
        }
    }
    None
}

/// A line without the marks of a quotation before it.
fn unquoted(line: &str) -> &str {
    let mut line = line;
    while let Some(rest) = line.trim_start().strip_prefix('>') {
        line = rest.strip_prefix(' ').unwrap_or(rest);
    }
    line
}

/// The paragraphs, list items and headings of a text, each on one line and with its indentation.
///
/// Code, comments and the installer's section are left out. As on a page the one that opens first
/// lasts to its own end: a fence inside a comment opens no code, and the mark of a comment inside
/// code opens no comment. What never ends hides nothing, for a limit may stand below it.
fn paragraphs(text: &str) -> Vec<(usize, String)> {
    // a quotation is read like the rest of the text, the code in it too
    let text: String = text.lines().map(|line| format!("{}\n", unquoted(line))).collect();
    let (mut out, mut open, mut at, mut depth) = (Vec::<(usize, String)>::new(), false, 0, 0);
    // from which column the text of the list items goes on that a line may belong to
    let mut lists = Vec::<usize>::new();
    // what has no end below is looked for once: fences by their length, comments, sections
    let (mut lone, mut comments, mut sections) = ([usize::MAX; 2], true, true);
    while at < text.len() {
        let rest = &text[at..];
        let line = &rest[..rest.find('\n').map_or(rest.len(), |end| end + 1)];
        let begins = text[..at].is_empty() || text[..at].ends_with('\n');
        let blank = line.trim().is_empty();
        if begins && !blank {
            depth = line.chars().map_while(|c| [(' ', 1), ('\t', 4)].iter().find(|(space, _)| *space == c).map(|(_, wide)| wide)).sum::<usize>();
            if !open || item(line) {
                while lists.last().is_some_and(|from| depth < *from) {
                    lists.pop();
                }
            }
            // set in by four after a blank line it is code, counted from the text of its list item
            if !open && depth >= 4 + lists.last().unwrap_or(&0) {
                at += line.len();
                continue;
            }
            if item(line) {
                let said = line.trim();
                let mark = said.find(char::is_whitespace).unwrap_or(said.len());
                let gap = said[mark..].chars().take_while(|c| *c == ' ').count();
                lists.push(depth + mark + if gap > 4 { 1 } else { gap.max(1) });
            }
        }
        if let Some((mark, count, _)) = fence(line.trim_end()) {
            let lone = &mut lone[usize::from(mark == '~')];
            if let Some(end) = (count < *lone).then(|| code_end(rest, mark, count)).flatten() {
                (open, at) = (false, at + end);
                continue;
            }
            *lone = count.min(*lone);
        }
        let hidden = opens(line).filter(|_| comments).and_then(|from| {
            let to = |end: &str| rest[from..].find(end).map(|to| (from, from + to + end.len()));
            let section = sections && line[..from].trim().is_empty() && line[from..].starts_with(SECTION.0);
            section.then(|| to(SECTION.1)).flatten().or_else(|| {
                sections &= !section;
                let comment = to(COMMENT.1);
                comments = comment.is_some();
                comment
            })
        });
        let said = line[..hidden.map_or(line.len(), |(from, _)| from)].trim();
        match out.last_mut().filter(|_| open && !said.starts_with(['#', '|']) && !item(said)) {
            _ if said.is_empty() => open &= !begins,
            Some((_, last)) => last.extend([" ", said]),
            None => out.push((depth, said.to_string())),
        }
        open |= !said.is_empty();
        at += hidden.map_or(line.len(), |(_, to)| to);
    }
    out
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod tests;
