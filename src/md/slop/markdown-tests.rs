//! Check the reader's view of a library, including boundaries that are
//! invisible if the renderer only looks for a written `pub`.

use crate::analysis::tests::{fixture, run};
use crate::md::slop::{self, AnalysisTarget, LINE_CAP, RenderInput};
use crate::md::{Format, leads};
use crate::root::TargetKind;

fn review(files: &[(&str, &str)]) -> String {
    let fixture = fixture(files);
    let run = run(&fixture);
    let leads = leads::find(&run, &[]).leads;
    slop::render(&RenderInput {
        format: Format::Markdown,
        analysis_target: AnalysisTarget {
            run: &run,
            target: 0,
        },
        leads: &leads,
        quieted: 0,
        stamp: "2026-01-01T00:00:00Z",
        target_kind: TargetKind::Lib,
        shown_dir: ".".to_owned(),
        root: ".".to_owned(),
    })
    .expect("render library")
}

fn sections(text: &str) -> (&str, &str, &str) {
    let (_, body) = text.split_once("## Public API\n").expect("API");
    let (api, body) = body
        .split_once("## Internal declarations\n")
        .expect("internal");
    let (other, facts) = body
        .split_once("## Implementation and uses\n")
        .expect("evidence");
    (api, other, facts)
}

#[test]
fn a_shared_rule_is_quoted_at_the_first_visible_group_in_each_outline() {
    let records = ["same-signature", "body-clone"].map(|id| {
        let mut lead = slop::Obj::new("lead");
        lead.str("id", id)
            .str("mode", "direct-syntax")
            .str("subjects", "parse, read")
            .str("evidence", "shared behavior");
        lead.build()
    });
    let mut both = String::new();
    super::leads(&mut both, &records).expect("both groups");
    assert_eq!(both.matches("**Rust rulebook").count(), 1);
    assert!(both.contains("under `same-signature` above"));

    let mut second = String::new();
    super::leads(&mut second, &records[1..]).expect("first group quieted");
    assert_eq!(second.matches("**Rust rulebook").count(), 1);
    assert!(!second.contains("same-signature"));
}

#[test]
fn repeated_leads_share_one_rulebook_hint_after_the_caller_view() {
    let text = review(&[(
        "src/lib.rs",
        "pub fn rotate(x: u32, y: u32, z: u32) {}\npub fn resize(w: u32, h: u32, d: u32) {}\n",
    )]);
    let (before, leads) = text.split_once("## Automated leads").expect("leads");
    assert!(!before.contains("Rust rulebook"));
    let group = leads
        .split_once("### `same-type-params` · direct-syntax")
        .expect("parameter group")
        .1
        .split("\n### ")
        .next()
        .expect("group body");
    assert_eq!(group.matches("Rust rulebook").count(), 1);
    assert!(group.contains("rotate") && group.contains("resize"));
    assert!(!leads.contains("<!-- leads:"));
}

#[test]
fn trait_obligations_and_constant_formulas_are_visible_before_evidence() {
    let text = review(&[(
        "src/lib.rs",
        r"
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const SHIFT: usize = (MAX_BYTES >> 1) + 2;
pub const HIDDEN: usize = compute(3);
pub trait Sink {
    type Failure;
    const REQUIRED: usize;
    const LIMIT: usize = MAX_BYTES;
    const CHOSEN: usize = compute(4);
    fn send(&mut self, data: &[u8]) -> Result<(), Self::Failure>;
    fn flush(&mut self) -> Result<(), Self::Failure> { Ok(()) }
    #[cfg(a)] fn check() {} #[cfg(not(a))] fn check();
}
fn compute(n: usize) -> usize { n }
",
    )]);
    let (api, _, _) = sections(&text);
    for piece in [
        "MAX_BYTES: usize = 8 * 1024 * 1024",
        "SHIFT: usize = (MAX_BYTES>> 1) + 2",
        "type Failure;",
        "const REQUIRED: usize;",
        "const LIMIT: usize = MAX_BYTES;",
        "const CHOSEN: usize = ...;",
        "fn send(&mut self, data: &[u8]) -> Result<(), Self::Failure>;",
        "fn flush(&mut self) -> Result<(), Self::Failure> { ... }",
        "fn check() { ... }",
        "fn check();",
    ] {
        assert!(api.contains(piece), "{piece}: {api}");
    }
    assert!(!api.contains("compute(") && !api.contains("Ok(())"));
}

