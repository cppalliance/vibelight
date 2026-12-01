//! Tests the `macro_rules!` engine: parsing definitions, matching each
//! fragment kind and repetition, transcribing, and expanding nested
//! invocations into items.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::{Expr, Fields, ImplItem, Item, Member, Pat, Stmt};

use self::Reject::{NoRule, Unsupported};
use super::{Budget, Failure, Failure as F, MacroRules, expand_items};
use crate::macros::path_text;

/// Expected failure class for a rejected macro invocation.
#[derive(Clone, Copy)]
pub(super) enum Reject {
    NoRule,
    Unsupported(&'static str),
}

pub(super) type ExpandRow = (&'static str, &'static str, &'static str, &'static str);
pub(super) type RejectRow = (&'static str, &'static str, &'static str, Reject);
type FailureRow = (&'static str, fn() -> Failure, &'static str);

/// The `events!` macro of runvil's `event.rs`, copied verbatim.
const EVENTS: &str = r#"macro_rules! events {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident {
                    $(
                        $(#[$field_meta:meta])*
                        $field:ident : $ty:ty
                    ),* $(,)?
                }
            ),* $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        #[non_exhaustive]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant {
                    /// The caller-chosen run identifier.
                    execution: String,
                    /// The reporting scope: the prompt's H2 heading text,
                    /// or an agent's name.
                    section: String,
                    /// The replay key: the nearest enclosing task and this
                    /// event's position within it.
                    provenance: Provenance,
                    $(
                        $(#[$field_meta])*
                        $field: $ty,
                    )*
                },
            )*
        }

        impl $name {
            /// The caller-chosen run identifier this event belongs to.
            #[must_use]
            pub fn execution(&self) -> &str {
                match self {
                    $( $name::$variant { execution, .. } )|* => execution,
                }
            }

            /// The reporting scope this event was reported under.
            #[must_use]
            pub fn section(&self) -> &str {
                match self {
                    $( $name::$variant { section, .. } )|* => section,
                }
            }

            /// The replay key: the nearest enclosing task and this event's
            /// position within it.
            #[must_use]
            pub fn provenance(&self) -> &Provenance {
                match self {
                    $( $name::$variant { provenance, .. } )|* => provenance,
                }
            }
        }
    };
}"#;

/// A tt-muncher that builds a struct one field at a time through internal
/// `@inner` rules.
const FIELDS: &str = "macro_rules! fields {
    (@inner $name:ident [$($done:tt)*]) => { pub struct $name { $($done)* } };
    (@inner $name:ident [$($done:tt)*] $field:ident $($rest:ident)*) => {
        fields!(@inner $name [$($done)* pub $field: u8,] $($rest)*);
    };
    ($name:ident { $($field:ident)* }) => { fields!(@inner $name [] $($field)*); };
}";

const FRAGMENT_CASES: &[(&str, &str)] = &[
    ("block", "{ let a = 1; a }"),
    ("expr", "a + b * 2"),
    ("expr_2021", "f(x, y)?"),
    ("ident", "name"),
    ("item", "pub struct Point { x: u8 }"),
    ("lifetime", "'a"),
    ("literal", "-1.5"),
    ("meta", "serde(rename = \"kind\")"),
    ("pat", "Some(1 | 2) | None"),
    ("pat_param", "(first, ..)"),
    ("path", "std::vec::Vec<u8>"),
    ("stmt", "let x = y"),
    ("tt", "[a, b]"),
    ("ty", "&'a mut [Option<u8>]"),
    ("vis", "pub(crate)"),
];

