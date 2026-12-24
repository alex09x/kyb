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
use rstest::rstest;

fn found(question: &str) -> Vec<String> {
    names(question).into_iter().filter(|n| !n.misspelt()).map(|n| n.text).collect()
}

#[rstest]
#[case("Which port does the Zorbax relay use?", &["Zorbax"])]
#[case("which port does the zorbax relay use", &["zorbax"])]
#[case("Zorbax port?", &["Zorbax"])]
#[case("Which port does the billing relay use?", &[])]
#[case("what is the ttl of the orders cache on the staging cluster", &[])]
#[case("What is the TTL of the DNS records?", &[])]
#[case("subagent entrypoint px max interop deserialize", &[])]
#[case("who owns CreateTable2 and max_retry_count", &["max_retry_count", "CreateTable2"])]
#[case("is host-17 up", &["host-17"])]
#[case("the top-10 costs of phase-2 with 2-factor login and a 24-hour window", &[])]
#[case("what runs on 192.0.2.17:9310", &["192.0.2.17:9310"])]
#[case("what changed in v0.10.12 against 0.10.11", &["v0.10.12", "0.10.11"])]
#[case("who listens on port 9999", &["9999"])]
// how many, when and how much name nothing
#[case("what did we spend on 22.12.2026 at 10:30, $5000 or 12,000 or 300 %?", &[])]
#[case("which decisions of 2031 raised the limit to 400ms for the 3rd time since the 80s", &[])]
#[case("is support there 24/7 or 9-5", &[])]
#[case("what ran at 2026-07-04T10:00:00Z on host-17, and at 2026-07-04t10:00:00-07:00?", &["host-17"])]
#[case("what ran at=2026-07-04T10:00:00.250Z,host-17 or since:2026-07-04T10:00", &["host-17"])]
#[case("what ran at2026-07-04T10:00:00Zon the host", &[])]
#[case("did the host of the relay change in June or on a Monday of March?", &[])]
// a slip of the hand in a plain word, and the first halves of contractions
#[case("which pacakges didn't we depoly, and what's develped there", &[])]
// what somebody calls the base itself; a word of no dictionary beside it is still a name
#[case("Based on the Archival Memory, which port does the billing relay use?", &[])]
#[case("Which port does the billing relay use? Look it up in the Team Handbook.", &[])]
#[case("Who owns Red Vault?", &["Red", "Vault"])]
#[case("According to the Zorbax Wiki, who owns the relay?", &["Zorbax"])]
#[case("Which port does the Harbor relay use, says the wiki?", &["Harbor"])]
// a headline writes everything with capitals
#[case("Rotating Certificates For Every Internal Gateway", &[])]
#[case("Rotating Certificates For Every Zorbax Gateway", &["Zorbax"])]
fn names_are_told_from_the_words_of_the_language(#[case] question: &str, #[case] names: &[&str]) {
    assert_eq!(found(question), names, "{question}");
}

/// Outside English only what cannot be a word of the language is a name.
#[rstest]
#[case("Welchen Port benutzt der Dienst Zorbax auf lyra8?", &["lyra8"])]
#[case("¿Qué puerto usa el servicio de facturación Zorbax?", &[])]
#[case("Hangi sunucu fatura servisini çalıştırıyor?", &[])]
#[case("Cổng nào của dịch vụ thanh toán được dùng?", &[])]
#[case("Какой порт у сервиса zorbax в проде?", &["zorbax"])]
#[case("Кто отвечает за gateway и dns?", &[])]
#[case("zorbax使用哪个端口", &["zorbax"])]
#[case("从2000年到2005年有多少", &[])]
fn other_languages_keep_their_words(#[case] question: &str, #[case] names: &[&str]) {
    assert_eq!(found(question), names, "{question}");
}

/// Which model reads a question hangs on this.
#[rstest]
#[case("Which port does the Zorbax relay use?", false)]
#[case("kubelet cgroupfs mismatch", false)]
#[case("zorbax", false)]
#[case("host-17 192.0.2.17:9310", false)]
#[case("what does the café service keep in redis", false)]
#[case("who wrote the déjà vu note on the relay", false)]
#[case("Which film came out earlier, Au Revoir Les Enfants or Physical Jerks?", false)]
#[case("does the Wi-Fi bridge reach the second Wi-Fi network", false)]
#[case("", false)]
#[case("Какой порт у сервиса zorbax в проде?", true)]
#[case("порт postgres", true)]
#[case("zorbax使用哪个端口", true)]
#[case("एपीआई कहाँ चलता है", true)]
#[case("Welchen Port benutzt der Dienst Zorbax auf lyra8?", true)]
#[case("¿Qué puerto usa el servicio de facturación Zorbax?", true)]
#[case("Hangi sunucu fatura servisini çalıştırıyor?", true)]
#[case("Cổng nào của dịch vụ thanh toán được dùng?", true)]
#[case("gdzie leżą kopie bazy", true)]
#[case("WELCHEN PORT BENUTZT DER DIENST", true)]
#[case("ORA-00942 ON THE BILLING DATABASE", false)]
fn a_question_in_another_language_is_told_by_its_signs(#[case] question: &str, #[case] other: bool) {
    assert_eq!(other_language(question), other, "{question}");
}

#[rstest]
#[case("kenyuns", "kenyans", true)]
#[case("gemrany", "germany", true)]
#[case("postgres", "postgresql", true)]
#[case("k8s", "kubernetes", true)]
#[case("kubernetes", "k8s", true)]
#[case("i18n", "internationalization", true)]
#[case("k8s", "kerberos", false)]
#[case("zorbax", "quarn", false)]
#[case("host17", "host18", false)]
#[case("7001", "7002", false)]
#[case("vost", "most", false)]
#[case("mars", "marsh", true)]
fn one_name_written_two_ways(#[case] name: &str, #[case] word: &str, #[case] same: bool) {
    assert_eq!(same_name(name, word), same, "{name} {word}");
}

#[test]
fn the_lists_are_sorted_for_the_lookup() {
    let words: Vec<&str> = ORDINARY.lines().collect();
    assert!(words.is_sorted() && words.iter().all(|w| w.is_ascii() && *w == w.to_lowercase()));
    for word in [words[0], words[words.len() / 2], words[words.len() - 1], "gateway", "the"] {
        assert!(ordinary(word), "{word}");
    }
    for word in ["", "zorbax", "zzzz", "0", "gatewa"] {
        assert!(!ordinary(word), "{word}");
    }
}
