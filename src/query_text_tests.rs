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

#[test]
fn marks_of_ordinary_text_are_no_syntax() {
    for (question, read) in [
        ("page gone: 404, or other options?", "page gone 404 or other options"),
        ("KYB - the knowledge base", "KYB the knowledge base"),
        ("a) restart it, b) reload", "a restart it b reload"),
        ("why does create_stream(name) fail", "why does create_stream name fail"),
        ("java -jar app.jar --verbose", "java jar app.jar verbose"),
        ("what must NOT be restarted", "what must not be restarted"),
        ("a 5\" disk and a 7\" one", "a 5 disk and a 7 one"),
        ("latency > 500 ms [prod] {x} ^2", "latency 500 ms prod x 2"),
        ("12,000 rows,two tables", "12,000 rows two tables"),
        ("lyra7:9310 and http://lyra7:9310/healthz", "lyra7 9310 and http lyra7 9310/healthz"),
        ("the 'quarn' relay's port", "the quarn relay's port"),
        ("SELECT * FROM jobs", "SELECT FROM jobs"),
        ("HOW TO STOP AND RESTART", "HOW TO STOP and RESTART"),
        ("where, or: when", "where or when"),
        ("कहाँ है हिन्दी", "कहाँ है हिन्दी"),
        // nothing in it to look for
        ("???", "???"),
        ("*", "*"),
        ("- ( )", "- ( )"),
    ] {
        assert_eq!(plain(question), read, "{question}");
    }
}

#[test]
fn words_in_quotes_count_side_by_side_too() {
    assert_eq!(plain("error \"no such file\" on boot"), "error no such file on boot \"no such file\"");
    assert_eq!(plain("the \"quarn\" relay"), "the quarn relay");
    assert_eq!(plain("{\"error\":\"no \\\"such\\\" file\"}"), "error no such file");
}

#[test]
fn a_query_is_kept_as_it_was_meant() {
    for (question, read) in [
        ("relay AND (quarn OR \"zorbax two\") -staging", "relay AND (quarn OR \"zorbax two\" ) -staging"),
        ("relay AND NOT quarn", "relay AND -quarn"),
        ("HTTP AND NOT TLS", "HTTP AND -TLS"),
        ("relay (port OR address", "relay port OR address"),
        ("relay OR port) address", "relay OR port address"),
        ("relay AND AND port", "relay AND port"),
        ("relay OR () port", "relay OR port"),
        ("relay: AND port^2", "relay AND port 2"),
        ("relay AND host:9310", "relay AND host-9310"),
        ("数据库 AND 备份", "数据库 AND 备份"),
        ("relay OR port --all - now", "relay OR port all now"),
    ] {
        assert_eq!(plain(question), read, "{question}");
    }
}

#[test]
fn a_question_stays_within_its_bounds() {
    for same in ["", "relay^2 AND (port -staging)", "a: b (c^2)", "NOT NOT a", "\"a b\"~2", "((a) (b))"] {
        assert_eq!(safe(same), same);
    }
    assert_eq!(safe("a: (b^2.5 c)"), "a: (b  c)");
    assert_eq!(safe("a\u{a0}b\u{2003}c\u{b}d"), "a b c d");
    assert_eq!(safe(&"a,b ".repeat(WORDS)), "a,b ".repeat(WORDS / 2));
    // a bracket in quotes closes nothing, and only the parser knows where quotes end
    for (many, most) in [("(", GROUPS), ("(\")\" ", GROUPS), ("a:(", GROUPS), ("NOT ", DENIALS)] {
        let few = many.repeat(most) + "relay";
        assert_eq!(safe(&few), few);
        let read = safe(&(many.repeat(most + 1) + "relay"));
        assert!(read.ends_with("relay") && !read.contains('(') && !read.contains("NOT"), "{read}");
    }
}
