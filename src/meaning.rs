/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A question as the model that knows its language reads it.
//!
//! bge-base-en-v1.5 is the better one on English and reads nothing else. A model that knows
//! many languages finds an English entry for a question in any of them, and would cost a server
//! a little on every English one. So a server may hold it beside its main model
//! (`KYB_MULTILINGUAL_MODEL`), with vectors of its own for the same entries: it reads the
//! questions in other languages, and an answer to a question in English stays what it was.

use crate::embed::Semantic;
use crate::features::Features;
use crate::{names, AppState};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A question and the one model whose vectors it can be compared with.
pub struct Meaning<'a> {
    model: &'a Semantic,
    question: Vec<f32>,
}

impl<'a> Meaning<'a> {
    pub async fn read(model: &'a Semantic, question: &str) -> Result<Meaning<'a>> {
        Ok(Meaning { model, question: model.embed_query(question).await? })
    }

    /// The similarity below which an entry is only the nearest there is.
    pub fn related(&self) -> Option<f32> {
        self.model.related
    }

    /// The `top` entries closest to the question, best first.
    pub async fn nearest(&self, top: usize) -> Vec<(String, f32)> {
        self.model.nearest(&self.question, top, usize::MAX).await
    }

    /// How similar each of `keys` is to the question. None for one without a vector.
    pub async fn similarity(&self, keys: &[&str]) -> Vec<Option<f32>> {
        self.model.similarity(&self.question, keys).await
    }

    /// Which piece of each of `keys` is the closest to the question, by its number.
    pub async fn closest_pieces(&self, keys: &HashSet<&str>) -> HashMap<String, usize> {
        self.model.closest_pieces(&self.question, keys).await
    }

    /// How close each of `texts` is to the question.
    pub async fn closeness(&self, texts: &[String]) -> Result<Vec<f32>> {
        self.model.closeness(&self.question, texts).await
    }
}

impl AppState {
    /// The model that reads `question`; None when this server compares no meanings.
    pub fn reader(&self, question: &str, features: Features) -> Option<&Semantic> {
        let beside = self.multilingual.as_ref().filter(|_| features.languages && names::other_language(question));
        beside.or(self.semantic.as_ref())
    }

    /// Whether some model of this server knows more languages than English.
    pub fn many_languages(&self) -> bool {
        self.semantic.iter().chain(&self.multilingual).any(|model| model.multilingual)
    }

    /// Whether `question` is in another language than the entries and is read by a model that
    /// knows it.
    pub fn translates(&self, question: &str, features: Features) -> bool {
        self.reader(question, features).is_some_and(|model| model.multilingual) && names::other_language(question)
    }

    /// Whether the meaning of `question` is lost on this server: it is in another language, and
    /// no model reads it, or one that knows English alone.
    pub fn deaf_to(&self, question: &str, features: Features) -> bool {
        self.reader(question, features).is_none_or(|model| !model.multilingual) && names::other_language(question)
    }
}

/// The model beside the main one, from the directory `dir`, with its vectors in `cache`. None
/// when there is no such directory in the settings, and when the model there is of no use: the
/// server works without it, and the log says why.
pub fn beside(main: Option<&Semantic>, dir: Option<&Path>, cache: PathBuf) -> Option<Semantic> {
    let dir = dir?;
    if main.is_some_and(|main| main.multilingual) {
        eprintln!("kyb: the model in {} is not loaded: the main one reads other languages itself", dir.display());
        return None;
    }
    match Semantic::load(dir, cache) {
        Ok(model) if model.multilingual => {
            eprintln!("kyb: questions in other languages are read by the model in {}", dir.display());
            Some(model)
        }
        Ok(_) => {
            eprintln!("kyb: the model in {} is not used: it is none of the multilingual ones this server knows", dir.display());
            None
        }
        Err(e) => {
            eprintln!("kyb: no model for questions in other languages ({e:#})");
            None
        }
    }
}
