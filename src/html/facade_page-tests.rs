//! Tests how a facade's page shows a declaration: what a user of the
//! facade can name, under the name that user writes, and a type's private
//! data, dim.

use std::collections::BTreeSet;

use super::{
    Groups, Links, Named, module_symbols, plain_named, public_refs, symbol_link, symbols, usage,
    used_by, using,
};
use crate::html::document::Document;
use crate::html::layout::decl::public_block;
use crate::html::layout::items::item_block;
use crate::html::layout::{Line, Span, span_text};
use crate::html::render_html::{ApiIds, Page};
use crate::html::tests::{block_lines, line_text, test_crate};
use crate::model::{Crate, Reach, ValueRef};
use crate::module_graph::Users;

/// Returns the id of the declaration `name`.
fn decl(krate: &Crate, name: &str) -> usize {
    (krate.decls.iter())
        .position(|d| d.name == name)
        .expect("the declaration is collected")
}

/// Returns the public block of the declaration `name`, shown as `shown`,
/// with each dim run between `<` and `>`.
fn public(krate: &Crate, name: &str, shown: &str) -> Vec<String> {
    let block = public_block(krate, decl(krate, name), shown);
    (block.lines.iter())
        .map(|line| {
            let text: String = (line.spans.iter())
                .map(|span| match span {
                    Span::DimOpen => "<",
                    Span::DimClose => ">",
                    other => span_text(other, &krate.refs),
                })
                .collect();
            format!("{}{text}", " ".repeat(line.indent))
        })
        .collect()
}

const PUBLIC_BLOCK_CASES: &[(&str, &str, &str)] = &[
    (
        "struct keeps public members and dims private data",
        "pub struct Holder {\n/// Counts the reads.\ncount: u32, pub value: u8, #[doc(hidden)] pub raw: u8 }\n\
         impl Holder { pub fn get(&self) -> u8 { self.value } fn bump(&mut self) {} #[doc(hidden)] pub fn secret(&self) {} }\n",
        "struct Holder\n{\npub:\n    value: u8,\n\nprivate:\n    <count: u32,>\n    <raw: u8,>\n\npub:\n    get() -> u8\n}",
    ),
    (
        "struct labels its private data",
        "pub struct Secret { a: u8, pub(crate) b: u16 }\nimpl Secret { pub fn open(&self) -> u8 { self.a } }\n",
        "struct Secret\n{\nprivate:\n    <a: u8,>\n    <b: u16,>\n\npub:\n    open() -> u8\n}",
    ),
    (
        "sealed struct with only private field",
        "pub struct Sealed { a: u8 }\n",
        "struct Sealed\n{\nprivate:\n    <a: u8,>\n}",
    ),
    (
        "tuple struct with private field and pub method",
        "pub struct Id(i64);\nimpl Id { pub fn get(self) -> i64 { self.0 } }\n",
        "struct Id(<i64>)\n{\npub:\n    get(\n        self) -> i64\n}",
    ),
    (
        "tuple struct starting private",
        "pub struct Pair(u16, pub u8);\n",
        "struct Pair(<u16>, pub u8)",
    ),
    (
        "tuple struct starting public",
        "pub struct Open(pub u8, u16);\n",
        "struct Open(pub u8, <u16>)",
    ),
    (
        "empty tuple struct",
        "pub struct Empty();\n",
        "struct Empty()",
    ),
    (
        "trait keeps its items",
        "pub trait Speak { fn say(&self); }\n",
        "trait Speak\n{\n    say()\n}",
    ),
    (
        "enum drops pub",
        "pub enum Mode { On }\n",
        "enum Mode\n{\n    On,\n}",
    ),
    (
        "union drops pub",
        "pub union Bits { pub word: u32 }\n",
        "union Bits\n{\npub:\n    word: u32,\n}",
    ),
    (
        "unsafe trait drops pub",
        "pub unsafe trait Raw {}\n",
        "unsafe trait Raw\n{\n}",
    ),
    (
        "type alias drops pub",
        "pub type Id = u32;\n",
        "using Id = u32",
    ),
    (
        "narrower visibility stays",
        "pub(crate) struct Inner;\n",
        "pub(crate) struct Inner",
    ),
];

#[test]
fn public_blocks_render_each_declaration_kind_and_visibility() {
    for &(label, source, expected) in PUBLIC_BLOCK_CASES {
        let krate = test_crate(source);
        let name = krate.decls[0].name.as_str();
        assert_eq!(public(&krate, name, name).join("\n"), expected, "{label}");
    }
}

