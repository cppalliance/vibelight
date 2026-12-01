//! Tests the matcher at its edges: where a `stmt` ends, the spacing a
//! punctuation must have, separators of more than one character, an empty
//! iteration before a separator, shallower metavariables inside deeper
//! repetitions, lifetimes and negative literals in repetitions, `$` at the
//! end of a matcher, `expr_2021`, and the budget on long lists.

use super::Failure;
use super::tests::Reject::{NoRule, Unsupported};
use super::tests::{
    ExpandRow, RejectRow, apply, assert_expand_cases, assert_reject_cases, parse_rules,
};

const COLON_PATH: &str =
    "($a:ident : $($r:tt)*) => { struct Colon; }; ($a:ident :: $b:ident) => { struct Path; };";
const SPLIT_GT: &str = "($a:ident > > $b:ident) => { struct Two; };";
const JOINED_ADD: &str = "($a:ident += $b:ident) => { fn f(a: &mut u8, b: u8) { *a += b; } };";
const SPLIT_ADD: &str = "($a:ident + = $b:ident) => { struct Split; };";
const ARROW_SEP: &str = "($($a:ident)=>*) => { $(struct $a;)* };";
const VIS_LIST: &str = "($($v:vis),*) => { $($v struct S;)* };";
const EXPR_2021: &str = "($e:expr_2021) => { struct Old; }; ($($t:tt)*) => { struct Other; };";

const EXPAND_CASES: &[ExpandRow] = &[
    (
        "stmt list",
        "($($s:stmt);*) => { fn f() { $($s;)* } };",
        "let a = 1; let b = 2",
        "fn f() { let a = 1; let b = 2; }",
    ),
    (
        "stmt expr",
        "($s:stmt) => { fn f() { $s; } };",
        "x + 1",
        "fn f() { x + 1; }",
    ),
    (
        "stmt semi",
        "($s:stmt ;) => { fn f() { $s; } };",
        "let a = 1;",
        "fn f() { let a = 1; }",
    ),
    (
        "stmt item",
        "($s:stmt) => { $s };",
        "struct S;",
        "struct S;",
    ),
    (
        "stmt generic",
        "($s:stmt , end) => { fn f() { $s; } };",
        "let m: Map<K, V> = make() , end",
        "fn f() { let m: Map<K, V> = make(); }",
    ),
    ("colon ::", COLON_PATH, "x::y", "struct Path;"),
    ("colon :", COLON_PATH, "x: y", "struct Colon;"),
    ("split > >", SPLIT_GT, "x > > y", "struct Two;"),
    (
        "joined +=",
        JOINED_ADD,
        "x += y",
        "fn f(a: &mut u8, b: u8) { *a += b; }",
    ),
    ("split + =", SPLIT_ADD, "x + = y", "struct Split;"),
    (
        "=> sep",
        ARROW_SEP,
        "A => B => C",
        "struct A; struct B; struct C;",
    ),
    (
        ":: sep",
        "($($a:ident)::+) => { use $($a)::+; };",
        "std::mem::swap",
        "use std::mem::swap;",
    ),
    ("empty before", VIS_LIST, ", pub", "struct S; pub struct S;"),
    (
        "empty after",
        VIS_LIST,
        "pub(crate),",
        "pub(crate) struct S; struct S;",
    ),
    (
        "shallow deep",
        "($($g:ident ($($i:ident),*));*) => { $($(fn $i() -> $g {})*)* };",
        "A (x, y); B (z)",
        "fn x() -> A {} fn y() -> A {} fn z() -> B {}",
    ),
    (
        "lt & neg lit",
        "($($l:lifetime),* ; $($n:literal),*) => { fn f<$($l),*>() -> [i8; 2] { [$($n),*] } };",
        "'a, 'b ; -1, 2",
        "fn f<'a, 'b>() -> [i8; 2] { [-1, 2] }",
    ),
    ("trailing $", "(a $) => { struct D; };", "a $", "struct D;"),
    ("expr_2021 ok", EXPR_2021, "a + 1", "struct Old;"),
    ("expr_2021 _", EXPR_2021, "_", "struct Other;"),
    ("expr_2021 const", EXPR_2021, "const { 1 }", "struct Other;"),
    (
        "expr _",
        "($e:expr) => { struct New; };",
        "_",
        "struct New;",
    ),
    (
        "expr const",
        "($e:expr) => { const X: u8 = $e; };",
        "const { 1 }",
        "const X: u8 = const { 1 };",
    ),
];

const REJECT_CASES: &[RejectRow] = &[
    ("joined >> vs > >", SPLIT_GT, "x >> y", NoRule),
    ("split + = vs +=", JOINED_ADD, "x + = y", NoRule),
    ("joined += vs + =", SPLIT_ADD, "x += y", NoRule),
    ("split = > vs =>", ARROW_SEP, "A = > B", NoRule),
    (
        "double $$",
        "($$) => {};",
        "$",
        Unsupported("neither a fragment nor a repetition"),
    ),
];

#[test]
fn matcher_edge_cases_expand_and_reject_as_expected() {
    assert_expand_cases(EXPAND_CASES);
    assert_reject_cases(REJECT_CASES);
}

#[test]
fn long_lists_stay_within_the_budget() {
    let types = parse_rules("($($t:ty)|*) => { $(impl Marker for $t {})* };");
    let names: Vec<String> = (0..8000).map(|n| format!("T{n}")).collect();
    assert!(apply(&types, &names.join(" | ")).is_ok());
    let paths = parse_rules("($($p:path)+) => {};");
    assert_eq!(
        apply(&paths, &"a ".repeat(4000)).err(),
        Some(Failure::StepLimit),
        "each parse spends a step per token read"
    );
}
