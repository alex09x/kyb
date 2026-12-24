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

/// What is asked on Wednesday 2026-12-23 at noon: the words, and the days or seconds they mean.
fn read(question: &str) -> String {
    let now = "2026-12-23T12:00:00Z".parse().unwrap();
    let Some(When { said, what, .. }) = asked(question, now) else { return String::new() };
    let show = |at: i64| {
        let at = DateTime::from_timestamp(at, 0).unwrap();
        match at.format("%H:%M:%S").to_string().as_str() {
            "00:00:00" | "23:59:59" => at.format("%Y-%m-%d").to_string(),
            _ if at == now => "now".to_string(),
            _ => at.format("%Y-%m-%dT%H:%M:%S").to_string(),
        }
    };
    let span = |from: i64, to: i64| if show(from) == show(to) { show(from) } else { format!("{}..{}", show(from), show(to)) };
    match what {
        What::At(from, to) => format!("{said}: at {}", span(from, to)),
        What::Until(to) => format!("{said}: until {}", show(to)),
        What::Before => format!("{said}: before"),
        What::Changed(0, to) => format!("{said}: changes until {}", show(to)),
        What::Changed(from, to) => format!("{said}: changes {}", span(from, to)),
    }
}

#[rstest]
#[case("Which port did the relay use on 2026-07-04?", "on 2026-07-04: at 2026-07-04")]
#[case("relay port 2026-07-04", "2026-07-04: at 2026-07-04")]
#[case("which port did the relay use on July 4, 2026", "on July 4, 2026: at 2026-07-04")]
#[case("where did the relay run on the 4th of July?", "on the 4th of July: at 2026-07-04")]
#[case("who owned the relay on 24 December", "on 24 December: at 2025-12-24")]
#[case("what was the timeout in July?", "in July: at 2026-07-01..2026-07-31")]
#[case("what was the timeout back in July 2025", "in July 2025: at 2025-07-01..2025-07-31")]
#[case("what was the timeout in 2026-07", "in 2026-07: at 2026-07-01..2026-07-31")]
#[case("what was the timeout by the end of July", "by the end of July: until 2026-07-31")]
#[case("what was the timeout at the beginning of July", "at the beginning of July: at 2026-07-01")]
#[case("the state of the relay as of 2026-07-04T10:00:00Z", "as of 2026-07-04T10:00:00Z: at 2026-07-04T10:00:00")]
#[case("who owned the relay in 2025?", "in 2025: at 2025-01-01..2025-12-31")]
#[case("who owned the relay in Q3?", "in Q3: at 2026-07-01..2026-09-30")]
#[case("which port did the relay use before July 4?", "before July 4: until 2026-07-03")]
#[case("which port did the relay use until 14.7.2026", "until 14.7.2026: until 2026-07-13")]
#[case("which port did the relay use prior to 7/14/2026", "prior to 7/14/2026: until 2026-07-13")]
#[case("who owned the relay earlier than May 2026", "earlier than May 2026: until 2026-04-30")]
#[case("who owned the relay before last year?", "before last year: until 2024-12-31")]
#[case("who owned the relay around may 2026", "around may 2026: at 2026-05-01..2026-05-31")]
#[case("who owned the relay in march?", "in march: at 2026-03-01..2026-03-31")]
#[case("who owned the relay last July", "last July: at 2026-07-01..2026-07-31")]
#[case("the owner of the relay around March of last year", "around March of last year: at 2025-03-01..2025-03-31")]
#[case("who owned the relay in the summer of 2026", "in the summer of 2026: at 2026-06-01..2026-08-31")]
#[case("who owned the relay in the summer?", "in the summer: at 2026-06-01..2026-08-31")]
#[case("who owned the relay last winter?", "last winter: at 2025-12-01..2026-02-28")]
#[case("who owned the relay in fall 2025", "in fall 2025: at 2025-09-01..2025-11-30")]
#[case("who owned the relay in early 2026?", "in early 2026: at 2026-01-01..2026-04-30")]
#[case("who owned the relay prior to mid-2026", "prior to mid-2026: until 2026-04-30")]
#[case("who owned the relay in late July", "in late July: at 2026-07-21..2026-07-31")]
#[case("who owned the relay in the third quarter of 2026", "in the third quarter of 2026: at 2026-07-01..2026-09-30")]
#[case("who owned the relay in the first half of this year", "in the first half of this year: at 2026-01-01..2026-06-30")]
#[case("who owned the relay in the last week of July", "in the last week of July: at 2026-07-25..2026-07-31")]
#[case("who owned the relay a couple of weeks ago", "a couple of weeks ago: at 2026-12-09")]
#[case("who has owned the relay in the past few months", "in the past few months: at 2026-07-23T12:00:00..now")]
#[case("who owned the relay a few months ago", "a few months ago: at 2026-07-23T12:00:00..2026-10-23T12:00:00")]
#[case("Back when it was still February, who owned the relay?", "Back when it was still February: at 2026-02-01..2026-02-28")]
#[case("relay owner July 2026", "July 2026: at 2026-07-01..2026-07-31")]
#[case("which port did the relay use yesterday?", "yesterday: at 2026-12-22")]
#[case("which port did the relay use two weeks ago?", "two weeks ago: at 2026-12-09")]
#[case("what was the port 3 hours ago", "3 hours ago: at 2026-12-23T09:00:00")]
#[case("where did its data come from a week ago", "a week ago: at 2026-12-16")]
#[case("which port did the relay use last week?", "last week: at 2026-12-14..2026-12-20")]
#[case("which port did the relay use last month?", "last month: at 2026-11-01..2026-11-30")]
#[case("where did it run on Monday", "on Monday: at 2026-12-21")]
#[case("where did it run last Wednesday", "last Wednesday: at 2026-12-16")]
#[case("which hosts ran it from 2026-07-01 to 2026-08-01", "from 2026-07-01 to 2026-08-01: at 2026-07-01..2026-08-01")]
#[case("which hosts ran it from 2026-08-01 to 2026-07-01", "from 2026-08-01 to 2026-07-01: at 2026-07-01..2026-08-01")]
#[case("which hosts ran it between November and January", "between November and January: at 2025-11-01..2026-01-31")]
#[case("which hosts ran it from 29 November to 3 February", "from 29 November to 3 February: at 2025-11-29..2026-02-03")]
#[case("which hosts ran it from last November to February", "from last November to February: at 2025-11-01..2026-02-28")]
#[case("which hosts ran it between Friday and Monday", "between Friday and Monday: at 2026-12-18..2026-12-21")]
#[case("which hosts ran it between Monday and Friday", "between Monday and Friday: at 2026-12-14..2026-12-18")]
#[case("who owned the relay on February 29", "on February 29: at 2024-02-29")]
#[case("who owned the relay this July", "this July: at 2026-07-01..2026-07-31")]
#[case("who owned the relay this winter", "this winter: at 2026-12-01..now")]
fn a_question_about_a_day_is_about_how_things_stood_then(#[case] question: &str, #[case] asked: &str) {
    assert_eq!(read(question), asked, "{question}");
}

