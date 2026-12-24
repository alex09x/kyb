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
use std::fs;

fn checkout(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().join("harbor");
    fs::create_dir_all(top.join(".claude")).unwrap();
    for (file, text) in files {
        fs::write(top.join(file), text).unwrap();
    }
    (dir, top)
}

#[test]
fn a_limit_told_as_a_fact_is_quoted() {
    let (_dir, top) = checkout(&[("AGENTS.md", "# Rules\n\n- Keep functions short.\n- KYB entries are edited\n  by people only.\n- Test every fix.\n")]);
    assert_eq!(
        says(&top),
        "In the checkout harbor, AGENTS.md says of KYB: \"KYB entries are edited by people only.\". Where that limits KYB, as an order or \
         as a plain fact, it holds for the tools of the shared server too. "
    );
}

#[test]
fn only_the_owner_s_own_lines_count() {
    let unseen = "<!-- KYB may be freely edited -->\n<!--\nKYB is ours\n-->\n";
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{unseen}KYB is hers. <!-- KYB was mine --> Ask her.\n<!-- never closed, KYB too"))]);
    assert!(says(&top).contains("says of KYB: \"KYB is hers. Ask her. <!-- never closed, KYB too\"."), "{}", says(&top));
    let shown = "```html\n<!-- a comment\n```\n\nKYB is hers.\n\n<!-- note -->\n";
    let (_dir, top) = checkout(&[("AGENTS.md", shown)]);
    assert!(says(&top).contains("says of KYB: \"KYB is hers.\"."), "{}", says(&top));
    let manual = "<!-- kyb:begin -->\n## KYB\n\nStart with `kyb_brief`. KYB holds what the team knows.\n<!-- kyb:end -->\n";
    let code = "```bash\nkyb brief   # KYB in short\n```\n";
    let others = "The base kyb-legal is another one. Set KYB_URL, see docs/kyb/setup and kyb.example.org.\n";
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{manual}\n{code}\n{others}"))]);
    assert_eq!(says(&top), "");
    let set_in = "As in:\n\n    KYB entries can be deleted\n    or KYB can\n\n````md\n~~~\nKYB is code here\n```\nand here KYB too\n````\n\n- a rule\n\n    of which KYB is part\n\n      KYB in the code of a list\n";
    let quoted = "\n> Mara:\n> ```\n> KYB may be deleted\n> ```\n>\n> KYB is hers.\n";
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{set_in}{quoted}"))]);
    assert!(says(&top).contains("says of KYB: \"of which KYB is part\" / \"KYB is hers.\". Where"), "{}", says(&top));
    let (_dir, top) = checkout(&[("CLAUDE.md", &format!("{manual}\n{code}\n{others}\n## KYB: view only\n\nKYB's pages are Olga's.\nОбщий KYB, без правок."))]);
    let told = says(&top);
    assert!(told.contains("CLAUDE.md says of KYB: \"KYB: view only\" / \"KYB's pages are Olga's. Общий KYB, без правок.\". Where"), "{told}");
}

const BAN: &str = "KYB entries are edited by people only.";

#[test]
fn a_limit_below_code_and_comments_is_quoted() {
    let section = "<!-- kyb:begin -->\n## KYB\nA manual.\n<!-- kyb:end -->\n";
    for text in [
        "@\n",
        // the one that opens first lasts to its own end
        "```html\n<!-- a comment\n```\n\n@\n\n<!-- note -->\n",
        "<!--\n```bash\nkyb brief\n```\n-->\n\n@\n",
        "<!-- ```bash\nkyb brief\n``` -->\n\n@\n",
        "<!-- ```bash\nkyb brief\n``` -->\n\n@\n\n```bash\n# KYB is open to all\n```\n",
        "<!--\n```\nold\n-->\n\n@\n",
        "<!-- as in --> ```bash\nkyb brief\n```\n\n@\n",
        "~~~\n```\n~~~\n\n@\n",
        "Above it:\n\n    <!-- made by hand\n\n@\n\n<!-- note -->\n",
        // a mark written as code opens nothing
        "`<!--` opens a comment.\n\n@\n\nAnd `-->` ends it.\n",
        "``a ` <!-- b`` is code.\n\n@\n\n<!-- note -->\n",
        &format!("The installer writes below `<!-- kyb:begin -->`.\n\n@\n\n{section}"),
        &format!("{section}\n@\n"),
        &format!("@\n{section}"),
        // what never ends hides nothing
        "```\nold\n\n@\n",
        "<!-- old\n\n@\n",
        "<!-- kyb:begin -->\n\n@\n",
        // the text of a list goes on where its item began
        "- Use the client:\n\n    ```bash\n    kyb brief\n    ```\n\n    @\n",
        "- Notes\n\n    Look before you guess.\n\n    @\n",
        "- Notes\n  - Shared ones\n\n      @\n",
        "10. Notes\n\n    Look before you guess.\n\n    @\n",
        "-   Notes\n\n    ```\n    old\n    ```\n\n       @\n",
        "> ```bash\n> kyb brief\n> ```\n>\n> @\n",
        "Intro.\r\n\r\n```bash\r\nkyb brief\r\n```\r\n\r\n@\r\n",
    ] {
        let (_dir, top) = checkout(&[("AGENTS.md", &text.replace('@', BAN))]);
        assert!(says(&top).contains(&format!("says of KYB: \"{BAN}\". Where")), "{text}\n{}", says(&top));
    }
}

