/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Redaction with planted secrets: synthetic values shaped like real credentials, none of
//! them a real secret.

use super::*;
use serde_json::json;

fn planted() -> Vec<(String, String)> {
    // (text containing the secret, the part that must disappear)
    let gh = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
    let pat = format!("github_pat_11ABCDEFG0{}", "x".repeat(60));
    let ant = format!("sk-ant-api03-{}", "Zz9".repeat(12));
    let oai = format!("sk-proj-{}", "Q".repeat(40));
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ0ZXN0In0.c2lnbmF0dXJlLXZhbHVl".to_string();
    vec![
        (gh.clone(), gh),
        (pat.clone(), pat),
        (ant.clone(), ant),
        (oai.clone(), oai),
        (concat!("AKIA", "ABCDEFGHIJKLMNOP").into(), concat!("AKIA", "ABCDEFGHIJKLMNOP").into()),
        (concat!("xox", "b-123456789012-abcdefABCDEF").into(), concat!("xox", "b-123456789012-abcdefABCDEF").into()),
        (jwt.clone(), jwt),
        ("Bearer abcDEF123456ghiJKL789".into(), "abcDEF123456ghiJKL789".into()),
        ("password=hunter2-correct-horse".into(), "hunter2-correct-horse".into()),
        ("OPENROUTER_API_KEY: or-v1-0123456789abcdef".into(), "or-v1-0123456789abcdef".into()),
        (concat!("postgres://app", ":S3cretPassw0rd@db.example.internal/orders").into(), "S3cretPassw0rd".into()),
        (
            concat!("-----BEGIN OPENSSH PRIVATE", " KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----").into(),
            "b3BlbnNzaC1rZXktdjEAAAAA".into(),
        ),
    ]
}

#[test]
fn every_planted_secret_is_masked() {
    for (text, secret) in planted() {
        let (out, n) = redact(&format!("before {text} after"));
        assert!(!out.contains(&secret), "{text} -> {out}");
        assert!(out.contains(MASK) && n >= 1, "{text} -> {out}");
    }
}

#[test]
fn ordinary_text_is_left_alone() {
    for text in [
        "batch_size: 64",
        "see src/api.rs:42",
        "commit e376af0382c0",
        "token budget is 24 keys",
        "the password field is required",
        "Bearer of bad news",
    ] {
        assert_eq!(redact(text), (text.to_string(), 0), "{text}");
    }
}

#[test]
fn a_quoted_value_with_spaces_is_masked_whole() {
    for text in [r#"password="correct horse battery""#, "client_secret: 'a b, c; d'"] {
        let (out, n) = redact(text);
        assert_eq!(n, 1, "{text} -> {out}");
        for word in ["horse", "battery", "b, c"] {
            assert!(!out.contains(word), "{text} -> {out}");
        }
    }
}

#[test]
fn an_unterminated_quote_is_masked_to_the_end_of_the_line() {
    for text in [r#"password="hunter2-unclosed"#, r#"password="abc private-suffix"#, "token='x y z\nnext line"] {
        let (out, n) = redact(text);
        for word in ["hunter2", "private-suffix", "abc", "x y z"] {
            assert!(!out.contains(word), "{text} -> {out}");
        }
        assert_eq!(n, 1, "{text} -> {out}");
    }
    assert!(redact("token='x y z\nnext line").0.contains("next line"));
}

#[test]
fn json_keys_and_short_values_are_masked() {
    for text in [r#"{"password": "hunter2"}"#, "{'api_key': 'abc'}", "password=abc12", r#""client_secret":42"#] {
        let (out, n) = redact(text);
        for word in ["hunter2", "abc", "42"] {
            assert!(!out.contains(word), "{text} -> {out}");
        }
        assert_eq!(n, 1, "{text} -> {out}");
    }
}