#[rstest]
#[case("What changed in the relay last week?", "last week: changes 2026-12-14..2026-12-20")]
#[case("what has changed since 2026-12-01", "since 2026-12-01: changes 2026-12-01..now")]
#[case("what was updated in the last 3 days", "in the last 3 days: changes 2026-12-20T12:00:00..now")]
#[case("which timeouts changed between July 1 and August 1", "between July 1 and August 1: changes 2026-07-01..2026-08-01")]
#[case("which port did the relay use after July 4", "after July 4: changes 2026-07-04..now")]
#[case("When did the port of the relay change?", "When: changes until now")]
#[case("when was the relay moved to elm3", "when: changes until now")]
#[case("When was elm3 the machine of the relay?", "When: changes until now")]
#[case("When did the deploy day of the relay change from Friday to Monday?", "When: changes until now")]
#[case("Can you tell me when they switched the relay to elm3?", "when: changes until now")]
#[case("Who took over the relay and when?", "when: changes until now")]
#[case("What date was the port of the relay updated?", "date: changes until now")]
#[case("On what date did the relay move to elm3?", "date: changes until now")]
#[case("What's the date the relay moved to elm3?", "date: changes until now")]
#[case("how long ago did the relay move", "how long ago: changes until now")]
#[case("Since when does the relay run on elm3?", "Since when: changes until now")]
#[case("how has the timeout of the relay changed?", "changed: changes until now")]
#[case("did the port of the relay ever change", "change: changes until now")]
#[case("history of the relay port", "history of: changes until now")]
#[case("how has the timeout moved over time", "over time: changes until now")]
#[case("which hosts did the relay run on over time", "over time: changes until now")]
fn a_question_about_change_is_about_what_moved(#[case] question: &str, #[case] asked: &str) {
    assert_eq!(read(question), asked, "{question}");
}

