//! The keys each wire type of a target reads or writes, so a drift check
//! can search the docs for every key. A type is a wire type as
//! `Decl::is_wire` says. A field's or a variant's key is its `rename`, or its
//! name under the container's `rename_all`, and each `alias` is a key too; a
//! skipped or flattened field has no key of its own, and a container's `tag`
//! and `content` are keys.

use syn::punctuated::Punctuated;
use syn::{Meta, Token};

use crate::attrs::string_value;
use crate::md::slop::split::Node;
use crate::md::slop::{Obj, Outline};
use crate::model::{MemberKind, Shape, path_order};
use crate::typerefs::strip_raw;

/// What a node's `serde` attributes say about its key.
#[derive(Default)]
struct Serde {
    rename: Vec<String>,
    rename_all: Option<String>,
    aliases: Vec<String>,
    tags: Vec<String>,
    skip: bool,
    flatten: bool,
}

impl Serde {
    /// Reads the `serde` attributes among a node's API attributes, each as
    /// written, such as `serde(rename = "id")`.
    fn of(attrs: &[String]) -> Serde {
        let mut out = Serde::default();
        for attr in attrs.iter().filter(|a| a.starts_with("serde")) {
            let Ok(Meta::List(list)) = syn::parse_str::<Meta>(attr) else {
                continue;
            };
            let Ok(items) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            else {
                continue;
            };
            for item in items {
                out.read(&item);
            }
        }
        out
    }

