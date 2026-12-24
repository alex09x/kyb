/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use crate::deadline::Deadline;
use crate::expiry;
use crate::model::{Entry, Window, KIND_KNOWLEDGE};
use crate::query_text;
use crate::store::Store;
use crate::trust;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tantivy::collector::{Count, DocSetCollector, TopDocs};
use tantivy::query::{AllQuery, BooleanQuery, Occur, Query, QueryParser, RangeQuery, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value, FAST, INDEXED, STORED,
    STRING,
};
use tantivy::tokenizer::{Language, LowerCaser, SimpleTokenizer, Stemmer, TextAnalyzer};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tantivy::{Index, IndexReader, IndexWriter, Order, ReloadPolicy, TantivyDocument, Term};

#[path = "index_asked.rs"]
mod asked;
#[path = "index_leads.rs"]
mod leads;
#[path = "index_names.rs"]
mod names;
#[path = "index_rank.rs"]
mod rank;
#[path = "index_supersede.rs"]
mod supersede;
#[path = "index_words.rs"]
mod words;

pub use asked::{Asked, Words};
pub use leads::{By, VIA_KEY};
pub use names::{Code, Named};
pub use rank::{Held, Place};
pub use supersede::Replaced;

/// English stemmer: entries are written in English (the write path refuses any
/// other script), so "certificates" finds "certificate". Identifiers
/// (CreateOrUpdateStream, NATS) are lowercased and stay one token.
const ANALYZER: &str = "en_stem";

pub struct Fields {
    doc_id: Field,
    key: Field,
    /// Tokenized copy of the key ("nats-streams" -> "nats streams") so a plain
    /// query matches the key itself, not just the prose.
    key_text: Field,
    title: Field,
    body: Field,
    /// Exact tag terms, for filtering.
    tags: Field,
    /// Tokenized copy of the tags, so free-text search finds an entry by its
    /// topic even when the tag word never appears in the body.
    tags_text: Field,
    /// "knowledge" | "incident" — exact term, for the kind filter.
    kind: Field,
    /// Incident metadata as exact terms (filters) …
    service: Field,
    status: Field,
    severity: Field,
    /// Task priority as an exact term — same shape as status/severity, so the
    /// `?priority=` filter is one more clause in the same BooleanQuery.
    priority: Field,
    /// Task ownership as exact terms: "what is agent-a holding" and "what hangs
    /// under this task" are filters, not free-text questions.
    assignee: Field,
    parent_task: Field,
    hosts: Field,
    knowledge: Field,
    /// Stored only: what a blocked task waits on rides on the hit; it is state,
    /// not prose people grep for.
    blocked_reason: Field,
    /// Tokenized + stored: "how did we fix X before" must be searchable.
    resolution: Field,
    /// Tokenized + stored: the "is it still happening?" check often names the
    /// exact tables/metrics people search by.
    detection: Field,
    /// Stored only (JSON): affected windows ride on the hit, nobody greps them.
    affected: Field,
    /// Stored only (JSON): a task's deadline rides on the hit, so the deadline
    /// block of every response is one query over the task heads, not a disk walk.
    deadline: Field,
    started_at: Field,
    detected_at: Field,
    mitigated_at: Field,
    resolved_at: Field,
    /// … and one tokenized copy of service+hosts+knowledge keys, so free text
    /// like "orders api" reaches an incident even when the prose never says it.
    meta_text: Field,
    sha: Field,
    committed_at: Field,
    /// Monotonic insertion order. Git commit times have 1-second granularity,
    /// so a burst of agent writes ties on committed_at and "recent" ordering
    /// becomes a coin flip; seq breaks the tie exactly.
    seq: Field,
    is_head: Field,
    updated_at: Field,
    event_date: Field,
    /// Unix seconds; `expiry::NEVER` without a term, so one range clause serves every search.
    expires_at: Field,
    origin: Field,
    /// `key@sha` of every version this one took the place of, and 1 when there is any.
    supersedes: Field,
    replaces: Field,
    /// What other entries can call this one, a row of words each, and the keys this one names
    /// (leads.rs). Only of head documents the base vouches for.
    names: Field,
    points: Field,
}

/// Retracted knowledge: key -> (committed_at, seq) of every deletion. Not a
/// document - nothing should ever find a tombstone - but the as_of snapshot
/// needs to know that a key had stopped existing by T.
type Tombstones = HashMap<String, Vec<(i64, u64)>>;

/// What a search reads: the documents of one commit and the tombstones that
/// belong to that same commit, published together by commit_and_reload. A
/// search holds one generation for its whole run. The two must never be paired
/// across generations: reindex renumbers every document, so a tombstone's seq
/// only means something next to the documents it was built with.
struct Generation {
    searcher: tantivy::Searcher,
    tombstones: Tombstones,
    /// The live entries whose current version another live one took the place of.
    superseded: HashMap<String, Replaced>,
    /// Read when a search first needs them.
    names: OnceLock<leads::Names>,
}

pub struct SearchIndex {
    pub index: Index,
    /// Reloaded only by commit_and_reload, never on its own: a reader that
    /// reloads behind our back would publish documents without their tombstones
    /// (and reindex's intermediate empty commit as a generation of its own).
    pub reader: IndexReader,
    fields: Fields,
    /// Next insertion sequence number; rebuilt by reindex(), advanced by
    /// upsert_head() and retract(). Startup always reindexes, so it is never stale.
    next_seq: AtomicU64,
    /// The tombstones the next commit_and_reload will publish, mutated only by
    /// whoever holds the IndexWriter: rebuilt by reindex(), extended by retract().
    pending_tombstones: Mutex<Tombstones>,
    generation: RwLock<Arc<Generation>>,
    /// Whether replaced entries leave the answers about the present, see features.rs.
    pub follow_supersedes: bool,
}

#[derive(serde::Serialize, Default, Clone)]
pub struct Hit {
    pub key: String,
    pub title: String,
    pub kind: String,
    pub body: String,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub service: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub severity: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub priority: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blocked_reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub assignee: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parent_task: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub knowledge: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolution: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detection: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub affected: Vec<Window>,
    /// due, hard, remind_days, waits_on, expected - each only when set.
    #[serde(flatten)]
    pub deadline: Deadline,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub started_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detected_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mitigated_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolved_at: String,
    pub sha: String,
    pub committed_at: String,
    pub is_head: bool,
    /// The day the thing described happened; `updated_at` is when the text last changed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub event_date: String,
    /// When it stops holding; `expired` once that is past.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub expires: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub expired: bool,
    /// `untrusted`: the words are a stranger's.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub origin: String,
    /// The versions of other entries it took the place of, as `key@sha`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<String>,
    pub updated_at: String,
    pub score: f32,
    /// How close the entry is by meaning; None when only words found it.
    #[serde(skip)]
    pub cosine: Option<f32>,
}

#[derive(Default, Clone)]
pub struct SearchOpts {
    pub tags: Vec<String>,
    pub history: bool,
    /// Unix seconds: answer as the base stood at that instant. Searches history
    /// and collapses to the newest version of each key committed at or before
    /// it, so a superseded value is returned when - and only when - it was still
    /// the current one. `history` is about *all* versions; this is about *one*
    /// moment, and they are different questions.
    pub as_of: Option<i64>,
    /// Unix seconds, inclusive: which entries moved inside this window. Answers
    /// "what changed while I was away", which is the question an agent taking
    /// over from another actually has - and which neither `history` (all time)
    /// nor `as_of` (one instant) can express.
    pub changed_between: Option<(i64, i64)>,
    pub limit: usize,
    /// Also return the live entries whose term is past, marked.
    pub expired: bool,
    /// Also return the entries another one took the place of.
    pub superseded: bool,
    /// Order by commit time instead of relevance ("what changed lately").
    pub recent: bool,
    /// Exact filters; None = no filter.
    pub kind: Option<String>,
    pub status: Option<String>,
    pub service: Option<String>,
    pub priority: Option<String>,
    pub assignee: Option<String>,
    pub parent_task: Option<String>,
    /// Read the marks of ordinary text in the question as such, not as query syntax.
    pub plain: bool,
}

fn text_opts() -> TextOptions {
    TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(ANALYZER)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    )
}

fn build_schema() -> Schema {
    let mut sb = Schema::builder();
    sb.add_text_field("doc_id", STRING | STORED);
    // FAST: a filtered hybrid search reads the keys of every match from the
    // column instead of deserializing whole stored documents
    sb.add_text_field("key", STRING | STORED | FAST);
    sb.add_text_field("key_text", text_opts());
    sb.add_text_field("title", text_opts().set_stored());
    sb.add_text_field("body", text_opts().set_stored());
    sb.add_text_field("tags", STRING | STORED);
    sb.add_text_field("tags_text", text_opts());
    sb.add_text_field("kind", STRING | STORED);
    sb.add_text_field("service", STRING | STORED);
    sb.add_text_field("status", STRING | STORED);
    sb.add_text_field("severity", STRING | STORED);
    sb.add_text_field("priority", STRING | STORED);
    sb.add_text_field("assignee", STRING | STORED);
    sb.add_text_field("parent_task", STRING | STORED);
    sb.add_text_field("hosts", STRING | STORED);
    sb.add_text_field("knowledge", STRING | STORED);
    sb.add_text_field("blocked_reason", TextOptions::default().set_stored());
    sb.add_text_field("resolution", text_opts().set_stored());
    sb.add_text_field("detection", text_opts().set_stored());
    sb.add_text_field("affected", TextOptions::default().set_stored());
    sb.add_text_field("deadline", TextOptions::default().set_stored());
    sb.add_text_field("started_at", TextOptions::default().set_stored());
    sb.add_text_field("detected_at", TextOptions::default().set_stored());
    sb.add_text_field("mitigated_at", TextOptions::default().set_stored());
    sb.add_text_field("resolved_at", TextOptions::default().set_stored());
    sb.add_text_field("meta_text", text_opts());
    sb.add_text_field("sha", STRING | STORED);
    sb.add_i64_field("committed_at", INDEXED | STORED | FAST);
    sb.add_u64_field("seq", STORED | FAST);
    sb.add_u64_field("is_head", INDEXED | STORED | FAST);
    sb.add_text_field("updated_at", TextOptions::default().set_stored());
    sb.add_text_field("event_date", TextOptions::default().set_stored());
    sb.add_i64_field("expires_at", INDEXED | STORED | FAST);
    sb.add_text_field("origin", STRING | STORED);
    sb.add_text_field("supersedes", STRING | STORED);
    sb.add_u64_field("replaces", INDEXED);
    sb.add_text_field("names", STRING);
    sb.add_text_field("points", STRING);
    sb.build()
}