#[rstest]
#[case("Which port did the relay use before the move?", "before: before")]
#[case("what was it before", "before: before")]
#[case("the relay's owner before Ann took over", "before: before")]
#[case("relay timeout before now?", "before: before")]
#[case("Prior to now, who owned the relay?", "Prior to: before")]
#[case("who owned the relay prior to the change", "prior to: before")]
#[case("Older owner of the relay?", "Older: before")]
#[case("back when Ann owned the relay, where did it run", "back when: before")]
#[case("who looked after the relay before Ann", "before: before")]
#[case("which machine kept its backups before?", "before: before")]
#[case("where did the relay use to run?", "use to: before")]
#[case("the port the relay used to listen on", "used to: before")]
#[case("what was the previous port of the relay", "previous: before")]
#[case("the relay’s old address", "old: before")]
#[case("who owned the relay previously?", "previously: before")]
#[case("which port does the relay no longer use", "no longer: before")]
fn a_question_about_what_was_so_needs_no_day(#[case] question: &str, #[case] asked: &str) {
    assert_eq!(read(question), asked, "{question}");
}

#[rstest]
#[case("Какой порт был у relay 2026-07-04?", "2026-07-04: at 2026-07-04")]
#[case("какой порт был у relay 4 июля 2026 года", "4 июля 2026: at 2026-07-04")]
#[case("Какой порт использовал relay 4 мая?", "4 мая: at 2026-05-04")]
#[case("какой порт был после 4 июля", "после 4 июля: changes 2026-07-04..now")]
#[case("что изменилось между 1 июля и 1 августа", "между 1 июля и 1 августа: changes 2026-07-01..2026-08-01")]
#[case("где работал relay 4-го июля", "4-го июля: at 2026-07-04")]
#[case("какой был таймаут в июле?", "в июле: at 2026-07-01..2026-07-31")]
#[case("какой был таймаут в июле прошлого года?", "в июле прошлого года: at 2025-07-01..2025-07-31")]
#[case("Какой был таймаут в мае 2025 года", "в мае 2025: at 2025-05-01..2025-05-31")]
#[case("кто отвечал за relay в 2025 году?", "в 2025: at 2025-01-01..2025-12-31")]
#[case("какой порт был у relay до 4 июля", "до 4 июля: until 2026-07-03")]
#[case("какой порт был к концу июля", "к концу июля: until 2026-07-31")]
#[case("кто владел relay в начале 2026 года", "в начале 2026: at 2026-01-01..2026-04-30")]
#[case("кто владел relay в середине июля", "в середине июля: at 2026-07-11..2026-07-20")]
#[case("Летом кто отвечал за relay?", "Летом: at 2026-06-01..2026-08-31")]
#[case("кто отвечал за relay прошлой зимой", "прошлой зимой: at 2025-12-01..2026-02-28")]
#[case("какой порт был вчера?", "вчера: at 2026-12-22")]
#[case("какой порт был позавчера?", "позавчера: at 2026-12-21")]
#[case("какой порт был две недели назад", "две недели назад: at 2026-12-09")]
#[case("какой порт был неделю назад", "неделю назад: at 2026-12-16")]
#[case("какой порт был пару недель назад", "пару недель назад: at 2026-12-09")]
#[case("какой порт был около двух недель назад", "около двух недель назад: at 2026-12-09")]
#[case("что было с relay до июля", "до июля: until 2026-06-30")]
#[case("кто работал с relay с июня по август", "с июня по август: at 2026-06-01..2026-08-31")]
#[case("какой порт был на прошлой неделе?", "на прошлой неделе: at 2026-12-14..2026-12-20")]
#[case("какой порт был в прошлом месяце", "в прошлом месяце: at 2026-11-01..2026-11-30")]
#[case("где он работал в понедельник", "в понедельник: at 2026-12-21")]
#[case("на каких хостах он работал с 1 июля по 1 августа", "с 1 июля по 1 августа: at 2026-07-01..2026-08-01")]
#[case("какой таймаут был в первом квартале 2026", "в первом квартале 2026: at 2026-01-01..2026-03-31")]
#[case("Что изменилось в relay на прошлой неделе?", "на прошлой неделе: changes 2026-12-14..2026-12-20")]
#[case("что поменяли за последние 3 дня", "за последние 3 дня: changes 2026-12-20T12:00:00..now")]
#[case("что изменилось с 1 декабря", "с 1 декабря: changes 2026-12-01..now")]
#[case("Когда изменился порт relay?", "Когда: changes until now")]
#[case("когда relay перенесли на elm3", "когда: changes until now")]
#[case("С каких пор relay работает на elm3?", "С каких пор: changes until now")]
#[case("история порта relay", "история: changes until now")]
#[case("какой порт был раньше", "раньше: before")]
#[case("кто отвечал за relay до Ann", "до: before")]
#[case("куда складывались бэкапы relay до изменения", "до: before")]
#[case("чем пользовались до переезда?", "до: before")]
#[case("прежний порт relay", "прежний: before")]
#[case("какой был предыдущий адрес relay?", "предыдущий: before")]
#[case("какой порт relay больше не использует", "больше не: before")]
fn a_question_in_russian_is_read_like_one_in_english(#[case] question: &str, #[case] asked: &str) {
    assert_eq!(read(question), asked, "{question}");
}

