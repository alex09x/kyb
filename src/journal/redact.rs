/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Mask secrets in text before it reaches git. Git objects outlive refs, so redaction must
//! happen before the write, never after. On by default; `KYB_JOURNAL_REDACT=0` turns it off.
//!
//! The patterns are the prototype's; Rust's regex has no look-around or back-references, so
//! each quote character gets its own pattern and the exceptions are checked in code.

use regex::{Captures, Regex};
use serde_json::Value;
use std::sync::OnceLock;

pub const MASK: &str = "[redacted]";

// The words after `cookie` are the same names in the languages the journal meets most
// (German, Spanish, Portuguese, French, Russian, Chinese, Japanese, Korean): text in any
// language is stored as written, so a key named in one of them is a credential key too. They
// take any ending (`пароль_базы`, `密码确认`); an English name takes only the listed ones, or
// `--tokenizer` would be one.
const KEY_NAME: &str = r"[\w\-]*(?:(?:password|passwd|pass[_-]?phrase|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret|authorization|cookie)(?:[_-]?(?:confirmation|confirm|value|hash))?|(?:passwort|kennwort|contrase[nñ]a|senha|mot[_-]?de[_-]?passe|пароль|токен|секрет|密码|密碼|口令|密钥|密鑰|令牌|パスワード|비밀번호)[\w\-]*)";

/// One shell word as the value of an option, whole: quoted pieces, escapes and bare
/// characters joined (`'can'\''t-x'`). It may start with one dash (`-x9`), never two (the
/// next option); a quote left open runs through the end of the line.
const SHELL_START: &str = r#"'[^'\n]*'|"(?:\\.|[^"\\\n])*"|\\[^\n]|-?[^\s"'\\\-]"#;
const SHELL_PART: &str = r#"'[^'\n]*'|"(?:\\.|[^"\\\n])*"|\\[^\n]|[^\s"'\\]"#;
const SHELL_CUT: &str = r#"'[^'\n]*$|"(?:\\.|[^"\\\n]|\\$)*$"#;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// mask the whole match, or only group `s` when the pattern has one
    Plain,
    /// a quoted value: skipped when it already is the mask
    Quoted,
    /// an unquoted value: skipped when it is the mask or an auth scheme word
    Assignment,
}

struct Pat {
    re: Regex,
    kind: Kind,
}

