/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Reads the first hits of a search together with the question. Optional.
//!
//! Words and vectors judge every entry without knowing the question it will be asked. A
//! cross-encoder takes the question and a passage as one text, so it tells the passage that
//! answers from one about the same things. That costs a run of the model for every hit,
//! which is why it reads only the first [`READ`] of the order words and meaning gave
//! (fusion.rs), and of each its title and hundred words (look.rs).
//!
//! `KYB_RERANKER` names the directory of the model, model.onnx and tokenizer.json, which
//! scripts/reranker-model.sh fetches. The model runs in this process. Without one, or when it
//! fails or is busy for too long, the order stays as it was. So does the order of a search by
//! words alone: whoever asks for that one gets it.

use crate::embed;
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;

/// How many hits are read.
pub const READ: usize = 24;
/// What the model counts in the new order; the order before it counts the rest.
const SHARE: f64 = 0.5;
/// The most tokens of a question and a passage together. A longer question loses its end.
const MAX_TOKENS: usize = 512;
/// Pairs in one run of the model. They are sorted by length, so little of it is padding.
const BATCH: usize = 8;
/// One search reads at a time. Another one waits this long for its turn and then goes
/// without: a late answer in a better order is worse than one in time.
const PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 2000 });

pub struct Reranker {
    model: Mutex<Model>,
    turn: Arc<Semaphore>,
}

enum Model {
    Onnx(Box<Onnx>),
    /// Stands in for a model in tests: the score of a question and a passage.
    #[cfg(test)]
    Fixed(fn(&str, &str) -> Result<f32>),
}

struct Onnx {
    session: ort::session::Session,
    tokenizer: tokenizers::Tokenizer,
    types: bool,
    pad: i64,
}

impl Reranker {
    /// The model `KYB_RERANKER` names. None when it is not set, and when the model cannot be
    /// used: the search works without it, and the log says why. `hybrid`: whether this server
    /// searches by meaning at all.
    pub fn from_env(hybrid: bool) -> Option<Arc<Reranker>> {
        let dir = PathBuf::from(std::env::var_os("KYB_RERANKER").filter(|dir| !dir.is_empty())?);
        let loaded = match hybrid {
            true => Self::load(&dir),
            false => Err(anyhow!("it orders what words and meaning found, and this server searches by words alone")),
        };
        match loaded {
            Ok(model) => {
                eprintln!("kyb: the first {READ} hits are read by the reranker in {}", dir.display());
                Some(Arc::new(model))
            }
            Err(e) => {
                eprintln!("kyb: no reranker ({e:#})");
                None
            }
        }
    }

    fn load(dir: &Path) -> Result<Reranker> {
        let mut model = Model::Onnx(Box::new(Onnx::load(dir)?));
        // an embedding model has the same two files and would shuffle the hits without a word
        let question = "Which port does the relay listen on?";
        let texts = ["The relay listens on port 7001.", "Radishes are sown in spring."].map(String::from);
        let read = model.read(question, &texts).context("a trial question")?;
        ensure!(read[0] > read[1], "{} does not tell an answer from an unrelated text", dir.display());
        Ok(Self::of(model))
    }

    fn of(model: Model) -> Reranker {
        Reranker { model: Mutex::new(model), turn: Arc::new(Semaphore::new(1)) }
    }

    /// How well each text answers the question, on the scale of the model. None when the
    /// other searches left it no turn in time.
    async fn read(self: &Arc<Self>, question: &str, texts: Vec<String>) -> Result<Option<Vec<f32>>> {
        let Ok(turn) = tokio::time::timeout(PATIENCE, self.turn.clone().acquire_owned()).await else { return Ok(None) };
        let (this, question, turn) = (self.clone(), question.to_string(), turn?);
        let read = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            this.model.lock().unwrap_or_else(|broken| broken.into_inner()).read(&question, &texts)
        });
        read.await?.map(Some)
    }

    /// Puts the first of `scored` (best first) in the order this model gives them and leaves
    /// the rest behind them as they are. `text` gives what to read of a key. False when they
    /// were not read.
    pub async fn reorder(self: &Arc<Self>, question: &str, scored: &mut [(String, f64)], text: impl Fn(&str) -> String) -> bool {
        let texts = scored.iter().take(READ).map(|(key, _)| text(key)).collect();
        match self.read(question, texts).await {
            Ok(Some(read)) => {
                blend(scored, &read);
                true
            }
            Ok(None) => {
                eprintln!("kyb: the reranker was busy for {PATIENCE:?}, a search went without it");
                false
            }
            Err(e) => {
                eprintln!("kyb: the hits were not read by the reranker: {e:#}");
                false
            }
        }
    }
}

