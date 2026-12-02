//! plait-kernel: Domain-agnostic CoW session state, typed value system,
//! and trait boundary (`DomainKernel` + `DomainItem`) for stripped headless apps.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;

const MAX_ASSET_BYTES: usize = 32 * 1024 * 1024;
const MAX_UNDO_HISTORY: usize = 32;

#[derive(Debug, Error)]
pub enum KernelError {
    #[error("item '{0}' not found")]
    NotFound(String),
    #[error("invalid item '{0}'")]
    InvalidItem(String),
    #[error("snapshot '{0}' not found")]
    SnapshotNotFound(String),
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("asset '{0}' not found")]
    AssetNotFound(String),
    #[error("host filesystem import is disabled")]
    FsImportDisabled,
    #[error("export error: {0}")]
    Export(String),
}

/// Any domain object stored in a transactional `Session` (mesh, 2D canvas, document, AST, ...).
pub trait DomainItem: Clone + Send + Sync + 'static {
    fn invariants(&self) -> Value;
    fn summary(&self) -> String;
    fn is_valid(&self) -> bool;
}

/// Typed value passed across `plait-lang` expressions and `DomainKernel` calls.
#[derive(Debug, Clone)]
pub enum Val<T> {
    Num(f64),
    Bool(bool),
    Str(String),
    List(Vec<Val<T>>),
    Item(T),
}

impl<T: Clone> Val<T> {
    pub fn as_num(&self, ctx: &str) -> Result<f64, String> {
        match self {
            Val::Num(n) => Ok(*n),
            _ => Err(format!("{ctx}: expected number")),
        }
    }

    pub fn as_bool(&self, ctx: &str) -> Result<bool, String> {
        match self {
            Val::Bool(b) => Ok(*b),
            Val::Num(n) => Ok(*n != 0.0),
            _ => Err(format!("{ctx}: expected bool")),
        }
    }

    pub fn as_str(&self, ctx: &str) -> Result<&str, String> {
        match self {
            Val::Str(s) => Ok(s.as_str()),
            _ => Err(format!("{ctx}: expected string")),
        }
    }

    pub fn as_vec2(&self, ctx: &str) -> Result<[f64; 2], String> {
        match self {
            Val::List(v) if v.len() == 2 => Ok([v[0].as_num(ctx)?, v[1].as_num(ctx)?]),
            _ => Err(format!("{ctx}: expected 2-tuple (x, y)")),
        }
    }

    pub fn as_vec2_list(&self, ctx: &str) -> Result<Vec<[f64; 2]>, String> {
        match self {
            Val::List(items) => items.iter().map(|it| it.as_vec2(ctx)).collect(),
            _ => Err(format!("{ctx}: expected list of (x, y) pairs")),
        }
    }

    pub fn as_item(&self, ctx: &str) -> Result<T, String> {
        match self {
            Val::Item(item) => Ok(item.clone()),
            _ => Err(format!("{ctx}: expected domain item")),
        }
    }
}

/// Validate and convert a finite non-negative number to `usize`.
pub fn non_neg_usize(v: f64, name: &str, ctx: &str) -> Result<usize, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!("{ctx}: '{name}' must be non-negative (got {v})"));
    }
    Ok(v as usize)
}

#[derive(Debug, Clone, Default)]
pub struct ExportOpts {
    pub size: usize,
    pub bundle: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    pub ok: bool,
    pub elapsed_ms: f64,
    pub items: BTreeMap<String, Value>,
    pub diff: String,
    pub notes: Vec<String>,
    pub text: String,
}

#[derive(Debug, Clone)]
struct Snapshot<T> {
    items: BTreeMap<String, Arc<T>>,
    last_modified: Option<String>,
}

/// Transactional Copy-on-Write session holding named `Arc<T>` items, snapshots, and sandbox caps.
#[derive(Debug, Clone)]
pub struct Session<T: DomainItem> {
    items: BTreeMap<String, Arc<T>>,
    last_modified: Option<String>,
    snapshots: BTreeMap<String, Snapshot<T>>,
    undo_stack: Vec<Snapshot<T>>,
    pub strict_mode: bool,
    pub allow_fs_import: bool,
    pub max_statements: usize,
    assets: BTreeMap<String, Vec<u8>>,
    notes: Vec<String>,
}