fn key() -> String {
    // (?P<pre>...) stands in for the prototype's look-behind: the key starts a word
    format!(r#"(?i)(?P<pre>^|[^a-z0-9_])["']?{KEY_NAME}["']?\s*[=:]\s*"#)
}

fn patterns() -> &'static [Pat] {
    static P: OnceLock<Vec<Pat>> = OnceLock::new();
    P.get_or_init(|| {
        let k = key();
        let p = |re: &str, kind| Pat { re: Regex::new(re).expect("redaction pattern"), kind };
        vec![
            // a whole PEM block first: the line-based patterns would mask only its first line
            p(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----", Kind::Plain),
            // a key cut off before its end marker (`head id_rsa`): mask through the end of the text
            p(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*", Kind::Plain),
            // an HTTP Authorization header: the whole value whatever the scheme, Digest's
            // quoted parameters included; quoted (JSON) or to the end of the line, which may
            // be the next one
            p(r#"(?i)\bauthorization["']?\s*[:=]\s*"(?P<s>(?:\\.|[^"\\\n])+)""#, Kind::Quoted),
            p(r#"(?i)\bauthorization["']?\s*[:=]\s*'(?P<s>(?:\\.|[^'\\\n])+)'"#, Kind::Quoted),
            p(r#"(?i)\bauthorization["']?[ \t]*[:=][ \t]*(?:\n[ \t]+)?(?P<s>[^\s"'|>][^\n]*)"#, Kind::Quoted),
            // a Cookie header: every pair, not just the first (`Cookie: a=1; b=2`). Quoted
            // whole (`-H 'Cookie: a=1; b="x"' URL`): up to the quote that opened it, other
            // quotes inside included; bare: to the end of the line
            p(r#"(?i)'(?:set-)?cookie[ \t]*:[ \t]*(?P<s>[^'\n]+)'"#, Kind::Quoted),
            p(r#"(?i)"(?:set-)?cookie[ \t]*:[ \t]*(?P<s>(?:\\.|[^"\\\n])+)""#, Kind::Quoted),
            // a quoted header cut off before its closing quote: through the end of the line
            p(r#"(?im)'(?:set-)?cookie[ \t]*:[ \t]*(?P<s>[^'\n]+)$"#, Kind::Quoted),
            p(r#"(?im)"(?:set-)?cookie[ \t]*:[ \t]*(?P<s>(?:\\.|[^"\\\n]|\\$)+)$"#, Kind::Quoted),
            // bare, or with a quoted key (`"Cookie": a=1; b=2`)
            p(r#"(?i)(?:^|[^'"\w-])(?:set-)?cookie[ \t]*:[ \t]*(?P<s>[^\s"'|>][^\n]*)"#, Kind::Quoted),
            p(r#"(?i)["'](?:set-)?cookie["'][ \t]*:[ \t]*(?P<s>[^\s"'|>][^\n]*)"#, Kind::Quoted),
            // JSON inside a JSON string: {\"password\":\"hunter2\"}, its own escapes included
            p(&format!(r#"(?i)(?P<pre>^|[^a-z0-9_])\\"{KEY_NAME}\\"\s*:\s*\\"(?P<s>(?:\\\\\\"|\\[^"]|[^"\\])+)\\""#), Kind::Quoted),
            // a command-line option with its value after a space: `--password hunter2`
            // (a double-quoted value with its escaped quotes, `"first\"rest"`, or cut off before
            // its closing quote through the end of the line)
            p(
                &format!(r#"(?im)(?:^|\s)['"]?--?{KEY_NAME}['"]?\s+(?P<s>(?:{SHELL_START})(?:{SHELL_PART})*(?:{SHELL_CUT})?|{SHELL_CUT})"#),
                Kind::Assignment,
            ),
            // HTTP basic auth given as an option (`curl -u name:secret`, `--user`, a proxy's):
            // the part after the colon
            p(r#"(?im)(?:^|\s)['"]?(?:-u|--user|--proxy-user|-U)['"]?(?:\s+|=)['"]?[^\s:'"]*:(?P<s>[^\s'"]+)"#, Kind::Assignment),
            // key = "value" masked whole, spaces and punctuation included, a string prefix
            // (`f"…"`, `b'…'`, `r"…"`) too
            p(&format!(r#"{k}(?:[rbfu]{{1,2}})?"(?P<s>(?:\\.|[^"\\\n])+)""#), Kind::Quoted),
            p(&format!(r#"{k}(?:[rbfu]{{1,2}})?'(?P<s>(?:\\.|[^'\\\n])+)'"#), Kind::Quoted),
            // an opening quote that never closes on its line: mask through the end of the line
            p(&format!(r#"(?m){k}(?:[rbfu]{{1,2}})?"(?P<s>(?:\\.|[^"\\\n]|\\$)+)$"#), Kind::Quoted),
            p(&format!(r#"(?m){k}(?:[rbfu]{{1,2}})?'(?P<s>(?:\\.|[^'\\\n]|\\$)+)$"#), Kind::Quoted),
            p(r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})\b", Kind::Plain),
            p(r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{20,}\b", Kind::Plain),
            p(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b", Kind::Plain),
            p(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}\b", Kind::Plain),
            p(r"\bAIza[0-9A-Za-z_\-]{35}\b", Kind::Plain),
            p(r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\b", Kind::Plain),
            p(r"(?i)\bbearer\s+(?P<s>[A-Za-z0-9._~+/\-]{16,}=*)", Kind::Plain),
            p(r"(?i)\b[a-z][a-z0-9+.\-]*://[^\s/:@]+:(?P<s>[^\s/@]+)@", Kind::Plain),
            // key = value without quotes, any length; a scheme word goes with its credential
            p(
                &format!(r#"{k}(?P<s>(?i:(?:basic|bearer|token|digest|negotiate)[ \t]+)?(?:\[redacted\][^\s"'`,;}}\]]+|[^\s"'`,;}}\]]+))"#),
                Kind::Assignment,
            ),
            // KYB's own access token (`kyb_` and 64 hex digits, as auth prints it), wherever it
            // sits, a word around it included. Last: a key before it (`--password kyb_…-rest`)
            // has masked its whole value already, glued tail and all, and no quote, `=` or key
            // after it can be taken for a part of it
            p(r"(?i)kyb_[0-9a-f]{64}", Kind::Plain),
        ]
    })
}

fn sensitive_key() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(&format!(r"(?i)^{KEY_NAME}s?$")).expect("key pattern"))
}

/// Whether the journal masks secrets (default) or stores text as it is.
pub fn enabled() -> bool {
    std::env::var("KYB_JOURNAL_REDACT").map(|v| v != "0").unwrap_or(true)
}

/// A value that already is the mask is left as it is: the mask alone, not one with more glued
/// to it (`[redacted]secret`). The bare-value class stops before `]`, so there the value is the
/// mask without its last character.
fn skip_assignment(text: &str, s: &str, s_end: usize) -> bool {
    let glued = |rest: &str| rest.starts_with(|c: char| !c.is_whitespace() && !"\"'`,;}]".contains(c));
    s == MASK || (s == &MASK[..MASK.len() - 1] && text[s_end..].starts_with(']') && !glued(&text[s_end + 1..]))
}

/// YAML block scalars under a credential key (`password: |` and the lines under it, blank
/// lines inside included). The block ends at the first line indented no deeper than its key,
/// which a regex without back-references cannot say.
fn yaml_blocks(text: &str) -> (String, usize) {
    static R: OnceLock<Regex> = OnceLock::new();
    let head = R.get_or_init(|| {
        Regex::new(&format!(r#"(?i)^(?P<ind>[ \t]*)(?:-[ \t]+)?["']?{KEY_NAME}["']?[ \t]*:[ \t]*[|>][-+0-9]*(?:[ \t]+#[^\n]*)?[ \t]*\r?$"#))
            .expect("yaml pattern")
    });
    let mut out: Vec<String> = vec![];
    let mut count = 0;
    let mut block: Option<usize> = None; // the indent of the key whose block this is
    for line in text.split('\n') {
        if let Some(ind) = block {
            let depth = line.len() - line.trim_start_matches([' ', '\t']).len();
            if line.trim().is_empty() {
                out.push(line.to_string());
                continue;
            }
            if depth > ind {
                // a CRLF text keeps its line ends
                let cr = if line.ends_with('\r') { "\r" } else { "" };
                out.push(format!("{}{MASK}{cr}", &line[..depth]));
                continue;
            }
            block = None;
        }
        if let Some(c) = head.captures(line) {
            block = Some(c["ind"].len());
            count += 1;
        }
        out.push(line.to_string());
    }
    (out.join("\n"), count)
}

/// A command given as an argument list, masked before it is joined into one line: the value
/// after a credential option (`--password`, `-token`) and after `--password=` whole, quotes
/// and spaces included, which the line patterns could cut short once shell-quoted.
pub fn argv(args: &[String]) -> (Vec<String>, usize) {
    static R: OnceLock<Regex> = OnceLock::new();
    let opt = R.get_or_init(|| Regex::new(&format!(r"(?i)^--?{KEY_NAME}(?P<eq>[=:])?")).expect("option pattern"));
    let mut out = Vec::with_capacity(args.len());
    let mut count = 0;
    // a whole credential option, alone or with `=value`; `--tokenizer-x` is none
    let is_option = |a: &str| opt.captures(a).is_some_and(|c| c.name("eq").is_some() || c.get(0).is_some_and(|m| m.end() == a.len()));
    let mut after_option = false;
    // basic auth (`-u name:secret`, `--user=name:secret`): the part after the colon
    let user_opt = |a: &str| matches!(a, "-u" | "-U" | "--user" | "--proxy-user");
    let mut after_user = false;
    let user_value = |v: &str| v.split_once(':').filter(|(_, p)| !p.is_empty() && *p != MASK).map(|(u, _)| format!("{u}:{MASK}"));
    for a in args {
        if std::mem::take(&mut after_user) {
            if let Some(m) = user_value(a) {
                out.push(m);
                count += 1;
                continue;
            }
        }
        if user_opt(a) {
            after_user = true;
            out.push(a.clone());
            continue;
        }
        if let Some((o, v)) = a.split_once('=').filter(|(o, _)| user_opt(o)) {
            if let Some(m) = user_value(v) {
                out.push(format!("{o}={m}"));
                count += 1;
                continue;
            }
        }
        // a credential option right after another (`--no-token --password x`) is an option,
        // not a value: it is kept and gets its own value masked
        if std::mem::take(&mut after_option) && !a.is_empty() && a != MASK && !is_option(a) {
            out.push(MASK.to_string());
            count += 1;
            continue;
        }
        match opt.captures(a) {
            Some(c) if c.name("eq").is_some() => {
                let end = c.get(0).expect("match").end();
                if a[end..].is_empty() || &a[end..] == MASK {
                    out.push(a.clone());
                } else {
                    out.push(format!("{}{MASK}", &a[..end]));
                    count += 1;
                }
            }
            Some(c) if c.get(0).expect("match").end() == a.len() => {
                after_option = true;
                out.push(a.clone());
            }
            _ => out.push(a.clone()),
        }
    }
    (out, count)
}

/// (masked text, number of masked spans)
pub fn redact(text: &str) -> (String, usize) {
    let (mut out, mut count) = yaml_blocks(text);
    for pat in patterns() {
        let current = out.clone();
        let replaced = pat.re.replace_all(&current, |c: &Captures| {
            let whole = c.get(0).expect("match");
            let s = c.name("s");
            if let Some(s) = s {
                let keep = match pat.kind {
                    Kind::Quoted => s.as_str() == MASK,
                    Kind::Assignment => skip_assignment(&current, s.as_str(), s.end()),
                    Kind::Plain => false,
                };
                if keep {
                    return whole.as_str().to_string();
                }
                count += 1;
                let a = s.start() - whole.start();
                let b = s.end() - whole.start();
                return format!("{}{MASK}{}", &whole.as_str()[..a], &whole.as_str()[b..]);
            }
            count += 1;
            // keep the character the key pattern consumed in front of the match
            match c.name("pre") {
                Some(pre) => format!("{}{MASK}", pre.as_str()),
                None => MASK.to_string(),
            }
        });
        out = replaced.into_owned();
    }
    (out, count)
}

/// A name that identifies something (a session, a branch) as the journal keeps it: one with
/// a secret in it becomes `masked-` and a hash of it, so two such names stay apart and the
/// secret stays out; any other is `language::id` of it.
pub fn ident(name: &str) -> String {
    use sha2::{Digest, Sha256};
    if !enabled() || redact(name).1 == 0 {
        return super::language::id(name);
    }
    let h = Sha256::digest(name.as_bytes());
    format!("masked-{}", h.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
}

/// Redact every string inside a JSON value; a value under a credential-like key is masked
/// whole whatever it looks like. Returns the number of masked spans.
pub fn redact_value(v: &mut Value) -> usize {
    match v {
        Value::String(s) => {
            let (t, n) = redact(s);
            *s = t;
            n
        }
        Value::Array(a) => {
            // an argument list (`["tool", "--password", "x"]`): the value after an option is
            // masked as such, which the line patterns cannot see across separate strings
            let mut n = 0;
            if a.len() > 1 && a.iter().all(Value::is_string) {
                let args: Vec<String> = a.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect();
                let (masked, k) = argv(&args);
                if k > 0 {
                    *a = masked.into_iter().map(Value::from).collect();
                    n += k;
                }
            }
            n + a.iter_mut().map(redact_value).sum::<usize>()
        }
        Value::Object(m) => {
            let mut n = 0;
            // a key can be a secret too (`{"ghp_...": true}`): mask it, keeping keys distinct
            for (i, (k, v)) in std::mem::take(m).into_iter().enumerate() {
                let (mut key, kn) = redact(&k);
                n += kn;
                if kn > 0 && m.contains_key(&key) {
                    key = format!("{key}#{i}");
                }
                m.insert(key, v);
            }
            for (k, x) in m.iter_mut() {
                let empty = match &*x {
                    Value::Null | Value::Bool(_) => true,
                    Value::String(s) => s.is_empty(),
                    Value::Array(a) => a.is_empty(),
                    Value::Object(o) => o.is_empty(),
                    Value::Number(_) => false,
                };
                if !empty && sensitive_key().is_match(k) {
                    *x = Value::from(MASK);
                    n += 1;
                } else {
                    n += redact_value(x);
                }
            }
            n
        }
        _ => 0,
    }
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