    fn read(&mut self, item: &Meta) {
        let Some(ident) = item.path().get_ident() else {
            return;
        };
        if ident == "skip" {
            self.skip = true;
            return;
        }
        if ident == "flatten" {
            self.flatten = true;
            return;
        }
        let target = if ident == "rename" {
            Some(&mut self.rename)
        } else if ident == "alias" {
            Some(&mut self.aliases)
        } else if ident == "tag" || ident == "content" {
            Some(&mut self.tags)
        } else if ident == "rename_all" {
            None
        } else {
            return;
        };
        let values: Vec<String> = match item {
            Meta::NameValue(nv) => string_value(&nv.value).into_iter().collect(),
            Meta::List(list) => list
                .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                .map(|inner| {
                    inner
                        .iter()
                        .filter_map(|m| match m {
                            Meta::NameValue(nv) => string_value(&nv.value),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Meta::Path(_) => Vec::new(),
        };
        match target {
            Some(list) => list.extend(values),
            None => self.rename_all = values.into_iter().next(),
        }
    }

    /// Consumes this serde attribute summary and returns the keys of a field
    /// or variant named `name` under a container's `rename_all`.
    fn into_keys(self, name: &str, rule: Option<&str>, variant: bool) -> Vec<String> {
        if self.skip || self.flatten {
            return Vec::new();
        }
        let name = strip_raw(name);
        let mut keys = if self.rename.is_empty() {
            vec![match rule {
                Some(rule) => renamed(name, rule, variant),
                None => name.to_owned(),
            }]
        } else {
            self.rename
        };
        keys.extend(self.aliases);
        keys
    }
}

/// Splits a name into lowercase words: a field's at its underscores, and a
/// variant's at each capital.
fn words(name: &str, variant: bool) -> Vec<String> {
    if !variant {
        return name.split('_').map(str::to_lowercase).collect();
    }
    let mut out: Vec<String> = Vec::new();
    for c in name.chars() {
        if c.is_uppercase() || out.is_empty() {
            out.push(String::new());
        }
        if let Some(last) = out.last_mut() {
            last.extend(c.to_lowercase());
        }
    }
    out
}

/// Applies a `rename_all` rule the way `serde` does.
fn renamed(name: &str, rule: &str, variant: bool) -> String {
    let push_capital = |out: &mut String, word: &str| {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    };
    match rule {
        "lowercase" if variant => name.to_lowercase(),
        "UPPERCASE" => name.to_uppercase(),
        "PascalCase" => {
            let mut out = String::with_capacity(name.len());
            for word in words(name, variant) {
                push_capital(&mut out, &word);
            }
            out
        }
        "camelCase" => {
            let mut out = String::with_capacity(name.len());
            for word in words(name, variant) {
                if out.is_empty() {
                    out.push_str(&word);
                } else {
                    push_capital(&mut out, &word);
                }
            }
            out
        }
        "snake_case" => words(name, variant).join("_"),
        "SCREAMING_SNAKE_CASE" => words(name, variant).join("_").to_uppercase(),
        "kebab-case" => words(name, variant).join("-"),
        "SCREAMING-KEBAB-CASE" => words(name, variant).join("-").to_uppercase(),
        _ => name.to_owned(),
    }
}

/// Returns a record for each wire type of the target that has keys, in
/// path order, its keys sorted.
pub(crate) fn wire_keys(outline: &Outline<'_>) -> Vec<Node> {
    let krate = outline.krate();
    let mut found: Vec<(Vec<String>, Node)> = Vec::new();
    for (d, decl) in krate.decls.iter().enumerate().filter(|(_, d)| d.is_wire()) {
        let container = Serde::of(&decl.meta.attrs);
        let rule = container.rename_all.as_deref();
        let mut keys = container.tags;
        match &decl.shape {
            Shape::Named => {
                for member in &decl.members {
                    if let MemberKind::Field(_) = member.kind {
                        keys.extend(Serde::of(&member.meta.attrs).into_keys(
                            &member.name,
                            rule,
                            false,
                        ));
                    }
                }
            }
            Shape::Enum(variants) => {
                for variant in variants {
                    keys.extend(Serde::of(&variant.meta.attrs).into_keys(
                        &variant.name,
                        rule,
                        true,
                    ));
                }
            }
            Shape::Tuple(_) | Shape::Unit | Shape::Trait { .. } | Shape::Alias(_) => {}
        }
        keys.sort();
        keys.dedup();
        if keys.is_empty() {
            continue;
        }
        let path = krate.decl_path(d);
        let mut obj = Obj::new("wire-keys");
        obj.str("path", path.join("::"))
            .strs("keys", keys)
            .loc("loc", &outline.own(decl.loc));
        found.push((path, obj.build()));
    }
    found.sort_by(|a, b| path_order(&a.0, &b.0));
    found.into_iter().map(|(_, record)| record).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELD_RENAMES: &[(&str, &str)] = &[
        ("camelCase", "totalTokens"),
        ("kebab-case", "total-tokens"),
        ("PascalCase", "TotalTokens"),
        ("lowercase", "total_tokens"),
    ];

    const VARIANT_RENAMES: &[(&str, &str)] = &[
        ("snake_case", "read_only"),
        ("lowercase", "readonly"),
        ("SCREAMING_SNAKE_CASE", "READ_ONLY"),
        ("SCREAMING-KEBAB-CASE", "READ-ONLY"),
        ("camelCase", "readOnly"),
    ];

    type KeyCase = (
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
        &'static [&'static str],
    );

    const KEY_CASES: &[KeyCase] = &[
        (
            "rename-alias",
            "serde(rename = \"id\", alias = \"key\")",
            "name",
            Some("camelCase"),
            &["id", "key"],
        ),
        ("skip", "serde(skip)", "x", None, &[]),
        ("flatten", "serde(flatten)", "x", None, &[]),
        (
            "split-rename",
            "serde(rename(serialize = \"a\", deserialize = \"b\"))",
            "x",
            None,
            &["a", "b"],
        ),
    ];

    #[test]
    fn rename_all_rules_spell_fields_and_variants_as_serde_does() {
        for &(rule, expected) in FIELD_RENAMES {
            assert_eq!(
                renamed("total_tokens", rule, false),
                expected,
                "field-{rule}"
            );
        }
        for &(rule, expected) in VARIANT_RENAMES {
            assert_eq!(renamed("ReadOnly", rule, true), expected, "variant-{rule}");
        }
    }

    #[test]
    fn a_rename_wins_aliases_add_and_skipped_fields_have_none() {
        for &(label, attr, name, rule, expected) in KEY_CASES {
            let attrs = [attr.to_owned()];
            assert_eq!(
                Serde::of(&attrs).into_keys(name, rule, false),
                expected,
                "{label}"
            );
        }
    }
}