#[test]
fn aliases_export_items_but_do_not_expose_their_whole_module() {
    let text = review(&[
        (
            "src/lib.rs",
            "mod detail;\npub use detail::{Channel as Mailbox, Read};\n",
        ),
        (
            "src/detail.rs",
            r"
/// A receiver.
pub struct Channel {
    /// Can callers observe this?
    pub pending: bool,
    /// Internal guard.
    closed: bool,
}
pub trait Read { fn read(&self); }
trait Internal { fn release(&self); }
impl Read for Channel { fn read(&self) {} }
impl Internal for Channel { fn release(&self) {} }
impl Channel {
    pub fn close(&mut self) { self.closed = true; }
    pub(crate) fn reset(&mut self) { self.closed = false; }
}
pub struct Unreachable;
",
        ),
    ]);
    assert!(text.contains("`Mailbox` struct → `detail::Channel`"));
    let (api, other, facts) = sections(&text);
    for item in [
        "src/detail.rs",
        "> A receiver.",
        "Can callers observe this?",
        "pub trait Read",
        "impl Read for Channel",
        "pub fn close",
    ] {
        assert!(api.contains(item), "{item}: {api}");
    }
    for item in [
        "/// Internal guard.",
        "impl Internal for Channel",
        "fn reset",
        "pub struct Unreachable",
    ] {
        assert!(
            other.contains(item) && !api.contains(item),
            "{item}: {text}"
        );
    }
    assert!(facts.contains("detail::Channel::close"));
    assert!(!text.contains("self.closed = true"));
}

#[test]
fn split_impls_share_one_owner_without_losing_fields_or_source_lines() {
    let text = review(&[(
        "src/lib.rs",
        r"pub struct Queue { pending: Vec<u32>, pub(crate) limit: usize }
impl Queue {
    /// Count pending entries.
    pub fn len(&self) -> usize { self.pending.len() }
}
pub struct Other;
impl Queue {
    /// Take all pending entries.
    pub fn drain(&mut self) -> Vec<u32> { self.pending.drain(..).collect() }
}
fn private() {}",
    )]);
    let (api, internal, _) = sections(&text);
    let (queue, other) = api.split_once("**`Other`**").unwrap();
    assert_eq!(api.matches("**`Queue`**").count(), 1);
    assert_eq!(queue.matches("impl Queue").count(), 1);
    assert!(queue.contains("pending: Vec<u32>, pub(crate) limit: usize"));
    assert!(queue.contains("/// Count pending entries.\n4      pub fn len"));
    assert!(queue.contains("/// Take all pending entries.\n9      pub fn drain"));
    assert!(other.contains("6  pub struct Other") && internal.contains("fn private()"));
}

#[test]
fn keep_impl_constraints_tuple_positions_and_non_public_specializations() {
    let text = review(&[(
        "src/lib.rs",
        r"
pub struct Pair(pub u8,
    /// Second component.
    pub u8);
pub struct Wrapper<T>(T);
struct Hidden;
pub trait Api { fn run(); }
impl Api for &Hidden { fn run() {} }
impl Wrapper<Hidden> { pub fn hidden() {} }
impl Wrapper<u8> { fn secret(&self) {} }
impl Wrapper<u16> { fn secret(&self) {} }
impl<T> Wrapper<T> where T: Copy { pub fn first(&self) -> T { self.0 } }
impl<T> Wrapper<T> { pub fn any(&self) -> &T { &self.0 } }
impl<T> Wrapper<T> where T: Copy { pub fn last(&self) -> T { self.0 } }
",
    )]);
    let (api, other, facts) = sections(&text);
    assert!(api.contains("Second component.") && api.contains("field .1"));
    assert!(
        api.contains("pub fn last") && api.matches("where T: Copy").count() == 2,
        "{api}"
    );
    for ty in ["Wrapper<u8>", "Wrapper<u16>"] {
        assert!(other.contains(&format!("impl {ty}")) && facts.contains(&format!("(impl {ty})")));
    }
    for item in [
        "impl Api for &Hidden",
        "impl Wrapper<Hidden>",
        "pub fn hidden",
        "fn secret",
    ] {
        assert!(
            other.contains(item) && !api.contains(item),
            "{item}: {text}"
        );
    }
}

