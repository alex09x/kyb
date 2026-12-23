/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! What the first hits lead to, for the part of a question that they leave open.
//!
//! "Who signed off the check after the outage of the quarn relay?" No entry says all of it: the
//! relay has an incident, the incident names its check, and only the check says who. A search
//! finds the ones that share words or meaning with the question. The next one is found through
//! what the entries say of each other (index_leads.rs) and is told beside the hits, with the
//! entry that led to it and the words that connect the two. The hits stay as they are.

use crate::fusion::{self, Scale};
use crate::index::{Asked, By, Hit, SearchOpts, Words, VIA_KEY};
use crate::links::VIA_LINK;
use crate::{look, verdict, AppState};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// The hits to start from: a fourth and a fifth lead to nothing more.
pub const STARTS: usize = 3;
/// So many entries are shown, besides those on the way to them.
const MOST: usize = 2;
/// How far links are followed, and from how many entries at each step. A name is followed
/// from a hit alone: it is a guess, and a guess after a guess brought nothing.
const STEPS: i32 = 3;
const FRONT: usize = 8;
/// What an entry has to be worth to be shown when a name leads to it, and when an author linked
/// it: a good entry has several links, and most of them do not answer what is asked. Without a
/// model less counts.
const BARS: (f64, f64) = (0.06, 0.3);
const BARS_BY_WORDS: (f64, f64) = (0.02, 0.06);
/// An entry that names a hit or links to it is less often what is looked for than one that a
/// hit leads to, and so is one that is a step further.
const BACK: f64 = 0.7;
const FADE: f64 = 0.7;
/// An entry this many times further from the question than the nearest one is from the
/// background says nothing to it.
const FAR: f64 = 3.0;

const NOTE: &str = "no hits: entries that the hits lead to, for what those leave open. `from` leads to each by the words in `says`, \
    which stand in `stated_in`. Where `inferred` is true nobody said that the two belong together: one only has the name or the key of the other in its text";

/// What was asked.
pub struct Question<'a> {
    pub text: &'a str,
    pub asked: &'a Asked,
    /// Its vector and the measure of similarity, when the model had a part in the search.
    pub meaning: Option<(&'a [f32], Scale)>,
}

/// An entry on the way.
struct Node {
    hit: Hit,
    /// How it was reached; None for a hit.
    way: Option<Way>,
    /// How well the hit at the beginning answers the question.
    strength: f64,
    /// The words of the question that the way holds up to here.
    have: Words,
    worth: f64,
}

struct Way {
    from: usize,
    by: By,
    back: bool,
    row: Vec<String>,
}

/// What the entries that `starts` lead to say, each start with its place on the page. None when
/// nothing is worth showing.
pub async fn say(st: &AppState, question: &Question<'_>, starts: Vec<(usize, Hit)>, page: &HashSet<String>, opts: &SearchOpts) -> Option<Value> {
    let told = async {
        let nodes = follow(st, question, starts, page, opts).await?;
        let shown = choose(&nodes, page, if question.meaning.is_some() { BARS } else { BARS_BY_WORDS });
        rows(st, question, &nodes, &shown).await
    };
    match told.await {
        Ok(rows) if rows.is_empty() => None,
        Ok(rows) => Some(json!({"entries": rows, "note": NOTE})),
        Err(e) => {
            eprintln!("kyb: the entries the hits lead to are left out: {e:#}");
            None
        }
    }
}