const COMMA_SEP: &str = "($($x:ident),* $(,)?) => { $(struct $x;)* };";
const PLUS_REP: &str = "($($x:ident)+) => { $(struct $x;)+ };";
const MAYBE_REP: &str = "($($x:ident)?) => { $(struct $x;)? };";
const FIRST_RULE: &str = "(special) => { struct First; }; ($x:ident) => { struct Second; }; ($x:ident) => { struct Third; };";
const ARROW_PATH: &str = "($a:ident => $b:ident :: $c:ident) => { use $b::$c as $a; };";
const PARALLEL: &str = "($($a:ident)* ; $($b:ident)*) => { $(const $a: u8 = $b;)* };";
const SKIP_BAD: &str = "(a) => { struct A; }; (b) => { ${count(x)} }; ($x:block2) => {};";

const EXPAND_CASES: &[ExpandRow] = &[
    (
        "comma list",
        COMMA_SEP,
        "A, B, C",
        "struct A; struct B; struct C;",
    ),
    ("comma trail", COMMA_SEP, "A, B,", "struct A; struct B;"),
    ("comma empty", COMMA_SEP, "", ""),
    (
        "bar sep",
        "($($x:ident)|*) => { enum E { $($x),* } };",
        "A | B | C",
        "enum E { A, B, C }",
    ),
    ("plus rep", PLUS_REP, "A B", "struct A; struct B;"),
    ("maybe 0", MAYBE_REP, "", ""),
    ("maybe 1", MAYBE_REP, "A", "struct A;"),
    (
        "empty vis",
        "($v:vis fn) => { $v struct S; };",
        "fn",
        "struct S;",
    ),
    (
        "bool lit",
        "($l:literal) => { const B: bool = $l; };",
        "true",
        "const B: bool = true;",
    ),
    ("first exact", FIRST_RULE, "special", "struct First;"),
    ("first ident", FIRST_RULE, "other", "struct Second;"),
    ("$crate", "() => { use $crate::x; };", "", "use crate::x;"),
    (
        "$crate rep",
        "($($x:ident),*) => { $(use $crate::$x;)* };",
        "a, b",
        "use crate::a; use crate::b;",
    ),
    (
        "arrow path",
        ARROW_PATH,
        "short => std::mem",
        "use std::mem as short;",
    ),
    (
        "nested reps",
        "($k:ident: $($n:ident { $($f:ident),* });*) => { $(struct $n { $($f: $k),* })* };",
        "u8: A { x, y }; B {}",
        "struct A { x: u8, y: u8 } struct B {}",
    ),
    (
        "parallel",
        PARALLEL,
        "x y ; z w",
        "const x: u8 = z; const y: u8 = w;",
    ),
    (
        "tt compound",
        "($op:tt $lt:tt $r:tt) => { fn f<$lt>(a: &$lt mut u8) { *a $op 1; } };",
        "+= 'a ..=",
        "fn f<'a>(a: &'a mut u8) { *a += 1; }",
    ),
    ("skip bad arm", SKIP_BAD, "a", "struct A;"),
    (
        "items past brace",
        "($($item:item)*) => { $(#[cfg(unix)] $item)* };",
        "const P: Point = Point { x: 1 }; fn f() -> u8 { 1 } struct S;",
        "#[cfg(unix)] const P: Point = Point { x: 1 }; #[cfg(unix)] fn f() -> u8 { 1 } #[cfg(unix)] struct S;",
    ),
    (
        "exprs past comma",
        "($($e:expr),*) => { const A: () = ($($e,)*); };",
        "f::<u8, u16>(), |a, b| a, x < y",
        "const A: () = (f::<u8, u16>(), |a, b| a, x < y,);",
    ),
];

