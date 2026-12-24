/*
 * KYB (Know Your Business) — semantic search
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! Local ONNX embeddings for the English knowledge base and the multilingual journal.
//!
//! Lexical search cannot bridge synonyms: a colloquial name for a database
//! shares no token with the entry that documents it.
//! Reranking a lexical top-K with vectors is a common pattern;
//! here the vectors also *retrieve*, because a question with no lexical anchor at all
//! gives BM25 nothing to rank — an empty result set cannot be reordered into a
//! good one. fusion.rs joins the two lists into one order.
//!
//! Entirely optional: with no model on disk the service runs lexical-only.

use anyhow::{anyhow, Context, Result};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// BGE v1.5 retrieval instruction prefix for queries; passages take no prefix.
const QUERY_PREFIX: &str = "Represent this sentence for searching relevant passages: ";
const PASSAGE_PREFIX: &str = "";
/// Long bodies are truncated: the head of an entry carries its topic.
const MAX_TOKENS: usize = 512;
/// The usual name of the output with one vector per token.
const HIDDEN: &str = "last_hidden_state";
/// The similarity from which two short English statements count as the same decision or
/// lesson, for bge-base-en-v1.5. Every model spreads its cosines differently, so each has
/// its own. Measured on 20 decisions phrased two ways, 40 same and 760 unrelated pairs;
/// kept same / let in unrelated: BGE at 0.62 32/0, Granite at 0.81 30/0, Arctic at 0.35 34/1.
const SAME_TOPIC: f32 = 0.62;
/// The similarity an entry needs to count as an answer when it does not share the rare words
/// of the question. Measured in eval/search: at 0.48 BGE keeps 100 of 102 English answers and
/// leaves 1.4 instead of 5 rows under a question the base cannot answer; Granite at 0.75
/// keeps 357 of 364 over all languages.
const RELATED: f32 = 0.48;

/// What a pinned multilingual model needs that BGE does not. Fed with BGE's recipe such a
/// model still loads and answers, only worse, so its files are recognised by content; a
/// copy in any directory keeps the recipe. Any other model gets BGE's.
struct Recipe {
    /// How `model_files` starts for these weights.
    weights: &'static str,
    name: &'static str,
    query_prefix: &'static str,
    pad: u32,
    /// The export's name for the per-token vectors.
    output: &'static str,
    /// This model's `SAME_TOPIC`.
    same_topic: f32,
    /// This model's `RELATED`.
    related: Option<f32>,
    /// Two tokens that only the matching tokenizer has under these ids.
    tokens: [(&'static str, u32); 2],
}

const MULTILINGUAL: [Recipe; 2] = [
    // scripts/journal-model.sh
    Recipe {
        weights: "9b352b5580db59ca5e84f88da4507651258c4da9-",
        name: "granite-r2",
        query_prefix: "",
        pad: 179935,
        output: HIDDEN,
        same_topic: 0.81,
        related: Some(0.75),
        tokens: [("<|startoftext|>", 179934), ("<|endoftext|>", 179935)],
    },
    // scripts/multilingual-model.sh
    Recipe {
        weights: "41be257bc2009053fbed42387008001f7fff1e5d-",
        name: "arctic-m-v2",
        query_prefix: "query: ",
        pad: 1,
        output: "token_embeddings",
        same_topic: 0.35,
        related: None,
        tokens: [("<pad>", 1), ("<mask>", 250001)],
    },
];

impl Recipe {
    /// Part of the vectors' fingerprint. Journals have carried Granite's string since
    /// 0.10.3: changing it re-embeds every one of them.
    fn stamp(&self) -> String {
        let Recipe { name, query_prefix, pad, .. } = self;
        format!("{name}|all-scripts|q={query_prefix}|p=|max_tokens={MAX_TOKENS}|pool=cls|pad={pad}{PRECISE}")
    }
}

/// Ends the stamp of vectors that X64_PRECISION may have changed, so an x86 machine embeds
/// again once instead of comparing saturated vectors with exact ones.
const PRECISE: &str = if cfg!(target_arch = "x86_64") { "|x64-precise" } else { "" };

/// The pinned BGE (scripts/server-model.sh). With and without X64_PRECISION its vectors
/// have cosine 1.0000 on Haswell, Skylake and Zen 4, so its stamp does not move.
const BGE_WEIGHTS: &str = "3cb03a0acd8974f545cdd2e4918bb43f87e9fe32-";

/// On x86 without VNNI, ONNX Runtime multiplies 8-bit weights in 16-bit sums that saturate.
/// Granite's weights use the whole range, and every pair of its vectors came out about 0.99
/// alike. This takes the slower exact path there; other CPUs ignore it.
const X64_PRECISION: (&str, &str) = ("session.x64quantprecision", "1");

/// ONNX Runtime threads for one embedding run: KYB_EMBED_THREADS (1 to 64), else `default`.
pub fn intra_threads(default: usize) -> usize {
    std::env::var("KYB_EMBED_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| (1..=64).contains(n))
        .unwrap_or(default)
}

pub struct Embedder {
    session: ort::session::Session,
    tokenizer: tokenizers::Tokenizer,
    /// Set for a pinned multilingual model; None means BGE's recipe.
    recipe: Option<&'static Recipe>,
    /// BERT/XLM-R exports take a third input; others do not. Detected at load
    /// time rather than assumed, so swapping the model does not break this.
    needs_token_types: bool,
}

/// An ONNX model with `threads` threads per run.
pub(crate) fn session(model: &Path, threads: usize) -> Result<ort::session::Session> {
    ort::session::Session::builder()
        .map_err(|e| anyhow!("ort builder: {e}"))?
        .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
        .map_err(|e| anyhow!("ort opt level: {e}"))?
        .with_intra_threads(threads)
        .map_err(|e| anyhow!("ort threads: {e}"))?
        .with_config_entry(X64_PRECISION.0, X64_PRECISION.1)
        .map_err(|e| anyhow!("ort precision: {e}"))?
        .commit_from_file(model)
        .map_err(|e| anyhow!("load {}: {e}", model.display()))
}

impl Embedder {
    /// With `threads` ONNX Runtime threads per run.
    fn load_with(dir: &Path, threads: usize) -> Result<Embedder> {
        let model = dir.join("model.onnx");
        let tok = dir.join("tokenizer.json");
        if !model.exists() || !tok.exists() {
            return Err(anyhow!("no model.onnx/tokenizer.json in {}", dir.display()));
        }
        let session = session(&model, threads)?;
        let mut tokenizer = tokenizers::Tokenizer::from_file(&tok)
            .map_err(|e| anyhow!("load {}: {e}", tok.display()))?;
        let truncation = tokenizers::TruncationParams {
            max_length: MAX_TOKENS,
            ..Default::default()
        };
        tokenizer
            .with_truncation(Some(truncation))
            .map_err(|e| anyhow!("truncation: {e}"))?;
        let needs_token_types = session.inputs().iter().any(|i| i.name() == "token_type_ids");
        Ok(Embedder {
            session,
            tokenizer,
            needs_token_types,
            recipe: None,
        })
    }

    /// The server's embedder and the fingerprint of its vectors: 4 threads, so a long-running
    /// server leaves the machine room. `KYB_MODEL` selects the model.
    pub fn load_server(dir: &Path) -> Result<(Embedder, String)> {
        Self::identified(dir, intra_threads(4), "")
    }

    /// The journal's embedder. Other models see English text only there, and the stamp says so.
    #[cfg(unix)]
    pub(crate) fn load_journal(dir: &Path, threads: usize) -> Result<(Self, String)> {
        Self::identified(dir, threads, "journal-english|")
    }

    fn identified(dir: &Path, threads: usize, scope: &str) -> Result<(Self, String)> {
        let weights = model_files(dir)?;
        let mut model = Self::load_with(dir, threads)?;
        model.recipe = MULTILINGUAL.iter().find(|r| weights.starts_with(r.weights));
        let Some(recipe) = model.recipe else {
            let cpu = if weights.starts_with(BGE_WEIGHTS) { "" } else { PRECISE };
            let stamp = fingerprint_of(&weights, &format!("{scope}{}{cpu}", embedding_recipe()));
            return Ok((model, stamp));
        };
        for (token, id) in recipe.tokens {
            anyhow::ensure!(
                model.tokenizer.token_to_id(token) == Some(id),
                "{} needs its matching tokenizer",
                recipe.name
            );
        }
        Ok((model, fingerprint_of(&weights, &recipe.stamp())))
    }

    #[cfg(unix)]
    pub(crate) fn multilingual(&self) -> bool {
        self.recipe.is_some()
    }

    pub fn embed_query(&mut self, text: &str) -> Result<Vec<f32>> {
        let prefix = self.recipe.map_or(QUERY_PREFIX, |r| r.query_prefix);
        let mut v = self.embed(&[format!("{prefix}{text}")])?;
        Ok(v.pop().unwrap_or_default())
    }

    pub fn embed_passages(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let prefixed: Vec<String> =
            texts.iter().map(|t| format!("{PASSAGE_PREFIX}{t}")).collect();
        self.embed(&prefixed)
    }

    /// CLS-pooled, L2-normalized vectors, so cosine is a plain dot product.
    fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(vec![]);
        }
        let encodings: Vec<tokenizers::Encoding> = texts
            .iter()
            .map(|t| self.tokenizer.encode(t.as_str(), true).map_err(|e| anyhow!("encode: {e}")))
            .collect::<Result<_>>()?;
        let batch = encodings.len();
        let maxlen = encodings.iter().map(|e| e.get_ids().len()).max().unwrap_or(1);
        let pad = self.recipe.map_or(0, |r| i64::from(r.pad));
        let mut ids = ndarray::Array2::<i64>::from_elem((batch, maxlen), pad);
        let mut mask = ndarray::Array2::<i64>::zeros((batch, maxlen));
        for (row, enc) in encodings.iter().enumerate() {
            for (col, (&id, &m)) in enc.get_ids().iter().zip(enc.get_attention_mask()).enumerate() {
                ids[[row, col]] = id as i64;
                mask[[row, col]] = m as i64;
            }
        }
        let ids_t = ort::value::TensorRef::from_array_view(&ids)
            .map_err(|e| anyhow!("ids tensor: {e}"))?;
        let mask_t = ort::value::TensorRef::from_array_view(&mask)
            .map_err(|e| anyhow!("mask tensor: {e}"))?;
        let types = ndarray::Array2::<i64>::zeros((batch, maxlen));
        let outputs = if self.needs_token_types {
            let types_t = ort::value::TensorRef::from_array_view(&types)
                .map_err(|e| anyhow!("types tensor: {e}"))?;
            self.session
                .run(ort::inputs![
                    "input_ids" => ids_t,
                    "attention_mask" => mask_t,
                    "token_type_ids" => types_t
                ])
                .map_err(|e| anyhow!("onnx run: {e}"))?
        } else {
            self.session
                .run(ort::inputs!["input_ids" => ids_t, "attention_mask" => mask_t])
                .map_err(|e| anyhow!("onnx run: {e}"))?
        };
        let name = self.recipe.map_or(HIDDEN, |r| r.output);
        let hidden = outputs
            .get(name)
            .ok_or_else(|| anyhow!("the model has no output named {name}"))?
            .try_extract_array::<f32>()
            .map_err(|e| anyhow!("extract {name}: {e}"))?;
        let hidden = hidden.into_dimensionality::<ndarray::Ix3>().context("expected 3d output")?;
        let dim = hidden.shape()[2];

        let mut out = Vec::with_capacity(batch);
        for row in 0..batch {
            let mut acc = vec![0f32; dim];
            if !encodings[row].get_attention_mask().is_empty() {
                for d in 0..dim {
                    acc[d] = hidden[[row, 0, d]];
                }
            }
            let norm = acc.iter().map(|v| v * v).sum::<f32>().sqrt();
            if norm > 0.0 {
                for v in acc.iter_mut() {
                    *v /= norm;
                }
            }
            out.push(acc);
        }
        Ok(out)
    }
}

/// Both vectors are L2-normalized, so this is their dot product.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Everything that decides what a vector comes out as, other than the text
/// itself.
///
/// Weights are the obvious half: vectors from different models are not
/// comparable, a cosine between them is a number with no meaning, and a cache
/// that never invalidates would never throw the old ones out. The index would
/// quietly become a mixture, search would keep returning results, and nothing
/// would fail.
///
/// The recipe is the half that is easy to miss. The cache is keyed by the text
/// of an entry, but the model is not handed that text - it is handed the text
/// with a prefix on the front, truncated to a token budget. Change either and
/// the same key now stands for a different input, with the same weights and the
/// same fingerprint. That is the identical failure one level down, and the only
/// way to see it would be search quietly getting worse.
///
/// QUERY_PREFIX belongs here too even though no passage vector is built with it:
/// a query embedded under a different instruction is not comparable with the
/// passages it is scored against.
fn embedding_recipe() -> String {
    format!("q={QUERY_PREFIX}|p={PASSAGE_PREFIX}|max_tokens={MAX_TOKENS}|pool=cls")
}

fn fingerprint_of(weights: &str, recipe: &str) -> String {
    format!("{weights}|{recipe}")
}

fn model_files(dir: &Path) -> Result<String> {
    let mut parts = vec![];
    for name in ["model.onnx", "tokenizer.json"] {
        let bytes = std::fs::read(dir.join(name))?;
        let oid = git2::Oid::hash_object(git2::ObjectType::Blob, &bytes)
            .map_err(|e| anyhow!("fingerprint {name}: {e}"))?;
        parts.push(oid.to_string());
    }
    Ok(parts.join("-"))
}

/// Content-addressed vector cache on disk.
///
/// Keyed by the hash of the embedded TEXT rather than by an entry key or a
/// commit sha, which makes it correct for free in three ways: a version's text
/// never changes, so an entry can never go stale; two versions with identical
/// text share one vector; and nothing has to be invalidated when an entry is
/// renamed, archived or rewritten.
///
/// It lives in the index directory because it is the same kind of thing as the
/// Tantivy index - derived, disposable, rebuildable from the canon. Deleting it
/// costs exactly one cold rebuild.
pub struct VectorCache {
    path: PathBuf,
    fingerprint: String,
    dim: usize,
    map: HashMap<[u8; 20], Vec<f32>>,
    /// Inserted since the last flush.
    unsaved: Vec<[u8; 20]>,
    /// The file on disk is whole and ours, so new records can be appended to it.
    appendable: bool,
}

const CACHE_MAGIC: &[u8; 8] = b"KYBVEC01";

pub fn text_hash(text: &str) -> [u8; 20] {
    let oid = git2::Oid::hash_object(git2::ObjectType::Blob, text.as_bytes())
        .expect("hashing a string cannot fail");
    let mut out = [0u8; 20];
    out.copy_from_slice(oid.as_bytes());
    out
}

impl VectorCache {
    /// Never fails: an unreadable, truncated or foreign cache is simply an empty
    /// one. A corrupt cache must cost a rebuild, never a start-up failure.
    pub fn open(path: PathBuf, fingerprint: String) -> VectorCache {
        let mut cache =
            VectorCache { path, fingerprint, dim: 0, map: HashMap::new(), unsaved: vec![], appendable: false };
        match cache.read() {
            Ok(n) if n > 0 => eprintln!("kyb: vector cache: {n} entries reused"),
            Ok(_) => {}
            Err(e) => eprintln!("kyb: vector cache ignored ({e}); embeddings will be recomputed"),
        }
        cache
    }

    fn read(&mut self) -> Result<usize> {
        let Ok(bytes) = std::fs::read(&self.path) else { return Ok(0) };
        let mut cur = 0usize;
        let take = |cur: &mut usize, n: usize| -> Result<&[u8]> {
            let end = cur.checked_add(n).ok_or_else(|| anyhow!("truncated"))?;
            if end > bytes.len() {
                return Err(anyhow!("truncated"));
            }
            let out = &bytes[*cur..end];
            *cur = end;
            Ok(out)
        };
        if take(&mut cur, 8)? != CACHE_MAGIC {
            return Err(anyhow!("not a kyb vector cache"));
        }
        let fp_len = u32::from_le_bytes(take(&mut cur, 4)?.try_into()?) as usize;
        let fp = std::str::from_utf8(take(&mut cur, fp_len)?)?.to_string();
        if fp != self.fingerprint {
            return Err(anyhow!("built by a different embedding model"));
        }
        let dim = u32::from_le_bytes(take(&mut cur, 4)?.try_into()?) as usize;
        if dim == 0 || dim > 8192 {
            return Err(anyhow!("implausible dimension {dim}"));
        }
        self.dim = dim;
        // A half-written tail is expected: upserts append, and a crash can land
        // mid-record. Keep what parsed and drop the rest.
        self.appendable = true;
        while cur < bytes.len() {
            let Ok(record) = take(&mut cur, 20 + dim * 4) else {
                self.appendable = false;
                break;
            };
            let (key, raw) = record.split_at(20);
            let mut hash = [0u8; 20];
            hash.copy_from_slice(key);
            let v = raw
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                .collect();
            self.map.insert(hash, v);
        }
        Ok(self.map.len())
    }

    pub fn get(&self, hash: &[u8; 20]) -> Option<Vec<f32>> {
        self.map.get(hash).cloned()
    }

    pub fn insert(&mut self, hash: [u8; 20], vector: Vec<f32>) {
        if self.dim == 0 {
            self.dim = vector.len();
        }
        if vector.len() != self.dim {
            return; // a model that changed under us; the fingerprint will catch it next start
        }
        if self.map.insert(hash, vector).is_none() {
            self.unsaved.push(hash);
        }
    }

    /// Drops the vectors of texts that are gone once they outnumber the live ones: every
    /// edit of a long entry leaves some behind.
    fn keep(&mut self, live: &HashSet<[u8; 20]>) {
        if self.map.len() > 2 * live.len() {
            self.map.retain(|hash, _| live.contains(hash));
            self.appendable = false;
            self.flush();
        }
    }

    fn records<'a>(&self, hashes: impl Iterator<Item = &'a [u8; 20]>) -> Vec<u8> {
        let mut out = vec![];
        for hash in hashes {
            out.extend_from_slice(hash);
            for f in &self.map[hash] {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        out
    }

    /// Appends the new records to a file known to be whole, and writes a new file in
    /// every other case. With several vectors per entry the file is tens of megabytes,
    /// too much to rewrite on each write to the base.
    pub fn flush(&mut self) {
        if self.map.is_empty() || (self.unsaved.is_empty() && self.appendable) {
            return;
        }
        let written = if self.appendable {
            let new = self.records(self.unsaved.iter());
            std::fs::OpenOptions::new().append(true).open(&self.path).and_then(|mut f| f.write_all(&new))
        } else {
            let mut out = CACHE_MAGIC.to_vec();
            out.extend_from_slice(&(self.fingerprint.len() as u32).to_le_bytes());
            out.extend_from_slice(self.fingerprint.as_bytes());
            out.extend_from_slice(&(self.dim as u32).to_le_bytes());
            out.extend(self.records(self.map.keys()));
            let tmp = self.path.with_extension("tmp");
            std::fs::write(&tmp, &out).and_then(|_| std::fs::rename(&tmp, &self.path))
        };
        // after a failure the file may end in half a record: the next flush replaces it
        self.appendable = written.is_ok();
        match written {
            Ok(()) => self.unsaved.clear(),
            Err(e) => eprintln!("kyb: vector cache not written ({e}); it will be tried again"),
        }
    }
}

/// The embedder plus a vector for every current entry.
///
/// HEAD-ONLY, and deliberately so for now: a key has vectors only for the version
/// in the working tree. Every consequence of that choice is downstream of this
/// struct - `search` returns keys rather than versions, the hybrid path
/// materialises a key's live document, and `/search` refuses to answer
/// `history`, `as_of` and `changed_between` semantically because no head vector
/// can stand for a past version.
///
/// Extending this to (key, sha) is the change that removes all of those
/// restrictions at once. It is not a local edit: the ticket/generation guard
/// below is keyed by key and exists to reject a stale vector landing after a
/// newer write, so versioning it needs care rather than a rename. The rebuild
/// cost also moves from one pass over the head entries to one over every
/// version in history.
///
/// Reranking alone cannot answer a question whose words appear nowhere in the
/// base — BM25 returns no candidates and there is nothing to reorder. So every
/// head entry is embedded and searched directly. The corpus is small (hundreds
/// of entries at most), so a brute-force scan is both simplest and fastest;
/// vectors live in memory and are rebuilt from the canon like everything else.
pub struct Semantic {
    embedder: tokio::sync::Mutex<Embedder>,
    vectors: tokio::sync::RwLock<VectorState>,
    cache: tokio::sync::Mutex<VectorCache>,
    pending: AtomicUsize,
    /// The similarity from which two short English statements are about the same thing.
    pub same_topic: f32,
    /// Below it an entry is near the question only because something has to be nearest.
    /// None: not measured for this model, so nothing is called weak.
    pub related: Option<f32>,
    /// Whether it knows other languages than English.
    pub multilingual: bool,
}

#[derive(Clone, Debug)]
pub struct UpdateTicket {
    key: String,
    generation: u64,
}

pub struct RebuildJob {
    /// Which rebuild this is; a newer one covers every entry, so an older one stops.
    number: u64,
    /// Entries whose vectors all came from the cache.
    ready: usize,
    missing: Vec<(UpdateTicket, Vec<String>)>,
}

#[derive(Default)]
struct VectorState {
    next_generation: u64,
    rebuilds: u64,
    expected: HashMap<String, u64>,
    /// Per key one vector for each piece of the entry (src/passages.rs), the head first.
    vectors: Vec<(String, Vec<Vec<f32>>)>,
}

impl VectorState {
    fn next_ticket(&mut self, key: &str) -> UpdateTicket {
        self.next_generation = self.next_generation.checked_add(1).expect("semantic update generation exhausted");
        let generation = self.next_generation;
        self.expected.insert(key.to_string(), generation);
        self.vectors.retain(|(stored, _)| stored != key);
        UpdateTicket { key: key.to_string(), generation }
    }

    fn install(&mut self, ticket: &UpdateTicket, vector: Vec<Vec<f32>>) -> bool {
        if self.expected.get(&ticket.key) != Some(&ticket.generation) {
            return false;
        }
        match self.vectors.iter_mut().find(|(key, _)| key == &ticket.key) {
            Some(slot) => slot.1 = vector,
            None => self.vectors.push((ticket.key.clone(), vector)),
        }
        true
    }

    fn reset(&mut self, keys: impl IntoIterator<Item = String>) -> Vec<UpdateTicket> {
        self.expected.clear();
        self.vectors.clear();
        keys.into_iter().map(|key| self.next_ticket(&key)).collect()
    }
}

impl Semantic {
    /// `cache_path` belongs in the index directory: it is derived, disposable
    /// data of exactly the same kind as the Tantivy index.
    pub fn load(dir: &Path, cache_path: PathBuf) -> Result<Semantic> {
        let (embedder, fingerprint) = Embedder::load_server(dir)?;
        Ok(Semantic {
            same_topic: embedder.recipe.map_or(SAME_TOPIC, |r| r.same_topic),
            related: embedder.recipe.map_or(Some(RELATED), |r| r.related),
            multilingual: embedder.recipe.is_some(),
            pending: AtomicUsize::new(0),
            embedder: tokio::sync::Mutex::new(embedder),
            vectors: tokio::sync::RwLock::new(VectorState::default()),
            cache: tokio::sync::Mutex::new(VectorCache::open(cache_path, fingerprint)),
        })
    }

    /// Reserve the next committed version of a key before releasing the
    /// service's writer lock. Until its embedding lands, no older vector is
    /// exposed for that key.
    pub async fn begin_upsert(&self, key: &str) -> UpdateTicket {
        self.vectors.write().await.next_ticket(key)
    }

    /// Invalidate a key before releasing the service's writer lock. Any
    /// embedding already in flight can then finish only as a no-op.
    pub async fn invalidate(&self, key: &str) {
        self.vectors.write().await.next_ticket(key);
    }

    /// Snapshot a complete rebuild while the service's writer lock is held.
    /// A concurrent write gets a newer ticket and wins even when the older
    /// rebuild finishes last.
    ///
    /// Whatever the cache holds is installed here, at no cost: the text of a version
    /// never changes, so a vector for that exact text is still the right one. An
    /// entry with only some of its pieces cached serves those until the rest is computed.
    pub async fn begin_rebuild(&self, docs: Vec<(String, Vec<String>)>) -> RebuildJob {
        let keys = docs.iter().map(|(key, _)| key.clone());
        let live = docs.iter().flat_map(|(_, pieces)| pieces).map(|p| text_hash(p)).collect();
        let mut cache = self.cache.lock().await;
        let mut state = self.vectors.write().await;
        let tickets = state.reset(keys);
        state.rebuilds += 1;
        let mut job = RebuildJob { number: state.rebuilds, ready: 0, missing: vec![] };
        for (ticket, (_, pieces)) in tickets.into_iter().zip(docs) {
            let cached: Vec<Vec<f32>> = pieces.iter().map_while(|p| cache.get(&text_hash(p))).collect();
            let complete = cached.len() == pieces.len();
            if !cached.is_empty() {
                state.install(&ticket, cached);
            }
            if complete {
                job.ready += 1;
            } else {
                job.missing.push((ticket, pieces));
            }
        }
        drop(state);
        cache.keep(&live);
        self.pending.store(job.missing.len(), Ordering::Relaxed);
        job
    }

    /// Computes what the cache did not hold. No lock is kept between batches, so
    /// searches and writes go on meanwhile, and the vectors are saved as they come:
    /// a restart half way continues instead of starting over.
    pub async fn finish_rebuild(&self, job: RebuildJob) -> Result<usize> {
        let mut done = job.ready;
        for (i, (ticket, pieces)) in job.missing.iter().enumerate() {
            let vectors = match self.embed_pieces(pieces).await {
                Ok(v) => v,
                Err(e) => {
                    self.cache.lock().await.flush();
                    return Err(e);
                }
            };
            {
                let mut state = self.vectors.write().await;
                if state.rebuilds != job.number {
                    break;
                }
                done += state.install(ticket, vectors) as usize;
                self.pending.store(job.missing.len() - i - 1, Ordering::Relaxed);
            }
            if i % 64 == 63 {
                self.cache.lock().await.flush();
            }
        }
        self.cache.lock().await.flush();
        eprintln!("kyb: embeddings: {} entries from cache, {} computed", job.ready, done - job.ready);
        Ok(done)
    }

    pub async fn finish_upsert(&self, ticket: UpdateTicket, pieces: &[String]) -> Result<bool> {
        let vectors = self.embed_pieces(pieces).await?;
        self.cache.lock().await.flush();
        Ok(self.vectors.write().await.install(&ticket, vectors))
    }

    /// How many entries still wait for vectors after a start or a reindex.
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }

    /// The vectors of an entry's pieces, from the cache where it has them. One piece at a
    /// time: a search waits only for the one in flight, and an int8 model scales a whole
    /// batch together, so a vector computed beside others comes out slightly off.
    async fn embed_pieces(&self, pieces: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let hash = text_hash(piece);
            let cached = self.cache.lock().await.get(&hash);
            out.push(match cached {
                Some(v) => v,
                None => {
                    let v = self.embed_passage(piece).await?;
                    self.cache.lock().await.insert(hash, v.clone());
                    // inference holds its thread; with one core the server answers in between
                    tokio::task::yield_now().await;
                    v
                }
            });
        }
        Ok(out)
    }

    /// Keys most similar to the query, best first. An entry is as similar as its closest piece.
    #[cfg(test)]
    pub async fn search(&self, query: &str, top: usize) -> Result<Vec<(String, f32)>> {
        Ok(self.nearest(&self.embed_query(query).await?, top, usize::MAX).await)
    }

    /// The same by the head of each entry alone: is the entry as a whole about this?
    /// `same_topic` is a bar for this similarity; some paragraph of a long entry
    /// clears it far more easily.
    pub async fn search_heads(&self, query: &str, top: usize) -> Result<Vec<(String, f32)>> {
        Ok(self.nearest(&self.embed_query(query).await?, top, 1).await)
    }

    /// How similar each of `keys` is to the question. None for one without a vector.
    pub async fn similarity(&self, question: &[f32], keys: &[&str]) -> Vec<Option<f32>> {
        let wanted: HashSet<&str> = keys.iter().copied().collect();
        let state = self.vectors.read().await;
        let found = state.vectors.iter().filter(|(key, _)| wanted.contains(key.as_str()));
        let near: HashMap<&str, f32> = found.map(|(key, pieces)| (key.as_str(), closest(question, pieces))).collect();
        keys.iter().map(|key| near.get(key).copied()).collect()
    }

    /// Which piece of each of `keys` is the closest to the question, by its number.
    pub async fn closest_pieces(&self, question: &[f32], keys: &HashSet<&str>) -> HashMap<String, usize> {
        let state = self.vectors.read().await;
        let closest = |v: &[Vec<f32>]| {
            let by_similarity = v.iter().map(|p| cosine(question, p)).enumerate();
            by_similarity.reduce(|best, next| if next.1 > best.1 { next } else { best }).map(|(place, _)| place)
        };
        let wanted = state.vectors.iter().filter(|(key, _)| keys.contains(key.as_str()));
        wanted.filter_map(|(key, v)| Some((key.clone(), closest(v)?))).collect()
    }

    /// Keys most similar to the question, best first, by the first `pieces` of each entry.
    pub async fn nearest(&self, question: &[f32], top: usize, pieces: usize) -> Vec<(String, f32)> {
        let state = self.vectors.read().await;
        let similarity = |v: &[Vec<f32>]| closest(question, &v[..v.len().min(pieces)]);
        let mut scored: Vec<(String, f32)> =
            state.vectors.iter().map(|(k, v)| (k.clone(), similarity(v))).collect();
        // the map has no order of its own: equal entries must not trade places between calls
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.truncate(top);
        scored
    }

    /// The vector of a question, also for a caller that keeps its own small set of vectors
    /// (the decision records of confident.rs).
    pub async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.embedder.lock().await.embed_query(text)
    }

    /// How close each of `texts` is to the question. They are read in one go, which costs an
    /// int8 model a little precision: enough to put them in order, not to be kept.
    pub async fn closeness(&self, question: &[f32], texts: &[String]) -> Result<Vec<f32>> {
        let vectors = self.embedder.lock().await.embed_passages(texts)?;
        Ok(vectors.iter().map(|v| cosine(question, v)).collect())
    }

    /// One passage vector: what a stored text is embedded as.
    pub async fn embed_passage(&self, text: &str) -> Result<Vec<f32>> {
        let mut v = self.embedder.lock().await.embed_passages(&[text.to_string()])?;
        Ok(v.pop().unwrap_or_default())
    }
}

/// The similarity of an entry is that of its closest piece.
fn closest(question: &[f32], pieces: &[Vec<f32>]) -> f32 {
    pieces.iter().map(|piece| cosine(question, piece)).fold(f32::MIN, f32::max)
}

/// The rank constant of reciprocal rank fusion. Chosen on the committed evaluation in eval/search
/// (scripts/eval-search.sh): with bge-base-en-v1.5, k=5 and w=0.8 score 61/85 top-1 and 81/85
/// recall@5 while keeping an agreed-on hit ahead of a single-list hit.
pub const RRF_K: f64 = 5.0;
/// How much the vector list counts against the lexical one in the fusion. On
/// the same evaluation 0.8 beat 0.4 to 0.7 at every k from 10 up.
pub const SEMANTIC_WEIGHT: f64 = 0.8;

/// Reciprocal rank fusion across two candidate lists that need not agree on
/// membership: a key present in only one list still scores from that list.
/// This is what lets a semantic-only hit enter results that lexical search
/// missed entirely. With the constants above a hit found by words alone scores less
/// than the first eighteen by meaning, so a page of ten cannot show it: that is why
/// fusion.rs replaces this. It stays as the way back, see features.rs.
pub fn fuse_lists(
    lexical: &[String],
    semantic: &[(String, f32)],
    semantic_weight: f64,
    k: f64,
) -> Vec<String> {
    let mut scores: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
    for (i, key) in lexical.iter().enumerate() {
        *scores.entry(key.as_str()).or_default() += (1.0 - semantic_weight) / (k + (i + 1) as f64);
    }
    for (i, (key, _)) in semantic.iter().enumerate() {
        *scores.entry(key.as_str()).or_default() += semantic_weight / (k + (i + 1) as f64);
    }
    let mut keys: Vec<(&str, f64)> = scores.into_iter().collect();
    keys.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    keys.into_iter().map(|(k, _)| k.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn fusion_admits_semantic_only_candidates() {
        // "c" was never found lexically; semantics rank it first
        let semantic = [("c".into(), 0.9), ("a".into(), 0.4)];
        let order = fuse_lists(&keys(&["a", "b"]), &semantic, SEMANTIC_WEIGHT, RRF_K);
        assert!(order.contains(&"c".to_string()), "semantic-only hit must enter results");
        assert_eq!(order[0], "a", "agreed-on hit outranks a single-list hit");
        assert!(order.iter().position(|k| k == "c") < order.iter().position(|k| k == "b"));
    }

    #[test]
    fn fusion_keeps_lexical_only_hits() {
        // an exact lexical match the model does not rate must survive
        let semantic = [("other".into(), 0.8)];
        let order = fuse_lists(&keys(&["exact"]), &semantic, SEMANTIC_WEIGHT, RRF_K);
        assert!(order.contains(&"exact".to_string()));
    }

    #[test]
    fn fusion_without_semantics_preserves_lexical_order() {
        let order = fuse_lists(&keys(&["a", "b", "c"]), &[], SEMANTIC_WEIGHT, RRF_K);
        assert_eq!(order, keys(&["a", "b", "c"]));
    }

    /// A recorded vector for a fixed string, compared on every run.
    ///
    /// The fingerprint names the inputs that happen to be CONSTANTS - prefixes,
    /// the token budget. It cannot name what is code: mean pooling instead of
    /// CLS, the L2 normalisation, the quantisation the weights were exported
    /// with, the ORT build underneath. Change any of those and the fingerprint
    /// is unmoved while the geometry is different, and the cache goes on serving
    /// yesterday's vectors against today's queries. That is the same failure
    /// this file has now met on three separate floors, so this closes the
    /// stairwell rather than one more landing: it cannot be bypassed by adding
    /// an unnamed step, because it checks the output instead of the recipe.
    ///
    /// It fails on a legitimate model upgrade too. That is the point - the
    /// fingerprint then gets updated deliberately, instead of the mismatch being
    /// discovered later as search quietly getting worse.
    ///
    /// TWO assertions, not one. Cosine catches weights, prefix, truncation,
    /// pooling and quantisation - but cosine is scale-invariant, so it is blind
    /// to exactly one of the things worth catching: dropping the normalisation.
    /// The norm is therefore checked separately.
    ///
    /// Regenerate deliberately, never casually:
    ///     KYB_GOLDEN_REGEN=1 mitts test golden_vector --nocapture
    #[test]
    fn golden_vector_is_stable() {
        // Deliberately longer than MAX_TOKENS. A short string would embed
        // identically at any token budget, so the budget - one of the three
        // things the recipe claims to cover - would not be checked at all.
        let golden_text = {
            let mut t = String::from(
                "the checkout service moved from port 8080 to 9090 during the migration. ",
            );
            for i in 0..700 {
                t.push_str(&format!("clause {i} about hosts queues retention and latency. "));
            }
            t
        };
        let golden_text = golden_text.as_str();
        let dir = std::path::PathBuf::from(
            std::env::var("KYB_MODEL").unwrap_or_else(|_| "./model".into()),
        );
        if !dir.join("model.onnx").exists() {
            eprintln!("golden_vector_is_stable: no model at {}, skipped", dir.display());
            return;
        }
        let (mut embedder, _) = Embedder::load_server(&dir).expect("model present but unloadable");
        let got = embedder
            .embed_passages(&[golden_text.to_string()])
            .expect("embedding failed")
            .pop()
            .expect("no vector");

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden-vector.json");
        if std::env::var("KYB_GOLDEN_REGEN").is_ok() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let body = serde_json::json!({
                "text_len": golden_text.len(),
                "recipe": embedding_recipe(),
                "dim": got.len(),
                "vector": got,
            });
            std::fs::write(&path, serde_json::to_string_pretty(&body).unwrap()).unwrap();
            eprintln!("golden vector written to {} ({} dims)", path.display(), got.len());
            return;
        }

        let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("no golden vector at {} ({e}); regenerate with KYB_GOLDEN_REGEN=1", path.display())
        });
        let want: serde_json::Value = serde_json::from_str(&raw).expect("golden vector is not JSON");
        // The recipe is already in the file; reading it turns detection into
        // diagnosis. A recipe mismatch is checked FIRST and names the component
        // that moved, because "the geometry differs" sends someone looking at
        // weights when the answer is a constant three lines away. And when the
        // recipe matches while the vector does not, that itself is the useful
        // half of the bisection: the change is in code, not in a constant.
        let recorded_recipe = want["recipe"].as_str().unwrap_or("<absent>");
        let current_recipe = embedding_recipe();
        if recorded_recipe != current_recipe {
            let moved: Vec<String> = current_recipe
                .split('|')
                .zip(recorded_recipe.split('|'))
                .filter(|(now, before)| now != before)
                .map(|(now, before)| format!("{before} -> {now}"))
                .collect();
            panic!(
                "the embedding recipe changed: {}.\n\
                 Every vector in every cache was built under the old one and is not \
                 comparable with what this build produces.\n\
                 If deliberate: regenerate with KYB_GOLDEN_REGEN=1.",
                if moved.is_empty() {
                    format!("{recorded_recipe} -> {current_recipe}")
                } else {
                    moved.join(", ")
                }
            );
        }

        let expected: Vec<f32> = want["vector"]
            .as_array()
            .expect("golden vector has no `vector`")
            .iter()
            .map(|v| v.as_f64().expect("not a number") as f32)
            .collect();

        assert_eq!(
            got.len(),
            expected.len(),
            "embedding dimension changed: {} -> {}. A different model, and every cached \
             vector is now incomparable.",
            expected.len(),
            got.len()
        );

        // Scale-invariant: catches weights, pooling and quantisation. Prefix and
        // token budget are caught exactly, above, by comparing the recipe string.
        //
        // THE THRESHOLD IS MEASURED, NOT CHOSEN. int8 kernels differ between CPU
        // architectures, so the same code over the same model file does not produce
        // the same floats everywhere. Measured with a vector recorded on
        // aarch64-apple-darwin:
        //
        //     e5-small (6 layers)      x86_64-linux noise: cosine 0.999563 (4.4e-4 off)
        //     bge-base-en-v1.5 (12 L)  x86_64-linux noise: cosine 0.995966 (4.0e-3 off)
        //     signal (wrong pooling)                       cosine ~0.89    (1.1e-1 off)
        //
        // 0.99 leaves 2.5x headroom over the observed 12-layer cross-arch int8
        // spread and still catches a pooling or weight change by >10x.
        let sim = cosine(&got, &expected);
        assert!(
            sim > 0.99,
            "the embedding pipeline changed: cosine with the recorded vector is {sim:.6}.\n\
             The recipe is UNCHANGED ({current_recipe}), so this is not a prefix or a token \
             budget - it is code or weights: pooling, quantisation, the model file, or the \
             ONNX runtime under it. The threshold already tolerates the spread between CPU \
             architectures, so this is a real change and not a different machine.\n\
             If that was deliberate, regenerate with KYB_GOLDEN_REGEN=1 and understand that \
             every cached vector built under the old pipeline is now incomparable."
        );

        // NOT scale-invariant, and therefore the only check that sees this one:
        // vectors are L2-normalised before they are stored, and cosine cannot
        // tell whether that step still happens.
        let norm = got.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!(
            (norm - 1.0).abs() < 1e-4,
            "vectors are supposed to be L2-normalised before storage, got norm {norm:.6}. \
             Cosine similarity would never have noticed this."
        );
    }

    /// The cache is keyed by an entry's text, but the model is handed that text
    /// with a prefix and a token budget applied. Those are part of what produced
    /// the vector, so they are part of what identifies it.
    #[test]
    fn the_fingerprint_covers_the_recipe_not_only_the_weights() {
        let weights = "same-weights";
        let base = fingerprint_of(weights, &embedding_recipe());

        for changed in [
            "q=query: |p=passage: |max_tokens=1024",      // a different token budget
            "q=query: |p=represent: |max_tokens=512",     // a different passage prefix
            "q=search: |p=passage: |max_tokens=512",      // a different query prefix
        ] {
            assert_ne!(
                base,
                fingerprint_of(weights, changed),
                "changing the embedding recipe must invalidate the cache: {changed}"
            );
        }

        // and the recipe actually names the three inputs it claims to cover
        let recipe = embedding_recipe();
        assert!(recipe.contains(QUERY_PREFIX), "{recipe}");
        assert!(recipe.contains(PASSAGE_PREFIX), "{recipe}");
        assert!(recipe.contains(&MAX_TOKENS.to_string()), "{recipe}");
    }

    /// A cache built from the same weights under BGE's recipe must not be reused under the
    /// model's own, and the stamp the journals carry must not move.
    #[test]
    fn a_multilingual_model_has_its_own_recipe_and_the_journal_stamp_is_unchanged() {
        let journals = "granite-r2|all-scripts|q=|p=|max_tokens=512|pool=cls|pad=179935";
        assert_eq!(MULTILINGUAL[0].stamp(), format!("{journals}{PRECISE}"));
        for r in &MULTILINGUAL {
            assert_ne!(r.stamp(), embedding_recipe());
            assert!(r.stamp().contains(&format!("|q={}|", r.query_prefix)), "{}", r.stamp());
        }
    }

    /// Fails on an x86 CPU without VNNI when X64_PRECISION is not set: every pair is 0.99
    /// alike there. `scripts/journal-model.sh journal-model --fetch` gets the model.
    #[test]
    fn granite_tells_related_text_from_unrelated() {
        let dir = std::path::PathBuf::from(
            std::env::var("KYB_GRANITE_MODEL").unwrap_or_else(|_| "./journal-model".into()),
        );
        if !dir.join("model.onnx").exists() {
            eprintln!("granite_tells_related_text_from_unrelated: no model at {}, skipped", dir.display());
            return;
        }
        let (mut model, _) = Embedder::load_server(&dir).expect("model present but unloadable");
        let texts = [
            "Keep the compiler cache under 37 gigabytes",
            "The compiler cache limit is 37 GB.",
            "In spring plant the radishes",
            "Radishes go in the ground in April.",
        ];
        let texts = model.embed_passages(&texts.map(String::from)).unwrap();
        for (question, related) in [
            ("what is the limit of the compiler cache", [0, 1]),
            ("какое ограничение у кэша компилятора", [0, 1]),
            ("что сажать весной", [2, 3]),
        ] {
            let q = model.embed_query(question).unwrap();
            let score: Vec<f32> = texts.iter().map(|t| cosine(&q, t)).collect();
            let low = related.map(|i| score[i]).into_iter().fold(f32::MAX, f32::min);
            let high = (0..4).filter(|i| !related.contains(i)).map(|i| score[i]).fold(f32::MIN, f32::max);
            eprintln!("{question}: {score:?}");
            assert!(low > high + 0.05, "{question}: {score:?}");
        }
    }

    #[test]
    fn cache_round_trips_and_a_new_model_invalidates_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vectors.cache");
        let a = text_hash("first passage");
        let b = text_hash("second passage");

        let mut cache = VectorCache::open(path.clone(), "model-A".into());
        cache.insert(a, vec![1.0, 0.0, 0.0]);
        cache.insert(b, vec![0.0, 1.0, 0.0]);
        cache.flush();

        // same model: everything comes back
        let reopened = VectorCache::open(path.clone(), "model-A".into());
        assert_eq!(reopened.get(&a), Some(vec![1.0, 0.0, 0.0]));
        assert_eq!(reopened.get(&b), Some(vec![0.0, 1.0, 0.0]));

        // different model: vectors from two models are not comparable, and a
        // cache that never invalidates would keep serving the old ones
        let other = VectorCache::open(path.clone(), "model-B".into());
        assert_eq!(other.get(&a), None, "a cache from another model must not be reused");
        assert_eq!(other.get(&b), None);
    }

    #[test]
    fn a_damaged_cache_costs_a_rebuild_not_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vectors.cache");
        let a = text_hash("passage");

        let b = text_hash("another");
        let mut cache = VectorCache::open(path.clone(), "m".into());
        cache.insert(a, vec![0.5; 8]);
        cache.insert(b, vec![0.25; 8]);
        cache.flush();

        // A crash mid-append leaves a half-written record: what parsed is kept
        // and the torn tail is dropped. Which of the two is torn depends on the
        // map's iteration order, so the assertion is about the count, not the
        // identity - a test that depends on HashMap ordering fails at random.
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 7]).unwrap();
        let truncated = VectorCache::open(path.clone(), "m".into());
        let survivors =
            [truncated.get(&a), truncated.get(&b)].into_iter().flatten().collect::<Vec<_>>();
        assert_eq!(survivors.len(), 1, "the whole record before the tear survives, the torn one does not");

        // nothing is appended behind the tear: the next flush writes a whole file,
        // and the one after that appends to it
        let mut mended = VectorCache::open(path.clone(), "m".into());
        for (text, v) in [("third", 0.75), ("fourth", 1.0)] {
            mended.insert(text_hash(text), vec![v; 8]);
            mended.flush();
        }
        let reopened = VectorCache::open(path.clone(), "m".into());
        assert_eq!(reopened.map.len(), 3);
        assert_eq!(reopened.get(&text_hash("third")), Some(vec![0.75; 8]));
        assert_eq!(reopened.get(&text_hash("fourth")), Some(vec![1.0; 8]));

        // something else entirely under that name
        std::fs::write(&path, b"this is not a vector cache at all").unwrap();
        assert_eq!(VectorCache::open(path.clone(), "m".into()).get(&a), None);

        // nothing there at all
        std::fs::remove_file(&path).unwrap();
        assert_eq!(VectorCache::open(path.clone(), "m".into()).get(&a), None);
    }

    #[test]
    fn vectors_of_gone_texts_are_dropped_once_they_outnumber_the_live() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vectors.cache");
        let mut cache = VectorCache::open(path.clone(), "m".into());
        let hashes: Vec<[u8; 20]> = (0..5).map(|i| text_hash(&i.to_string())).collect();
        for h in &hashes {
            cache.insert(*h, vec![0.5; 4]);
        }
        cache.flush();
        cache.keep(&hashes[..3].iter().copied().collect());
        assert_eq!(VectorCache::open(path.clone(), "m".into()).map.len(), 5, "a few old ones may stay");
        cache.keep(&hashes[..2].iter().copied().collect());
        let reopened = VectorCache::open(path, "m".into());
        assert_eq!(reopened.map.len(), 2);
        assert!(hashes[..2].iter().all(|h| reopened.get(h).is_some()));
    }

    /// The cache is keyed by the text, not by the entry: two entries that say
    /// the same thing share one vector, and renaming an entry costs nothing.
    #[test]
    fn the_cache_is_keyed_by_content() {
        assert_eq!(text_hash("same words"), text_hash("same words"));
        assert_ne!(text_hash("same words"), text_hash("same words "));
    }

    #[test]
    fn cosine_of_identical_normalized_vectors_is_one() {
        let a = vec![0.6f32, 0.8];
        assert!((cosine(&a, &a) - 1.0).abs() < 1e-6);
        let b = vec![0.8f32, -0.6];
        assert!(cosine(&a, &b).abs() < 1e-6, "orthogonal");
    }

    #[test]
    fn late_vector_cannot_replace_a_newer_committed_version() {
        let mut state = VectorState::default();
        let old = state.next_ticket("service");
        let new = state.next_ticket("service");
        assert!(state.install(&new, vec![vec![2.0]]));
        assert!(!state.install(&old, vec![vec![1.0]]));
        assert_eq!(state.vectors, vec![("service".into(), vec![vec![2.0]])]);
    }

    #[test]
    fn delete_invalidates_an_embedding_already_in_flight() {
        let mut state = VectorState::default();
        let pending = state.next_ticket("service");
        state.next_ticket("service");
        assert!(!state.install(&pending, vec![vec![1.0]]));
        assert!(state.vectors.is_empty());
    }

    #[test]
    fn rebuild_snapshot_cannot_overwrite_a_later_write() {
        let mut state = VectorState::default();
        let rebuild = state.reset(["service".to_string()]).pop().unwrap();
        let later = state.next_ticket("service");
        assert!(state.install(&later, vec![vec![2.0]]));
        assert!(!state.install(&rebuild, vec![vec![1.0]]));
        assert_eq!(state.vectors, vec![("service".into(), vec![vec![2.0]])]);
    }



    // Runs only when a model is present: CI and dev machines stay lexical-only.
    #[test]
    fn model_understands_english_paraphrase_synonyms() {
        let dir = std::path::Path::new("model");
        if !dir.join("model.onnx").exists() {
            eprintln!("skipping: no model in ./model");
            return;
        }
        let (mut e, _) = Embedder::load_server(dir).unwrap();
        let q = e.embed_query("which machine hosts the document database").unwrap();
        let docs = e
            .embed_passages(&[
                "MongoDB runs on host-a and is the authoritative database".into(),
                "Chart pattern detector pulls Binance klines every few minutes".into(),
            ])
            .unwrap();
        let mongo = cosine(&q, &docs[0]);
        let noise = cosine(&q, &docs[1]);
        assert!(mongo > noise + 0.1, "english paraphrase must reach the matching entry: {mongo} vs {noise}");
    }
}