/// The hits and everything they lead to.
async fn follow(st: &AppState, question: &Question<'_>, starts: Vec<(usize, Hit)>, page: &HashSet<String>, opts: &SearchOpts) -> Result<Vec<Node>> {
    let all = question.asked.words();
    let (mut nodes, mut places): (Vec<Node>, Vec<_>) = (vec![], vec![]);
    let hits: Vec<&Hit> = starts.iter().map(|(_, hit)| hit).collect();
    let held = st.index.holding(question.asked, &hits, fusion::TOGETHER)?;
    let measured = nearness(st, question, &hits).await;
    for (((place, hit), (have, at)), near) in starts.into_iter().zip(held).zip(measured) {
        let words = open(&have, &Words::new());
        let strength = near.map_or(words, |near| (words + near.clamp(0.0, 1.0)) / 2.0) / (1 + place) as f64;
        nodes.push(Node { hit, way: None, strength, have, worth: 0.0 });
        places.push(at);
    }
    let mut seen: HashSet<String> = nodes.iter().map(|node| node.hit.key.clone()).collect();
    let mut front: Vec<usize> = (0..nodes.len()).collect();
    for step in 0..STEPS {
        let mut leads = vec![];
        for at in front.drain(..).filter(|at| open(&all, &nodes[*at].have) > 0.0) {
            let names = (step == 0).then(|| (question.text, places[at]));
            leads.extend(st.index.leads(&nodes[at].hit, names, opts)?.into_iter().map(|lead| (at, lead)));
        }
        // an entry on the page is not told again, but links may lead on from it
        leads.retain(|(_, lead)| !seen.contains(&lead.hit.key) && (lead.by != By::Name || !page.contains(&lead.hit.key)));
        let hits: Vec<&Hit> = leads.iter().map(|(_, lead)| &lead.hit).collect();
        let held = st.index.holding(question.asked, &hits, fusion::TOGETHER)?;
        let measured = nearness(st, question, &hits).await;
        let mut best: HashMap<String, Node> = HashMap::new();
        for (((from, lead), (has, _)), near) in leads.into_iter().zip(held).zip(measured) {
            let before = &nodes[from];
            let near = near.map_or(0.0, |near| (near / FAR + 1.0).clamp(0.0, 1.0));
            let adds = open(&has, &before.have) + near * open(&all, &before.have);
            let less = FADE.powi(step) * if lead.back { BACK } else { 1.0 };
            let worth = less * adds * before.strength / lead.named as f64;
            if best.get(&lead.hit.key).is_none_or(|other| worth > other.worth) {
                let have = before.have.iter().chain(&has).map(|(word, part)| (word.clone(), *part)).collect();
                let way = Some(Way { from, by: lead.by, back: lead.back, row: lead.row });
                best.insert(lead.hit.key.clone(), Node { strength: before.strength, hit: lead.hit, way, have, worth });
            }
        }
        let mut found: Vec<Node> = best.into_values().collect();
        found.sort_by(|a, b| b.worth.total_cmp(&a.worth).then_with(|| a.hit.key.cmp(&b.hit.key)));
        for (nth, node) in found.into_iter().enumerate() {
            seen.insert(node.hit.key.clone());
            if nth < FRONT {
                front.push(nodes.len());
            }
            nodes.push(node);
        }
    }
    Ok(nodes)
}

/// How near the question each of `hits` is by the measure of the search; None without a model.
async fn nearness(st: &AppState, question: &Question<'_>, hits: &[&Hit]) -> Vec<Option<f64>> {
    let (Some(semantic), Some((vector, scale))) = (&st.semantic, question.meaning) else { return vec![None; hits.len()] };
    let keys: Vec<&str> = hits.iter().map(|hit| hit.key.as_str()).collect();
    semantic.similarity(vector, &keys).await.into_iter().map(|near| near.map(|near| scale.place(near))).collect()
}

/// What `words` hold of the question beyond those of `have`, from 0 to 1.
fn open(words: &Words, have: &Words) -> f64 {
    words.iter().filter(|(word, _)| !have.contains_key(*word)).map(|(_, part)| part).sum::<f64>().min(1.0)
}

/// The best entries that are worth showing, each after those on the way to it.
fn choose(nodes: &[Node], page: &HashSet<String>, (named, stated): (f64, f64)) -> Vec<usize> {
    let over = |at: usize| nodes[at].way.as_ref().map_or(0.0, |way| nodes[at].worth / if way.by == By::Name { named } else { stated });
    let mut ends: Vec<usize> = (0..nodes.len()).filter(|&at| over(at) >= 1.0 && !page.contains(&nodes[at].hit.key)).collect();
    // of equal ones the first, which is the shorter way
    ends.sort_by(|a, b| over(*b).total_cmp(&over(*a)));
    let mut out: Vec<usize> = vec![];
    for end in ends.into_iter().take(MOST) {
        let mut way = vec![];
        let mut at = end;
        while let Some(step) = &nodes[at].way {
            if !out.contains(&at) && !page.contains(&nodes[at].hit.key) {
                way.push(at);
            }
            at = step.from;
        }
        out.extend(way.into_iter().rev());
    }
    out
}

async fn rows(st: &AppState, question: &Question<'_>, nodes: &[Node], shown: &[usize]) -> Result<Vec<Value>> {
    let hits: Vec<&Hit> = shown.iter().map(|at| &nodes[*at].hit).collect();
    let passages = look::read(st, question.asked, question.meaning.map(|(vector, _)| vector), &hits).await?;
    let mut out = vec![];
    for ((node, way), passage) in shown.iter().filter_map(|at| Some((&nodes[*at], nodes[*at].way.as_ref()?))).zip(passages) {
        let (hit, from) = (&node.hit, &nodes[way.from].hit);
        let states = if way.back { hit } else { from };
        let mut row = json!({"key": hit.key, "sha": hit.sha, "title": hit.title, "passage": passage, "from": from.key,
            "stated_in": format!("{}@{}", states.key, states.sha)});
        let by = match way.by {
            By::Name => "name",
            By::Stated(via) => via,
        };
        row["by"] = json!(by);
        if way.by == By::Name || by == VIA_KEY {
            row["inferred"] = json!(true);
        }
        // a field of an incident or a task has no words
        if way.by == By::Name || [VIA_KEY, VIA_LINK].contains(&by) {
            row["says"] = json!(st.index.sentence(states, &way.row));
        }
        verdict::mark(&st.index, hit, &mut row);
        out.push(row);
    }
    Ok(out)
}

#[cfg(test)]
#[path = "chains_tests.rs"]
mod tests;
