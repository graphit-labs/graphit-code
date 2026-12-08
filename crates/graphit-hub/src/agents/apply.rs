//! Merge rendered host files into the project. Graphit owns only its marked blocks, keys,
//! entries and files; everything else in a file is kept byte for byte. A piece the user
//! edited since Graphit wrote it is reported as a conflict and left alone.
use super::files::{Format, HostFile};
use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// What one install or removal changed.
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Report {
    pub changed: Vec<PathBuf>,
    pub unchanged: Vec<PathBuf>,
    pub conflicts: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Kind {
    Block,
    Key {
        json: bool,
        path: Vec<String>,
    },
    Entries {
        json: bool,
        parent: Vec<String>,
        marker: String,
        /// Top-level keys Graphit set only because they were missing (Cursor's `version`).
        #[serde(default)]
        defaults: Vec<String>,
    },
    File,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    path: PathBuf,
    kind: Kind,
    hash: String,
    owners: BTreeSet<String>,
}

/// Ownership records for one scope (a project, or the user's global configuration).
#[derive(Default, Serialize, Deserialize)]
pub struct State {
    #[serde(skip)]
    file: PathBuf,
    records: BTreeMap<String, Record>,
}
impl State {
    pub fn load(file: &Path) -> io::Result<Self> {
        let mut state: Self = match fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error),
        };
        state.file = file.to_owned();
        Ok(state)
    }
    pub fn save(&self) -> io::Result<()> {
        if self.records.is_empty() {
            return match fs::remove_file(&self.file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let mut bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        bytes.push(b'\n');
        write(&self.file, &bytes, false)
    }
    /// Agents with at least one record in this scope.
    pub fn owners(&self) -> BTreeSet<String> {
        self.records
            .values()
            .flat_map(|record| record.owners.iter().cloned())
            .collect()
    }
}

/// JSON text with object keys sorted, so equal values compare equal whatever the
/// key order a parser produced.
fn canonical(value: &Value) -> String {
    fn sort(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let sorted: BTreeMap<_, _> =
                    map.iter().map(|(k, v)| (k.clone(), sort(v))).collect();
                Value::Object(sorted.into_iter().collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(sort).collect()),
            other => other.clone(),
        }
    }
    sort(value).to_string()
}
fn hash(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}
fn id(path: &Path, kind: &Kind) -> String {
    let suffix = match kind {
        Kind::Block => "block".to_owned(),
        Kind::Key { path, .. } => format!("key:{}", path.join("\u{1f}")),
        Kind::Entries { parent, marker, .. } => {
            format!("entries:{}:{marker}", parent.join("\u{1f}"))
        }
        Kind::File => "file".to_owned(),
    };
    format!("{}#{suffix}", path.display())
}

/// Install `files`. `owners` and `states` are per scope: the project, then global files
/// (absolute paths). Pieces an owner installed before and no longer renders are removed
/// unless another owner still uses them.
pub fn install(
    root: &Path,
    brand: &str,
    owners: [&str; 2],
    files: &[HostFile],
    states: &mut [&mut State; 2],
) -> io::Result<Report> {
    let mut report = Report::default();
    let mut wanted = BTreeSet::new();
    for file in files {
        let path = file.path().to_owned();
        let scope = usize::from(path.is_absolute());
        let owner = owners[scope];
        let state = &mut *states[scope];
        for (kind, desired) in pieces(file) {
            let key = id(&path, &kind);
            wanted.insert(key.clone());
            let previous = state.records.get(&key).map(|record| record.hash.clone());
            let outcome = edit(root, brand, file, &kind, desired.as_deref(), previous)?;
            report.push(&path, outcome);
            if outcome == Outcome::Conflict {
                continue;
            }
            let record = state.records.entry(key).or_insert_with(|| Record {
                path: path.clone(),
                kind: kind.clone(),
                hash: String::new(),
                owners: BTreeSet::new(),
            });
            record.hash = desired.as_deref().map(hash).unwrap_or_default();
            record.owners.insert(owner.to_owned());
        }
    }
    for (state, owner) in states.iter_mut().zip(owners) {
        release(
            root,
            brand,
            owner,
            |key| wanted.contains(key),
            state,
            &mut report,
        )?;
    }
    report.dedup();
    Ok(report)
}