impl<T: DomainItem> Default for Session<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: DomainItem> Session<T> {
    pub fn new() -> Self {
        Self {
            items: BTreeMap::new(),
            last_modified: None,
            snapshots: BTreeMap::new(),
            undo_stack: Vec::new(),
            strict_mode: true,
            allow_fs_import: true,
            max_statements: 4_096,
            assets: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    pub fn set_item(&mut self, name: impl Into<String>, item: T) -> Result<(), KernelError> {
        let name = name.into();
        if self.strict_mode && !item.is_valid() {
            return Err(KernelError::InvalidItem(name));
        }
        self.items.insert(name.clone(), Arc::new(item));
        self.last_modified = Some(name);
        Ok(())
    }

    pub fn get_item(&self, name: &str) -> Result<&Arc<T>, KernelError> {
        self.items
            .get(name)
            .ok_or_else(|| KernelError::NotFound(name.to_string()))
    }

    pub fn remove_item(&mut self, name: &str) -> Result<(), KernelError> {
        if self.items.remove(name).is_none() {
            return Err(KernelError::NotFound(name.to_string()));
        }
        if self.last_modified.as_deref() == Some(name) {
            self.last_modified = self.items.keys().next_back().cloned();
        }
        Ok(())
    }

    pub fn item_names(&self) -> Vec<String> {
        self.items.keys().cloned().collect()
    }

    pub fn last_modified(&self) -> Option<&str> {
        self.last_modified.as_deref()
    }

    /// Resolve explicit target name, falling back to `last_modified` or sole item.
    pub fn resolve_target(&self, target: Option<&str>) -> Result<(&str, &Arc<T>), KernelError> {
        if let Some(name) = target.filter(|s| !s.is_empty()) {
            let (k, v) = self
                .items
                .get_key_value(name)
                .ok_or_else(|| KernelError::NotFound(name.to_string()))?;
            return Ok((k.as_str(), v));
        }
        if let Some(ref last) = self.last_modified {
            if let Some(item) = self.items.get(last) {
                return Ok((last.as_str(), item));
            }
        }
        if let Some((k, v)) = self.items.iter().next_back() {
            return Ok((k.as_str(), v));
        }
        Err(KernelError::NotFound("no items in session".into()))
    }

    pub fn summaries(&self) -> BTreeMap<String, String> {
        self.items
            .iter()
            .map(|(k, v)| (k.clone(), v.summary()))
            .collect()
    }

    pub fn checkpoint(&mut self, tag: impl Into<String>) {
        self.snapshots.insert(
            tag.into(),
            Snapshot {
                items: self.items.clone(),
                last_modified: self.last_modified.clone(),
            },
        );
    }

    pub fn rollback(&mut self, tag: &str) -> Result<(), KernelError> {
        let snap = self
            .snapshots
            .get(tag)
            .cloned()
            .ok_or_else(|| KernelError::SnapshotNotFound(tag.to_string()))?;
        self.items = snap.items;
        self.last_modified = snap.last_modified;
        Ok(())
    }

    pub fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(Snapshot {
            items: self.items.clone(),
            last_modified: self.last_modified.clone(),
        });
    }

    pub fn undo(&mut self) -> Result<(), KernelError> {
        let snap = self.undo_stack.pop().ok_or(KernelError::NothingToUndo)?;
        self.items = snap.items;
        self.last_modified = snap.last_modified;
        Ok(())
    }

    pub fn reset(&mut self) {
        self.items.clear();
        self.last_modified = None;
        self.snapshots.clear();
        self.undo_stack.clear();
        self.notes.clear();
    }

    pub fn insert_asset(&mut self, key: impl Into<String>, bytes: Vec<u8>) {
        self.assets.insert(key.into(), bytes);
    }

    pub fn load_asset_bytes(&self, key_or_path: &str) -> Result<Vec<u8>, KernelError> {
        if let Some(bytes) = self.assets.get(key_or_path) {
            return Ok(bytes.clone());
        }
        if !self.allow_fs_import {
            return Err(KernelError::FsImportDisabled);
        }
        let path = Path::new(key_or_path);
        let meta = std::fs::metadata(path).map_err(|_| KernelError::AssetNotFound(key_or_path.to_string()))?;
        if meta.len() as usize > MAX_ASSET_BYTES {
            return Err(KernelError::Export(format!("asset '{key_or_path}' exceeds {MAX_ASSET_BYTES} bytes")));
        }
        std::fs::read(path).map_err(|_| KernelError::AssetNotFound(key_or_path.to_string()))
    }

    pub fn push_note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }

    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    pub fn observe(
        &mut self,
        elapsed_ms: f64,
        prev_summaries: Option<&BTreeMap<String, String>>,
    ) -> Observation {
        let mut items_map = BTreeMap::new();
        let mut all_valid = true;
        let mut lines = Vec::new();
        let mut diffs = Vec::new();

        for (name, item) in &self.items {
            let valid = item.is_valid();
            if !valid {
                all_valid = false;
            }
            let sum = item.summary();
            items_map.insert(name.clone(), item.invariants());
            lines.push(format!("- {name}: {sum}"));

            if let Some(prev) = prev_summaries {
                match prev.get(name) {
                    None => diffs.push(format!("+{name}")),
                    Some(old) if old != &sum => diffs.push(format!("~{name}")),
                    _ => {}
                }
            }
        }

        if let Some(prev) = prev_summaries {
            for old_name in prev.keys() {
                if !self.items.contains_key(old_name) {
                    diffs.push(format!("-{old_name}"));
                }
            }
        }

        let notes = self.take_notes();
        let diff_str = if diffs.is_empty() {
            "none".into()
        } else {
            diffs.join(" ")
        };

        let status = if all_valid { "OK" } else { "WARN" };
        let mut text = format!("{status} [{elapsed_ms:.2}ms] items={}", self.items.len());
        for l in lines {
            text.push('\n');
            text.push_str(&l);
        }
        if prev_summaries.is_some() {
            text.push_str("\ndiff: ");
            text.push_str(&diff_str);
        }
        for n in &notes {
            text.push_str("\nnote: ");
            text.push_str(n);
        }

        Observation {
            ok: all_valid,
            elapsed_ms,
            items: items_map,
            diff: diff_str,
            notes,
            text,
        }
    }
}