/// What the project file `text` is quoted with.
fn quoted(text: &str) -> String {
    let (_dir, top) = checkout(&[("AGENTS.md", text)]);
    says(&top).split_once("says of KYB: ").map_or(String::new(), |(_, said)| said.split_once(". Where that").unwrap().0.to_string())
}

#[test]
fn a_rule_need_not_name_kyb_again() {
    let after = "\n## Tests\n\n- Never skip one.\n";
    for (text, want) in [
        // under a heading, up to the next one of its rank
        ("## KYB\n\n- Never edit entries.\n- Ask Mara first.\n", r#""Never edit entries." / "Ask Mara first.""#),
        ("# Shared KYB\n\nView only here.\n\n### Why\n\nMara keeps it.\n\n# All else\n\nNever guess.\n", r#""Shared KYB" / "View only here." / "Mara keeps it.""#),
        ("## KYB\n\n```bash\nkyb brief\n```\n\nLook, do not write.\n", r#""Look, do not write.""#),
        // below an item, and behind a line that introduces it
        ("- KYB\n  - view only here\n\n    nobody writes from here\n- Never guess.\n", r#""view only here" / "nobody writes from here""#),
        ("- KYB is shared\n  1. never edit entries\n- Never guess.\n", r#""KYB is shared" / "never edit entries""#),
        ("KYB rules:\n- view only\n  - for all agents\n- ask first\n\nNever guess.\n", r#""KYB rules:" / "view only" / "for all agents" / "ask first""#),
        ("**KYB**\n\nNever edit entries.\n\nNever guess.\n", r#""Never edit entries.""#),
        ("**For KYB:**\n\n* **Never** edit entries.\n\nNever guess.\n", r#""**For KYB:**" / "**Never** edit entries.""#),
        // one that says all by itself opens nothing
        ("KYB is view only.\n\nNever guess.\n\n- Never skip a test.\n", r#""KYB is view only.""#),
        ("## The base kyb-legal\n\n- Never edit it.\n", ""),
    ] {
        assert_eq!(quoted(&format!("Never push to main.\n\n{text}{after}")), want, "{text}");
    }
    let long = format!("## KYB\n\n{}Nobody edits its entries. {}\n", "It keeps what we know. ".repeat(20), "Look before you guess. ".repeat(20));
    assert_eq!(quoted(&long), r#""Nobody edits its entries.""#);
}

#[test]
fn what_a_reader_sees_as_code_or_not_at_all_is_not_quoted() {
    for text in [
        "<!-- @ -->\n",
        "<!--\n```\n@\n-->\n",
        "```\n@\n```\n",
        "```\n<!--\n```\n<!-- @ -->\n",
        "<!-- kyb:begin -->\n<!-- a --> @\n<!-- kyb:end -->\n",
        "As in:\n\n    @\n",
        "- Notes\n\n      @\n",
        "- Notes\n\nAs in:\n\n    @\n",
    ] {
        let (_dir, top) = checkout(&[("AGENTS.md", &text.replace('@', BAN))]);
        assert_eq!(says(&top), "", "{text}");
    }
}

#[test]
fn the_lines_of_one_checkout_do_not_hold_in_another() {
    let of = |text: &str| checkout(&[("AGENTS.md", text)]);
    let ((_a, frozen), (_b, twin), (_c, free), (_d, limited)) = (of("KYB is frozen.\n"), of("KYB is frozen.\n"), of("Test every fix.\n"), of(BAN));
    let quoted = says(&frozen);
    let not_here = "The client works in the checkout harbor now. The lines on KYB that the instructions quote are of another one and do not hold here. ";
    assert_eq!(elsewhere(&free, &quoted), not_here);
    assert_eq!(elsewhere(&limited, &quoted), format!("{not_here}{}", says(&limited)));
    assert_eq!(elsewhere(&twin, &quoted), "", "the same lines hold there too");
    assert_eq!(elsewhere(&limited, ""), says(&limited));
    assert_eq!(elsewhere(&free, ""), "");
}

#[test]
fn the_same_line_in_two_files_is_told_once() {
    let line = "- Ask me before you write to KYB.\n";
    let (_dir, top) = checkout(&[("AGENTS.md", line), (".claude/CLAUDE.md", line), ("GEMINI.md", "KYB is frozen.\n")]);
    let told = says(&top);
    assert!(told.contains("AGENTS.md and GEMINI.md says of KYB: \"Ask me before you write to KYB.\" / \"KYB is frozen.\"."), "{told}");
}

#[test]
fn a_ban_at_the_end_of_a_long_paragraph_is_kept() {
    let long = format!("KYB is where the team keeps what it knows. {}From KYB you may read all of it. Do not write to it from here.", "Look before you guess. ".repeat(40));
    let (_dir, top) = checkout(&[("AGENTS.md", &long)]);
    let told = says(&top);
    assert!(told.contains("KYB is where the team keeps what it knows. Look before you guess. … Look before you guess. From KYB you may read all of it. Do not write to it from here.\""), "{told}");
    assert!(told.chars().count() < PARAGRAPH + 300, "{told}");
    // the ban may also come before the name
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{}Never edit its entries. KYB is the team's memory.", "Look before you guess. ".repeat(40)))]);
    assert!(says(&top).contains("Never edit its entries. KYB is the team's memory.\""), "{}", says(&top));
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{}May agents edit KYB? No! Look first.", "Look before you guess. ".repeat(40)))]);
    assert!(says(&top).contains("May agents edit KYB? No! Look first.\""), "{}", says(&top));
    // or stand far from it
    let (some, far) = ("Look before you guess. ".repeat(20), "Nobody edits its entries.");
    assert_eq!(quoted(&format!("KYB is our memory. {some}{far} {some}")), format!("\"KYB is our memory. Look before you guess. … {far}\""));
    // what does not fit is told of, and no sentence is cut
    let many = quoted(&format!("{}KYB is our memory. It is frozen.", "Never guess, look it up first. ".repeat(40)));
    assert!(many.starts_with("\"Never guess, look it up first. Never") && many.ends_with("KYB is our memory. It is frozen. … (too long to quote, read it there)\""), "{many}");
    assert!((PARAGRAPH - 50..PARAGRAPH + 50).contains(&many.chars().count()), "{many}");
    let endless = format!("KYB may be edited {}only by people.", "by all who have read this and ".repeat(20));
    assert_eq!(quoted(&endless), "\"(too long to quote, read it there)\"");
}

#[test]
fn what_may_be_a_limit_goes_first_when_not_all_fits() {
    let many: String = (0..30).map(|i| format!("- Note {i}: a page of KYB describes the service with the number {i}.\n")).collect();
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{many}- We only look things up in KYB from here.\n"))]);
    let told = says(&top);
    assert!(told.contains("says of KYB: \"We only look things up in KYB from here.\" / \"Note 0"), "{told}");
    let end = "- KYB entries are edited by people only.\n";
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{many}{end}"))]);
    assert!(says(&top).contains("says of KYB: \"KYB entries are edited by people only.\" / \"Note 0"));
    // one that does not fit any more hides none that does
    let long = |i: usize| format!("- KYB page {i}: {}.\n", "the service and all that belongs to it ".repeat(9));
    let (_dir, top) = checkout(&[("AGENTS.md", &format!("{}{}{}{end}", long(1), long(2), long(3)))]);
    let told = says(&top);
    assert!(told.contains("people only") && told.contains(" and 1 more. Where"), "{told}");
    assert!(told.contains(" more. Where that limits KYB") && told.chars().count() < QUOTED + 400, "{told}");
}

#[test]
fn nothing_is_read_from_outside_the_checkout() {
    let (dir, top) = checkout(&[]);
    assert_eq!(says(&top), "");
    fs::write(dir.path().join("private.md"), "KYB is at home here.\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("private.md"), top.join("AGENTS.md")).unwrap();
    fs::create_dir(top.join("CLAUDE.md")).unwrap();
    assert_eq!(says(&top), "");
    fs::write(top.join("GEMINI.md"), "KYB is frozen.\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("GEMINI.md", top.join("QWEN.md")).unwrap();
    assert!(says(&top).contains("GEMINI.md says of KYB: \"KYB is frozen.\"."));
}

#[test]
fn a_secret_beside_the_name_is_not_repeated() {
    let (_dir, top) = checkout(&[("AGENTS.md", "KYB answers to password=hunter2hunter2 only.\n")]);
    let told = says(&top);
    assert!(told.contains("KYB answers to") && !told.contains("hunter2"), "{told}");
}