const REJECT_CASES: &[RejectRow] = &[
    ("ident _", "($i:ident) => {};", "_", NoRule),
    ("comma sep", COMMA_SEP, "A B", NoRule),
    ("plus empty", PLUS_REP, "", NoRule),
    ("maybe two", MAYBE_REP, "A B", NoRule),
    (
        "maybe sep",
        "($($x:ident),?) => { $(struct $x;)? };",
        "A",
        Unsupported("separator"),
    ),
    ("first miss", FIRST_RULE, "1", NoRule),
    ("split arrow", ARROW_PATH, "short = > std::mem", NoRule),
    ("split path", ARROW_PATH, "short => std: :mem", NoRule),
    ("unequal reps", PARALLEL, "x y ; z", Unsupported("repeats")),
    (
        "no rep var",
        "($x:ident) => { $(struct $x;)* };",
        "A",
        Unsupported("no metavariable"),
    ),
    (
        "shallow var",
        "($($x:ident)*) => { struct $x; };",
        "A",
        Unsupported("shallower"),
    ),
    ("metavar expr", SKIP_BAD, "b", Unsupported("${...}")),
    ("unknown kind", SKIP_BAD, "c", Unsupported("block2")),
];

const FAILURE_TEXTS: &[FailureRow] = &[
    (
        "unsupported",
        || F::Unsupported("a reason".into()),
        "unsupported: a reason",
    ),
    ("no rule", || F::NoRuleMatched, "no rule matched"),
    ("step limit", || F::StepLimit, "the step limit was reached"),
    (
        "depth limit",
        || F::DepthLimit,
        "the depth limit was reached",
    ),
    ("too large", || F::TooLarge, "the expansion is too large"),
    (
        "not items",
        || F::NotItems("expected item".into()),
        "the expansion is not items: expected item",
    ),
];

/// Parses a `macro_rules!` definition from its source.
fn rules(source: &str) -> MacroRules {
    let definition: syn::ItemMacro = syn::parse_str(source).unwrap();
    MacroRules::parse(&definition.mac.tokens).unwrap()
}

/// Parses the body inside `macro_rules! m { <body> }`.
pub(super) fn parse_rules(body: &str) -> MacroRules {
    MacroRules::parse(&tokens(body)).unwrap()
}

/// Lexes source into tokens.
fn tokens(source: &str) -> TokenStream {
    source.parse().unwrap()
}

/// Applies `rules` to the tokens of `input` with a fresh budget.
pub(super) fn apply(rules: &MacroRules, input: &str) -> Result<TokenStream, Failure> {
    rules.apply(&tokens(input), &mut Budget::new())
}

/// Asserts that each `(label, body, input, expected)` row expands to valid
/// items matching `expected` tokens.
pub(super) fn assert_expand_cases(rows: &[ExpandRow]) {
    for &(label, body, input, expected) in rows {
        let output = apply(&parse_rules(body), input)
            .unwrap_or_else(|err| panic!("{label}: unexpected failure {err}"));
        assert_eq!(words(output.clone()), words(tokens(expected)), "{label}");
        assert!(
            syn::parse2::<syn::File>(output).is_ok(),
            "{label}: output keeps valid item syntax and token spacing"
        );
    }
}

/// Asserts that each `(label, body, input, expected)` row fails with `expected`.
pub(super) fn assert_reject_cases(rows: &[RejectRow]) {
    for &(label, body, input, expected) in rows {
        match (expected, apply(&parse_rules(body), input).err()) {
            (NoRule, Some(Failure::NoRuleMatched)) => {}
            (Unsupported(needle), Some(Failure::Unsupported(reason)))
                if reason.contains(needle) => {}
            (_, got) => panic!("{label}: unexpected result {got:?}"),
        }
    }
}

/// Returns the text of each token, with each group's delimiters around its
/// tokens and invisible delimiters left out.
fn words(stream: TokenStream) -> Vec<String> {
    let mut out = Vec::new();
    for tree in stream {
        let TokenTree::Group(group) = tree else {
            out.push(tree.to_string());
            continue;
        };
        let (open, close) = match group.delimiter() {
            Delimiter::Parenthesis => ("(", ")"),
            Delimiter::Brace => ("{", "}"),
            Delimiter::Bracket => ("[", "]"),
            Delimiter::None => ("", ""),
        };
        out.push(open.to_owned());
        out.extend(words(group.stream()));
        out.push(close.to_owned());
    }
    out.retain(|word| !word.is_empty());
    out
}