/// Evaluation context passed into domain constructors and pipeline operators.
pub struct EvalCtx<'a, T: DomainItem> {
    pub session: &'a mut Session<T>,
    pub line: usize,
}

/// Core trait implemented once per stripped headless application domain.
pub trait DomainKernel: Send + Sync + 'static {
    type Item: DomainItem;

    fn name(&self) -> &'static str;
    fn spec(&self) -> &'static str;
    fn spec_gbnf(&self) -> &'static str;
    fn spec_topic(&self, topic: &str) -> Result<&'static str, String>;

    /// Declare operator names that can also be called functionally (`op(item, ...)`).
    fn is_op(&self, _name: &str) -> bool {
        false
    }

    /// Declare bare identifier keywords (e.g. `x`, `y`, `center`, `top`) treated as strings.
    fn is_keyword(&self, _id: &str) -> bool {
        false
    }

    fn eval_ctor(
        &self,
        name: &str,
        pos: &[Val<Self::Item>],
        kw: &HashMap<String, Val<Self::Item>>,
        ctx: &mut EvalCtx<'_, Self::Item>,
    ) -> Result<Val<Self::Item>, String>;

    fn apply_op(
        &self,
        item: Self::Item,
        op: &str,
        pos: &[Val<Self::Item>],
        kw: &HashMap<String, Val<Self::Item>>,
        ctx: &mut EvalCtx<'_, Self::Item>,
    ) -> Result<Self::Item, String>;

    fn export_bytes(
        &self,
        session: &Session<Self::Item>,
        format: &str,
        target: Option<&str>,
        opts: &ExportOpts,
    ) -> Result<Vec<u8>, String>;

    fn content_type(&self, format: &str) -> &'static str {
        match format {
            "svg" => "image/svg+xml",
            "json" => "application/json; charset=utf-8",
            "png" => "image/png",
            "txt" => "text/plain; charset=utf-8",
            _ => "application/octet-stream",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug, Clone, PartialEq)]
    struct DummyItem {
        size: f64,
    }

    impl DomainItem for DummyItem {
        fn invariants(&self) -> Value {
            json!({ "size": self.size, "valid": self.is_valid() })
        }

        fn summary(&self) -> String {
            format!("size={:.2} valid={}", self.size, self.is_valid())
        }

        fn is_valid(&self) -> bool {
            self.size.is_finite() && self.size > 0.0
        }
    }

    #[test]
    fn test_session_cow_checkpoint_rollback_and_undo() {
        let mut session = Session::new();
        session.push_undo();
        session.set_item("a", DummyItem { size: 2.0 }).unwrap();
        session.checkpoint("v1");

        let prev = session.summaries();
        session.push_undo();
        session.set_item("b", DummyItem { size: 4.0 }).unwrap();
        let obs = session.observe(1.0, Some(&prev));
        assert!(obs.ok);
        assert_eq!(obs.diff, "+b");

        session.rollback("v1").unwrap();
        assert_eq!(session.item_names(), vec!["a"]);

        session.set_item("c", DummyItem { size: 3.0 }).unwrap();
        session.undo().unwrap();
        assert_eq!(session.item_names(), vec!["a"]);
    }

    #[test]
    fn test_strict_mode_and_fs_sandbox() {
        let mut session = Session::new();
        assert!(session.set_item("bad", DummyItem { size: -1.0 }).is_err());

        session.strict_mode = false;
        assert!(session.set_item("bad", DummyItem { size: -1.0 }).is_ok());
        assert!(!session.observe(0.0, None).ok);

        session.allow_fs_import = false;
        session.insert_asset("mem.txt", b"hello".to_vec());
        assert_eq!(session.load_asset_bytes("mem.txt").unwrap(), b"hello");
        assert!(matches!(
            session.load_asset_bytes("/etc/hosts"),
            Err(KernelError::FsImportDisabled)
        ));
    }
}
