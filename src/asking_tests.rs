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

const PORT: &str = "which port does the relay use?";

#[test]
fn a_question_is_found_behind_what_stands_before_it() {
    for before in [
        "Based on the team archive, ", "According to our notes, ", "Going by what we have on file, ", "Question: ", "From the wiki: ",
        "Could you please tell me ", "I would like to know ", "so do you happen to know ", "Quick one from the support team: ",
        "The billing service is waiting, ", "Check the runbook and tell me ", "The relay is slow and we depend on it. ",
    ] {
        assert_eq!(parts(&format!("{before}{PORT}")), [PORT], "{before}");
    }
    assert_eq!(parts("the relay is slow, what do I look at first"), ["what do I look at first"], "without a mark");
    assert_eq!(parts("From the wiki: relay ports"), ["relay ports"]);
    assert_eq!(parts("Please check the notes and answer briefly: the relay listens on 7001"), ["the relay listens on 7001"]);
}

#[test]
fn of_several_sentences_the_questions_count() {
    assert_eq!(parts(&format!("Hi! Quick question while I have you here. {PORT} Thanks a lot!")), [PORT]);
    assert_eq!(parts("The relay moved to host-17. According to the notes, is it healthy? Who owns it?"),
        ["According to the notes, is it healthy?", "is it healthy?", "Who owns it?"]);
    // where none is one, every sentence may be what is looked for
    assert_eq!(parts("The relay listens on 7001. Give me one line."), ["The relay listens on 7001.", "Give me one line."]);
}

#[test]
fn a_question_with_nothing_around_it_has_no_parts() {
    for whole in [
        PORT, "relay port", "", "relay-port-7001", "the relay, the gateway and the billing service",
        // a condition and what is told of a name belong to the question
        "When the backup fails, who is told?", "Which relay, that serves billing, was moved?",
        "The relay on host-17, which serves billing, is down",
        "What did J. Smith write about St. Mary?", "pumps vs. valves", "Doe v. Roe", "case No. 7001 against Roe Inc. and others",
        "which opus, 4 or Op. 5, was first?",
        "is port 7001, not 7002, the one the relay uses?",
    ] {
        assert!(parts(whole).is_empty(), "{whole}: {:?}", parts(whole));
    }
    // another language is looked at whole, whatever stands before the question
    assert!(parts("Laut Handbuch, welchen Port nutzt das Relais?").is_empty());
}