impl Model {
    fn read(&mut self, question: &str, texts: &[String]) -> Result<Vec<f32>> {
        match self {
            Model::Onnx(model) => model.read(question, texts),
            #[cfg(test)]
            Model::Fixed(score) => texts.iter().map(|text| score(question, text)).collect(),
        }
    }
}

impl Onnx {
    fn load(dir: &Path) -> Result<Onnx> {
        let half = std::thread::available_parallelism().map_or(4, |n| n.get() / 2);
        let session = embed::session(&dir.join("model.onnx"), embed::intra_threads(half.clamp(4, 8)))?;
        let path = dir.join("tokenizer.json");
        let mut tokenizer = tokenizers::Tokenizer::from_file(&path).map_err(|e| anyhow!("load {}: {e}", path.display()))?;
        let truncation = tokenizers::TruncationParams { max_length: MAX_TOKENS, ..Default::default() };
        tokenizer.with_truncation(Some(truncation)).map_err(|e| anyhow!("truncation: {e}"))?;
        tokenizer.with_padding(None);
        let types = session.inputs().iter().any(|input| input.name() == "token_type_ids");
        let pad = ["<pad>", "[PAD]"].iter().find_map(|token| tokenizer.token_to_id(token)).map_or(0, i64::from);
        Ok(Onnx { session, tokenizer, types, pad })
    }

    fn read(&mut self, question: &str, texts: &[String]) -> Result<Vec<f32>> {
        let encode = |text: &String| self.tokenizer.encode((question, text.as_str()), true).map_err(|e| anyhow!("encode: {e}"));
        let pairs = texts.iter().map(encode).collect::<Result<Vec<_>>>()?;
        let mut by_length: Vec<usize> = (0..pairs.len()).collect();
        by_length.sort_by_key(|&i| pairs[i].len());
        let mut out = vec![0.0; pairs.len()];
        for batch in by_length.chunks(BATCH) {
            let longest = batch.iter().map(|&i| pairs[i].len()).max().unwrap_or(1);
            let mut ids = ndarray::Array2::<i64>::from_elem((batch.len(), longest), self.pad);
            let mut mask = ndarray::Array2::<i64>::zeros((batch.len(), longest));
            let mut types = ndarray::Array2::<i64>::zeros((batch.len(), longest));
            for (row, &i) in batch.iter().enumerate() {
                for (col, (&id, &kind)) in pairs[i].get_ids().iter().zip(pairs[i].get_type_ids()).enumerate() {
                    (ids[[row, col]], mask[[row, col]], types[[row, col]]) = (id.into(), 1, kind.into());
                }
            }
            let tensor = |array| ort::value::TensorRef::from_array_view(array).map_err(|e| anyhow!("tensor: {e}"));
            let mut inputs = ort::inputs!["input_ids" => tensor(&ids)?, "attention_mask" => tensor(&mask)?];
            if self.types {
                inputs.push(("token_type_ids".into(), tensor(&types)?.into()));
            }
            let outputs = self.session.run(inputs).map_err(|e| anyhow!("onnx run: {e}"))?;
            let scores = outputs[0].try_extract_array::<f32>().map_err(|e| anyhow!("extract: {e}"))?;
            if scores.len() != batch.len() {
                bail!("this model gives {} numbers for {} pairs, a reranker gives one for each", scores.len(), batch.len());
            }
            batch.iter().zip(scores.iter()).for_each(|(&i, score)| out[i] = *score);
        }
        ensure!(out.iter().all(|score| score.is_finite()), "a score is no number");
        Ok(out)
    }
}

/// `read` are the scores of the first of `scored`. They count from 0 for the worst of them
/// to 1 for the best: every model has its own scale.
fn blend(scored: &mut [(String, f64)], read: &[f32]) {
    let low = read.iter().copied().fold(f32::INFINITY, f32::min);
    let range = read.iter().copied().fold(f32::NEG_INFINITY, f32::max) - low;
    let first = scored.len().min(read.len());
    for ((_, score), read) in scored.iter_mut().zip(read) {
        let read = if range > 0.0 { f64::from((read - low) / range) } else { 0.0 };
        *score = SHARE * read + (1.0 - SHARE) * *score;
    }
    scored[..first].sort_by(|a, b| b.1.total_cmp(&a.1));
}

#[cfg(test)]
#[path = "rerank_tests.rs"]
mod tests;