/// Entries whose term, if they have one, ends after `at`.
fn holds_at(at: i64) -> (Occur, Box<dyn Query>) {
    let after = std::ops::Bound::Excluded(at);
    (Occur::Must, Box::new(RangeQuery::new_i64_bounds("expires_at".to_string(), after, std::ops::Bound::Unbounded)))
}

fn head_doc_id(key: &str) -> String {
    format!("head/{key}")
}

fn hist_doc_id(sha: &str, key: &str) -> String {
    format!("{sha}/{key}")
}

fn iso(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339())
        .unwrap_or_default()
}

/// The file of embedding vectors kept next to the Tantivy files in the index
/// directory, keyed by text hash and model fingerprint.
pub const VECTOR_CACHE: &str = "vectors.cache";
/// The same of the model beside the main one (meaning.rs).
pub const MULTILINGUAL_CACHE: &str = "vectors-multilingual.cache";

/// The extensions of a Tantivy segment's component files, deletes aside.
const SEGMENT_EXTENSIONS: [&str; 6] = ["idx", "pos", "term", "store", "fast", "fieldnorm"];

/// Whether a file name is a Tantivy segment file: 32 hex digits (the segment
/// id) and a component extension (`<id>.idx`), or the deletes file, which
/// carries an opstamp (`<id>.<opstamp>.del`). Nothing else matches.
fn is_segment_file(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    let id_ok = parts[0].len() == 32 && parts[0].bytes().all(|b| b.is_ascii_hexdigit());
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    id_ok
        && match parts[1..] {
            [ext] => SEGMENT_EXTENSIONS.contains(&ext),
            [stamp, "del"] => digits(stamp),
            _ => false,
        }
}