#[test]
fn a_type_in_private_data_links_only_to_a_heading_of_the_page_and_counts_for_nothing() {
    let krate = test_crate(
        "pub struct Inner;\npub struct Holder {\n    inner: Inner,\n    pub open: Inner,\n}\n",
    );
    let block = public_block(&krate, decl(&krate, "Holder"), "Holder");
    let line = |text: &str| {
        (block.lines.iter())
            .find(|line| line_text(line, &krate.refs) == text)
            .expect("the block has the line")
    };
    let (private, open) = (line("inner: Inner,"), line("open: Inner,"));
    assert_eq!(private.spans.first(), Some(&Span::DimOpen));
    assert_eq!(public_refs(private).count(), 0, "no user writes it");
    assert_eq!(public_refs(open).count(), 1, "a user writes a public field");
    let doc = Document {
        refs: krate.refs.clone(),
        decl_ids: vec!["type.t.Inner".to_owned(); krate.decls.len()],
        ..Document::default()
    };
    let render = |api: &ApiIds| {
        let page = Page {
            doc: &doc,
            member_links: None,
            run: &[],
            foreign: None,
            ids: false,
            api: Some((api, 0)),
        };
        let mut out = String::new();
        page.line(&mut out, private);
        out
    };
    assert_eq!(
        render(&ApiIds::new()),
        "    <span class=\"dim\"><span class=\"src\">inner</span>: Inner,</span>",
        "the page does not show Inner, so the name is plain text though its crate's page has it"
    );
    let shown = ApiIds::from([(
        (0, Reach::Decl(decl(&krate, "Inner"))),
        "api.Inner".to_owned(),
    )]);
    assert_eq!(
        render(&shown),
        "    <span class=\"dim\"><span class=\"src\">inner</span>: \
         <a href=\"#api.Inner\">Inner</a>,</span>"
    );
}