/// Returns the names of named fields, in order.
fn field_names(fields: &Fields) -> Vec<String> {
    fields
        .iter()
        .filter_map(|field| field.ident.as_ref().map(ToString::to_string))
        .collect()
}

#[test]
fn the_events_macro_stamps_the_coordinates_on_every_variant() {
    let input = "/// One thing that happened during a run.
        pub enum Event {
            /// Prompt parsing began.
            ParseStarted {},
            RunStarted {},
            TaskAbandoned {
                /// The task that stopped.
                task: TaskId,
                #[serde(default, skip_serializing_if = \"Option::is_none\")]
                reason: Option<AbandonReason>,
            },
        }";
    let items = expand_items(&rules(EVENTS), &tokens(input), &|_| None).unwrap();
    let [Item::Enum(event), Item::Impl(accessors)] = items.as_slice() else {
        panic!("the expansion is one enum and one impl");
    };
    let attrs: Vec<String> = event.attrs.iter().map(|a| path_text(a.path())).collect();
    assert_eq!(attrs, ["doc", "derive", "serde", "non_exhaustive"]);
    let coordinates = ["execution", "section", "provenance"];
    let fields = |payload: &[&str]| -> Vec<String> {
        coordinates
            .iter()
            .chain(payload)
            .map(|name| (*name).to_owned())
            .collect()
    };
    let variants: Vec<(String, usize, Vec<String>)> = event
        .variants
        .iter()
        .map(|v| (v.ident.to_string(), v.attrs.len(), field_names(&v.fields)))
        .collect();
    let expected = [
        ("ParseStarted".to_owned(), 1, fields(&[])),
        ("RunStarted".to_owned(), 0, fields(&[])),
        ("TaskAbandoned".to_owned(), 0, fields(&["task", "reason"])),
    ];
    assert_eq!(variants, expected);
    let payload: Vec<Vec<String>> = (event.variants[2].fields.iter().skip(3))
        .map(|field| field.attrs.iter().map(|a| path_text(a.path())).collect())
        .collect();
    assert_eq!(payload, [["doc"], ["serde"]]);
    let paths = [
        "Event::ParseStarted",
        "Event::RunStarted",
        "Event::TaskAbandoned",
    ];
    let mut methods = Vec::new();
    for item in &accessors.items {
        let ImplItem::Fn(method) = item else {
            panic!("every accessor is a method");
        };
        methods.push(method.sig.ident.to_string());
        let [Stmt::Expr(Expr::Match(body), None)] = method.block.stmts.as_slice() else {
            panic!("an accessor's body is one match");
        };
        let [arm] = body.arms.as_slice() else {
            panic!("the match has one arm");
        };
        let Pat::Or(or) = &arm.pat else {
            panic!("the arm is an or-pattern");
        };
        let named: Vec<String> = or
            .cases
            .iter()
            .map(|case| match case {
                Pat::Struct(variant) => {
                    let bound: Vec<String> = (variant.fields.iter())
                        .map(|field| match &field.member {
                            Member::Named(name) => name.to_string(),
                            Member::Unnamed(_) => String::new(),
                        })
                        .collect();
                    assert_eq!(
                        bound,
                        [method.sig.ident.to_string()],
                        "an arm binds its field"
                    );
                    path_text(&variant.path)
                }
                _ => String::new(),
            })
            .collect();
        assert_eq!(named, paths);
    }
    assert_eq!(methods, coordinates);
}

#[test]
fn every_fragment_kind_matches_a_typical_input() {
    for &(kind, input) in FRAGMENT_CASES {
        let parsed = parse_rules(&format!("($x:{kind} , end) => {{ $x }};"));
        let output = apply(&parsed, &format!("{input} , end")).unwrap();
        let trees: Vec<TokenTree> = output.clone().into_iter().collect();
        let invisible = matches!(trees.as_slice(),
            [TokenTree::Group(group)] if group.delimiter() == Delimiter::None);
        assert_eq!(invisible, kind.starts_with("expr"), "{kind}");
        assert_eq!(words(output), words(tokens(input)), "{kind}");
    }
}