/// Removes the Tantivy index from `dir` and nothing else: the files Tantivy
/// lists as its own in `.managed.json` (or, when that list is missing or
/// unreadable, every file named like a segment), then `meta.json` and the
/// list. The vector cache, an audit log pointed into this directory or any
/// other file stays. Without `meta.json` the next open creates a fresh index.
fn remove_tantivy_files(dir: &Path) -> Result<()> {
    let listed: Option<Vec<String>> = std::fs::read(dir.join(".managed.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let listed = match listed {
        Some(names) => names,
        None => {
            let mut names = vec![];
            for item in std::fs::read_dir(dir)? {
                let name = item?.file_name().to_string_lossy().into_owned();
                if is_segment_file(&name) {
                    names.push(name);
                }
            }
            names
        }
    };
    let names = listed.iter().map(String::as_str).chain(["meta.json", ".managed.json"]);
    for name in names {
        // a name from the list is a bare file name; anything else is not ours
        if name.is_empty() || name.contains(['/', '\\']) || name == ".." {
            continue;
        }
        match std::fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

impl SearchIndex {
    pub fn open_or_create(dir: &Path) -> Result<SearchIndex> {
        std::fs::create_dir_all(dir)?;
        let schema = build_schema();
        let mmap = tantivy::directory::MmapDirectory::open(dir)?;
        let index = match Index::open_or_create(mmap, schema.clone()) {
            Ok(index) => index,
            // Schema changed since this index was written. Git is the truth and
            // startup reindexes anyway, so throwing the index away is safe.
            // Only Tantivy's own files go: the vector cache shares the directory
            // and does not depend on the schema, so an upgrade does not re-embed
            // the base, and a file someone else keeps here (an audit log) stays.
            Err(err) => {
                eprintln!("kyb: index schema mismatch ({err}), rebuilding from git");
                remove_tantivy_files(dir)?;
                let mmap = tantivy::directory::MmapDirectory::open(dir)?;
                Index::open_or_create(mmap, schema.clone())?
            }
        };
        let analyzer = TextAnalyzer::builder(SimpleTokenizer::default())
            .filter(LowerCaser)
            .filter(Stemmer::new(Language::English))
            .build();
        index.tokenizers().register(ANALYZER, analyzer);
        let f = |n: &str| schema.get_field(n).expect("field from our own schema");
        let fields = Fields {
            doc_id: f("doc_id"),
            key: f("key"),
            key_text: f("key_text"),
            title: f("title"),
            body: f("body"),
            tags: f("tags"),
            tags_text: f("tags_text"),
            kind: f("kind"),
            service: f("service"),
            status: f("status"),
            severity: f("severity"),
            priority: f("priority"),
            assignee: f("assignee"),
            parent_task: f("parent_task"),
            hosts: f("hosts"),
            knowledge: f("knowledge"),
            blocked_reason: f("blocked_reason"),
            resolution: f("resolution"),
            detection: f("detection"),
            affected: f("affected"),
            deadline: f("deadline"),
            started_at: f("started_at"),
            detected_at: f("detected_at"),
            mitigated_at: f("mitigated_at"),
            resolved_at: f("resolved_at"),
            meta_text: f("meta_text"),
            sha: f("sha"),
            committed_at: f("committed_at"),
            seq: f("seq"),
            is_head: f("is_head"),
            updated_at: f("updated_at"),
            event_date: f("event_date"),
            expires_at: f("expires_at"),
            origin: f("origin"),
            supersedes: f("supersedes"),
            replaces: f("replaces"),
            names: f("names"),
            points: f("points"),
        };
        let reader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
        let generation =
            Generation { searcher: reader.searcher(), tombstones: HashMap::new(), superseded: HashMap::new(), names: OnceLock::new() };
        Ok(SearchIndex {
            index,
            reader,
            fields,
            next_seq: AtomicU64::new(1),
            pending_tombstones: Mutex::new(HashMap::new()),
            generation: RwLock::new(Arc::new(generation)),
            follow_supersedes: true,
        })
    }

    pub fn writer(&self) -> Result<IndexWriter> {
        Ok(self.index.writer(50_000_000)?)
    }

    fn make_doc(
        &self,
        e: &Entry,
        sha: &str,
        committed_at: i64,
        is_head: bool,
        seq: u64,
    ) -> TantivyDocument {
        let mut d = TantivyDocument::default();
        let id = if is_head { head_doc_id(&e.key) } else { hist_doc_id(sha, &e.key) };
        d.add_text(self.fields.doc_id, id);
        d.add_text(self.fields.key, &e.key);
        d.add_text(self.fields.key_text, e.key.replace('-', " "));
        d.add_text(self.fields.title, &e.title);
        d.add_text(self.fields.body, &e.body);
        for t in &e.tags {
            d.add_text(self.fields.tags, t.to_lowercase());
        }
        d.add_text(self.fields.tags_text, e.tags.join(" ").replace('-', " "));
        d.add_text(self.fields.kind, &e.kind);
        if !e.service.is_empty() {
            d.add_text(self.fields.service, e.service.to_lowercase());
        }
        if !e.status.is_empty() {
            d.add_text(self.fields.status, &e.status);
        }
        if !e.severity.is_empty() {
            d.add_text(self.fields.severity, &e.severity);
        }
        if !e.priority.is_empty() {
            d.add_text(self.fields.priority, &e.priority);
        }
        if !e.blocked_reason.is_empty() {
            d.add_text(self.fields.blocked_reason, &e.blocked_reason);
        }
        if !e.assignee.is_empty() {
            d.add_text(self.fields.assignee, &e.assignee);
        }
        if !e.parent_task.is_empty() {
            d.add_text(self.fields.parent_task, &e.parent_task);
        }
        for h in &e.hosts {
            d.add_text(self.fields.hosts, h.to_lowercase());
        }
        for k in &e.knowledge {
            d.add_text(self.fields.knowledge, k);
        }
        if !e.resolution.is_empty() {
            d.add_text(self.fields.resolution, &e.resolution);
        }
        if !e.detection.is_empty() {
            d.add_text(self.fields.detection, &e.detection);
        }
        if !e.affected.is_empty() {
            let json = serde_json::to_string(&e.affected).expect("windows always serialize");
            d.add_text(self.fields.affected, json);
        }
        if !e.deadline.is_empty() {
            let json = serde_json::to_string(&e.deadline).expect("a deadline always serializes");
            d.add_text(self.fields.deadline, json);
        }
        for (f, v) in [
            (self.fields.started_at, &e.started_at),
            (self.fields.detected_at, &e.detected_at),
            (self.fields.mitigated_at, &e.mitigated_at),
            (self.fields.resolved_at, &e.resolved_at),
        ] {
            if !v.is_empty() {
                d.add_text(f, v);
            }
        }
        // SimpleTokenizer splits on non-alphanumerics, so orders_api and
        // orders-api-architecture both become searchable words here
        let meta = format!(
            "{} {} {} {}",
            e.service,
            e.hosts.join(" "),
            e.knowledge.join(" "),
            e.deadline.waits_on
        );
        if !meta.trim().is_empty() {
            d.add_text(self.fields.meta_text, meta);
        }
        d.add_text(self.fields.sha, sha);
        d.add_i64(self.fields.committed_at, committed_at);
        d.add_u64(self.fields.seq, seq);
        d.add_u64(self.fields.is_head, is_head as u64);
        d.add_text(self.fields.updated_at, &e.updated_at);
        d.add_text(self.fields.event_date, &e.event_date);
        d.add_i64(self.fields.expires_at, expiry::end(&e.expires));
        d.add_text(self.fields.origin, &e.origin);
        for replaced in &e.supersedes {
            d.add_text(self.fields.supersedes, replaced);
        }
        d.add_u64(self.fields.replaces, !e.supersedes.is_empty() as u64);
        // what a stranger calls their entry names it for nobody, and it leads nowhere
        if is_head && e.origin != trust::UNTRUSTED {
            if let Some(name) = self.name_of(&e.title) {
                d.add_text(self.fields.names, name.join(" "));
            }
            for (key, _) in leads::pointed(&e.key, &e.parent_task, &e.knowledge, [&e.title, &e.body, &e.resolution, &e.detection]) {
                d.add_text(self.fields.points, key);
            }
        }
        d
    }

    /// Incremental update after a git commit: replace the head doc,
    /// append a history doc (<sha>/<key>) — history only grows.
    pub fn upsert_head(
        &self,
        w: &mut IndexWriter,
        e: &Entry,
        sha: &str,
        committed_at: i64,
    ) -> Result<()> {
        w.delete_term(Term::from_field_text(self.fields.doc_id, &head_doc_id(&e.key)));
        let seq = self.next_seq.fetch_add(1, AtomicOrdering::SeqCst);
        w.add_document(self.make_doc(e, sha, committed_at, true, seq))?;
        w.add_document(self.make_doc(e, sha, committed_at, false, seq))?;
        Ok(())
    }

    pub fn delete_head(&self, w: &mut IndexWriter, key: &str) {
        w.delete_term(Term::from_field_text(self.fields.doc_id, &head_doc_id(key)));
    }

    /// A knowledge entry was deleted now: from this instant on, an as_of
    /// snapshot no longer has a current version of it.
    pub fn retract(&self, key: &str, committed_at: i64) {
        let seq = self.next_seq.fetch_add(1, AtomicOrdering::SeqCst);
        self.pending_tombstones
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_default()
            .push((committed_at, seq));
    }

    /// The generation searches read right now.
    fn generation(&self) -> Arc<Generation> {
        self.generation.read().unwrap().clone()
    }

    /// Publish: the committed documents and the pending tombstones become one
    /// generation, swapped in as a unit. A search already holding the previous
    /// generation finishes with the previous documents and the previous tombstones.
    pub fn commit_and_reload(&self, w: &mut IndexWriter) -> Result<()> {
        w.commit()?;
        self.reader.reload()?;
        let searcher = self.reader.searcher();
        let superseded = if self.follow_supersedes { self.superseded_now(&searcher)? } else { HashMap::new() };
        let tombstones = self.pending_tombstones.lock().unwrap().clone();
        let generation = Generation { searcher, tombstones, superseded, names: OnceLock::new() };
        *self.generation.write().unwrap() = Arc::new(generation);
        Ok(())
    }

    /// Full rebuild from git: entire history, plus one "live" doc per key —
    /// the version the default search sees. Live is the working tree for keys
    /// that exist there, and the latest historical version for archived
    /// incidents/tasks (closed things stay findable). Deleted knowledge is a
    /// retraction: history-only. Returns (live, history) doc counts.
    pub fn reindex(&self, w: &mut IndexWriter, store: &Store) -> Result<(usize, usize)> {
        w.delete_all_documents()?;
        // Tantivy resets the writer stamper when deleting every segment. Its
        // delete-then-add contract requires a commit boundary before new docs;
        // without it a multi-threaded writer can discard part of this rebuild.
        // Do not reload the reader yet: searches keep seeing the previous
        // complete generation until the replacement generation commits below.
        w.commit()?;
        // walk_history is chronological, so seq = walk order
        let (hist, retractions) = store.walk_history_and_retractions()?;
        let mut seq = 0u64;
        let mut last: HashMap<String, (Entry, String, i64, u64)> = HashMap::new();
        for h in &hist {
            seq += 1;
            w.add_document(self.make_doc(&h.entry, &h.sha, h.committed_at, false, seq))?;
            last.insert(h.entry.key.clone(), (h.entry.clone(), h.sha.clone(), h.committed_at, seq));
        }
        // a retraction after `n` documents outranks seq n and everything before
        // it; published together with these documents by commit_and_reload below
        let mut tombstones: Tombstones = HashMap::new();
        for r in retractions {
            tombstones.entry(r.key).or_default().push((r.committed_at, r.after as u64));
        }
        let heads = store.list_committed()?;
        let mut live = 0usize;
        let mut alive: HashSet<&str> = HashSet::new();
        for e in &heads {
            alive.insert(e.key.as_str());
            let (sha, at, sq) = last
                .get(&e.key)
                .map(|(_, s, a, q)| (s.clone(), *a, *q))
                .unwrap_or_default();
            w.add_document(self.make_doc(e, &sha, at, true, sq))?;
            live += 1;
        }
        for (key, (entry, sha, at, sq)) in &last {
            if alive.contains(key.as_str()) || entry.kind == KIND_KNOWLEDGE {
                continue;
            }
            w.add_document(self.make_doc(entry, sha, *at, true, *sq))?;
            live += 1;
        }
        self.next_seq.store(seq + 1, AtomicOrdering::SeqCst);
        *self.pending_tombstones.lock().unwrap() = tombstones;
        self.commit_and_reload(w)?;
        Ok((live, hist.len()))
    }

    /// The live doc of one key (tree version, or the archived latest). One past its term,
    /// or replaced by another, only when `opts` asks for such.
    pub fn get_live(&self, key: &str, opts: &SearchOpts) -> Result<Option<Hit>> {
        if !opts.superseded && self.replaced(key).is_some() {
            return Ok(None);
        }
        Ok(self.hit_of(&head_doc_id(key))?.filter(|h| opts.expired || !h.expired))
    }

    /// The version `sha` of `key`, whatever became of the entry since.
    pub fn get_version(&self, key: &str, sha: &str) -> Result<Option<Hit>> {
        self.hit_of(&hist_doc_id(sha, key))
    }

    fn hit_of(&self, id: &str) -> Result<Option<Hit>> {
        let searcher = self.reader.searcher();
        let q = TermQuery::new(Term::from_field_text(self.fields.doc_id, id), IndexRecordOption::Basic);
        let top = searcher.search(&q, &TopDocs::with_limit(1))?;
        top.first().map(|(score, addr)| self.to_hit(&searcher, *addr, *score)).transpose()
    }

    pub fn search(&self, q: &str, opts: &SearchOpts) -> Result<Vec<Hit>> {
        self.search_named(q, &Named::default(), false, opts)
    }

    /// The search for a question whose codes are known, each in the spellings of the base; `alone`
    /// when nothing but words puts the hits in order. If not, the entries that have a code of the
    /// question follow those the cut has left: "what does the compiler mean by E0005" is about one
    /// entry, and dozens of others have "compiler" and "mean" in their headlines.
    pub fn search_named(&self, q: &str, named: &Named, alone: bool, opts: &SearchOpts) -> Result<Vec<Hit>> {
        let text = if opts.plain { query_text::plain(q) } else { q.to_string() };
        let (generation, text) = (self.generation(), named.spelled(&text, alone));
        let mut hits = self.search_in(&generation, &text, None, opts)?;
        if alone || hits.len() < opts.limit {
            return Ok(hits);
        }
        // where versions are asked for, each is a hit of its own; elsewhere one stands for its entry
        let versions = opts.history && opts.as_of.is_none() && opts.changed_between.is_none();
        for code in named.rarest() {
            for hit in self.search_in(&generation, &text, Some(code), opts)? {
                if !hits.iter().any(|h| h.key == hit.key && (!versions || h.sha == hit.sha)) {
                    hits.push(hit);
                }
            }
        }
        Ok(hits)
    }

    /// `code` is one that every hit has to have.
    fn search_in(&self, generation: &Generation, q: &str, code: Option<&Code>, opts: &SearchOpts) -> Result<Vec<Hit>> {
        let searcher = generation.searcher.clone();
        let base: Box<dyn Query> = if q.trim().is_empty() {
            Box::new(AllQuery)
        } else {
            let mut parser = QueryParser::for_index(
                &self.index,
                vec![
                    self.fields.key_text,
                    self.fields.title,
                    self.fields.body,
                    self.fields.tags_text,
                    self.fields.meta_text,
                    self.fields.resolution,
                    self.fields.detection,
                ],
            );
            parser.set_field_boost(self.fields.title, 2.0);
            // a tag match is a strong topical signal, but weaker than the headline
            parser.set_field_boost(self.fields.tags_text, 1.5);
            parser.set_field_boost(self.fields.key_text, 1.5);
            parser.set_field_boost(self.fields.meta_text, 1.5);
            // lenient: broken query syntax from an agent must not fail the request
            let (query, _errs) = parser.parse_query_lenient(&query_text::safe(q));
            query
        };
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, base)];
        if let Some(code) = code {
            clauses.push((Occur::Must, Box::new(self.having_any(&code.rows))));
        }
        // History docs cover ALL versions (current included); head docs are the
        // HEAD slice. Filter strictly by one of the two worlds, otherwise a
        // history search duplicates the current version (head + history doc
        // sharing one sha).
        // as_of is a history question - it asks for a version, not for the head -
        // so it selects the history world the same way --history does.
        let as_of = opts.as_of;
        let window = opts.changed_between;
        // Both read versions rather than the head slice; both collapse to one
        // row per key afterwards.
        let versioned = opts.history || as_of.is_some() || window.is_some();
        let head_val = if versioned { 0 } else { 1 };
        clauses.push((
            Occur::Must,
            Box::new(TermQuery::new(
                Term::from_field_u64(self.fields.is_head, head_val),
                IndexRecordOption::Basic,
            )),
        ));
        if let Some(at) = as_of {
            clauses.push((
                Occur::Must,
                Box::new(RangeQuery::new_i64(
                    "committed_at".to_string(),
                    i64::MIN..at.saturating_add(1),
                )),
            ));
        }
        if let Some((lo, hi)) = window {
            clauses.push((
                Occur::Must,
                Box::new(RangeQuery::new_i64(
                    "committed_at".to_string(),
                    lo..hi.saturating_add(1),
                )),
            ));
        }
        clauses.extend(self.filter_clauses(opts));
        // a question about one moment asks what held then; one about versions asks for all
        match as_of {
            Some(at) => clauses.push(holds_at(at)),
            None if !versioned && !opts.expired => clauses.push(holds_at(chrono::Utc::now().timestamp())),
            None => {}
        }
        if !versioned && !opts.superseded {
            clauses.extend(self.not_replaced(generation));
        }
        let query = BooleanQuery::new(clauses);
        let limit = opts.limit.max(1);
        // An as_of or changed_between answer is one document per key, and which
        // one wins is decided after retrieval - so the top-k must be taken from
        // the whole matching set, not from a k-sized window that a single busy
        // key could fill with its own superseded versions. The matching set is
        // counted first, so no budget can truncate it. The corpus is hundreds to
        // thousands of entries by design (see the README), so collecting every
        // match and collapsing in memory is both exact and cheap.
        let collapse = as_of.is_some() || window.is_some();
        let fetch = if collapse { searcher.search(&query, &Count)?.max(limit) } else { limit };
        let top: Vec<(f32, tantivy::DocAddress)> = if opts.recent {
            // seq, not committed_at: git time is 1s-granular and a write burst
            // ties on it, turning "latest first" into segment-order roulette
            searcher
                .search(
                    &query,
                    &TopDocs::with_limit(fetch).order_by_fast_field::<u64>("seq", Order::Desc),
                )?
                .into_iter()
                // ordering by a fast field skips scoring; report 0 rather than a fake score
                .map(|(_seq, addr)| (0.0f32, addr))
                .collect()
        } else {
            self.ranked(&searcher, &query, fetch)?
        };
        // as_of is a snapshot question: which version of each key was current
        // at T is decided first, and only that version is asked whether it
        // matches the words and the filters. Deciding after filtering would let
        // a superseded version answer for a key whose current version at T no
        // longer says the word, or no longer carries the status.
        let snapshot = match as_of {
            Some(at) => {
                let mut current = self.current_version_per_key(generation, at, window)?;
                if self.follow_supersedes && !opts.superseded {
                    self.drop_superseded_at(&searcher, at, &mut current)?;
                }
                Some(current)
            }
            None => None,
        };
        let top = if collapse {
            self.collapse_to_latest_per_key(&searcher, top, limit, snapshot.as_ref())?
        } else {
            top
        };
        let mut hits = vec![];
        for (score, addr) in top {
            hits.push(self.to_hit(&searcher, addr, score)?);
        }
        Ok(hits)
    }

    /// Keys of the live documents (the current state, archived incidents and
    /// tasks included) that pass the exact filters of `opts`: one index query,
    /// with each key read from the `key` fast column rather than the stored
    /// document. A filtered hybrid search intersects the vector ranking with
    /// this set instead of looking keys up one by one.
    pub fn live_keys_matching(&self, opts: &SearchOpts) -> Result<HashSet<String>> {
        let generation = self.generation();
        let searcher = &generation.searcher;
        let addrs = searcher.search(&BooleanQuery::new(self.admitted(&generation, opts)), &DocSetCollector)?;
        let mut columns = HashMap::new();
        let mut keys = HashSet::with_capacity(addrs.len());
        let mut key = String::new();
        for addr in addrs {
            let column = match columns.entry(addr.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let reader = searcher.segment_reader(addr.segment_ord);
                    e.insert(reader.fast_fields().str("key")?)
                }
            };
            let Some(column) = column.as_ref() else { continue };
            for ord in column.term_ords(addr.doc_id) {
                key.clear();
                if column.ord_to_str(ord, &mut key)? {
                    keys.insert(key.clone());
                }
            }
        }
        Ok(keys)
    }

    /// What a live document has to be for a search about the present to show it.
    fn admitted(&self, generation: &Generation, opts: &SearchOpts) -> Vec<(Occur, Box<dyn Query>)> {
        let mut clauses = vec![self.live()];
        clauses.extend(self.filter_clauses(opts));
        if !opts.expired {
            clauses.push(holds_at(chrono::Utc::now().timestamp()));
        }
        if !opts.superseded {
            clauses.extend(self.not_replaced(generation));
        }
        clauses
    }

    /// The live documents, one per key.
    fn live(&self) -> (Occur, Box<dyn Query>) {
        let head = Term::from_field_u64(self.fields.is_head, 1);
        (Occur::Must, Box::new(TermQuery::new(head, IndexRecordOption::Basic)))
    }

    /// The exact filters of a search (tags, kind, status, service, priority,
    /// assignee, parent task) as index clauses, folded the way the stored
    /// fields are.
    fn filter_clauses(&self, opts: &SearchOpts) -> Vec<(Occur, Box<dyn Query>)> {
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![];
        for t in &opts.tags {
            clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(self.fields.tags, &t.to_lowercase()),
                    IndexRecordOption::Basic,
                )),
            ));
        }
        let exact = [
            (self.fields.kind, opts.kind.as_deref(), false),
            (self.fields.status, opts.status.as_deref(), false),
            (self.fields.service, opts.service.as_deref(), true),
            (self.fields.priority, opts.priority.as_deref(), false),
            // an assignee label is stored verbatim, so the filter matches it verbatim
            (self.fields.assignee, opts.assignee.as_deref(), false),
            (self.fields.parent_task, opts.parent_task.as_deref(), false),
        ];
        for (field, value, fold) in exact {
            let Some(v) = value.filter(|v| !v.is_empty()) else { continue };
            let v = if fold { v.to_lowercase() } else { v.to_string() };
            clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(field, &v),
                    IndexRecordOption::Basic,
                )),
            ));
        }
        clauses
    }

    /// The version of every key that was current at `at`: key -> `seq` of its
    /// newest history document committed at or before that instant (and inside
    /// the window, when one is set). Every history document up to T is visited,
    /// so a key is never lost to a candidate budget; the corpus is hundreds to
    /// thousands of entries by design, so this is a few milliseconds.
    fn current_version_per_key(
        &self,
        generation: &Generation,
        at: i64,
        window: Option<(i64, i64)>,
    ) -> Result<HashMap<String, u64>> {
        let searcher = &generation.searcher;
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![
            (
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_u64(self.fields.is_head, 0),
                    IndexRecordOption::Basic,
                )),
            ),
            (
                Occur::Must,
                Box::new(RangeQuery::new_i64(
                    "committed_at".to_string(),
                    i64::MIN..at.saturating_add(1),
                )),
            ),
        ];
        if let Some((lo, hi)) = window {
            clauses.push((
                Occur::Must,
                Box::new(RangeQuery::new_i64(
                    "committed_at".to_string(),
                    lo..hi.saturating_add(1),
                )),
            ));
        }
        let addrs = searcher.search(&BooleanQuery::new(clauses), &DocSetCollector)?;
        let mut current: HashMap<String, u64> = HashMap::new();
        for addr in addrs {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let key = doc.get_first(self.fields.key).and_then(|v| v.as_str()).unwrap_or_default();
            let seq = doc.get_first(self.fields.seq).and_then(|v| v.as_u64()).unwrap_or(0);
            match current.get_mut(key) {
                Some(best) => *best = (*best).max(seq),
                None => {
                    current.insert(key.to_string(), seq);
                }
            }
        }
        // a knowledge entry deleted by T, and not written again since, had no
        // current version at T - judged by the tombstones of this very generation
        let tombstones = &generation.tombstones;
        current.retain(|key, seq| {
            !tombstones
                .get(key)
                .is_some_and(|ts| ts.iter().any(|(t_at, t_seq)| *t_at <= at && *t_seq >= *seq))
        });
        Ok(current)
    }

    /// One document per key.
    ///
    /// With a snapshot (as_of), a row survives only if it is the version that
    /// was current at T - a superseded version that still matched the query is
    /// dropped even when nothing newer matched. Without one (changed_between),
    /// the newest matching version inside the window wins.
    ///
    /// Ordering is by `seq`, the chronological walk position assigned when the
    /// index was built, never by `committed_at` - git timestamps are 1s-granular
    /// and a burst of writes ties on them, which would make "newest" depend on
    /// segment order. Relevance order among the survivors is preserved: the
    /// caller asked for the best answers, not the most recent ones.
    fn collapse_to_latest_per_key(
        &self,
        searcher: &tantivy::Searcher,
        top: Vec<(f32, tantivy::DocAddress)>,
        limit: usize,
        snapshot: Option<&HashMap<String, u64>>,
    ) -> Result<Vec<(f32, tantivy::DocAddress)>> {
        let mut best: HashMap<String, (u64, usize)> = HashMap::new();
        let mut rows: Vec<(f32, tantivy::DocAddress)> = Vec::with_capacity(top.len());
        for (score, addr) in top {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let key = doc
                .get_first(self.fields.key)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let seq = doc.get_first(self.fields.seq).and_then(|v| v.as_u64()).unwrap_or(0);
            if let Some(current) = snapshot {
                if current.get(&key) == Some(&seq) {
                    rows.push((score, addr));
                    if rows.len() == limit {
                        break;
                    }
                }
                continue;
            }
            let idx = rows.len();
            rows.push((score, addr));
            match best.get(&key) {
                Some((prev_seq, _)) if *prev_seq >= seq => {}
                _ => {
                    best.insert(key, (seq, idx));
                }
            }
        }
        if snapshot.is_some() {
            return Ok(rows);
        }
        let keep: HashSet<usize> = best.values().map(|(_, idx)| *idx).collect();
        Ok(rows
            .into_iter()
            .enumerate()
            .filter(|(idx, _)| keep.contains(idx))
            .map(|(_, row)| row)
            .take(limit)
            .collect())
    }

    fn to_hit(
        &self,
        searcher: &tantivy::Searcher,
        addr: tantivy::DocAddress,
        score: f32,
    ) -> Result<Hit> {
        let doc: TantivyDocument = searcher.doc(addr)?;
        let text =
            |f: Field| doc.get_first(f).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let multi = |f: Field| -> Vec<String> {
            doc.get_all(f).filter_map(|v| v.as_str()).map(String::from).collect()
        };
        let ends = doc.get_first(self.fields.expires_at).and_then(|v| v.as_i64()).unwrap_or(expiry::NEVER);
        Ok(Hit {
            key: text(self.fields.key),
            title: text(self.fields.title),
            kind: text(self.fields.kind),
            body: text(self.fields.body),
            tags: multi(self.fields.tags),
            service: text(self.fields.service),
            hosts: multi(self.fields.hosts),
            severity: text(self.fields.severity),
            status: text(self.fields.status),
            priority: text(self.fields.priority),
            blocked_reason: text(self.fields.blocked_reason),
            assignee: text(self.fields.assignee),
            parent_task: text(self.fields.parent_task),
            knowledge: multi(self.fields.knowledge),
            resolution: text(self.fields.resolution),
            detection: text(self.fields.detection),
            affected: serde_json::from_str(&text(self.fields.affected)).unwrap_or_default(),
            deadline: serde_json::from_str(&text(self.fields.deadline)).unwrap_or_default(),
            started_at: text(self.fields.started_at),
            detected_at: text(self.fields.detected_at),
            mitigated_at: text(self.fields.mitigated_at),
            resolved_at: text(self.fields.resolved_at),
            sha: text(self.fields.sha),
            committed_at: iso(
                doc.get_first(self.fields.committed_at).and_then(|v| v.as_i64()).unwrap_or(0),
            ),
            is_head: doc.get_first(self.fields.is_head).and_then(|v| v.as_u64()).unwrap_or(0) == 1,
            updated_at: text(self.fields.updated_at),
            event_date: text(self.fields.event_date),
            expires: if ends == expiry::NEVER { String::new() } else { iso(ends).replace("+00:00", "Z") },
            expired: ends <= chrono::Utc::now().timestamp(),
            origin: text(self.fields.origin),
            supersedes: multi(self.fields.supersedes),
            score,
            cosine: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Entry;
    use rstest::rstest;

    fn entry(key: &str, title: &str, body: &str) -> Entry {
        Entry {
            key: key.into(),
            title: title.into(),
            tags: vec!["infra".into()],
            body: body.into(),
            ..Default::default()
        }
    }

    /// Mini rig: temp git repo + temp index, everything indexed.
    fn mini(docs: &[(&str, &str, &str)]) -> (SearchIndex, tempfile::TempDir, tempfile::TempDir) {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        for (k, t, b) in docs {
            store.upsert(entry(k, t, b), "2026-07-20").unwrap();
        }
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();
        (index, data, idxd)
    }

    fn o(history: bool) -> SearchOpts {
        SearchOpts { tags: vec![], history, limit: 10, ..Default::default() }
    }

    // --- stemming/tokenization: query form vs body form ---
    #[rstest]
    #[case("certificates", "renew the certificate before it expires", true)]
    #[case("certificate", "both certificates expire in March", true)]
    #[case("rollbacks", "a rollback restores the previous image", true)]
    #[case("streams", "always use the stream helper", true)]
    #[case("streaming", "consumers read the streams in order", true)]
    #[case("deployed", "deploy only through the pipeline", true)]
    #[case("deploys", "the deployment runs from CI", true)]
    #[case("indexes", "rebuild the index from git", true)]
    #[case("migrations", "the migration added a column", true)]
    #[case("outages", "the outage lasted an hour", true)]
    #[case("nats", "NATS is alive", true)]
    #[case("NATS", "we write to nats all the time", true)]
    #[case("createorupdatestream", "call CreateOrUpdateStream", true)]
    #[case("kubernetes", "we do not run kube", false)]
    #[case("postgres", "only clickhouse and mongo", false)]
    fn stemming_matrix(#[case] q: &str, #[case] body: &str, #[case] should_match: bool) {
        let (index, _d, _i) = mini(&[("k", "title", body)]);
        let hits = index.search(q, &o(false)).unwrap();
        assert_eq!(!hits.is_empty(), should_match, "q='{q}' vs body='{body}'");
    }

    // --- broken query syntax must never fail the search ---
    #[rstest]
    #[case("")]
    #[case("   ")]
    #[case("\"unclosed")]
    #[case("title:(((")]
    #[case("AND OR NOT")]
    #[case("a:b:c")]
    #[case("()")]
    #[case("[]")]
    #[case("*")]
    #[case("-dash")]
    #[case("+plus")]
    #[case("^boost^^")]
    #[case("word)")]
    #[case("слово)")]
    #[case("~~~")]
    fn garbage_queries_dont_crash(#[case] q: &str) {
        let (index, _d, _i) = mini(&[("k", "title", "an ordinary body")]);
        let (done, answered) = std::sync::mpsc::channel();
        let asked = q.to_string();
        std::thread::spawn(move || {
            for plain in [false, true] {
                let of = |history| SearchOpts { plain, ..o(history) };
                done.send(index.search(&asked, &of(false)).is_ok() && index.search(&asked, &of(true)).is_ok()).unwrap();
            }
        });
        for _ in 0..2 {
            let answer = answered.recv_timeout(std::time::Duration::from_secs(20));
            assert_eq!(answer, Ok(true), "on q={:?}", q.chars().take(60).collect::<String>());
        }
    }

    /// Every two marks in a group, once and many times over: each question is answered.
    #[test]
    fn marks_in_any_order_are_answered() {
        const MARKS: [&str; 11] = ["(", ")", "\"", "^2", " NOT ", " AND ", "-", "[", "]", "\u{a0}", ":"];
        let (index, _d, _i) = mini(&[("k", "title", "an ordinary body")]);
        let (done, answered) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (first, second) in MARKS.iter().flat_map(|first| MARKS.map(|second| (*first, second))) {
                for times in [1, 60] {
                    let q = format!("title:({first}ordinary{second} body").repeat(times);
                    done.send([false, true].iter().all(|plain| index.search(&q, &SearchOpts { plain: *plain, ..o(false) }).is_ok())).unwrap();
                }
            }
        });
        for n in 0..MARKS.len() * MARKS.len() * 2 {
            assert_eq!(answered.recv_timeout(std::time::Duration::from_secs(20)), Ok(true), "question {n}");
        }
    }

    #[test]
    fn ordinary_punctuation_loses_no_words() {
        let (index, _d, _i) = mini(&[("pages", "Removed pages", "A removed page answers 404 at once.")]);
        let found = |q: &str, plain| index.search(q, &SearchOpts { plain, ..o(false) }).unwrap().len();
        for q in ["gone: 404", "step) 404", "[404]", "error - 404", "what is NOT 404", "http://404/", "\"removed 404\""] {
            assert_eq!(found(q, true), 1, "{q}");
            assert_eq!(found(q, false), 0, "{q}, the way 0.10.11 reads it");
        }
        assert_eq!(found("*", true), 1);
        for q in ["*", "???", "- - -"] {
            assert_eq!(found(q, true), found(q, false), "{q} has no word to look for");
        }
        // and what is written as a query is one
        for (q, hits) in [
            ("removed AND NOT 500", 1),
            ("removed AND 404 -500", 1),
            ("removed AND NOT 404", 0),
            ("removed AND 500", 0),
            ("500 OR (removed AND page)", 1),
            ("500 OR \"removed 404\"", 0),
        ] {
            assert_eq!(found(q, true), hits, "{q}");
        }
    }

    fn make_incident(key: &str, service: &str, status: &str) -> Entry {
        Entry {
            key: key.into(),
            title: format!("{service} incident"),
            kind: "incident".into(),
            service: service.into(),
            hosts: vec!["host-a".into()],
            severity: "high".into(),
            status: status.into(),
            knowledge: vec!["orders-api-architecture".into()],
            body: "The pipeline stalled and metrics stopped flowing.".into(),
            ..Default::default()
        }
    }

    // kind/status/service are exact filters; free text still applies on top
    #[test]
    fn incident_filters() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        store.upsert(entry("orders-api-architecture", "orders_api", "The gRPC gateway."), "2026-07-22").unwrap();
        store.upsert(make_incident("inc-2026-07-22-orders-api-oom", "orders_api", "open"), "2026-07-22").unwrap();
        store.upsert(make_incident("inc-2026-07-21-landing-gap", "web_app", "resolved"), "2026-07-22").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let by = |kind: Option<&str>, status: Option<&str>, service: Option<&str>| {
            index
                .search("", &SearchOpts {
                    limit: 10,
                    kind: kind.map(String::from),
                    status: status.map(String::from),
                    service: service.map(String::from),
                    ..Default::default()
                })
                .unwrap()
        };
        assert_eq!(by(None, None, None).len(), 3, "no filter sees everything");
        assert_eq!(by(Some("incident"), None, None).len(), 2);
        assert_eq!(by(Some("knowledge"), None, None).len(), 1);
        assert_eq!(by(Some("incident"), Some("open"), None).len(), 1);
        assert_eq!(by(Some("incident"), None, Some("ORDERS_API")).len(), 1, "service filter is case-insensitive");
        assert_eq!(by(Some("incident"), Some("open"), Some("web_app")).len(), 0);

        // incident fields come back on the hit
        let hits = by(Some("incident"), Some("open"), None);
        let h = &hits[0];
        assert_eq!(h.kind, "incident");
        assert_eq!(h.service, "orders_api");
        assert_eq!(h.status, "open");
        assert_eq!(h.severity, "high");
        assert_eq!(h.hosts, vec!["host-a"]);
        assert_eq!(h.knowledge, vec!["orders-api-architecture"]);

        // free text reaches the incident through service/knowledge meta_text:
        // the body never says "api", the service name does
        let hits = index
            .search("orders api", &SearchOpts { limit: 10, kind: Some("incident".into()), ..Default::default() })
            .unwrap();
        assert_eq!(hits.len(), 2, "both incidents mention orders_api or link its knowledge: {:?}",
            hits.iter().map(|h| &h.key).collect::<Vec<_>>());

        // knowledge hits carry kind too, with empty incident fields
        let hits = by(Some("knowledge"), None, None);
        assert_eq!(hits[0].kind, "knowledge");
        assert!(hits[0].service.is_empty());
        assert!(hits[0].status.is_empty());
    }

    fn make_task(key: &str, status: &str, priority: &str) -> Entry {
        Entry {
            key: key.into(),
            title: format!("{key} task"),
            kind: "task".into(),
            status: status.into(),
            priority: priority.into(),
            body: "Raise the retention window for container logs.".into(),
            ..Default::default()
        }
    }

    // priority is an exact filter alongside kind/status, and both new fields
    // ride back on the hit
    #[test]
    fn task_priority_filter_and_hit_fields() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        store.upsert(make_task("task-high-one", "open", "high"), "2026-08-15").unwrap();
        store.upsert(make_task("task-high-two", "in_progress", "high"), "2026-08-15").unwrap();
        store.upsert(make_task("task-low-one", "open", "low"), "2026-08-15").unwrap();
        let mut blocked = make_task("task-blocked", "blocked", "");
        blocked.blocked_reason = "waiting on the host-a disk upgrade".into();
        store.upsert(blocked, "2026-08-15").unwrap();
        store.upsert(entry("plain-note", "A note", "nothing to do with tasks"), "2026-08-15").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let by = |status: Option<&str>, priority: Option<&str>| {
            index
                .search("", &SearchOpts {
                    limit: 10,
                    kind: Some("task".into()),
                    status: status.map(String::from),
                    priority: priority.map(String::from),
                    ..Default::default()
                })
                .unwrap()
        };
        assert_eq!(by(None, None).len(), 4, "all tasks, the note excluded");
        assert_eq!(by(None, Some("high")).len(), 2);
        assert_eq!(by(None, Some("low")).len(), 1);
        assert_eq!(by(None, Some("critical")).len(), 0, "nothing is critical");
        assert_eq!(by(Some("open"), Some("high")).len(), 1, "filters combine");

        let h = &by(None, Some("low"))[0];
        assert_eq!(h.key, "task-low-one");
        assert_eq!(h.priority, "low");
        assert!(h.blocked_reason.is_empty());

        let h = &by(Some("blocked"), None)[0];
        assert_eq!(h.blocked_reason, "waiting on the host-a disk upgrade");
        assert!(h.priority.is_empty(), "unranked stays unranked");
    }

    // assignee and parent_task are exact filters of the same shape, and both
    // ride back on the hit
    #[test]
    fn task_assignee_and_parent_filters() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let mut parent = make_task("task-migrate-logs", "in_progress", "high");
        parent.assignee = "agent-a".into();
        store.upsert(parent, "2026-08-15").unwrap();
        let mut child = make_task("task-migrate-logs-step-one", "in_progress", "");
        child.assignee = "agent-a".into();
        child.parent_task = "task-migrate-logs".into();
        store.upsert(child, "2026-08-15").unwrap();
        let mut other = make_task("task-swap-disk", "open", "");
        other.assignee = "agent-b".into();
        other.parent_task = "task-migrate-logs".into();
        store.upsert(other, "2026-08-15").unwrap();
        store.upsert(make_task("task-unclaimed", "open", ""), "2026-08-15").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let by = |assignee: Option<&str>, parent: Option<&str>| {
            index
                .search("", &SearchOpts {
                    limit: 10,
                    kind: Some("task".into()),
                    assignee: assignee.map(String::from),
                    parent_task: parent.map(String::from),
                    ..Default::default()
                })
                .unwrap()
        };
        assert_eq!(by(None, None).len(), 4, "no filter sees every task");
        assert_eq!(by(Some("agent-a"), None).len(), 2, "what one owner holds");
        assert_eq!(by(Some("agent-b"), None).len(), 1);
        assert_eq!(by(Some("Agent-A"), None).len(), 0, "the label matches verbatim");
        assert_eq!(by(None, Some("task-migrate-logs")).len(), 2, "the children of one parent");
        assert_eq!(by(Some("agent-a"), Some("task-migrate-logs")).len(), 1, "filters combine");
        assert_eq!(by(None, Some("task-nothing-hangs-here")).len(), 0);

        let h = &by(Some("agent-a"), Some("task-migrate-logs"))[0];
        assert_eq!(h.key, "task-migrate-logs-step-one");
        assert_eq!(h.assignee, "agent-a");
        assert_eq!(h.parent_task, "task-migrate-logs");
        // an unclaimed top-level task carries neither
        let all = by(None, None);
        let h = all.iter().find(|h| h.key == "task-unclaimed").unwrap();
        assert!(h.assignee.is_empty());
        assert!(h.parent_task.is_empty());
    }

    // the two deletion semantics: archived closed entries stay in the default
    // search as their latest version; deleted knowledge is a retraction and
    // drops to history-only
    #[test]
    fn archived_entries_live_in_default_search() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        store.upsert(entry("gone-note", "Wrong note", "a retracted statement"), "2026-07-20").unwrap();
        store.delete("gone-note").unwrap();
        // the control: the same words in an entry that stays, so a search that
        // returns nothing at all cannot pass the retraction check below
        store
            .upsert(
                entry("kept-note", "Kept note", "quotes the retracted statement"),
                "2026-07-20",
            )
            .unwrap();
        let mut inc = make_incident("inc-2026-07-20-oom", "svc", "resolved");
        inc.resolution = "raised the memory limit".into();
        store.upsert(inc, "2026-07-20").unwrap();
        store.archive("inc-2026-07-20-oom").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        // the archived incident is a first-class default-search citizen
        let hits = index.search("memory limit", &o(false)).unwrap();
        assert_eq!(hits.len(), 1, "{:?}", hits.iter().map(|h| &h.key).collect::<Vec<_>>());
        assert_eq!(hits[0].key, "inc-2026-07-20-oom");
        assert!(hits[0].is_head);
        assert_eq!(hits[0].status, "resolved");
        assert!(index.get_live("inc-2026-07-20-oom", &SearchOpts::default()).unwrap().is_some());

        // the retracted note is not, while the kept one answers the same query;
        // history still holds both
        let keys = |hits: Vec<Hit>| hits.into_iter().map(|h| h.key).collect::<Vec<_>>();
        assert_eq!(
            keys(index.search("retracted statement", &o(false)).unwrap()),
            ["kept-note"]
        );
        let mut past = keys(index.search("retracted statement", &o(true)).unwrap());
        past.sort();
        assert_eq!(past, ["gone-note", "kept-note"]);
        assert!(index.get_live("gone-note", &SearchOpts::default()).unwrap().is_none());
    }

    // the key set a filtered hybrid search picks from: live documents only
    // (archived incidents in, retracted knowledge out), filters folded like
    // the search applies them
    #[test]
    fn live_keys_matching_follows_the_live_documents_and_the_filters() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let mut tagged = entry("tagged-note", "Tagged", "a note");
        tagged.tags = vec!["Edge".into()];
        store.upsert(tagged, "2026-07-20").unwrap();
        let mut plain = entry("plain-note", "Plain", "a note");
        plain.tags = vec![];
        store.upsert(plain, "2026-07-20").unwrap();
        let mut gone = entry("gone-note", "Gone", "a note");
        gone.tags = vec!["edge".into()];
        store.upsert(gone, "2026-07-20").unwrap();
        store.delete("gone-note").unwrap();
        store.upsert(make_incident("inc-2026-07-20-oom", "svc", "resolved"), "2026-07-20").unwrap();
        store.archive("inc-2026-07-20-oom").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let sorted = |opts: SearchOpts| {
            let mut v: Vec<String> = index.live_keys_matching(&opts).unwrap().into_iter().collect();
            v.sort();
            v
        };
        assert_eq!(sorted(SearchOpts::default()), ["inc-2026-07-20-oom", "plain-note", "tagged-note"]);
        assert_eq!(sorted(SearchOpts { tags: vec!["EDGE".into()], ..Default::default() }), ["tagged-note"]);
        assert_eq!(
            sorted(SearchOpts { service: Some("SVC".into()), ..Default::default() }),
            ["inc-2026-07-20-oom"]
        );
        assert!(sorted(SearchOpts { tags: vec!["nowhere".into()], ..Default::default() }).is_empty());
    }

    // an index written with another schema is rebuilt; the vector cache and a
    // file someone else keeps in the directory (an audit log) survive
    #[test]
    fn a_schema_change_removes_only_the_tantivy_files() {
        let idxd = tempfile::tempdir().unwrap();
        let mut old = Schema::builder();
        let legacy = old.add_text_field("legacy", STRING | STORED);
        let old_index = Index::create_in_dir(idxd.path(), old.build()).unwrap();
        let mut w: IndexWriter = old_index.writer(15_000_000).unwrap();
        w.add_document(tantivy::doc!(legacy => "old")).unwrap();
        w.commit().unwrap();
        drop(w);
        std::fs::write(idxd.path().join(VECTOR_CACHE), b"cached vectors").unwrap();
        std::fs::write(idxd.path().join("audit.jsonl"), b"{}\n").unwrap();
        let segments = |dir: &Path| -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| is_segment_file(n))
                .collect();
            v.sort();
            v
        };
        let old_segments = segments(idxd.path());
        assert!(!old_segments.is_empty(), "the old index wrote a segment");

        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        assert!(index.search("anything", &o(false)).unwrap().is_empty());
        let left: Vec<String> =
            segments(idxd.path()).into_iter().filter(|s| old_segments.contains(s)).collect();
        assert!(left.is_empty(), "old segment files left behind: {left:?}");
        assert_eq!(std::fs::read(idxd.path().join(VECTOR_CACHE)).unwrap(), b"cached vectors");
        assert_eq!(std::fs::read(idxd.path().join("audit.jsonl")).unwrap(), b"{}\n");
        // and it is a working index of the current schema
        let mut w = index.writer().unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        let store = Store::open(store_dir.path()).unwrap();
        store.upsert(entry("fresh-note", "Fresh", "a fresh note"), "2026-07-20").unwrap();
        index.reindex(&mut w, &store).unwrap();
        assert_eq!(index.search("fresh", &o(false)).unwrap()[0].key, "fresh-note");
    }

    // without a readable .managed.json the segments are found by their names
    #[test]
    fn a_rebuild_without_the_managed_list_finds_segments_by_name() {
        let idxd = tempfile::tempdir().unwrap();
        let seg = "0123456789abcdef0123456789abcdef.idx";
        std::fs::write(idxd.path().join(seg), b"x").unwrap();
        std::fs::write(idxd.path().join("meta.json"), b"{}").unwrap();
        std::fs::write(idxd.path().join(".managed.json"), b"not json").unwrap();
        std::fs::write(idxd.path().join("audit.jsonl"), b"{}\n").unwrap();
        remove_tantivy_files(idxd.path()).unwrap();
        assert!(!idxd.path().join(seg).exists());
        assert!(!idxd.path().join("meta.json").exists());
        assert!(idxd.path().join("audit.jsonl").exists());
        assert!(!is_segment_file("audit.jsonl"));
        assert!(!is_segment_file("0123456789abcdef0123456789abcdef"));
        // a file that only borrows the id shape is not a segment
        assert!(!is_segment_file("0123456789abcdef0123456789abcdef.jsonl"));
        assert!(!is_segment_file("0123456789abcdef0123456789abcdef.7.idx"));
        assert!(is_segment_file("0123456789abcdef0123456789abcdef.12.del"));
        assert!(!is_segment_file("0123456789abcdef0123456789abcdef.del"));
        assert!(!is_segment_file("0123456789abcdef0123456789abcdef.12.backup.del"));
        assert!(is_segment_file("0123456789abcdef0123456789abcdef.fieldnorm"));
    }

    #[test]
    fn title_ranks_above_body() {
        let (index, _d, _i) = mini(&[
            ("in-body", "totally different", "terraform is mentioned in the body"),
            ("in-title", "terraform config", "nothing special here"),
        ]);
        let hits = index.search("terraform", &o(false)).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].key, "in-title", "title hit must rank first");
    }

    #[test]
    fn as_of_returns_the_version_that_was_current_then() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();

        store.upsert(entry("svc", "Service", "the port is 8080"), "2026-07-19").unwrap();
        // git timestamps are whole seconds, so two versions written inside one
        // second are genuinely indistinguishable by time - see as_of_is_second_granular.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let mid = chrono::Utc::now().timestamp();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        store.upsert(entry("svc", "Service", "the port is 9090"), "2026-07-21").unwrap();

        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        // head: today's answer
        let hits = index.search("port", &o(false)).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].body.contains("9090"), "head must be current: {}", hits[0].body);

        // as_of before the change: the value that was true then, exactly one doc
        let opts = SearchOpts { as_of: Some(mid), limit: 10, ..Default::default() };
        let hits = index.search("port", &opts).unwrap();
        assert_eq!(hits.len(), 1, "as_of must collapse to one version per key");
        assert!(hits[0].body.contains("8080"), "as_of must be the superseded value: {}", hits[0].body);
        assert!(!hits[0].is_head);

        // as_of after everything: back to the current value, still one doc
        let opts = SearchOpts {
            as_of: Some(chrono::Utc::now().timestamp() + 60),
            limit: 10,
            ..Default::default()
        };
        let hits = index.search("port", &opts).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].body.contains("9090"));
    }

    #[test]
    fn as_of_before_an_entry_existed_does_not_find_it() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let before = chrono::Utc::now().timestamp() - 3600;
        store.upsert(entry("svc", "Service", "the port is 8080"), "2026-07-19").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let opts = SearchOpts { as_of: Some(before), limit: 10, ..Default::default() };
        assert!(index.search("port", &opts).unwrap().is_empty(), "an entry cannot predate itself");
    }

    /// A key with a long history must not crowd the result with its own
    /// superseded versions - that is the whole reason the collapse exists.
    #[test]
    fn as_of_collapses_a_busy_key_to_one_row() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        for i in 0..8 {
            store
                .upsert(entry("busy", "Busy", &format!("shared token, revision {i}")), "2026-07-20")
                .unwrap();
        }
        store.upsert(entry("other", "Other", "shared token, elsewhere"), "2026-07-20").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let opts = SearchOpts {
            as_of: Some(chrono::Utc::now().timestamp() + 60),
            limit: 10,
            ..Default::default()
        };
        let hits = index.search("shared token", &opts).unwrap();
        let keys: Vec<&str> = hits.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(hits.len(), 2, "one row per key, got {keys:?}");
        assert!(keys.contains(&"busy") && keys.contains(&"other"), "{keys:?}");
        let busy = hits.iter().find(|h| h.key == "busy").unwrap();
        assert!(busy.body.contains("revision 7"), "newest surviving version wins: {}", busy.body);
    }

    /// Honest about the resolution of the thing: git commits carry whole
    /// seconds, so two versions written inside one second cannot be told apart
    /// by as_of, and the later one wins. Benchmarks built on as_of must skip
    /// transitions whose neighbours share a timestamp.
    #[test]
    fn as_of_is_second_granular() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        store.upsert(entry("svc", "Service", "value one"), "2026-07-19").unwrap();
        store.upsert(entry("svc", "Service", "value two"), "2026-07-20").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let versions = store.history("svc").unwrap();
        let opts = SearchOpts {
            as_of: Some(store.rev_time(&versions[0].sha).unwrap().unwrap()),
            limit: 10,
            ..Default::default()
        };
        let hits = index.search("value", &opts).unwrap();
        assert_eq!(hits.len(), 1, "still exactly one row per key");
        assert!(hits[0].body.contains("value two"), "a tie resolves to the later version");
    }

    /// The snapshot is chosen before it is searched. A version that was already
    /// superseded at T must not answer for its key just because it still says
    /// the word - or still carries the status - that the version current at T
    /// no longer does.
    #[test]
    fn as_of_never_answers_from_a_version_already_superseded_at_that_instant() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();

        store.upsert(entry("svc", "Service", "runs on legacyhost"), "2026-07-19").unwrap();
        let mut inc = entry("inc-1", "Outage", "the api was down");
        inc.kind = "incident".into();
        inc.service = "api".into();
        inc.status = "open".into();
        store.upsert(inc.clone(), "2026-07-19").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        store.upsert(entry("svc", "Service", "runs on newhost"), "2026-07-20").unwrap();
        inc.status = "resolved".into();
        store.upsert(inc, "2026-07-20").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let after_both = chrono::Utc::now().timestamp();

        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        // the word was removed by the version current at T: no answer, not the old one
        let at = |q: &str, status: Option<&str>| {
            let opts = SearchOpts {
                as_of: Some(after_both),
                status: status.map(String::from),
                limit: 10,
                ..Default::default()
            };
            index.search(q, &opts).unwrap()
        };
        assert!(
            at("legacyhost", None).is_empty(),
            "a superseded version must not answer: {:?}",
            at("legacyhost", None).iter().map(|h| &h.body).collect::<Vec<_>>()
        );
        let hits = at("newhost", None);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].body.contains("newhost"));

        // the same for a filter: the incident was resolved by T, so it is not open at T
        assert!(at("", Some("open")).is_empty(), "status is read from the version current at T");
        let hits = at("", Some("resolved"));
        assert_eq!(hits.iter().map(|h| h.key.as_str()).collect::<Vec<_>>(), vec!["inc-1"]);
    }

    /// Documents and tombstones are read from one generation, even across a
    /// reindex that renumbers everything. The interleaving from the review: live
    /// write A (seq 1), delete A (2), write B (3), delete B (4); a rebuild gives
    /// A=1, B=2 with tombstones 1 and 2. A search that began before the rebuild
    /// must judge B(3) by the old tombstone (4), never by the new one (2), or a
    /// deleted entry comes back.
    #[test]
    fn as_of_pairs_documents_with_the_tombstones_of_their_own_generation() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let mut w = index.writer().unwrap();
        let now = chrono::Utc::now().timestamp();
        let created = |out: crate::store::UpsertOutcome| match out {
            crate::store::UpsertOutcome::Created(c) => c,
            _ => panic!("expected a creation"),
        };
        for key in ["a", "b"] {
            let c = created(store.upsert(entry(key, "Short lived", "a fact that was retracted"), "2026-07-19").unwrap());
            index.upsert_head(&mut w, &c.entry, &c.sha, c.committed_at).unwrap();
            index.commit_and_reload(&mut w).unwrap();
            store.delete(key).unwrap();
            index.delete_head(&mut w, key);
            index.retract(key, now);
            index.commit_and_reload(&mut w).unwrap();
        }
        let c = created(store.upsert(entry("kept", "Kept", "a fact that stays"), "2026-07-19").unwrap());
        index.upsert_head(&mut w, &c.entry, &c.sha, c.committed_at).unwrap();
        index.commit_and_reload(&mut w).unwrap();

        let opts = SearchOpts { as_of: Some(now + 3600), limit: 10, ..Default::default() };
        let keys = |hits: Vec<Hit>| hits.into_iter().map(|h| h.key).collect::<Vec<_>>();
        // a search that began before the rebuild holds the live generation …
        let before = index.generation();
        assert_eq!(keys(index.search_in(&before, "fact", None, &opts).unwrap()), vec!["kept"]);
        // … the rebuild renumbers every document and tombstone …
        index.reindex(&mut w, &store).unwrap();
        assert_ne!(
            before.tombstones, index.generation().tombstones,
            "the rebuild must have renumbered, or this test proves nothing"
        );
        // … and the old search still finishes against its own pair, as a new one does
        assert_eq!(keys(index.search_in(&before, "fact", None, &opts).unwrap()), vec!["kept"]);
        assert_eq!(keys(index.search("fact", &opts).unwrap()), vec!["kept"]);
    }

    /// A retracted knowledge entry stops existing at the instant of its deletion:
    /// before it the snapshot has it, after it nothing does - until it is written
    /// again. An archived incident is not a retraction; it stays findable at its
    /// last version, as it does at head.
    #[test]
    fn as_of_forgets_retracted_knowledge_from_the_instant_of_its_deletion() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let pause = || std::thread::sleep(std::time::Duration::from_millis(1100));

        store.upsert(entry("gone", "Gone", "an ephemeral fact"), "2026-07-19").unwrap();
        let mut inc = entry("inc-old", "Old outage", "the queue was stuck");
        inc.kind = "incident".into();
        inc.service = "queue".into();
        inc.status = "resolved".into();
        store.upsert(inc, "2026-07-19").unwrap();
        pause();
        let while_alive = chrono::Utc::now().timestamp();
        pause();
        store.delete("gone").unwrap();
        store.archive("inc-old").unwrap();
        pause();
        let after_deletion = chrono::Utc::now().timestamp();

        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();
        let at = |q: &str, t: i64| {
            let opts = SearchOpts { as_of: Some(t), limit: 10, ..Default::default() };
            index.search(q, &opts).unwrap()
        };
        assert_eq!(at("ephemeral", while_alive).len(), 1, "it existed then");
        assert!(at("ephemeral", after_deletion).is_empty(), "retracted: no current version at T");
        assert_eq!(at("queue", after_deletion).len(), 1, "archived is not retracted");

        // written again with the very same text: a new version, current from then on
        pause();
        store.upsert(entry("gone", "Gone", "an ephemeral fact"), "2026-07-22").unwrap();
        index.reindex(&mut w, &store).unwrap();
        assert!(at("ephemeral", after_deletion).is_empty(), "still gone at the earlier instant");
        assert_eq!(at("ephemeral", chrono::Utc::now().timestamp() + 60).len(), 1, "back since the rewrite");
    }

    #[test]
    fn history_search_no_duplicates() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        store.upsert(entry("k", "t", "common word, first version"), "2026-07-19").unwrap();
        store.upsert(entry("k", "t", "common word, second version"), "2026-07-20").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        // history=true: exactly the versions (2), no head-world duplicate of current
        let hits = index.search("common", &o(true)).unwrap();
        assert_eq!(hits.len(), 2, "duplicates: {:?}", hits.iter().map(|h| &h.sha).collect::<Vec<_>>());
        assert!(hits.iter().all(|h| !h.is_head));
        let shas: std::collections::HashSet<_> = hits.iter().map(|h| h.sha.clone()).collect();
        assert_eq!(shas.len(), 2);
        // head: exactly one current
        let hits = index.search("common", &o(false)).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].is_head);
    }

    // --- tags: AND semantics and case-insensitivity ---
    #[test]
    fn multi_tag_and_semantics() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let mut e = entry("k", "t", "body");
        e.tags = vec!["NATS".into(), "Infra".into()];
        store.upsert(e, "2026-07-20").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let search_tags = |tags: &[&str]| {
            index
                .search("", &SearchOpts {
                    tags: tags.iter().map(|s| s.to_string()).collect(),
                    limit: 10,
                    ..Default::default()
                })
                .unwrap()
                .len()
        };
        assert_eq!(search_tags(&["nats"]), 1, "case must not matter");
        assert_eq!(search_tags(&["NATS", "infra"]), 1, "both tags present");
        assert_eq!(search_tags(&["nats", "prod"]), 0, "AND: prod is absent");
        assert_eq!(search_tags(&["prod"]), 0);
    }

    // A tag is a topic label; free-text search must honour it even when the
    // word never appears in the prose — otherwise you can only find a tag you
    // already guessed.
    #[test]
    fn tags_are_searchable_as_text() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let mut e = entry("probe", "Nothing to see", "This body talks about apples and bicycles.");
        e.tags = vec!["kubernetes".into(), "multi-word-tag".into()];
        store.upsert(e, "2026-07-20").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        assert_eq!(index.search("kubernetes", &o(false)).unwrap().len(), 1, "tag must be findable");
        assert_eq!(index.search("multi word tag", &o(false)).unwrap().len(), 1, "dashed tag tokenized");
        assert!(index.search("postgres", &o(false)).unwrap().is_empty(), "no false positives");
    }

    // The key itself carries meaning; "nats streams" should reach nats-streams
    // even when the prose never spells it out.
    #[test]
    fn key_is_searchable_tokenized() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        store
            .upsert(entry("orders-api-deploy", "Shipping notes", "Ships through the pipeline."), "2026-07-20")
            .unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        assert_eq!(index.search("orders api", &o(false)).unwrap().len(), 1);
        assert_eq!(index.search("orders-api-deploy", &o(false)).unwrap().len(), 1);
    }

    #[test]
    fn sort_by_recent_overrides_relevance() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        // "shared" appears twice in the older entry, so relevance favours it
        store
            .upsert(entry("older", "Shared shared topic", "shared shared shared word"), "2026-07-19")
            .unwrap();
        store.upsert(entry("newer", "Later note", "shared word once"), "2026-07-20").unwrap();
        let mut w = index.writer().unwrap();
        index.reindex(&mut w, &store).unwrap();

        let by_score = index.search("shared", &o(false)).unwrap();
        assert_eq!(by_score[0].key, "older", "relevance should favour the denser match");

        let by_time = index
            .search("shared", &SearchOpts { tags: vec![], history: false, limit: 10, recent: true, ..Default::default() })
            .unwrap();
        assert_eq!(by_time[0].key, "newer", "recent sort must put the latest commit first");
    }

    // A burst of writes lands within one git-time second (1s granularity), so
    // committed_at ties; recent order must still be exact insertion order —
    // both incrementally and after a full reindex.
    #[test]
    fn recent_sort_stable_within_one_second() {
        let data = tempfile::tempdir().unwrap();
        let idxd = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idxd.path()).unwrap();
        let mut w = index.writer().unwrap();
        for i in 0..6 {
            let out = store.upsert(entry(&format!("burst-{i}"), "t", "same body"), &format!("2026-07-22T00:00:0{i}Z")).unwrap();
            let c = match out {
                crate::store::UpsertOutcome::Created(c) => c,
                _ => panic!(),
            };
            index.upsert_head(&mut w, &c.entry, &c.sha, c.committed_at).unwrap();
        }
        index.commit_and_reload(&mut w).unwrap();
        let opts = SearchOpts { limit: 10, recent: true, ..Default::default() };
        let keys = |index: &SearchIndex| -> Vec<String> {
            index.search("", &opts).unwrap().into_iter().map(|h| h.key).collect()
        };
        let want: Vec<String> = (0..6).rev().map(|i| format!("burst-{i}")).collect();
        assert_eq!(keys(&index), want, "incremental path");
        index.reindex(&mut w, &store).unwrap();
        assert_eq!(keys(&index), want, "after full reindex");
    }

    #[test]
    fn limit_respected() {
        let docs: Vec<(String, String, String)> = (0..7)
            .map(|i| (format!("k-{i}"), format!("title {i}"), "the same body about the service".to_string()))
            .collect();
        let refs: Vec<(&str, &str, &str)> =
            docs.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())).collect();
        let (index, _d, _i) = mini(&refs);
        for limit in [1, 3, 7, 50] {
            let hits = index
                .search("service", &SearchOpts { limit, ..Default::default() })
                .unwrap();
            assert_eq!(hits.len(), limit.min(7), "limit={limit}");
        }
    }

    #[test]
    fn search_head_and_history() {
        let data = tempfile::tempdir().unwrap();
        let idx_dir = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let index = SearchIndex::open_or_create(idx_dir.path()).unwrap();
        let mut w = index.writer().unwrap();

        // only v1 says "replicas" — the stem check below needs it
        store
            .upsert(entry("nats-streams", "NATS: CreateOrUpdateStream", "Always set the replicas through CreateOrUpdateStream."), "2026-07-19")
            .unwrap();
        store
            .upsert(entry("nats-streams", "NATS: CreateOrUpdateStream", "New rule: config moved to terraform."), "2026-07-20")
            .unwrap();
        let (heads, hist) = index.reindex(&mut w, &store).unwrap();
        assert_eq!(heads, 1);
        assert_eq!(hist, 2);

        let opts = |history| SearchOpts { tags: vec![], history, limit: 10, ..Default::default() };

        // stem: "replica" matches "replicas" from the old version → history only
        let old_only = index.search("replica", &opts(false)).unwrap();
        assert!(old_only.is_empty(), "old text must not be found in HEAD");
        let old_hist = index.search("replica", &opts(true)).unwrap();
        assert_eq!(old_hist.len(), 1);
        assert!(!old_hist[0].is_head);

        // current text is found in HEAD, sha is set
        let head = index.search("terraform config", &opts(false)).unwrap();
        assert_eq!(head.len(), 1);
        assert!(head[0].is_head);
        assert_eq!(head[0].sha.len(), 40);

        // tag filter
        let tagged = index
            .search("nats", &SearchOpts { tags: vec!["infra".into()], history: false, limit: 10, recent: false, ..Default::default() })
            .unwrap();
        assert_eq!(tagged.len(), 1);
        let missing = index
            .search("nats", &SearchOpts { tags: vec!["absent".into()], history: false, limit: 10, recent: false, ..Default::default() })
            .unwrap();
        assert!(missing.is_empty());

        // incremental upsert without a full reindex
        let out = store.upsert(entry("orders-api", "orders_api deploys", "Deploys go through the pipeline only."), "2026-07-20").unwrap();
        let c = match out {
            crate::store::UpsertOutcome::Created(c) => c,
            _ => panic!(),
        };
        index.upsert_head(&mut w, &c.entry, &c.sha, c.committed_at).unwrap();
        index.commit_and_reload(&mut w).unwrap();
        let found = index.search("pipeline deploys", &opts(false)).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "orders-api");
    }
}