#[rstest]
#[case("какой порт использует relay")]
#[case("что проверить до релиза")]
#[case("что делать, когда relay упал")]
#[case("какие модели проверить до выкатки")]
#[case("какой канал открыть до релиза, где правила")]
#[case("как восстановить предыдущий бэкап")]
#[case("в какой среде работает relay")]
#[case("на каком хосте relay")]
#[case("за что отвечает relay")]
#[case("какие пароли поменять до выкатки")]
#[case("что запланировано на январь 2027")]
#[case("с чего начать")]
fn a_question_in_russian_about_the_present_asks_nothing_of_the_past(#[case] question: &str) {
    assert_eq!(read(question), "", "{question}");
}

/// "This July" is the one of this year, and in January it has not come yet.
#[test]
fn this_july_is_no_other_july() {
    let asked = |question: &str| super::asked(question, "2026-01-15T12:00:00Z".parse().unwrap()).map(|when| when.said);
    assert_eq!(asked("who looks after the relay this July"), None);
    assert_eq!(asked("who looked after the relay this winter").as_deref(), Some("this winter"));
    assert_eq!(asked("who looked after the relay last July").as_deref(), Some("last July"));
}

/// Most questions are about the present, whatever words they have.
#[rstest]
#[case("which port does the relay use?")]
#[case("what do I have to check before the release?")]
#[case("what do I check prior to restarting the relay")]
#[case("what is the date format of the logs")]
#[case("what to do when the relay fails")]
#[case("what did we do when the relay failed")]
#[case("what is planned for early 2027")]
#[case("how does Spring read its configuration")]
#[case("which day is the relay deployed on")]
#[case("what did we do before restarting it")]
#[case("which tool is used to deploy the relay")]
#[case("how do I change the port of the relay")]
#[case("what should be changed when the relay moves")]
#[case("when does the certificate expire")]
#[case("why did the 2026-08-09 incident take so long")]
#[case("what caused the July outage")]
#[case("notes of inc-2026-08-09-relay-down")]
#[case("what is due by 2026-12-31?")]
#[case("what will run on 2027-01-04")]
#[case("what listens on 2022?")]
#[case("who owned the relay on February 16th, 1728")]
#[case("notes on A Brief History of the Relay")]
#[case("do the timeouts add up over time")]
#[case("release notes of 4.6.11")]
#[case("what was the port on 8/1/2026")]
#[case("may I restart the relay")]
#[case("how to restore a previous backup")]
#[case("")]
fn a_question_about_the_present_asks_nothing_of_the_past(#[case] question: &str) {
    assert_eq!(read(question), "", "{question}");
}