#[test]
fn edge_values_are_masked_and_the_key_is_kept() {
    assert_eq!(redact(r#"token="token"#).0, format!(r#"token="{MASK}"#));
    assert!(!redact(r#"password="hunter2\"#).0.contains("hunter2"));
    assert!(!redact(r#"password="a\\""#).0.contains(r"a\\"));
    assert_eq!(redact(r#"password="a""#).0, format!(r#"password="{MASK}""#));
}

#[test]
fn a_quoted_secret_with_the_other_quote_or_an_escape_inside_is_masked_whole() {
    let gh = format!(r#"password="ghp_{} don't expose""#, "C".repeat(36));
    for text in [gh.as_str(), r"secret='it\'s private'", r#"api_key="a\"b c""#] {
        let (out, _) = redact(text);
        for word in ["expose", "private", "b c", "don"] {
            assert!(!out.contains(word), "{text} -> {out}");
        }
    }
}

#[test]
fn a_secret_matched_by_two_patterns_is_masked_once() {
    let gh = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
    assert_eq!(redact(&format!("token={gh}")), (format!("token={MASK}"), 1));
}

#[test]
fn nested_values_are_redacted() {
    let mut v = json!({
        "input": {"command": concat!("curl -H 'Authorization: Bearer abcDEF", "123456ghiJKL789' x")},
        "list": [concat!("AKIA", "ABCDEFGHIJKLMNOP")]
    });
    assert_eq!(redact_value(&mut v), 2);
    let s = v.to_string();
    assert!(!s.contains("abcDEF123456ghiJKL789") && !s.contains(concat!("AKIA", "ABCDEFGHIJKLMNOP")), "{s}");
}

#[test]
fn values_under_credential_keys_go_whole() {
    let mut v = json!({
        "headers": {"Authorization": "Basic dXNlcjpwYXNz"},
        "password": {"value": "nested-secret"},
        "tokens": ["t1-secret", "t2-secret"],
        "note": "lock order matters"
    });
    redact_value(&mut v);
    let s = v.to_string();
    for secret in ["dXNlcjpwYXNz", "nested-secret", "t1-secret"] {
        assert!(!s.contains(secret), "{s}");
    }
    assert!(s.contains("lock order matters"));
}

#[test]
fn cut_keys_yaml_blocks_cli_options_suffixed_keys_and_secret_keys_are_masked() {
    let cases = [
        (concat!("-----BEGIN RSA PRIVATE", " KEY-----\nMIIEowIBAAKCAQEA0123456789\nabcdefghij"), "MIIEowIBAAKCAQEA0123456789"),
        ("db:\n  password: |\n    hunter2-block\n    second-line\nport: 5432", "hunter2-block"),
        ("db:\n  password: |\n    hunter2-block\n    second-line\nport: 5432", "second-line"),
        ("curl --password hunter2-flag https://x", "hunter2-flag"),
        ("some-cli --api-key 'abc 123 quoted'", "abc 123 quoted"),
        ("password_confirmation=hunter2-confirm", "hunter2-confirm"),
    ];
    for (text, secret) in cases {
        let (out, n) = redact(text);
        assert!(n > 0 && !out.contains(secret), "{secret} survived in {out}");
    }
    let (out, _) = redact("db:\n  password: |\n    hunter2-block\nport: 5432");
    assert!(out.contains("port: 5432"), "the lines after a YAML block stay: {out}");
    let (out, n) = redact("run --verbose --token --dry-run");
    assert_eq!((out.as_str(), n), ("run --verbose --token --dry-run", 0), "a flag is not a value");

    let gh = format!("ghp_{}", "K".repeat(36));
    let mut v = json!({gh.clone(): true, "password_confirmation": "hunter2-c", "note": "ok"});
    assert!(redact_value(&mut v) >= 2);
    let s = v.to_string();
    assert!(!s.contains(&gh) && !s.contains("hunter2-c") && s.contains("\"note\":\"ok\""), "{s}");
}

#[test]
fn second_review_cases_are_masked() {
    let cases = [
        ("password: |\n  first-secret\n\n  second-secret\nport: 1", "second-secret"),
        ("Authorization: ApiKey abcdef-apikey-value", "abcdef-apikey-value"),
        ("curl --password token https://example.com", " token "),
        ("password = bearer short-one", "short-one"),
        (r#"{"out": "{\"password\":\"hunter2-escaped\"}"}"#, "hunter2-escaped"),
    ];
    for (text, secret) in cases {
        let (out, _) = redact(text);
        assert!(!out.contains(secret), "{secret:?} survived in {out}");
    }
    assert!(redact("password: |\n  a\n\n  b\nport: 1").0.contains("port: 1"));
}

#[test]
fn third_review_cases() {
    let cases = [
        (r#"Authorization: Digest username="alice", response="cred-response-value""#, "cred-response-value"),
        ("authorization: |\n  block-secret-value\n", "block-secret-value"),
        ("Authorization: \n  Bearer short-token", "short-token"),
        (r#"{"out": "{\"password\":\"before\\\"after-part\"}"}"#, "after-part"),
    ];
    for (text, secret) in cases {
        let (out, _) = redact(text);
        assert!(!out.contains(secret), "{secret:?} survived in {out}");
    }
    let (out, _) = redact("db:\n  password: |\n    secret\n\n  host: production\n  user: app");
    assert!(out.contains("host: production") && out.contains("user: app") && !out.contains("secret\n"), "{out}");
}

#[test]
fn yaml_with_comment_or_crlf_cookie_pairs_and_argv_values_are_masked() {
    let cases = [
        ("password: | # lab\n  syntheticdemo\nport: 1", "syntheticdemo"),
        ("password: |\r\n  syntheticdemo\r\nport: 1\r\n", "syntheticdemo"),
        ("Cookie: sid=first-cookie-value; theme=second-cookie-value", "second-cookie-value"),
        ("set-cookie: sid=first-cookie-value; Path=/; Secure", "first-cookie-value"),
    ];
    for (text, secret) in cases {
        let (out, _) = redact(text);
        assert!(!out.contains(secret), "{secret:?} survived in {out:?}");
    }
    assert!(redact("password: |\r\n  x\r\nport: 1\r\n").0.contains("port: 1\r\n"));

    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let (out, n) = argv(&args(&["cmd", "--password", "two words it's-synthetic", "-v"]));
    assert_eq!((out, n), (args(&["cmd", "--password", MASK, "-v"]), 1));
    let (out, n) = argv(&args(&["cmd", "--api-key=a b'synthetic", "--token=", "--name", "x"]));
    assert_eq!((out, n), (args(&["cmd", &format!("--api-key={MASK}"), "--token=", "--name", "x"]), 1));
}

#[test]
fn a_credential_option_after_another_and_a_quoted_cookie_header() {
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let (out, n) = argv(&args(&["cmd", "--no-token", "--password", "two words"]));
    assert_eq!((out, n), (args(&["cmd", "--no-token", "--password", MASK]), 1));
    let (out, _) = redact("curl -H 'Cookie: a=first-pair; b=second-pair' https://example.com/x");
    assert!(!out.contains("second-pair") && out.ends_with("' https://example.com/x"), "{out}");
}

#[test]
fn quotes_inside_a_cookie_and_an_option_that_only_starts_like_one() {
    let (out, _) = redact(r#"Cookie: sid="quoted-cookie-secret"; other=other-pair-secret"#);
    assert!(!out.contains("quoted-cookie-secret") && !out.contains("other-pair-secret"), "{out}");
    let (out, _) = redact(r#"curl -H 'Cookie: sid="quoted-cookie-secret"; b=2' https://example.com/x"#);
    assert!(!out.contains("quoted-cookie-secret") && out.ends_with("' https://example.com/x"), "{out}");
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let (out, _) = argv(&args(&["cmd", "--password", "--tokenizer-synthetic"]));
    assert_eq!(out, args(&["cmd", "--password", MASK]));
}

#[test]
fn a_cookie_with_a_quoted_key_or_without_its_closing_quote() {
    for text in [r#""Cookie": sid=first-pair; session=second-pair-secret"#, "curl -H 'Cookie: sid=first-pair; session=second-pair-secret"] {
        let (out, _) = redact(text);
        assert!(!out.contains("second-pair-secret"), "{out}");
    }
}

#[test]
fn kybs_own_token_and_an_escaped_quote_in_an_option_value() {
    let token = format!("kyb_{}", "0".repeat(64));
    let (out, n) = redact(&format!("token created:\n{token}\n"));
    assert!(!out.contains(&token) && n == 1, "{out}");
    let (out, _) = redact(r#"tool --password "first\"syntheticdemo" --verbose"#);
    assert!(!out.contains("syntheticdemo") && out.contains("--verbose"), "{out}");
    let (out, _) = redact(r#"tool --password "cut \"off-syntheticdemo"#);
    assert!(!out.contains("syntheticdemo"), "{out}");
}

#[test]
fn kybs_token_inside_a_word_or_with_something_glued_to_it() {
    let hex = "a".repeat(64);
    let (out, _) = redact(&format!("issued_kyb_{hex} saved to backup_kyb_{hex}.txt"));
    assert!(!out.contains(&hex), "{out}");
    let (out, _) = redact(&format!("tool --password kyb_{hex}-private-suffix --verbose"));
    assert!(!out.contains(&hex) && !out.contains("private-suffix") && out.contains("--verbose"), "{out}");
    let (out, _) = redact(&format!("password=kyb_{hex}-private-suffix"));
    assert!(!out.contains("private-suffix"), "{out}");
}

#[test]
fn kybs_token_followed_by_punctuation_and_more_secret() {
    let (out, _) = redact(&format!("password=kyb_{}abc)secret-tail", "b".repeat(64)));
    assert!(!out.contains("secret-tail"), "{out}");
}

#[test]
fn a_credential_right_after_kybs_token_is_masked_too() {
    let (out, _) = redact(&format!(r#"kyb_{},password="hunter2-synthetic""#, "c".repeat(64)));
    assert!(!out.contains("hunter2-synthetic"), "{out}");
}

#[test]
fn an_equals_sign_glued_to_kybs_token_is_part_of_it() {
    let (out, _) = redact(&format!("password=kyb_{}=private-suffix", "d".repeat(64)));
    assert!(!out.contains("private-suffix"), "{out}");
}

#[test]
fn an_assignment_right_after_kybs_token_and_an_equals_sign() {
    let (out, _) = redact(&format!(r#"kyb_{}=password="hunter2-synthetic""#, "e".repeat(64)));
    assert!(!out.contains("hunter2-synthetic"), "{out}");
}

#[test]
fn a_quoted_kyb_token_does_not_swallow_the_next_options_key() {
    let t = format!("kyb_{}", "0".repeat(64));
    for text in [
        format!(r#"tool "{t}" --password "syntheticdemo""#),
        format!(r#"tool '{t}' --password 'syntheticdemo'"#),
        format!(r#"tool "{t}" password="syntheticdemo""#),
    ] {
        let (out, _) = redact(&text);
        assert!(!out.contains("syntheticdemo") && !out.contains(&t), "{out}");
    }
}

#[test]
fn a_dash_led_or_shell_joined_option_value_is_masked_whole() {
    for (text, gone) in [
        ("tool --password -plantedA1 --next", "plantedA1"),
        ("tool --password 'can'\\''t-plantedB2' --next", "t-plantedB2"),
        ("tool --password \"one\"'two-plantedC3' x", "two-plantedC3"),
        ("tool --passphrase plantedD4", "plantedD4"),
    ] {
        let (out, n) = redact(text);
        assert!(n > 0 && !out.contains(gone), "{text} -> {out}");
        assert!(!out.contains("planted"), "{text} -> {out}");
    }
    // the next option stays an option
    assert_eq!(redact("tool --password --verbose").0, "tool --password --verbose");
}

#[test]
fn a_prefixed_string_a_passphrase_key_and_an_argument_list() {
    for text in [r#"password = f"plantedE5""#, "password = b'plantedF6'", r#"secret=r"plantedG7""#] {
        let (out, _) = redact(text);
        assert!(!out.contains("planted"), "{text} -> {out}");
    }
    let mut v = json!({"passphrase": "correct planted horse", "args": ["tool", "--password", "plantedH8"]});
    assert!(redact_value(&mut v) >= 2);
    assert!(!v.to_string().contains("planted"), "{v}");
    assert_eq!(v["args"][0], "tool");
}

#[test]
fn names_with_a_secret_in_them_stay_apart_and_hide_it() {
    let (a, b) = (ident("token=plantedJ1"), ident("token=plantedJ2"));
    assert!(a.starts_with("masked-") && a != b && a == ident("token=plantedJ1"), "{a} {b}");
    assert!(!a.contains("planted"));
    assert_eq!(ident("feature/login"), "feature/login");
}

#[test]
fn basic_auth_options_quoted_option_names_and_a_mask_with_a_tail() {
    for text in [
        "curl -u someone:plantedK1 https://example.org",
        "curl --user=someone:plantedK2 x",
        "curl '--password' 'plantedK3' https://example.org",
        "password=[redacted]plantedK4",
        "tool --password [redacted]plantedK5",
    ] {
        let (out, _) = redact(text);
        assert!(!out.contains("planted"), "{text} -> {out}");
    }
    assert_eq!(redact("curl -u someone:[redacted] x").0, "curl -u someone:[redacted] x");
    assert_eq!(redact("password=[redacted] next").0, "password=[redacted] next");
    let list: Vec<String> = ["curl", "-u", "someone:plantedK6", "--user=x:plantedK7"].map(String::from).to_vec();
    let (out, n) = argv(&list);
    assert!(n == 2 && !out.join(" ").contains("planted") && out[2] == "someone:[redacted]", "{out:?}");
}
