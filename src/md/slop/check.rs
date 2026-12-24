//! Checks a markdown outline against its schema, for the tests: the stamp
//! line, prompt and fenced records, each of at most [`LINE_CAP`] characters that
//! parses as a [`Node`] matching the schema with no unknown or missing key
//! and prints back the same. Each `more` record follows its owner or the
//! owner's last part, with the next part number, and adds to a field the
//! owner has; the owner joined with its parts must meet the schema too. The
//! joined records must hold their kinds in order, sorted lists, leads
//! grouped by id with each subject once, a `doc` record only after the
//! record it belongs to, and module ranges that tile the catalog's lines,
//! each starting at its module's own record. No record has a `url`, and
//! every location is a string in its printed form. In `Raw` mode every
//! source line is positive and the header has its `root`; in
//! `NormalizedGolden` mode, as the golden files hold them, every source
//! line is 0 and the header has no `root`.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::md::slop::facts::path_str_order;
use crate::md::slop::split::{LINE_CAP, Node, owner};
use crate::md::slop::{Loc, SCHEMA};
use crate::model::name_order;

impl Loc {
    /// Reads a location the way it prints, or `None` when the text is no
    /// location in its printed form.
    pub(crate) fn parse(text: &str) -> Option<Loc> {
        let mut parts = text.rsplitn(3, ':');
        let (line, file) = (parts.next()?, parts.next()?);
        let stem = parts.next();
        let valid = !file.is_empty()
            && !file.contains('\\')
            && stem.is_none_or(|stem| !stem.is_empty())
            && line.bytes().all(|b| b.is_ascii_digit());
        let loc = Loc {
            stem: stem.map(str::to_owned),
            file: file.to_owned(),
            line: line.parse().ok().filter(|_| valid)?,
        };
        (loc.to_string() == text).then_some(loc)
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Node, D::Error> {
        deserializer.deserialize_any(NodeVisitor)
    }
}

/// Reads a [`Node`], keeping its keys in the order they come.
struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = Node;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Node, E> {
        Ok(Node::Scalar(Value::Bool(v)))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Node, E> {
        Ok(Node::Scalar(Value::from(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Node, E> {
        Ok(Node::Scalar(Value::from(v)))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Node, E> {
        Ok(Node::Scalar(Value::from(v)))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Node, E> {
        Ok(Node::Text(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Node, E> {
        Ok(Node::Text(v))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Node, E> {
        Ok(Node::Scalar(Value::Null))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Node::List(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry()? {
            entries.push(entry);
        }
        Ok(Node::Map(entries))
    }
}

/// How an outline's locations are checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// As a run writes it: positive lines, and the header's `root`.
    Raw,
    /// As a golden holds it: every line 0, and no `root`.
    NormalizedGolden,
}

/// The lists whose entries sort with [`name_order`].
const NAMED: [&str; 6] = ["attributes", "attrs", "cfgs", "derives", "lints", "limits"];
/// The lists whose entries are paths, sorted segment by segment.
const PATHS: [&str; 3] = ["named_by", "reexported_by", "direct_callers"];
/// The lists whose entries sort as plain text.
const PLAIN: [&str; 4] = ["crates", "tests", "ops", "keys"];
/// The lists of maps whose `path` is a module's, sorted segment by segment
/// with `crate` first.
const MODULES: [&str; 1] = ["uses"];

/// The section of the catalog's records, which print last.
const CATALOG: usize = 8;

/// Expected JSON value shape for one schema field.
#[derive(Clone, Copy)]
enum Ty {
    Str,
    Loc,
    Enum(&'static [&'static str]),
    Usize,
    Bool,
    StrList,
    LocList,
    AnyList,
    CountMap,
    Obj(&'static [Field]),
    ObjList(&'static [Field]),
}

/// One field of an outline JSON object in its required print order.
#[derive(Clone, Copy)]
struct Field {
    name: &'static str,
    required: bool,
    ty: Ty,
}

const fn req(name: &'static str, ty: Ty) -> Field {
    Field {
        name,
        required: true,
        ty,
    }
}

const fn opt(name: &'static str, ty: Ty) -> Field {
    Field {
        name,
        required: false,
        ty,
    }
}

const TARGET_NAMES: &[&str] = &["lib", "bin", "single-file"];
const LEAD_MODES: &[&str] = &["resolved", "direct-syntax", "lexical"];
const SURFACE_KINDS: &[&str] = &[
    "mod", "struct", "enum", "union", "trait", "alias", "fn", "value", "macro", "external",
];

const MODULE_RANGE: &[Field] = &[
    req("path", Ty::Str),
    opt("vis", Ty::Str),
    opt("eff", Ty::Str),
    opt("from", Ty::Usize),
    opt("to", Ty::Usize),
];
const DEP: &[Field] = &[req("path", Ty::Str), req("n", Ty::Usize)];
const SPELLING: &[Field] = &[
    req("text", Ty::Str),
    req("count", Ty::Usize),
    req("locs", Ty::LocList),
];
const PARAM_DOC: &[Field] = &[req("param", Ty::Str), req("doc", Ty::Str)];
const BODY_COMMENT: &[Field] = &[req("text", Ty::Str), req("line", Ty::Usize)];
const BODY_RECORD: &[Field] = &[
    req("statements", Ty::Usize),
    req("tokens", Ty::Usize),
    opt("loops", Ty::Usize),
    opt("loop_depth", Ty::Usize),
    opt("tries", Ty::Usize),
    opt("errs", Ty::Usize),
    opt("nones", Ty::Usize),
    opt("awaits", Ty::Usize),
    opt("panics", Ty::Usize),
    opt("macros", Ty::StrList),
    opt("single", Ty::Str),
];

const HEADER: &[Field] = &[
    req("schema", Ty::Usize),
    req("crate", Ty::Str),
    req("target", Ty::Enum(TARGET_NAMES)),
    opt("dir", Ty::Str),
    opt("root", Ty::Str),
    opt("quieted", Ty::Usize),
];
const MODULES_REC: &[Field] = &[req("items", Ty::ObjList(MODULE_RANGE))];
const LEAD: &[Field] = &[
    req("id", Ty::Str),
    req("mode", Ty::Enum(LEAD_MODES)),
    req("subjects", Ty::StrList),
    req("evidence", Ty::Str),
    opt("locs", Ty::LocList),
    opt("limits", Ty::StrList),
    opt("module", Ty::Str),
    opt("count", Ty::Usize),
];
const SURFACE: &[Field] = &[
    req("path", Ty::Str),
    req("kind", Ty::Enum(SURFACE_KINDS)),
    opt("item", Ty::Str),
    opt("test_support", Ty::Bool),
];
const DEPS: &[Field] = &[req("path", Ty::Str), req("uses", Ty::ObjList(DEP))];
const EXTERNAL: &[Field] = &[
    req("path", Ty::Str),
    req("uses", Ty::Usize),
    req("named_by", Ty::StrList),
    opt("summary", Ty::Str),
];
const SPELLING_REC: &[Field] = &[
    req("path", Ty::Str),
    opt("preferred", Ty::Str),
    req("spellings", Ty::ObjList(SPELLING)),
];
const WIRE_KEYS: &[Field] = &[
    req("path", Ty::Str),
    req("keys", Ty::StrList),
    req("loc", Ty::Loc),
];
const DOC: &[Field] = &[req("path", Ty::Str), req("text", Ty::Str)];
const MOD: &[Field] = &[
    req("path", Ty::Str),
    req("loc", Ty::Loc),
    opt("cfgs", Ty::StrList),
    opt("lints", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("types", Ty::Usize),
    opt("functions", Ty::Usize),
    opt("values", Ty::Usize),
    opt("reexports", Ty::Usize),
    opt("mix", Ty::CountMap),
    opt("fan_in", Ty::Usize),
    opt("fan_out", Ty::Usize),
    opt("comment", Ty::Str),
    opt("dangling", Ty::Str),
];
const TYPE_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("eff", Ty::Str),
    opt("via", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("attrs", Ty::StrList),
    opt("derives", Ty::StrList),
    opt("attributes", Ty::StrList),
    opt("lints", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("named_by", Ty::StrList),
    opt("reexported_by", Ty::StrList),
    opt("crates", Ty::StrList),
    opt("tests", Ty::StrList),
    opt("comment", Ty::Str),
    opt("dangling", Ty::Str),
];
const TRAIT_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("eff", Ty::Str),
    opt("via", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("attrs", Ty::StrList),
    opt("attributes", Ty::StrList),
    opt("lints", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("named_by", Ty::StrList),
    opt("reexported_by", Ty::StrList),
    opt("crates", Ty::StrList),
    opt("tests", Ty::StrList),
    opt("comment", Ty::Str),
    opt("dangling", Ty::Str),
];
const ALIAS_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("eff", Ty::Str),
    opt("via", Ty::Str),
    opt("impl", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("attrs", Ty::StrList),
    opt("lints", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("named_by", Ty::StrList),
    opt("reexported_by", Ty::StrList),
    opt("crates", Ty::StrList),
    opt("tests", Ty::StrList),
    opt("comment", Ty::Str),
];
const FIELD_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("test_support", Ty::Bool),
    opt("comment", Ty::Str),
];
const VARIANT_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("test_support", Ty::Bool),
    opt("comments", Ty::ObjList(BODY_COMMENT)),
    opt("comment", Ty::Str),
];
const FN_REC: &[Field] = &[
    req("path", Ty::Str),
    req("sig", Ty::Str),
    req("loc", Ty::Loc),
    opt("eff", Ty::Str),
    opt("via", Ty::Str),
    opt("impl", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("attrs", Ty::StrList),
    opt("attributes", Ty::StrList),
    opt("lints", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("param_docs", Ty::ObjList(PARAM_DOC)),
    opt("direct_callers", Ty::StrList),
    opt("reexported_by", Ty::StrList),
    opt("crates", Ty::StrList),
    opt("tests", Ty::StrList),
    opt("body", Ty::Obj(BODY_RECORD)),
    opt("ops", Ty::StrList),
    opt("comments", Ty::ObjList(BODY_COMMENT)),
    opt("comment", Ty::Str),
];
const VALUE_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    opt("value", Ty::Str),
    req("loc", Ty::Loc),
    opt("eff", Ty::Str),
    opt("via", Ty::Str),
    opt("impl", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("attrs", Ty::StrList),
    opt("lints", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("reexported_by", Ty::StrList),
    opt("crates", Ty::StrList),
    opt("tests", Ty::StrList),
    opt("body", Ty::Obj(BODY_RECORD)),
    opt("comments", Ty::ObjList(BODY_COMMENT)),
    opt("comment", Ty::Str),
];
const EXTERN_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("eff", Ty::Str),
    opt("via", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("attrs", Ty::StrList),
    opt("lints", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("comment", Ty::Str),
];
const USE_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("via", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("comment", Ty::Str),
];
const IMPL_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("locs", Ty::LocList),
    opt("via", Ty::Str),
    opt("attributes", Ty::StrList),
    opt("macros", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("comment", Ty::Str),
    opt("dangling", Ty::Str),
];
const MACRO_REC: &[Field] = &[
    req("path", Ty::Str),
    req("rust", Ty::Str),
    req("loc", Ty::Loc),
    opt("via", Ty::Str),
    opt("cfgs", Ty::StrList),
    opt("attrs", Ty::StrList),
    opt("test_support", Ty::Bool),
    opt("comment", Ty::Str),
];
const UNSUPPORTED_REC: &[Field] = &[
    req("path", Ty::Str),
    req("text", Ty::Str),
    req("loc", Ty::Loc),
];
const MORE_REC: &[Field] = &[
    req("path", Ty::Str),
    opt("id", Ty::Str),
    req("field", Ty::Str),
    req("part", Ty::Usize),
    opt("items", Ty::AnyList),
    opt("text", Ty::Str),
];

/// Returns the field schema for a record's `k` tag.
fn schema_for(kind: &str) -> Option<&'static [Field]> {
    Some(match kind {
        "vibelight-outline" => HEADER,
        "modules" => MODULES_REC,
        "lead" => LEAD,
        "surface" => SURFACE,
        "deps" => DEPS,
        "external" => EXTERNAL,
        "spelling" => SPELLING_REC,
        "wire-keys" => WIRE_KEYS,
        "doc" => DOC,
        "mod" => MOD,
        "struct" | "enum" | "union" => TYPE_REC,
        "trait" => TRAIT_REC,
        "alias" => ALIAS_REC,
        "field" => FIELD_REC,
        "variant" => VARIANT_REC,
        "fn" => FN_REC,
        "const" | "static" => VALUE_REC,
        "extern" => EXTERN_REC,
        "use" => USE_REC,
        "impl" => IMPL_REC,
        "macro" => MACRO_REC,
        "unsupported" => UNSUPPORTED_REC,
        "more" => MORE_REC,
        _ => return None,
    })
}

/// Validates a node against a field value type.
fn validate_ty(node: &Node, ty: Ty) -> Result<(), String> {
    match (node, ty) {
        (Node::Text(_), Ty::Str)
        | (Node::Scalar(Value::Bool(_)), Ty::Bool)
        | (Node::List(_), Ty::AnyList) => Ok(()),
        (Node::Text(s), Ty::Loc) => {
            Loc::parse(s).ok_or_else(|| format!("`{s}` is no location"))?;
            Ok(())
        }
        (Node::Text(s), Ty::Enum(allowed)) => {
            if allowed.contains(&s.as_str()) {
                Ok(())
            } else {
                Err(format!("unknown enum value `{s}`"))
            }
        }
        (Node::Scalar(v), Ty::Usize) => {
            if v.as_u64().is_some() {
                Ok(())
            } else {
                Err(format!("expected unsigned integer, got {v}"))
            }
        }
        (Node::List(items), Ty::StrList) => {
            items.iter().try_for_each(|item| validate_ty(item, Ty::Str))
        }
        (Node::List(items), Ty::LocList) => {
            items.iter().try_for_each(|item| validate_ty(item, Ty::Loc))
        }
        (Node::Map(entries), Ty::CountMap) => entries
            .iter()
            .try_for_each(|(_, v)| validate_ty(v, Ty::Usize)),
        (Node::Map(entries), Ty::Obj(fields)) => validate_obj(entries, fields),
        (Node::List(items), Ty::ObjList(fields)) => items.iter().try_for_each(|item| match item {
            Node::Map(entries) => validate_obj(entries, fields),
            _ => Err("expected object element".to_owned()),
        }),
        _ => Err("value has wrong JSON type".to_owned()),
    }
}

/// Validates that `entries` match `schema` in exact order with no missing
/// required fields and no unknown fields.
fn validate_obj(entries: &[(String, Node)], schema: &[Field]) -> Result<(), String> {
    let mut si = 0;
    for (key, value) in entries {
        while si < schema.len() && schema[si].name != key {
            if schema[si].required {
                return Err(format!("missing required field `{}`", schema[si].name));
            }
            si += 1;
        }
        if si == schema.len() {
            return Err(format!("unknown or out-of-order field `{key}`"));
        }
        if !schema[si].required {
            if let Node::List(items) = value {
                if items.is_empty() && !matches!(schema[si].ty, Ty::AnyList) {
                    return Err(format!("empty optional list `{key}`"));
                }
            }
        }
        validate_ty(value, schema[si].ty).map_err(|why| format!("field `{key}`: {why}"))?;
        si += 1;
    }
    for missing in &schema[si..] {
        if missing.required {
            return Err(format!("missing required field `{}`", missing.name));
        }
    }
    Ok(())
}

/// Validates a top-level record node against its `k` schema.
fn validate_record(node: &Node) -> Result<(), String> {
    let Node::Map(entries) = node else {
        return Err("record is not a JSON object".to_owned());
    };
    let Some((k_key, Node::Text(kind))) = entries.first() else {
        return Err("record does not start with `k`".to_owned());
    };
    if k_key != "k" {
        return Err("record does not start with `k`".to_owned());
    }
    let schema = schema_for(kind).ok_or_else(|| format!("unknown record kind `{kind}`"))?;
    validate_obj(&entries[1..], schema)
}

fn kind_of(node: &Node) -> &str {
    node.get("k").and_then(Node::text).unwrap_or_default()
}

fn usize_field(node: &Node, key: &str) -> Option<usize> {
    match node.get(key) {
        Some(Node::Scalar(v)) => v.as_u64().and_then(|n| usize::try_from(n).ok()),
        Some(Node::Text(_) | Node::List(_) | Node::Map(_)) | None => None,
    }
}

/// A record with the parts that continue it, joined.
struct Joined {
    node: Node,
    /// The output line the record starts on.
    start: usize,
    /// The number of its last part, the record itself being part 1.
    part: usize,
}

/// Adds a `more` part to the record it continues: the part's items to the
/// array, or its text to the string, that its `field` names.
///
/// # Errors
/// Names the field when the record has no such array or string, or the
/// part carries no items or text for it.
pub(crate) fn join(record: &mut Node, more: &Node) -> Result<(), String> {
    let field = more
        .get("field")
        .and_then(Node::text)
        .ok_or("`more` record has no `field`")?;
    let mut at = record;
    for step in field.split('.') {
        let next = match at {
            Node::Map(entries) => (entries.iter_mut())
                .find(|(key, _)| key == step)
                .map(|(_, value)| value),
            Node::List(items) => step.parse().ok().and_then(|i: usize| items.get_mut(i)),
            Node::Text(_) | Node::Scalar(_) => None,
        };
        at = next.ok_or_else(|| format!("`{field}` names no field of the record"))?;
    }
    match (at, more.get("items"), more.get("text")) {
        (Node::List(list), Some(Node::List(items)), None) if !items.is_empty() => {
            list.extend(items.iter().cloned());
        }
        (Node::Text(text), None, Some(Node::Text(extra))) if !extra.is_empty() => {
            text.push_str(extra);
        }
        _ => return Err(format!("the part does not continue `{field}`")),
    }
    Ok(())
}

/// Checks a whole outline, naming the first line that breaks the schema.
pub(crate) fn check(text: &str, mode: Mode) -> Result<(), String> {
    let (stamp, body) = text.split_once('\n').ok_or("missing stamp")?;
    let prefix = super::preamble();
    let records = body
        .strip_prefix(&prefix)
        .ok_or("missing review prompt")?
        .strip_suffix("```\n")
        .ok_or("missing closing fence")?;
    check_records(stamp, records, prefix.lines().count(), mode)
}

/// Record snapshots omit the shared prompt and use the corresponding line numbers.
pub(crate) fn check_snapshot(text: &str, mode: Mode) -> Result<(), String> {
    let (stamp, body) = text.split_once('\n').ok_or("missing stamp")?;
    check_records(stamp, body, 0, mode)
}

fn check_records(stamp: &str, text: &str, offset: usize, mode: Mode) -> Result<(), String> {
    if text.contains('\r') {
        return Err("the outline holds a CR".to_owned());
    }
    let Some(body) = text.strip_suffix('\n') else {
        return Err("the outline does not end in a line break".to_owned());
    };
    let lines: Vec<&str> = body.split('\n').collect();
    if let Some(n) = lines.iter().position(|line| line.is_empty()) {
        return Err(format!("line {} is blank", n + offset + 2));
    }
    if !(stamp.starts_with("*Updated ") && stamp.ends_with('*')) {
        return Err("line 1 is no stamp line".to_owned());
    }
    let mut joined: Vec<Joined> = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let at = n + offset + 2;
        if line.chars().count() > LINE_CAP {
            return Err(format!("line {at} is wider than {LINE_CAP} characters"));
        }
        let node = parse(line).map_err(|why| format!("line {at} {why}"))?;
        if kind_of(&node) != "more" {
            joined.push(Joined {
                node,
                start: at,
                part: 1,
            });
            continue;
        }
        let last = (joined.last_mut()).ok_or_else(|| format!("line {at} continues nothing"))?;
        let path = node.get("path").and_then(Node::text).unwrap_or_default();
        let id = node.get("id").and_then(Node::text);
        let part = usize_field(&node, "part").unwrap_or(0);
        if owner(&last.node) != (path, id) || part != last.part + 1 {
            return Err(format!("line {at} is no next part of the record above it"));
        }
        join(&mut last.node, &node).map_err(|why| format!("line {at}: {why}"))?;
        last.part += 1;
    }
    let mut records = Vec::with_capacity(joined.len());
    let mut starts = Vec::with_capacity(joined.len());
    for part in joined {
        let at = part.start;
        validate_record(&part.node)
            .map_err(|why| format!("the record on line {at}, joined, breaks the schema: {why}"))?;
        walk(&part.node, mode).map_err(|why| format!("line {at}: {why}"))?;
        records.push(part.node);
        starts.push(at);
    }
    order(&records, &starts, mode)?;
    leads(&records)?;
    docs(&records, &starts)?;
    ranges(&records, &starts, lines.len() + offset + 1)
}

/// Reads one line as a schema-valid [`Node`] that prints back the same.
pub(crate) fn parse(line: &str) -> Result<Node, String> {
    let node: Node = serde_json::from_str(line).map_err(|e| format!("breaks the schema: {e}"))?;
    let again = serde_json::to_string(&node).map_err(|e| e.to_string())?;
    if again != line {
        return Err(format!("is not in the schema's form:\n{line}\n{again}"));
    }
    validate_record(&node).map_err(|why| format!("breaks the schema: {why}"))?;
    Ok(node)
}

/// Returns where a kind prints: its section, with the catalog last.
fn section(record: &Node) -> usize {
    match kind_of(record) {
        "vibelight-outline" => 0,
        "modules" => 1,
        "lead" => 2,
        "surface" => 3,
        "deps" => 4,
        "external" => 5,
        "spelling" => 6,
        "wire-keys" => 7,
        _ => CATALOG,
    }
}

/// Checks the header, the modules record, and the order of the sections.
fn order(records: &[Node], starts: &[usize], mode: Mode) -> Result<(), String> {
    let Some(header) = records
        .first()
        .filter(|r| kind_of(r) == "vibelight-outline")
    else {
        return Err("first record is no header".to_owned());
    };
    let schema = usize_field(header, "schema");
    let dir = header.get("dir").and_then(Node::text);
    if schema != Some(SCHEMA as usize) || dir == Some(".") {
        return Err("header has another schema or a `.` folder".to_owned());
    }
    let root = header.get("root").and_then(Node::text);
    let fine = match mode {
        Mode::Raw => root.is_some_and(|r| !r.is_empty() && !r.contains('\\')),
        Mode::NormalizedGolden => root.is_none(),
    };
    if !fine {
        return Err(format!("header breaks the {mode:?} rules for `root`"));
    }
    if records.get(1).map(kind_of) != Some("modules") || starts.get(1) != Some(&(starts[0] + 1)) {
        return Err("header must be followed by the modules record".to_owned());
    }
    for (n, pair) in records.windows(2).enumerate() {
        let (a, b) = (section(&pair[0]), section(&pair[1]));
        if b < a || (b == a && b < 2) {
            return Err(format!("line {} is out of the kinds' order", starts[n + 1]));
        }
    }
    Ok(())
}

/// Checks that each lead id's leads are together and that every lead names
/// each subject once and gives a summary's module and count together.
fn leads(records: &[Node]) -> Result<(), String> {
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut last: Option<&str> = None;
    for record in records {
        if kind_of(record) != "lead" {
            continue;
        }
        let id = record.get("id").and_then(Node::text).unwrap_or_default();
        if last != Some(id) && !done.insert(id) {
            return Err(format!("the {id} leads are not together"));
        }
        last = Some(id);
        let Some(Node::List(subjects)) = record.get("subjects") else {
            return Err(format!("a {id} lead repeats a subject or has none"));
        };
        let unique: BTreeSet<&str> = subjects.iter().filter_map(Node::text).collect();
        if unique.len() != subjects.len() || subjects.is_empty() {
            return Err(format!("a {id} lead repeats a subject or has none"));
        }
        let has_module = record.get("module").is_some();
        let count = usize_field(record, "count");
        if has_module != count.is_some() || count.is_some_and(|c| c <= 5) {
            return Err(format!("a {id} summary is malformed"));
        }
    }
    Ok(())
}

/// Returns a catalog record's path; `None` for any other record.
fn path_of(record: &Node) -> Option<&str> {
    (section(record) == CATALOG && !matches!(kind_of(record), "doc" | "more"))
        .then(|| record.get("path").and_then(Node::text))
        .flatten()
}

/// Checks that each `doc` record follows a catalog record of its path.
fn docs(records: &[Node], starts: &[usize]) -> Result<(), String> {
    for (n, pair) in records.windows(2).enumerate() {
        if kind_of(&pair[1]) == "doc" {
            let owner = path_of(&pair[0]).filter(|_| kind_of(&pair[0]) != "unsupported");
            let doc_path = pair[1].get("path").and_then(Node::text);
            let doc_text = pair[1].get("text").and_then(Node::text).unwrap_or_default();
            if owner != doc_path || doc_text.is_empty() {
                return Err(format!(
                    "line {} is a doc after another record",
                    starts[n + 1]
                ));
            }
        }
    }
    Ok(())
}

/// Compares module paths, with `crate` first.
fn module_path_order(a: &str, b: &str) -> Ordering {
    match (a == "crate", b == "crate") {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => path_str_order(a, b),
    }
}

/// Checks that the module ranges are in path order and tile the catalog's
/// lines, `more` records included, up to the last line, each starting at
/// its module's own record, and that every module record starts a range.
fn ranges(records: &[Node], starts: &[usize], last: usize) -> Result<(), String> {
    let Some(Node::List(items)) = records
        .get(1)
        .filter(|r| kind_of(r) == "modules")
        .and_then(|r| r.get("items"))
    else {
        return Err("missing module list".to_owned());
    };
    let first = records.iter().position(|r| section(r) == CATALOG);
    let mut next = first.map_or(last + 1, |i| starts[i]);
    let mut previous: Option<&str> = None;
    let mut begun = BTreeSet::new();
    for item in items {
        let path = item.get("path").and_then(Node::text).unwrap_or_default();
        if previous.is_some_and(|p| module_path_order(p, path) == Ordering::Greater) {
            return Err(format!("module {path} is out of path order"));
        }
        previous = Some(path);
        let (from, to) = (usize_field(item, "from"), usize_field(item, "to"));
        let (Some(from), Some(to)) = (from, to) else {
            if from.is_some() || to.is_some() {
                return Err(format!("module {path} has half a range"));
            }
            continue;
        };
        if from != next || to < from || to > last {
            return Err(format!("module {path} has the range {from}..{to}"));
        }
        match starts.binary_search(&from).map(|i| &records[i]) {
            Ok(own)
                if kind_of(own) == "mod" && own.get("path").and_then(Node::text) == Some(path) => {}
            _ => return Err(format!("module {path}'s range starts elsewhere")),
        }
        begun.insert(from);
        next = to + 1;
    }
    if next != last + 1 {
        return Err(format!("the module ranges end at line {}", next - 1));
    }
    for (record, &at) in records.iter().zip(starts) {
        if kind_of(record) == "mod" && !begun.contains(&at) {
            return Err(format!("the module record on line {at} starts no range"));
        }
    }
    Ok(())
}

/// Checks a location string against the mode's rule for its line.
fn location(text: Option<&str>, mode: Mode) -> Result<(), String> {
    let loc = text
        .and_then(Loc::parse)
        .ok_or("a location is no location string")?;
    let fine = match mode {
        Mode::Raw => loc.line > 0,
        Mode::NormalizedGolden => loc.line == 0,
    };
    if fine {
        Ok(())
    } else {
        Err(format!("the location {loc} breaks the {mode:?} rules"))
    }
}

/// Checks every location and list of a record's node.
fn walk(node: &Node, mode: Mode) -> Result<(), String> {
    match node {
        Node::Map(entries) => {
            for (key, inner) in entries {
                if key == "url" {
                    return Err("a record has a `url`".to_owned());
                }
                if key == "line" {
                    let line = match inner {
                        Node::Scalar(v) => v.as_u64().ok_or("a line is no number")?,
                        _ => return Err("a line is no number".to_owned()),
                    };
                    if (mode == Mode::Raw) != (line > 0) {
                        return Err(format!("a comment line breaks the {mode:?} rules"));
                    }
                }
                if key == "loc" {
                    location(inner.text(), mode)?;
                }
                if key == "locs" {
                    let Node::List(locs) = inner else {
                        return Err("`locs` is no list".to_owned());
                    };
                    locs.iter().try_for_each(|loc| location(loc.text(), mode))?;
                }
                if let Node::List(items) = inner {
                    if items.is_empty() {
                        return Err(format!("`{key}` is an empty list"));
                    }
                    sorted(key, items)?;
                }
                walk(inner, mode)?;
            }
            Ok(())
        }
        Node::List(items) => items.iter().try_for_each(|item| walk(item, mode)),
        Node::Text(_) | Node::Scalar(_) => Ok(()),
    }
}

/// Checks that a list of names, or of maps named by a module's `path`, is
/// sorted, each entry once.
fn sorted(key: &str, items: &[Node]) -> Result<(), String> {
    let modules = MODULES.contains(&key);
    let texts: Vec<&str> = (items.iter())
        .filter_map(|item| {
            if modules {
                item.get("path").and_then(Node::text)
            } else {
                item.text()
            }
        })
        .collect();
    if texts.len() != items.len() {
        return Ok(());
    }
    let less = |a: &str, b: &str| {
        if NAMED.contains(&key) {
            name_order(a, b) == Ordering::Less
        } else if PATHS.contains(&key) {
            path_str_order(a, b).then_with(|| a.cmp(b)) == Ordering::Less
        } else if modules {
            module_path_order(a, b) == Ordering::Less
        } else if PLAIN.contains(&key) {
            a < b
        } else {
            true
        }
    };
    if texts.windows(2).all(|w| less(w[0], w[1])) {
        Ok(())
    } else {
        Err(format!("`{key}` is not sorted, each entry once"))
    }
}