/// The value at `key` in a project-relative structured file, `None` when the file or the
/// key is absent. Comments and trailing commas are accepted in JSON, as agents accept them.
pub fn read(root: &Path, file: &Path, format: Format, key: &[String]) -> io::Result<Option<Value>> {
    let text = match fs::read_to_string(root.join(file)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Document::parse(format == Format::Json, &text)?.get(key)
}

/// Remove everything the owners installed that no other owner still uses.
pub fn remove(
    root: &Path,
    brand: &str,
    owners: [&str; 2],
    states: &mut [&mut State; 2],
) -> io::Result<Report> {
    let mut report = Report::default();
    for (state, owner) in states.iter_mut().zip(owners) {
        release(root, brand, owner, |_| false, state, &mut report)?;
    }
    report.dedup();
    Ok(report)
}

fn release(
    root: &Path,
    brand: &str,
    owner: &str,
    keep: impl Fn(&str) -> bool,
    state: &mut State,
    report: &mut Report,
) -> io::Result<()> {
    let stale: Vec<_> = state
        .records
        .iter()
        .filter(|(key, record)| record.owners.contains(owner) && !keep(key))
        .map(|(key, _)| key.clone())
        .collect();
    for key in stale {
        let record = state.records.get_mut(&key).expect("record");
        record.owners.remove(owner);
        if !record.owners.is_empty() {
            continue;
        }
        let record = state.records.remove(&key).expect("record");
        let file = match &record.kind {
            Kind::Block => HostFile::Block {
                path: record.path.clone(),
                body: String::new(),
            },
            Kind::File => HostFile::File {
                path: record.path.clone(),
                content: String::new(),
                executable: false,
            },
            Kind::Key { json, .. } | Kind::Entries { json, .. } => HostFile::Keys {
                path: record.path.clone(),
                format: if *json { Format::Json } else { Format::Toml },
                keys: Vec::new(),
                defaults: Vec::new(),
            },
        };
        let outcome = edit(root, brand, &file, &record.kind, None, Some(record.hash))?;
        report.push(&record.path, outcome);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    Changed,
    Unchanged,
    Conflict,
}
impl Report {
    fn push(&mut self, path: &Path, outcome: Outcome) {
        let list = match outcome {
            Outcome::Changed => &mut self.changed,
            Outcome::Unchanged => &mut self.unchanged,
            Outcome::Conflict => &mut self.conflicts,
        };
        list.push(path.to_owned());
    }
    fn dedup(&mut self) {
        for list in [&mut self.changed, &mut self.conflicts] {
            list.sort();
            list.dedup();
        }
        self.unchanged.sort();
        self.unchanged.dedup();
        self.unchanged
            .retain(|path| !self.changed.contains(path) && !self.conflicts.contains(path));
    }
}

/// The ownership pieces of one host file with their desired canonical text.
fn pieces(file: &HostFile) -> Vec<(Kind, Option<String>)> {
    match file {
        HostFile::Block { body, .. } => vec![(Kind::Block, Some(body.clone()))],
        HostFile::File { content, .. } => vec![(Kind::File, Some(content.clone()))],
        HostFile::Keys { format, keys, .. } => keys
            .iter()
            .map(|(path, value)| {
                let kind = Kind::Key {
                    json: *format == Format::Json,
                    path: path.clone(),
                };
                (kind, Some(canonical(value)))
            })
            .collect(),
        HostFile::Entries {
            format,
            parent,
            marker,
            entries,
            defaults,
            ..
        } => {
            let kind = Kind::Entries {
                json: *format == Format::Json,
                parent: parent.clone(),
                marker: marker.clone(),
                defaults: defaults
                    .iter()
                    .filter_map(|(path, _)| path.first().cloned())
                    .collect(),
            };
            vec![(
                kind,
                Some(Value::from_iter(entries.iter().map(|(_, v)| v.clone())).to_string()),
            )]
        }
    }
}

/// Apply one piece, or remove it when `desired` is `None`.
fn edit(
    root: &Path,
    brand: &str,
    file: &HostFile,
    kind: &Kind,
    desired: Option<&str>,
    previous: Option<String>,
) -> io::Result<Outcome> {
    let path = root.join(file.path());
    let original = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let text = original.clone().unwrap_or_default();
    // A piece is ours to change when it is absent, still what Graphit wrote, or already
    // what Graphit wants. Marked blocks, and keys whose value mentions the brand, with no record
    // (a checkout whose files came with the repository) are adopted; foreign values and files are not.
    let owned = |current: Option<String>| match current {
        None => true,
        Some(current) => {
            Some(&current) == desired.map(str::to_owned).as_ref()
                || match previous.as_deref() {
                    Some(recorded) => hash(&current) == recorded,
                    None => match kind {
                        Kind::Block => true,
                        Kind::Key { .. } => current.contains(brand),
                        _ => false,
                    },
                }
        }
    };
    let updated = match kind {
        Kind::File => {
            if !owned(original.clone()) {
                return Ok(Outcome::Conflict);
            }
            match desired {
                Some(content) => Some(content.to_owned()),
                None => {
                    if original.is_some() {
                        fs::remove_file(&path)?;
                        prune_dirs(root, &path);
                        return Ok(Outcome::Changed);
                    }
                    return Ok(Outcome::Unchanged);
                }
            }
        }
        Kind::Block => {
            let (begin, end) = markers(brand);
            let current = block(&text, &begin, &end);
            if !owned(current.as_ref().map(|(_, body)| (*body).to_owned())) {
                return Ok(Outcome::Conflict);
            }
            let rest = match current {
                Some((range, _)) => {
                    let mut rest = text.clone();
                    rest.replace_range(range, "");
                    rest
                }
                None => text.clone(),
            };
            Some(match desired {
                Some(body) => with_block(&rest, &format!("{begin}\n{body}\n{end}\n")),
                None => tidy(&rest),
            })
        }
        Kind::Key { json, path: key } => {
            let mut document = Document::parse(*json, &text)?;
            if !owned(document.get(key)?.map(|value| canonical(&value))) {
                return Ok(Outcome::Conflict);
            }
            match desired {
                Some(value) => {
                    let value: Value = serde_json::from_str(value).map_err(io::Error::other)?;
                    document.set(key, &value)?;
                    if let HostFile::Keys { defaults, .. } = file {
                        document.defaults(defaults)?;
                    }
                }
                None => document.remove(key)?,
            }
            Some(document.render())
        }
        Kind::Entries {
            json,
            parent,
            marker,
            defaults,
        } => {
            let mut document = Document::parse(*json, &text)?;
            let entries = match file {
                HostFile::Entries { entries, .. } if desired.is_some() => entries.as_slice(),
                _ => &[],
            };
            document.replace_entries(parent, marker, entries)?;
            if let HostFile::Entries { defaults, .. } = file
                && desired.is_some()
            {
                document.defaults(defaults)?;
            }
            if desired.is_none() && document.only_keys(defaults) {
                Some(String::new())
            } else {
                Some(document.render())
            }
        }
    };
    let Some(updated) = updated else {
        return Ok(Outcome::Unchanged);
    };
    if Some(&updated) == original.as_ref() {
        return Ok(Outcome::Unchanged);
    }
    if updated.trim().is_empty() || updated.trim() == "{}" {
        if original.is_some() {
            fs::remove_file(&path)?;
            prune_dirs(root, &path);
            return Ok(Outcome::Changed);
        }
        return Ok(Outcome::Unchanged);
    }
    let executable = matches!(
        file,
        HostFile::File {
            executable: true,
            ..
        }
    );
    write(&path, updated.as_bytes(), executable)?;
    Ok(Outcome::Changed)
}

fn markers(brand: &str) -> (String, String) {
    (
        format!("<!-- {brand}:begin -->"),
        format!("<!-- {brand}:end -->"),
    )
}
/// The block's byte range (including its trailing newline) and body.
fn block<'t>(text: &'t str, begin: &str, end: &str) -> Option<(std::ops::Range<usize>, &'t str)> {
    let start = text.find(begin)?;
    let body_start = start + begin.len();
    let close = body_start + text[body_start..].find(end)?;
    let mut stop = close + end.len();
    if text[stop..].starts_with('\n') {
        stop += 1;
    }
    Some((start..stop, text[body_start..close].trim_matches('\n')))
}
fn with_block(rest: &str, block: &str) -> String {
    let rest = rest.trim_end();
    if rest.is_empty() {
        block.to_owned()
    } else {
        format!("{rest}\n\n{block}")
    }
}
fn tidy(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

/// Remove directories left empty by a removal, up to the project root.
fn prune_dirs(root: &Path, path: &Path) {
    let mut dir = path.parent();
    while let Some(current) = dir {
        if current == root || !current.starts_with(root) || fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

fn write(path: &Path, bytes: &[u8], executable: bool) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let file = tempfile::NamedTempFile::new_in(dir)?;
    fs::write(file.path(), bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = match fs::metadata(path) {
            Ok(metadata) => metadata.permissions().mode(),
            Err(_) => 0o644,
        };
        let mode = if executable { mode | 0o755 } else { mode };
        fs::set_permissions(file.path(), fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// A JSON(C) or TOML document edited in place, keeping comments and foreign content.
enum Document {
    Json(CstRootNode),
    Toml(toml_edit::DocumentMut),
}
fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}
fn json_options() -> jsonc_parser::ParseOptions {
    jsonc_parser::ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    }
}
fn cst_input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(v) => CstInputValue::Bool(*v),
        Value::Number(v) => CstInputValue::Number(v.to_string()),
        Value::String(v) => CstInputValue::String(v.clone()),
        Value::Array(v) => CstInputValue::Array(v.iter().map(cst_input).collect()),
        Value::Object(v) => {
            CstInputValue::Object(v.iter().map(|(k, v)| (k.clone(), cst_input(v))).collect())
        }
    }
}
fn jsonc_json(value: jsonc_parser::JsonValue<'_>) -> Value {
    use jsonc_parser::JsonValue as J;
    match value {
        J::String(v) => Value::String(v.into_owned()),
        J::Number(v) => serde_json::from_str(v).unwrap_or(Value::Null),
        J::Boolean(v) => Value::Bool(v),
        J::Object(v) => v
            .take_inner()
            .into_iter()
            .map(|(k, v)| (k.into_owned(), jsonc_json(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        J::Array(v) => v.take_inner().into_iter().map(jsonc_json).collect(),
        J::Null => Value::Null,
    }
}
fn toml_value(value: &Value) -> toml_edit::Value {
    match value {
        Value::Bool(v) => (*v).into(),
        Value::Number(v) => match v.as_i64() {
            Some(v) => v.into(),
            None => v.as_f64().unwrap_or_default().into(),
        },
        Value::String(v) => v.as_str().into(),
        Value::Array(v) => toml_edit::Value::Array(v.iter().map(toml_value).collect()),
        Value::Object(v) => toml_edit::Value::InlineTable(
            v.iter().map(|(k, v)| (k.as_str(), toml_value(v))).collect(),
        ),
        Value::Null => "".into(),
    }
}
fn toml_table(value: &Value) -> toml_edit::Table {
    let mut table = toml_edit::Table::new();
    if let Value::Object(map) = value {
        for (key, value) in map {
            table.insert(key, toml_edit::Item::Value(toml_value(value)));
        }
    }
    table
}
fn toml_json(item: &toml_edit::Item) -> Value {
    fn value(v: &toml_edit::Value) -> Value {
        match v {
            toml_edit::Value::String(s) => Value::String(s.value().clone()),
            toml_edit::Value::Integer(i) => Value::from(*i.value()),
            toml_edit::Value::Float(f) => Value::from(*f.value()),
            toml_edit::Value::Boolean(b) => Value::Bool(*b.value()),
            toml_edit::Value::Datetime(d) => Value::String(d.value().to_string()),
            toml_edit::Value::Array(a) => a.iter().map(value).collect(),
            toml_edit::Value::InlineTable(t) => t
                .iter()
                .map(|(k, v)| (k.to_owned(), value(v)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
        }
    }
    match item {
        toml_edit::Item::Value(v) => value(v),
        toml_edit::Item::Table(t) => t
            .iter()
            .map(|(k, v)| (k.to_owned(), toml_json(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        toml_edit::Item::ArrayOfTables(a) => a
            .iter()
            .map(|t| toml_json(&toml_edit::Item::Table(t.clone())))
            .collect(),
        toml_edit::Item::None => Value::Null,
    }
}

/// Remove `path` and every parent table the removal leaves empty; true when `table` is empty.
fn toml_remove(table: &mut toml_edit::Table, path: &[String]) -> bool {
    if let Some((first, rest)) = path.split_first() {
        if rest.is_empty() {
            table.remove(first);
        } else if let Some(child) = table.get_mut(first).and_then(toml_edit::Item::as_table_mut)
            && toml_remove(child, rest)
        {
            table.remove(first);
        }
    }
    table.is_empty()
}

impl Document {
    fn parse(json: bool, text: &str) -> io::Result<Self> {
        if json {
            let text = if text.trim().is_empty() { "{}" } else { text };
            let root = CstRootNode::parse(text, &json_options())
                .map_err(|_| invalid("invalid JSON configuration"))?;
            root.object_value()
                .ok_or_else(|| invalid("JSON configuration is not an object"))?;
            Ok(Self::Json(root))
        } else {
            Ok(Self::Toml(
                text.parse()
                    .map_err(|_| invalid("invalid TOML configuration"))?,
            ))
        }
    }
    fn render(&self) -> String {
        match self {
            Self::Json(root) => {
                let mut text = root.to_string();
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                text
            }
            Self::Toml(doc) => doc.to_string(),
        }
    }
    fn json_object(root: &CstRootNode, path: &[String], create: bool) -> Option<CstObject> {
        let mut object = root.object_value()?;
        for key in path {
            object = match object.get(key) {
                Some(prop) => prop.object_value()?,
                None if create => object.object_value_or_set(key),
                None => return None,
            };
        }
        Some(object)
    }
    fn get(&self, path: &[String]) -> io::Result<Option<Value>> {
        let (last, parents) = path.split_last().ok_or(io::ErrorKind::InvalidInput)?;
        match self {
            Self::Json(root) => {
                let Some(prop) = Self::json_object(root, parents, false).and_then(|o| o.get(last))
                else {
                    return Ok(None);
                };
                let text = prop
                    .value()
                    .map(|value| value.to_string())
                    .unwrap_or_default();
                jsonc_parser::parse_to_value(&text, &json_options())
                    .map(|value| value.map(|value| jsonc_json(value)))
                    .map_err(|_| invalid("invalid JSON value"))
            }
            Self::Toml(doc) => {
                let mut item = doc.as_item();
                for key in path {
                    match item.get(key) {
                        Some(next) => item = next,
                        None => return Ok(None),
                    }
                }
                Ok(Some(toml_json(item)))
            }
        }
    }
    fn set(&mut self, path: &[String], value: &Value) -> io::Result<()> {
        let (last, parents) = path.split_last().ok_or(io::ErrorKind::InvalidInput)?;
        match self {
            Self::Json(root) => {
                let object = Self::json_object(root, parents, true)
                    .ok_or_else(|| invalid("JSON configuration has a non-object parent"))?;
                match object.get(last) {
                    Some(prop) => prop.set_value(cst_input(value)),
                    None => {
                        object.append(last, cst_input(value));
                    }
                }
            }
            Self::Toml(doc) => {
                let mut table = doc.as_table_mut();
                for key in parents {
                    if !table.contains_key(key) {
                        let mut implicit = toml_edit::Table::new();
                        implicit.set_implicit(true);
                        table.insert(key, toml_edit::Item::Table(implicit));
                    }
                    table = table[key.as_str()]
                        .as_table_mut()
                        .ok_or_else(|| invalid("TOML configuration has a non-table parent"))?;
                }
                table.insert(last, toml_edit::Item::Table(toml_table(value)));
            }
        }
        Ok(())
    }
    /// Whether every top-level key is one of `keys`.
    fn only_keys(&self, keys: &[String]) -> bool {
        match self {
            Self::Json(root) => root.object_value().is_some_and(|object| {
                object.properties().iter().all(|prop| {
                    prop.name()
                        .and_then(|name| name.decoded_value().ok())
                        .is_some_and(|name| keys.contains(&name))
                })
            }),
            Self::Toml(doc) => doc.iter().all(|(key, _)| keys.iter().any(|k| k == key)),
        }
    }
    fn defaults(&mut self, defaults: &[(Vec<String>, Value)]) -> io::Result<()> {
        for (path, value) in defaults {
            if self.get(path)?.is_none() {
                self.set(path, value)?;
            }
        }
        Ok(())
    }
    fn remove(&mut self, path: &[String]) -> io::Result<()> {
        let (last, parents) = path.split_last().ok_or(io::ErrorKind::InvalidInput)?;
        match self {
            Self::Json(root) => {
                if let Some(prop) =
                    Self::json_object(root, parents, false).and_then(|o| o.get(last))
                {
                    prop.remove();
                }
                // Drop parents this removal left empty.
                for depth in (0..parents.len()).rev() {
                    let Some(object) = Self::json_object(root, &parents[..=depth], false) else {
                        continue;
                    };
                    if !object.properties().is_empty() {
                        break;
                    }
                    if let Some(prop) = Self::json_object(root, &parents[..depth], false)
                        .and_then(|o| o.get(&parents[depth]))
                    {
                        prop.remove();
                    }
                }
            }
            Self::Toml(doc) => {
                toml_remove(doc.as_table_mut(), path);
            }
        }
        Ok(())
    }
    fn replace_entries(
        &mut self,
        parent: &[String],
        marker: &str,
        entries: &[(String, Value)],
    ) -> io::Result<()> {
        match self {
            Self::Json(root) => {
                let Some(object) = Self::json_object(root, parent, !entries.is_empty()) else {
                    return Ok(());
                };
                for prop in object.properties() {
                    let Some(array) = prop.array_value() else {
                        continue;
                    };
                    let mut removed = false;
                    for element in array.elements() {
                        if element.to_string().contains(marker) {
                            element.remove();
                            removed = true;
                        }
                    }
                    if removed && array.elements().is_empty() {
                        prop.remove();
                    }
                }
                for (key, value) in entries {
                    object.array_value_or_set(key).append(cst_input(value));
                }
                if entries.is_empty() && object.properties().is_empty() && !parent.is_empty() {
                    self.remove(parent)?;
                }
            }
            Self::Toml(doc) => {
                let mut table = doc.as_table_mut();
                for key in parent {
                    match table.get_mut(key).and_then(toml_edit::Item::as_table_mut) {
                        Some(next) => table = next,
                        None => return Ok(()),
                    }
                }
                let keys: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
                for key in keys {
                    let Some(array) = table
                        .get_mut(&key)
                        .and_then(toml_edit::Item::as_array_of_tables_mut)
                    else {
                        continue;
                    };
                    let before = array.len();
                    array.retain(|entry| !entry.to_string().contains(marker));
                    if before != array.len() && array.is_empty() {
                        table.remove(&key);
                    }
                }
                for (key, value) in entries {
                    let item = table
                        .entry(key)
                        .or_insert(toml_edit::Item::ArrayOfTables(Default::default()));
                    item.as_array_of_tables_mut()
                        .ok_or_else(|| invalid("TOML configuration has a non-array entry list"))?
                        .push(toml_table(value));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