/// Returns the sidebar's API entries of a crate `runvil` for `counts`, each
/// a module path with `.` between its names, empty for the crate root.
fn tree(counts: &[(&str, usize)]) -> String {
    let paths: Vec<Vec<String>> = (counts.iter())
        .map(|(path, _)| {
            path.split('.')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .collect();
    let counts: Vec<(&[String], usize)> = (paths.iter().zip(counts))
        .map(|(path, (_, count))| (path.as_slice(), *count))
        .collect();
    let mut out = String::new();
    super::api_tree(&mut out, "runvil", &counts);
    out
}

type ApiTreeCase = (&'static str, &'static [(&'static str, usize)], &'static str);

const API_TREE_CASES: &[ApiTreeCase] = &[
    (
        "root with child modules",
        &[("", 18), ("effect", 3), ("vfs.path", 2)],
        "<li><a href=\"#api\">API</a></li>\n\
         <li><a href=\"#api.mod\">runvil</a> <span class=\"dim\">18</span>\n<ul>\n\
         <li><a href=\"#api.mod.effect\">effect</a> <span class=\"dim\">3</span></li>\n\
         <li><a href=\"#api.mod.vfs.path\">vfs::path</a> <span class=\"dim\">2</span></li>\n\
         </ul>\n</li>\n",
    ),
    (
        "root alone is one line",
        &[("", 5)],
        "<li><a href=\"#api\">API</a></li>\n\
         <li><a href=\"#api.mod\">runvil</a> <span class=\"dim\">5</span></li>\n",
    ),
    ("empty api", &[], "<li><a href=\"#api\">API</a></li>\n"),
    (
        "empty root with one module",
        &[("effect", 3)],
        "<li><a href=\"#api\">API</a></li>\n\
         <li>runvil\n<ul>\n\
         <li><a href=\"#api.mod.effect\">effect</a> <span class=\"dim\">3</span></li>\n\
         </ul>\n</li>\n",
    ),
    (
        "empty root with multiple modules",
        &[("effect", 3), ("vfs.path", 2)],
        "<li><a href=\"#api\">API</a></li>\n\
         <li>runvil\n<ul>\n\
         <li><a href=\"#api.mod.effect\">effect</a> <span class=\"dim\">3</span></li>\n\
         <li><a href=\"#api.mod.vfs.path\">vfs::path</a> <span class=\"dim\">2</span></li>\n\
         </ul>\n</li>\n",
    ),
];

#[test]
fn api_tree_renders_root_and_module_hierarchy() {
    for &(label, counts, expected) in API_TREE_CASES {
        assert_eq!(tree(counts), expected, "{label}");
    }
}

/// Returns an item of the API with the heading id `id`, which declaration
/// `decl` of target 0 defines when given.
fn named(name: &str, suffix: &'static str, id: &str, decl: Option<usize>) -> Named {
    let mut named = plain_named(name, suffix, 0, Line::default());
    id.clone_into(&mut named.id);
    named.item = decl.map(Reach::Decl);
    named
}

/// Returns the sidebar's list of symbols by module of a crate `runvil`,
/// when no item names another but declaration 0.
fn by_module(groups: Vec<(&[&str], Vec<Named>)>) -> String {
    let groups: Groups = (groups.into_iter())
        .map(|(path, items)| {
            let path = path.iter().map(|&name| name.to_owned()).collect();
            (path, (None, items))
        })
        .collect();
    let used = BTreeSet::from([(0, Reach::Decl(0))]);
    let mut out = String::new();
    module_symbols(&mut out, "runvil", &groups, &used);
    out
}

#[test]
fn the_sidebar_lists_the_symbols_of_each_module_under_the_module() {
    let groups: Vec<(&[&str], Vec<Named>)> = vec![
        (
            &[],
            vec![
                named("Error", "", "api.Error", Some(0)),
                named("make", "()", "fn.runvil.make", None),
            ],
        ),
        (
            &["effect"],
            vec![named("Round", "", "api.effect.Round", Some(1))],
        ),
        (
            &["vfs", "path"],
            vec![named("join", "!", "api.vfs.path.join", None)],
        ),
    ];
    assert_eq!(
        by_module(groups),
        "<hr>\n<ul class=\"modules\">\n\
         <li><a href=\"#api.mod\">runvil</a>\n<ul>\n\
         <li><a href=\"#api.Error\">Error</a></li>\n\
         <li><a href=\"#fn.runvil.make\">make()</a></li>\n\
         </ul>\n</li>\n\
         <li><a href=\"#api.mod.effect\">effect</a>\n<ul>\n\
         <li><a href=\"#api.effect.Round\"><b>Round</b></a></li>\n\
         </ul>\n</li>\n\
         <li><a href=\"#api.mod.vfs.path\">vfs::path</a>\n<ul>\n\
         <li><a href=\"#api.vfs.path.join\">join!</a></li>\n\
         </ul>\n</li>\n\
         </ul>\n",
        "the crate is a top-level entry like each module, and a type that nothing names is bold"
    );
}

#[test]
fn an_api_in_one_module_has_no_list_by_module() {
    let root: Vec<(&[&str], Vec<Named>)> =
        vec![(&[], vec![named("Error", "", "api.Error", Some(0))])];
    assert_eq!(
        by_module(root),
        "",
        "it would repeat the list of every symbol"
    );
    assert_eq!(by_module(Vec::new()), "");
}

#[test]
fn a_crate_uses_what_it_names_and_what_the_code_of_those_items_names() {
    let item = |d: usize| (0, Reach::Decl(d));
    // Crate 1 names item 0. Crate 3 names item 3, and does not use the
    // facade.
    let named_by = Users::from([
        (item(0), BTreeSet::from([1])),
        (item(3), BTreeSet::from([3])),
    ]);
    // The code of item 0 names item 1, whose code names item 2, whose code
    // names item 0 again. The code of item 3 names item 4.
    let links = Links::from([
        (item(0), BTreeSet::from([item(1)])),
        (item(1), BTreeSet::from([item(2)])),
        (item(2), BTreeSet::from([item(0)])),
        (item(3), BTreeSet::from([item(4)])),
    ]);
    let users = used_by(&[1, 2], &named_by, &links);
    let by_one = BTreeSet::from([1]);
    assert_eq!(
        users,
        Users::from([
            (item(0), by_one.clone()),
            (item(1), by_one.clone()),
            (item(2), by_one)
        ]),
        "crate 1 uses the item it names and what the chain from that item's code names, as \
         it uses the type of a field of a value that it builds; crate 2 names nothing; and \
         what crate 3 names counts for nothing"
    );
    let of =
        |decl: Option<usize>, total| using(&named("Round", "", "api.Round", decl), &users, total);
    assert_eq!(of(Some(2), 2), Some((1, 2)), "crate 1 uses it, crate 2 not");
    assert_eq!(of(Some(4), 2), Some((0, 2)), "neither user reaches it");
    assert_eq!(of(None, 2), None, "the item is not of the run");
    assert_eq!(of(Some(2), 0), None, "no crate uses the facade");
}

type UseNoteCase = (&'static str, Option<(usize, usize)>, &'static str);

const USE_NOTE_CASES: &[UseNoteCase] = &[
    ("every user uses it", Some((4, 4)), ""),
    ("plural users", Some((2, 4)), " &middot; 2 of 4 use it"),
    ("singular user", Some((1, 4)), " &middot; 1 of 4 uses it"),
    ("none of many use it", Some((0, 4)), " &middot; unused"),
    ("none of one uses it", Some((0, 1)), " &middot; unused"),
    ("its one user uses it", Some((1, 1)), ""),
    ("facade has no users", None, ""),
];

#[test]
fn an_item_ends_its_line_with_unused_or_with_how_many_users_use_it() {
    for &(label, using, expected) in USE_NOTE_CASES {
        let mut item = named("Round", "", "api.Round", Some(1));
        item.using = using;
        assert_eq!(item.use_note(), expected, "{label}");
    }
}

#[test]
fn only_the_list_by_module_prints_an_unused_item_dim() {
    let with = |using: Option<(usize, usize)>| {
        let mut item = named("Round", "", "api.Round", Some(1));
        item.using = using;
        item
    };
    let used = BTreeSet::new();
    let plain = "<a href=\"#api.Round\"><b>Round</b></a>";
    assert_eq!(
        symbol_link(&with(Some((0, 4))), &used, true),
        "<a class=\"dim\" href=\"#api.Round\"><b>Round</b></a>",
        "dim, since none of the four uses it, and bold, since no item names it"
    );
    assert_eq!(symbol_link(&with(Some((1, 4))), &used, true), plain);
    assert_eq!(symbol_link(&with(None), &used, true), plain);
    assert_eq!(
        symbol_link(&with(Some((0, 4))), &used, false),
        plain,
        "the list of every symbol by name has no dim name"
    );
    let groups: Groups = [
        (Vec::new(), (None, vec![with(Some((0, 4)))])),
        (
            vec!["effect".to_owned()],
            (None, vec![named("Other", "", "api.effect.Other", Some(2))]),
        ),
    ]
    .into_iter()
    .collect();
    let mut by_module = String::new();
    module_symbols(&mut by_module, "runvil", &groups, &used);
    assert!(
        by_module.contains("<li><a class=\"dim\" href=\"#api.Round\"><b>Round</b></a></li>"),
        "{by_module}"
    );
    let mut by_name = String::new();
    symbols(&mut by_name, &groups, &used);
    assert!(
        by_name.contains(&format!("<li>{plain}</li>")) && !by_name.contains("class=\"dim\""),
        "{by_name}"
    );
}

const USAGE_CASES: &[(&str, &str, [usize; 3], &str)] = &[
    ("no crate uses it", "runvil", [0, 0, 122], ""),
    (
        "many crates none unused",
        "runvil",
        [4, 0, 122],
        " 4 crates here use runvil. Every item is used.",
    ),
    (
        "many crates many unused",
        "runvil",
        [4, 57, 122],
        " 4 crates here use runvil. 57 of its 122 items are unused.",
    ),
    (
        "one crate none unused",
        "relay",
        [1, 0, 6],
        " 1 crate here uses relay. Every item is used.",
    ),
    (
        "one crate one unused",
        "relay",
        [1, 1, 6],
        " 1 crate here uses relay. 1 of its 6 items is unused.",
    ),
    (
        "one crate two unused",
        "relay",
        [1, 2, 6],
        " 1 crate here uses relay. 2 of its 6 items are unused.",
    ),
];

#[test]
fn the_opening_line_counts_the_users_and_the_unused_items() {
    for &(label, title, [users, unused, items], expected) in USAGE_CASES {
        assert_eq!(usage(title, users, unused, items), expected, "{label}");
    }
}

#[test]
fn a_renamed_declaration_and_value_show_the_name_users_write() {
    let krate = test_crate("pub struct Inner;\npub fn make() -> u8 { 0 }\n");
    assert_eq!(public(&krate, "Inner", "Outer"), ["struct Outer"]);
    let item = (krate.modules[0].items.iter())
        .position(|item| item.name == "make")
        .expect("the function is collected");
    let at = ValueRef { module: 0, item };
    assert_eq!(
        block_lines(&krate, &item_block(&krate, at, "build")),
        ["build() -> u8"]
    );
}