#[test]
fn macro_rules_expand_as_expected() {
    assert_expand_cases(EXPAND_CASES);
}

#[test]
fn rejected_macro_rules_return_expected_failures() {
    assert_reject_cases(REJECT_CASES);
    assert!(MacroRules::parse(&tokens("(a) => {} junk")).is_err());
}

#[test]
fn a_recursive_macro_with_inner_rules_expands_through_the_lookup() {
    let rules = rules(FIELDS);
    let lookup = |path: &syn::Path| path.is_ident("fields").then_some(&rules);
    let items = expand_items(&rules, &tokens("Point { x y z }"), &lookup).unwrap();
    let [Item::Struct(point)] = items.as_slice() else {
        panic!("the expansion is one struct");
    };
    assert_eq!(point.ident, "Point");
    assert_eq!(field_names(&point.fields), ["x", "y", "z"]);
}

#[test]
fn a_macro_that_invokes_itself_forever_stops_at_the_depth_limit() {
    let forever = parse_rules("() => { forever! {} };");
    let lookup = |path: &syn::Path| path.is_ident("forever").then_some(&forever);
    let found = expand_items(&forever, &TokenStream::new(), &lookup).err();
    assert_eq!(found, Some(Failure::DepthLimit));
    let munch = parse_rules("() => {}; ($first:tt $($rest:tt)*) => { munch! { $($rest)* } };");
    let lookup = |path: &syn::Path| path.is_ident("munch").then_some(&munch);
    let nested = |depth: usize| expand_items(&munch, &tokens(&"x ".repeat(depth - 1)), &lookup);
    assert!(nested(128).is_ok(), "128 nested expansions are allowed");
    assert_eq!(nested(129).err(), Some(Failure::DepthLimit));
}

#[test]
fn definitions_and_unresolved_invocations_stay_items() {
    let rules =
        parse_rules("($name:ident) => { macro_rules! $name { ($x:expr) => { $x }; } other! {} };");
    let lookup = |path: &syn::Path| {
        (path.is_ident("make") || path.is_ident("macro_rules")).then_some(&rules)
    };
    let items = expand_items(&rules, &tokens("inner"), &lookup).unwrap();
    let [Item::Macro(definition), Item::Macro(other)] = items.as_slice() else {
        panic!("the expansion is a definition and an invocation");
    };
    assert!(
        definition
            .ident
            .as_ref()
            .is_some_and(|ident| ident == "inner")
    );
    assert_eq!(path_text(&other.mac.path), "other");
    let inner = MacroRules::parse(&definition.mac.tokens).unwrap();
    assert_eq!(
        words(apply(&inner, "1 + 2").unwrap()),
        words(tokens("1 + 2"))
    );
}

#[test]
fn runaway_expansions_stop_at_the_budget_and_non_items_fail() {
    let dup = parse_rules("($($t:tt)*) => { dup! { $($t)* $($t)* } };");
    let lookup = |path: &syn::Path| path.is_ident("dup").then_some(&dup);
    assert_eq!(
        expand_items(&dup, &tokens("a"), &lookup).err(),
        Some(Failure::TooLarge)
    );
    let slow = parse_rules("($($a:tt)* $($b:tt)* $($c:tt)* !) => {};");
    assert_eq!(
        apply(&slow, &"x ".repeat(300)).err(),
        Some(Failure::StepLimit)
    );
    let sum = parse_rules("() => { 1 + 1 };");
    assert!(matches!(
        expand_items(&sum, &TokenStream::new(), &|_| None).err(),
        Some(Failure::NotItems(_))
    ));
}

#[test]
fn failures_read_as_short_lowercase_reasons() {
    for &(label, build, text) in FAILURE_TEXTS {
        assert_eq!(build().to_string(), text, "{label}");
    }
}
