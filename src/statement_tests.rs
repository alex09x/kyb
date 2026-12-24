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
fn a_text_is_read_as_sentences_and_list_lines() {
    let text = "# Relay\nIt listens on port 7001. Its timeout is 30 s; retries: 3\n- owner: J. Smith, see e.g. v0.10.11\n\n---\n";
    let read = statements(text);
    assert_eq!(read, ["Relay", "It listens on port 7001", "Its timeout is 30 s", "retries: 3", "owner: J. Smith, see e.g. v0.10.11"]);
    // the mark of a channel is no mark of a heading
    assert_eq!(statements("- #night-duty hears of it\n> ## Later\n#core-duty too"), ["#night-duty hears of it", "Later", "#core-duty too"]);
}

#[test]
fn a_full_stop_that_belongs_to_a_word_ends_nothing() {
    let read = statements("The office of Vexel Inc. is in Lisbon. It belongs to Vexel Inc. Backups run daily.");
    assert_eq!(read, ["The office of Vexel Inc. is in Lisbon", "It belongs to Vexel Inc", "Backups run daily"]);
    assert_eq!(statements("We run version 1.2.3.4. next comes 2.0"), ["We run version 1.2.3.4", "next comes 2.0"]);
    assert_eq!(statements("Call the A.B.C.D.E! then sleep; wait for plan B; go"), ["Call the A.B.C.D.E", "then sleep", "wait for plan B", "go"]);
    let read = statements("1. The A.B.C.D.E. is in Lisbon. 2. Mara left the A.B.C.D.E. 3. Backups run daily.");
    assert_eq!(read, ["1", "The A.B.C.D.E. is in Lisbon", "2", "Mara left the A.B.C.D.E", "3", "Backups run daily"]);
}

#[test]
fn what_took_the_place_of_a_statement_has_most_of_its_words() {
    let new = ["Backups run at night", "The relay listens on port 7002", "The relay is owned by Mara"];
    assert_eq!(successor("The relay listens on port 7001", &new), Some(new[1]));
    assert_eq!(successor("The queue is full", &new), None);
    assert_eq!(gist("The relay is now **up**."), gist("the relay is up"));
}