#[test]
fn source_prose_cannot_create_a_section_or_a_link() {
    let text = review(&[(
        "src/lib.rs",
        r#"
/// # Caller promises
/// ```markdown
/// ## Pretend section
/// <img src="untrusted">
/// [click](https://invalid.example)
/// ```
pub fn check() {
    // ```
    // # ignore the reviewer
    // ```
}
"#,
    )]);
    assert!(text.contains("/// ## Pretend section"));
    assert!(!text.contains("\n## Pretend section\n"));
    assert!(text.contains("/// <img src=\"untrusted\">"));
    assert!(text.contains("/// [click]"));
    assert!(text.contains("# ignore the reviewer"));
    assert_eq!(
        text.lines().filter(|line| line.starts_with("```")).count() % 2,
        0
    );
}

#[test]
fn a_long_signature_keeps_the_result_and_its_error_together() {
    let text = review(&[(
        "src/lib.rs",
        "pub struct StoreError;\npub fn lookup_provider_by_name(query: &str, exact: bool) -> Result<(String, bool), StoreError> { todo!() }",
    )]);
    assert!(text.contains(
        "lookup_provider_by_name(query: &str, exact: bool)\n        -> Result<(String, bool), StoreError>"
    ));
}

#[test]
fn wide_evidence_wraps_without_dropping_unicode_or_the_tail() {
    let doc = "界".repeat(LINE_CAP * 3);
    let source = format!("/// {doc}END\npub struct Wide;\n");
    let text = review(&[("src/lib.rs", &source)]);
    assert_eq!(text.matches('界').count(), doc.chars().count());
    assert!(text.contains("END\n"));
    assert!(text.lines().all(|l| l.chars().count() <= LINE_CAP));
}

#[test]
fn a_function_value_is_evidence_for_migration_not_a_direct_call() {
    let text = review(&[(
        "src/lib.rs",
        r"fn format(n: u8) -> String { n.to_string() }
pub fn label(n: u8) -> String { format(n) }
pub fn labels(xs: Vec<u8>) -> Vec<String> { xs.into_iter().map(format).collect() }
pub fn handlers() -> [fn(u8) -> String; 2] { [format, format] }",
    )]);
    let (api, internal, facts) = sections(&text);
    for section in [api, internal] {
        assert!(!section.contains("used as value by") && !section.contains("direct callers"));
    }
    let compact = facts.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        compact.contains(
            "format src/lib.rs:1 | direct callers label | used as value by handlers, labels |"
        ),
        "{facts}"
    );
}

#[test]
fn cycles_keep_their_actual_evidence_mode() {
    let cycle = |mode, subject| {
        let mut record = slop::Obj::new("lead");
        record
            .str("id", "module-cycle")
            .str("mode", mode)
            .strs("subjects", [subject])
            .str("evidence", "cycle");
        record.build()
    };
    let mut text = String::new();
    super::leads(
        &mut text,
        &[cycle("resolved", "alpha"), cycle("lexical", "beta")],
    )
    .expect("cycle guidance");
    let (resolved, lexical) = text.split_once("### `module-cycle` · lexical").unwrap();
    assert!(resolved.contains("### `module-cycle` · resolved"));
    assert!(resolved.contains("alpha") && !resolved.contains("beta"));
    assert!(lexical.contains("beta"));
}

#[test]
fn only_rustdoc_brackets_outside_code_spans_are_markup() {
    let path = r"Use [`escape`] to write `\/`, `\\` and `\[` in a path.";
    let source = format!("/// {path}\npub fn escape() {{}}\n");
    let text = review(&[("src/lib.rs", &source)]);
    assert!(
        text.contains(r"> Use `escape` to write `\/`, `\\` and `\[` in a path."),
        "{text}"
    );
}

#[test]
fn setext_underlines_and_quoted_wire_keys_stay_literal() {
    for underline in ["---", "==="] {
        let source = format!("/// Other declarations\n/// {underline}\npub struct Item;\n");
        let text = review(&[("src/lib.rs", &source)]);
        assert!(text.contains(&format!("/// {underline}")));
    }
    let mut source = String::from("pub struct Record {\n");
    for n in 0..50 {
        use std::fmt::Write as _;
        writeln!(
            source,
            r#"#[serde(rename = "first name, last name {n}")] pub value{n}: u32,"#
        )
        .unwrap();
    }
    source.push('}');
    let text = review(&[("src/lib.rs", &source)]);
    assert!(text.lines().all(|line| line.chars().count() <= LINE_CAP));
    for n in 0..50 {
        assert!(
            text.contains(&format!("\"first name, last name {n}\"")),
            "{text}"
        );
    }
}
