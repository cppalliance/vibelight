//! Expands `macro_rules!` invocations into Rust items the way rustc does,
//! hygiene aside: a definition parses into rules, an invocation takes the
//! first rule whose matcher matches all of its tokens, and the
//! item-position invocations an expansion holds expand in place. Each
//! crate-level expansion prints as Rust into a virtual source file whose
//! origin names the invocation, and the collector reads that file's items
//! into the invoking module.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display};
use std::iter;
use std::rc::Rc;

use proc_macro2::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};
use syn::buffer::Cursor;
use syn::parse::{Parse, ParseStream, Parser};
use syn::{Attribute, Block, Expr, Item, ItemMacro, Meta, Pat, Path, Stmt, Type, Visibility};

use crate::model::{FileId, Loc, ModId, Warning};
use crate::modtree::ModSource;
use crate::source::{Origin, SourceFile};
use crate::{attrs, macros};

/// rustc's default recursion limit: how deep expansions may nest, with the
/// top-level expansion at depth 1.
const DEPTH_LIMIT: usize = 128;

/// The matcher steps one top-level expansion may take.
const STEP_LIMIT: usize = 1_000_000;

/// The output tokens one top-level expansion may write.
const TOKEN_LIMIT: usize = 200_000;

/// The runs of punctuation that rustc lexes as one token. Each entry less
/// its last character is an entry too, or a single character.
const COMPOUND: [&str; 24] = [
    "!=", "%=", "&&", "&=", "*=", "+=", "-=", "->", "..", "...", "..=", "/=", "::", "<<", "<<=",
    "<=", "==", "=>", ">=", ">>", ">>=", "^=", "|=", "||",
];

/// The items one invocation expands into, parsed from the virtual file
/// that holds them.
pub(crate) struct Expansion {
    pub(crate) file: FileId,
    pub(crate) items: Vec<Item>,
}

/// The expansions of a crate, keyed by the invoking file and the byte where
/// the invocation's path starts.
pub(crate) type Expansions = BTreeMap<(FileId, usize), Expansion>;

/// The crate's definitions, each parsed or with why it does not parse, by
/// name and with the module that holds it.
type Definitions = BTreeMap<String, Vec<(ModId, Result<MacroRules, String>)>>;

/// Returns the byte where an invocation's path starts in its file, the key
/// of its expansion.
pub(crate) fn key(file: &SourceFile, mac: &ItemMacro) -> usize {
    file.start(mac.mac.path.segments[0].ident.span())
}

/// Expands every item-position invocation of a walked tree that names a
/// `macro_rules!` definition of the crate, test-only ones aside. Appends a
/// virtual file per expansion to `files` and a warning per invocation that
/// does not expand, and returns the expansions.
pub(crate) fn expand(
    files: &mut Vec<SourceFile>,
    sources: &[ModSource],
    warnings: &mut Vec<Warning>,
) -> Expansions {
    let mut definitions = Definitions::new();
    for (m, source) in sources.iter().enumerate() {
        for item in &source.items {
            let Item::Macro(mac) = item else {
                continue;
            };
            if let (Some(name), false) = (&mac.ident, attrs::is_test_only(&mac.attrs)) {
                if mac.mac.path.is_ident("macro_rules") {
                    let rules = MacroRules::parse(&mac.mac.tokens).map_err(|f| f.to_string());
                    let name = name.to_string();
                    definitions.entry(name).or_default().push((m, rules));
                }
            }
        }
    }
    let parents: Vec<Option<ModId>> = sources.iter().map(|s| s.decl.map(|(p, _)| p)).collect();
    let resolver = Resolver {
        definitions: &definitions,
        parents: &parents,
    };
    let mut out = Expansions::new();
    for (m, source) in sources.iter().enumerate() {
        for item in &source.items {
            let Item::Macro(mac) = item else {
                continue;
            };
            if mac.mac.path.is_ident("macro_rules") || attrs::is_test_only(&mac.attrs) {
                continue;
            }
            let rules = match resolver.resolve(m, &mac.mac.path) {
                Ok(Some(rules)) => rules,
                Ok(None) => continue,
                Err(reason) => {
                    warnings.push(warning(&files[source.file], mac, &reason));
                    continue;
                }
            };
            let lookup = |path: &Path| resolver.resolve(m, path).ok().flatten();
            let printed = expand_items(rules, &mac.mac.tokens, &lookup)
                .map_err(|failure| failure.to_string())
                .and_then(|items| printed(items, &mac.attrs));
            let invoking = &files[source.file];
            let (text, parsed) = match printed {
                Ok(text) => {
                    let parsed = syn::parse_file(&text);
                    (text, parsed)
                }
                Err(reason) => {
                    warnings.push(warning(invoking, mac, &reason));
                    continue;
                }
            };
            let Ok(parsed) = parsed else {
                warnings.push(warning(invoking, mac, "the expansion prints as no items"));
                continue;
            };
            if parsed.items.is_empty() {
                continue;
            }
            let at = mac.mac.path.segments[0].ident.span().start();
            let origin = Origin {
                loc: Loc {
                    file: source.file,
                    line: u32::try_from(at.line).unwrap_or(0),
                },
                module: m,
                via: format!("{}!", macros::path_text(&mac.mac.path)),
            };
            let key = (source.file, key(invoking, mac));
            let mut file = SourceFile::new(invoking.rel.clone(), &text);
            file.origin = Some(origin);
            let expansion = Expansion {
                file: files.len(),
                items: parsed.items,
            };
            files.push(file);
            out.insert(key, expansion);
        }
    }
    out
}

/// Resolves macro names to the crate's definitions.
struct Resolver<'d> {
    definitions: &'d Definitions,
    /// Each module's parent, `None` for the root.
    parents: &'d [Option<ModId>],
}

impl<'d> Resolver<'d> {
    /// Returns the definition that an invocation in module `m` names: `None`
    /// for a name the crate does not define, or a path into another crate,
    /// and why not when the crate defines the name but no definition is
    /// the one, or the one does not parse.
    fn resolve(&self, m: ModId, path: &Path) -> Result<Option<&'d MacroRules>, String> {
        let first = &path.segments[0].ident;
        let inside =
            path.segments.len() == 1 || first == "crate" || first == "self" || first == "super";
        let Some(last) = path.segments.last().filter(|_| inside) else {
            return Ok(None);
        };
        let Some(found) = self.definitions.get(&last.ident.to_string()) else {
            return Ok(None);
        };
        let rules = if let [(_, only)] = found.as_slice() {
            only
        } else {
            let mut at = Some(m);
            loop {
                let Some(module) = at else {
                    let n = found.len();
                    return Err(format!(
                        "the crate defines it {n} times, and no module around the invocation does"
                    ));
                };
                let mut defs = found.iter().filter(|def| def.0 == module);
                match (defs.next(), defs.next()) {
                    (Some((_, one)), None) => break one,
                    (None, _) => at = self.parents[module],
                    (Some(_), Some(_)) => {
                        let count = 2 + defs.count();
                        return Err(format!("one module defines it {count} times"));
                    }
                }
            }
        };
        rules.as_ref().map(Some).map_err(Clone::clone)
    }
}

/// Prints an expansion's items as Rust, each with the invocation's `cfg`
/// attributes first, or says why it cannot: an expansion that writes a
/// `mod` item would give the module tree a module no file walk found.
fn printed(mut items: Vec<Item>, attrs: &[Attribute]) -> Result<String, String> {
    if items.iter().any(|item| matches!(item, Item::Mod(_))) {
        return Err("the expansion writes a `mod` item".to_owned());
    }
    for item in &mut items {
        if let Some(own) = attrs_mut(item) {
            own.splice(
                0..0,
                attrs.iter().filter(|a| a.path().is_ident("cfg")).cloned(),
            );
        }
    }
    let file = syn::File {
        shebang: None,
        frontmatter: None,
        attrs: Vec::new(),
        items,
    };
    Ok(prettyplease::unparse(&file))
}

/// Returns an item's attributes, or `None` for an item syn keeps as tokens.
fn attrs_mut(item: &mut Item) -> Option<&mut Vec<Attribute>> {
    Some(match item {
        Item::Const(i) => &mut i.attrs,
        Item::Enum(i) => &mut i.attrs,
        Item::ExternCrate(i) => &mut i.attrs,
        Item::Fn(i) => &mut i.attrs,
        Item::ForeignMod(i) => &mut i.attrs,
        Item::Impl(i) => &mut i.attrs,
        Item::Macro(i) => &mut i.attrs,
        Item::Mod(i) => &mut i.attrs,
        Item::Static(i) => &mut i.attrs,
        Item::Struct(i) => &mut i.attrs,
        Item::Trait(i) => &mut i.attrs,
        Item::TraitAlias(i) => &mut i.attrs,
        Item::Type(i) => &mut i.attrs,
        Item::Union(i) => &mut i.attrs,
        Item::Use(i) => &mut i.attrs,
        _ => return None,
    })
}

/// Returns the warning for an invocation that does not expand.
fn warning(file: &SourceFile, mac: &ItemMacro, reason: &str) -> Warning {
    let at = mac.mac.path.segments[0].ident.span().start();
    let name = macros::path_text(&mac.mac.path);
    Warning {
        file: file.rel.clone(),
        line: u32::try_from(at.line).unwrap_or(0),
        message: format!("macro `{name}!` not expanded: {reason}"),
    }
}

/// One parsed `macro_rules!` definition.
struct MacroRules {
    rules: Vec<Rule>,
}

/// One rule: its matcher and its transcriber, each parsed, or the reason the
/// engine does not handle it, which fails an expansion only when the
/// expansion reaches it.
struct Rule {
    matcher: Result<Vec<Matcher>, String>,
    transcriber: Result<Vec<Piece>, String>,
}

/// Why an expansion stopped.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// A construct the engine does not handle, with a short reason.
    Unsupported(String),
    /// No rule's matcher matches all of the input.
    NoRuleMatched,
    /// The budget's matcher steps ran out.
    StepLimit,
    /// Expansions nested deeper than rustc's default recursion limit.
    DepthLimit,
    /// The budget's output tokens ran out.
    TooLarge,
    /// The transcribed tokens are not Rust items, with syn's message.
    NotItems(String),
}

impl Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(reason) => write!(f, "unsupported: {reason}"),
            Self::NoRuleMatched => f.write_str("no rule matched"),
            Self::StepLimit => f.write_str("the step limit was reached"),
            Self::DepthLimit => f.write_str("the depth limit was reached"),
            Self::TooLarge => f.write_str("the expansion is too large"),
            Self::NotItems(message) => write!(f, "the expansion is not items: {message}"),
        }
    }
}

impl MacroRules {
    /// Parses the tokens inside a `macro_rules! name { ... }` definition's
    /// braces: rules `(matcher) => {transcriber}` separated by `;`, with an
    /// optional trailing `;`. Each side may use any delimiter. A rule that
    /// holds a construct the engine does not handle still parses, and only
    /// an expansion that reaches it fails, with `Failure::Unsupported`.
    fn parse(body: &TokenStream) -> Result<Self, Failure> {
        let trees: Vec<TokenTree> = body.clone().into_iter().collect();
        let mut rest = trees.as_slice();
        let mut rules = Vec::new();
        while !rest.is_empty() {
            let [
                TokenTree::Group(matcher),
                TokenTree::Punct(eq),
                TokenTree::Punct(gt),
                TokenTree::Group(transcriber),
                after @ ..,
            ] = rest
            else {
                return Err(unsupported(
                    "a rule that is not `(matcher) => {transcriber}`",
                ));
            };
            if eq.as_char() != '=' || gt.as_char() != '>' {
                return Err(unsupported("a rule whose sides `=>` does not separate"));
            }
            rules.push(Rule {
                matcher: parse_matcher(&matcher.stream()),
                transcriber: parse_transcriber(&transcriber.stream()),
            });
            rest = match after {
                [TokenTree::Punct(semi), next @ ..] if semi.as_char() == ';' => next,
                [] => after,
                _ => return Err(unsupported("rules that `;` does not separate")),
            };
        }
        Ok(Self { rules })
    }

    /// Transcribes `input`, the tokens inside an invocation's delimiters,
    /// with the first rule whose matcher matches all of it.
    fn apply(&self, input: &TokenStream, budget: &mut Budget) -> Result<TokenStream, Failure> {
        let tokens = normalized(input.clone().into_iter().collect());
        for rule in &self.rules {
            let matcher = rule
                .matcher
                .as_ref()
                .map_err(|reason| unsupported(reason))?;
            if let Some(bindings) = match_tokens(matcher, &tokens, budget)? {
                let pieces = rule
                    .transcriber
                    .as_ref()
                    .map_err(|reason| unsupported(reason))?;
                return transcribe(pieces, &bindings, budget);
            }
        }
        Err(Failure::NoRuleMatched)
    }
}

/// Shared limits for one top-level expansion: matcher steps and output tokens.
struct Budget {
    steps: usize,
    tokens: usize,
}

impl Budget {
    /// Returns a budget of 1,000,000 matcher steps and 200,000 output tokens.
    fn new() -> Self {
        Self {
            steps: STEP_LIMIT,
            tokens: TOKEN_LIMIT,
        }
    }

    /// Spends one matcher step, or fails with `Failure::StepLimit` when none
    /// is left.
    fn step(&mut self) -> Result<(), Failure> {
        self.steps(1)
    }

    /// Spends `count` matcher steps, one for each token a parse or a copy
    /// reads, or fails with `Failure::StepLimit` when fewer are left.
    fn steps(&mut self, count: usize) -> Result<(), Failure> {
        self.steps = self.steps.checked_sub(count).ok_or(Failure::StepLimit)?;
        Ok(())
    }

    /// Spends `count` output tokens, or fails with `Failure::TooLarge` when
    /// fewer are left.
    fn emit(&mut self, count: usize) -> Result<(), Failure> {
        self.tokens = self.tokens.checked_sub(count).ok_or(Failure::TooLarge)?;
        Ok(())
    }
}

/// Expands an item-position invocation into items: transcribes `input` with
/// `rules`, parses the result as items, and expands each nested
/// item-position invocation whose path `lookup` resolves, in place and depth
/// first, up to depth 128 (rustc's default recursion limit).
fn expand_items<'r>(
    rules: &'r MacroRules,
    input: &TokenStream,
    lookup: &impl Fn(&Path) -> Option<&'r MacroRules>,
) -> Result<Vec<Item>, Failure> {
    expand_once(rules, input, lookup, &mut Budget::new(), 1)
}

/// Expands one invocation at `depth` for `expand_items`, spending from the
/// budget of the whole top-level call.
fn expand_once<'r>(
    rules: &'r MacroRules,
    input: &TokenStream,
    lookup: &impl Fn(&Path) -> Option<&'r MacroRules>,
    budget: &mut Budget,
    depth: usize,
) -> Result<Vec<Item>, Failure> {
    if depth > DEPTH_LIMIT {
        return Err(Failure::DepthLimit);
    }
    let tokens = rules.apply(input, budget)?;
    let file =
        syn::parse2::<syn::File>(tokens).map_err(|error| Failure::NotItems(error.to_string()))?;
    let mut items = Vec::new();
    for item in file.items {
        match invocation(&item, lookup) {
            Some((nested, tokens)) => {
                items.extend(expand_once(nested, tokens, lookup, budget, depth + 1)?);
            }
            None => items.push(item),
        }
    }
    Ok(items)
}

/// Returns the definition `lookup` resolves for an item-position invocation,
/// with the invocation's tokens, or `None` for any other item, a
/// `macro_rules!` definition included.
fn invocation<'i, 'r>(
    item: &'i Item,
    lookup: &impl Fn(&Path) -> Option<&'r MacroRules>,
) -> Option<(&'r MacroRules, &'i TokenStream)> {
    let Item::Macro(item) = item else {
        return None;
    };
    if item.mac.path.is_ident("macro_rules") {
        return None;
    }
    Some((lookup(&item.mac.path)?, &item.mac.tokens))
}

/// Returns `Failure::Unsupported` with `reason`.
fn unsupported(reason: &str) -> Failure {
    Failure::Unsupported(reason.to_owned())
}

/// A repetition operator.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    /// `*`: any number of iterations.
    Any,
    /// `+`: at least one iteration.
    Many,
    /// `?`: at most one iteration.
    Maybe,
}

/// Parses what follows the parentheses of a repetition, `sep? op`, and
/// returns the separator's tokens, empty when there is none, the operator,
/// and how many trees they took. The separator is one token as rustc lexes
/// it, so `=>` and `::` are separators too.
fn repetition(rest: &[TokenTree]) -> Result<(Vec<TokenTree>, Op, usize), String> {
    if let Some(op) = operator(rest) {
        return Ok((Vec::new(), op, 1));
    }
    let len = token_len(rest);
    let missing = "a repetition without `*`, `+`, or `?`".to_owned();
    if len == 0 || matches!(rest.first(), Some(TokenTree::Group(_))) {
        return Err(missing);
    }
    match operator(&rest[len..]) {
        Some(Op::Maybe) => Err("a `?` repetition with a separator".to_owned()),
        Some(op) => Ok((rest[..len].to_vec(), op, len + 1)),
        None => Err(missing),
    }
}

/// Returns the repetition operator that is the whole first token of `tokens`.
fn operator(tokens: &[TokenTree]) -> Option<Op> {
    let Some(TokenTree::Punct(punct)) = tokens.first() else {
        return None;
    };
    if token_len(tokens) != 1 {
        return None;
    }
    match punct.as_char() {
        '*' => Some(Op::Any),
        '+' => Some(Op::Many),
        '?' => Some(Op::Maybe),
        _ => None,
    }
}

/// Returns how many trees at the start of `tokens` rustc lexes as one token:
/// two for a lifetime, the length of a run of joint punctuation that forms
/// one compound operator, or else one; none for no tokens.
fn token_len(tokens: &[TokenTree]) -> usize {
    let Some(TokenTree::Punct(first)) = tokens.first() else {
        return usize::from(!tokens.is_empty());
    };
    if first.as_char() == '\'' && matches!(tokens.get(1), Some(TokenTree::Ident(_))) {
        return 2;
    }
    let mut buf = [0u8; 3];
    let Ok(b0) = u8::try_from(first.as_char()) else {
        return 1;
    };
    buf[0] = b0;
    let mut len = 1;
    while len < buf.len() {
        let (Some(TokenTree::Punct(last)), Some(TokenTree::Punct(next))) =
            (tokens.get(len - 1), tokens.get(len))
        else {
            break;
        };
        let Ok(byte) = u8::try_from(next.as_char()) else {
            break;
        };
        buf[len] = byte;
        if last.spacing() != Spacing::Joint
            || !COMPOUND.iter().any(|op| op.as_bytes() == &buf[..=len])
        {
            break;
        }
        len += 1;
    }
    len
}

/// Returns `tokens` with the spacing that only a neighbor gave made alone:
/// punctuation stays joint only inside a token rustc lexes as one, so that
/// the `,` of `,$x` matches a `,` with any spacing and writes no glue.
fn normalized(mut tokens: Vec<TokenTree>) -> Vec<TokenTree> {
    let mut at = 0;
    while at < tokens.len() {
        let len = token_len(&tokens[at..]);
        if let Some(TokenTree::Punct(last)) = tokens.get_mut(at + len - 1) {
            *last = alone(last);
        }
        at += len;
    }
    tokens
}

/// Returns `punct` with alone spacing.
fn alone(punct: &Punct) -> Punct {
    let mut alone = Punct::new(punct.as_char(), Spacing::Alone);
    alone.set_span(punct.span());
    alone
}

/// What a fragment `$name:kind` matches; `expr_2021` is `expr` without `_`
/// and `const` blocks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Block,
    Expr,
    Expr2021,
    Ident,
    Item,
    Lifetime,
    Literal,
    Meta,
    Pat,
    PatParam,
    Path,
    Stmt,
    Tt,
    Ty,
    Vis,
}

impl Kind {
    /// Returns the kind a fragment specifier names.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "block" => Self::Block,
            "expr" => Self::Expr,
            "expr_2021" => Self::Expr2021,
            "ident" => Self::Ident,
            "item" => Self::Item,
            "lifetime" => Self::Lifetime,
            "literal" => Self::Literal,
            "meta" => Self::Meta,
            "pat" => Self::Pat,
            "pat_param" => Self::PatParam,
            "path" => Self::Path,
            "stmt" => Self::Stmt,
            "tt" => Self::Tt,
            "ty" => Self::Ty,
            "vis" => Self::Vis,
            _ => return None,
        })
    }
}

/// Returns how many trees at the start of `tokens` a fragment of `kind`
/// takes, or `None` when none starts there, spending a step for each tree a
/// parse reads. A kind syn parses gets a short window first, so that a long
/// input is not parsed again for every fragment: one tree for `block` and
/// two for `vis`, which hold any such fragment, and for the others the
/// trees up to where the fragment must end if it gets that far, a result
/// that stands only when it fills the window. No type, path, or parameter
/// pattern holds a `|` outside a group, so their windows end there too.
fn fragment_len(
    kind: Kind,
    tokens: &[TokenTree],
    budget: &mut Budget,
) -> Result<Option<usize>, Failure> {
    let parse: fn(ParseStream<'_>) -> syn::Result<()> = match kind {
        Kind::Ident => {
            let found = matches!(tokens.first(), Some(TokenTree::Ident(ident)) if ident != "_");
            return Ok(found.then_some(1));
        }
        Kind::Lifetime => {
            return Ok(
                matches!(tokens, [TokenTree::Punct(quote), TokenTree::Ident(_), ..]
                if quote.as_char() == '\'')
                .then_some(2),
            );
        }
        Kind::Literal => return Ok(literal_len(tokens)),
        Kind::Tt => return Ok(Some(token_len(tokens)).filter(|&len| len > 0)),
        Kind::Stmt => return stmt_len(tokens, budget),
        Kind::Expr2021 if matches!(tokens.first(), Some(TokenTree::Ident(word)) if word == "_" || word == "const") =>
        {
            return Ok(None);
        }
        Kind::Block => skip::<Block>,
        Kind::Expr | Kind::Expr2021 => skip::<Expr>,
        Kind::Item => skip::<Item>,
        Kind::Meta => skip::<Meta>,
        Kind::Pat => |input| Pat::parse_multi_with_leading_vert(input).map(drop),
        Kind::PatParam => |input| Pat::parse_single(input).map(drop),
        Kind::Path => skip::<Path>,
        Kind::Ty => skip::<Type>,
        Kind::Vis => skip::<Visibility>,
    };
    let bar = || (tokens.iter()).position(|tree| is_punct(tree, '|'));
    let (end, exact) = match kind {
        Kind::Block => (1, true),
        Kind::Vis => (2, true),
        Kind::Item => (
            past(tokens, |tree| is_punct(tree, ';') || is_brace(tree)),
            false,
        ),
        Kind::Ty | Kind::Path | Kind::PatParam => {
            (expr_end(tokens).min(bar().unwrap_or(tokens.len())), false)
        }
        Kind::Expr
        | Kind::Expr2021
        | Kind::Ident
        | Kind::Lifetime
        | Kind::Literal
        | Kind::Meta
        | Kind::Pat
        | Kind::Stmt
        | Kind::Tt => (expr_end(tokens), false),
    };
    let end = end.min(tokens.len());
    budget.steps(end)?;
    let found = parsed_len(parse, tokens[..end].iter().cloned());
    if exact || end == tokens.len() || found == Some(end) {
        return Ok(found);
    }
    budget.steps(tokens.len())?;
    Ok(parsed_len(parse, tokens.iter().cloned()))
}

/// Returns how many trees a `stmt` fragment takes from the start of
/// `tokens`, as rustc reads one: a statement that ends where a `,`, `;`, or
/// `=>` may follow it, without a `;` it does not own, and an item with the
/// `;` its own syntax ends in, as `struct S;` has.
fn stmt_len(tokens: &[TokenTree], budget: &mut Budget) -> Result<Option<usize>, Failure> {
    let arrow = |at: usize| tokens.get(at + 1).is_some_and(|next| is_punct(next, '>'));
    let follows = |at: &usize| match &tokens[*at] {
        TokenTree::Punct(punct) if punct.as_char() == ',' || punct.as_char() == ';' => true,
        TokenTree::Punct(eq) => eq.as_char() == '=' && eq.spacing() == Spacing::Joint && arrow(*at),
        _ => false,
    };
    for end in (1..tokens.len()).filter(follows).chain([tokens.len()]) {
        if end > 0 && tokens.get(end).is_some_and(|tree| is_punct(tree, ';')) {
            budget.steps(end + 1)?;
            if parsed_len(skip::<Item>, tokens[..=end].iter().cloned()) == Some(end + 1) {
                return Ok(Some(end + 1));
            }
        }
        budget.steps(end + 1)?;
        let semi = iter::once(Punct::new(';', Spacing::Alone).into());
        let found = parsed_len(skip::<Stmt>, tokens[..end].iter().cloned().chain(semi));
        if end > 0 && (found == Some(end) || found == Some(end + 1)) {
            return Ok(Some(end));
        }
    }
    Ok(None)
}

/// Returns how many trees a `literal` fragment takes from the start of
/// `tokens`: a literal, `true`, or `false`, after an optional `-`.
fn literal_len(tokens: &[TokenTree]) -> Option<usize> {
    let minus = usize::from(matches!(tokens.first(), Some(tree) if is_punct(tree, '-')));
    match tokens.get(minus)? {
        TokenTree::Literal(_) => Some(minus + 1),
        TokenTree::Ident(word) if word == "true" || word == "false" => Some(minus + 1),
        _ => None,
    }
}

/// Returns the index just past the first tree of `tokens` that `ends` an
/// item or statement reaching that far, or the length when none does. A
/// parse of the trees before that index stands only when it takes them all.
fn past(tokens: &[TokenTree], ends: impl Fn(&TokenTree) -> bool) -> usize {
    tokens
        .iter()
        .position(ends)
        .map_or(tokens.len(), |at| at + 1)
}

/// Returns the index of the first `,`, `;`, or `=>` in `tokens`, or the
/// length when there is none. An expression, type, pattern, path, or meta
/// holds one outside a group only inside a closure's `|...|` or a generic
/// `<...>`, which the trees before it leave open, so a parse of them that
/// takes them all is the fragment's whole parse.
fn expr_end(tokens: &[TokenTree]) -> usize {
    (0..tokens.len())
        .find(|&at| {
            let arrow = matches!(&tokens[at], TokenTree::Punct(eq)
                if eq.as_char() == '=' && eq.spacing() == Spacing::Joint)
                && tokens.get(at + 1).is_some_and(|next| is_punct(next, '>'));
            arrow || is_punct(&tokens[at], ',') || is_punct(&tokens[at], ';')
        })
        .unwrap_or(tokens.len())
}

/// Runs `parse` with syn at the start of `tokens` and returns how many trees
/// it took, or `None` when it fails or stops inside an invisible group.
fn parsed_len(
    parse: fn(ParseStream<'_>) -> syn::Result<()>,
    tokens: impl IntoIterator<Item = TokenTree>,
) -> Option<usize> {
    let counted = |input: ParseStream<'_>| {
        let start = input.cursor();
        parse(input)?;
        let end = input.cursor();
        let mut cursor = start;
        let mut taken = 0;
        while cursor != end {
            let Some((_, next)) = cursor.token_tree() else {
                return Err(input.error("the fragment stops inside an invisible group"));
            };
            cursor = next;
            taken += 1;
        }
        input.step(|_| Ok(((), Cursor::empty())))?;
        Ok(taken)
    };
    counted.parse2(tokens.into_iter().collect()).ok()
}

/// Parses one `T` and drops it.
fn skip<T: Parse>(input: ParseStream<'_>) -> syn::Result<()> {
    input.parse::<T>().map(drop)
}

/// Tells whether `tree` is the punctuation `ch`.
fn is_punct(tree: &TokenTree, ch: char) -> bool {
    matches!(tree, TokenTree::Punct(punct) if punct.as_char() == ch)
}

/// Tells whether `tree` is a brace group.
fn is_brace(tree: &TokenTree) -> bool {
    matches!(tree, TokenTree::Group(group) if group.delimiter() == Delimiter::Brace)
}

/// One element of a matcher.
enum Matcher {
    /// An identifier, punctuation, or literal that the input must repeat.
    Token(TokenTree),
    /// A group whose contents the inner matcher must match whole.
    Group(Delimiter, Vec<Matcher>),
    /// A fragment `$name:kind`.
    Fragment(String, Kind),
    /// A repetition `$( ... ) sep? op`.
    Repeat(MatchRepeat),
}

/// A repetition in a matcher.
struct MatchRepeat {
    body: Vec<Matcher>,
    /// The separator's tokens, empty when there is none.
    sep: Vec<TokenTree>,
    op: Op,
    /// Every metavariable the body binds, at any depth.
    names: Vec<String>,
}

/// The token trees one fragment consumed, and its kind.
struct Fragment {
    tokens: Vec<TokenTree>,
    kind: Kind,
}

/// What a metavariable captured: one fragment, or one capture for each
/// iteration of the outermost repetition it is inside.
enum Capture {
    One(Fragment),
    Many(Vec<Capture>),
}

/// The captures of a match, by metavariable name.
type Bindings = BTreeMap<String, Capture>;

/// Parses a matcher, or returns why the engine does not handle it.
fn parse_matcher(stream: &TokenStream) -> Result<Vec<Matcher>, String> {
    let mut names = Vec::new();
    let matcher = matcher_level(stream, &mut names)?;
    let count = names.len();
    names.sort();
    names.dedup();
    if names.len() == count {
        Ok(matcher)
    } else {
        Err("a metavariable bound twice".to_owned())
    }
}

/// Parses one level of a matcher, adding each name it binds to `names`.
fn matcher_level(stream: &TokenStream, names: &mut Vec<String>) -> Result<Vec<Matcher>, String> {
    let trees = normalized(stream.clone().into_iter().collect());
    let mut matcher = Vec::new();
    let mut at = 0;
    while let Some(tree) = trees.get(at) {
        at += 1;
        matcher.push(match tree {
            TokenTree::Group(group) => {
                Matcher::Group(group.delimiter(), matcher_level(&group.stream(), names)?)
            }
            TokenTree::Punct(dollar) if dollar.as_char() == '$' && at < trees.len() => {
                let (element, used) = matcher_metavariable(&trees[at..], names)?;
                at += used;
                element
            }
            token => Matcher::Token(token.clone()),
        });
    }
    Ok(matcher)
}

/// Parses what follows a `$` in a matcher, a fragment or a repetition, and
/// returns it with how many trees it took.
fn matcher_metavariable(
    rest: &[TokenTree],
    names: &mut Vec<String>,
) -> Result<(Matcher, usize), String> {
    match rest {
        [
            TokenTree::Ident(name),
            TokenTree::Punct(colon),
            TokenTree::Ident(kind),
            ..,
        ] if colon.as_char() == ':' && name != "crate" => {
            let kind = Kind::named(&kind.to_string())
                .ok_or_else(|| format!("the fragment kind `{kind}`"))?;
            let name = name.to_string();
            names.push(name.clone());
            Ok((Matcher::Fragment(name, kind), 3))
        }
        [TokenTree::Group(group), after @ ..] if group.delimiter() == Delimiter::Parenthesis => {
            let first = names.len();
            let body = matcher_level(&group.stream(), names)?;
            let (sep, op, used) = repetition(after)?;
            let names = names[first..].to_vec();
            Ok((
                Matcher::Repeat(MatchRepeat {
                    body,
                    sep,
                    op,
                    names,
                }),
                1 + used,
            ))
        }
        _ => Err("a `$` that starts neither a fragment nor a repetition".to_owned()),
    }
}

/// Matches normalized `tokens` against `matcher` and returns the captures of
/// the first match that consumes them all, or `None` when there is none.
fn match_tokens(
    matcher: &[Matcher],
    tokens: &[TokenTree],
    budget: &mut Budget,
) -> Result<Option<Bindings>, Failure> {
    let mut search = Search {
        log: Vec::new(),
        budget,
    };
    let found = search.level(matcher, tokens)?;
    Ok(found.then(|| bindings(search.log)))
}

/// A backtracking search for one match, with the log of the path it is on.
struct Search<'m, 'b> {
    log: Vec<Entry<'m>>,
    budget: &'b mut Budget,
}

/// One event on the path of a match. Replaying a match's log in order
/// rebuilds its captures.
enum Entry<'m> {
    /// A fragment bound a metavariable.
    Bind(&'m str, Fragment),
    /// A repetition began.
    Open(&'m MatchRepeat),
    /// An iteration of the innermost open repetition began.
    Next,
    /// The innermost open repetition ended.
    Close,
}

/// Where a match stands at one level: the elements left in the sequence it
/// is in, its position in the tokens, and the iteration it is inside.
struct State<'m> {
    elems: &'m [Matcher],
    pos: usize,
    frame: Option<Rc<At<'m>>>,
}

/// A repetition between iterations: `count` iterations are done, the next
/// tokens start at `pos`, `rest` follows the repetition, and `outer` is the
/// iteration the repetition is inside. The frame of an iteration in progress
/// is the point where that iteration began.
#[derive(Clone)]
struct At<'m> {
    rep: &'m MatchRepeat,
    count: usize,
    pos: usize,
    rest: &'m [Matcher],
    outer: Option<Rc<At<'m>>>,
}

/// A point to come back to when the path ahead fails: ending the
/// repetition at `at`, with the log cut back to `log` entries.
struct Choice<'m> {
    log: usize,
    at: At<'m>,
}

impl<'m> Search<'m, '_> {
    /// Tells whether `matcher` matches all of `tokens`, leaving the entries
    /// of the first such match on the log.
    fn level(&mut self, matcher: &'m [Matcher], tokens: &[TokenTree]) -> Result<bool, Failure> {
        let mut choices = Vec::new();
        let mut state = State {
            elems: matcher,
            pos: 0,
            frame: None,
        };
        while !self.run(&mut state, &mut choices, tokens)? {
            let Some(choice) = choices.pop() else {
                return Ok(false);
            };
            self.log.truncate(choice.log);
            state = self.stop(choice.at);
        }
        Ok(true)
    }

    /// Advances `state` until its path matches all of `tokens` or fails,
    /// pushing a choice at each repetition that could also end where the
    /// path takes one more iteration. A group matches when the inner matcher
    /// matches its contents whole, and its first such match stands, since
    /// whether the rest matches depends only on where the group ends.
    fn run(
        &mut self,
        state: &mut State<'m>,
        choices: &mut Vec<Choice<'m>>,
        tokens: &[TokenTree],
    ) -> Result<bool, Failure> {
        loop {
            self.budget.step()?;
            let Some((first, rest)) = state.elems.split_first() else {
                let Some(frame) = state.frame.take() else {
                    return Ok(state.pos == tokens.len());
                };
                let progressed = state.pos > frame.pos;
                let mut at = Rc::unwrap_or_clone(frame);
                at.count += 1;
                at.pos = state.pos;
                if !self.decide(state, choices, tokens, at, progressed)? {
                    return Ok(false);
                }
                continue;
            };
            let taken = match first {
                Matcher::Token(want) => tokens
                    .get(state.pos)
                    .is_some_and(|got| same(want, got))
                    .then_some(1),
                Matcher::Group(delimiter, inner) => match tokens.get(state.pos) {
                    Some(TokenTree::Group(group)) if group.delimiter() == *delimiter => {
                        let inside = normalized(group.stream().into_iter().collect());
                        self.budget.steps(inside.len())?;
                        self.level(inner, &inside)?.then_some(1)
                    }
                    _ => None,
                },
                Matcher::Fragment(name, kind) => {
                    self.fragment(name, *kind, tokens.get(state.pos..).unwrap_or_default())?
                }
                Matcher::Repeat(rep) => {
                    let outer = state.frame.take();
                    let at = At {
                        rep,
                        count: 0,
                        pos: state.pos,
                        rest,
                        outer,
                    };
                    if !self.decide(state, choices, tokens, at, true)? {
                        return Ok(false);
                    }
                    continue;
                }
            };
            let Some(taken) = taken else {
                return Ok(false);
            };
            state.elems = rest;
            state.pos += taken;
        }
    }

    /// Goes on from a repetition between iterations: into one more iteration
    /// when the operator allows it and any separator is there, keeping the
    /// end of the repetition as a choice, or else past the end. Returns false
    /// when neither is possible. An iteration that took no tokens is the
    /// last unless a separator follows it, so a body that matches nothing
    /// cannot loop.
    fn decide(
        &mut self,
        state: &mut State<'m>,
        choices: &mut Vec<Choice<'m>>,
        tokens: &[TokenTree],
        at: At<'m>,
        progressed: bool,
    ) -> Result<bool, Failure> {
        let may_end = at.count > 0 || at.rep.op != Op::Many;
        let moves = progressed || !at.rep.sep.is_empty();
        let may_go_on = moves && (at.count == 0 || at.rep.op != Op::Maybe);
        let start = if may_go_on {
            self.separator(&at, tokens)?
        } else {
            None
        };
        let Some(start) = start else {
            if may_end {
                *state = self.stop(at);
            }
            return Ok(may_end);
        };
        if may_end {
            choices.push(Choice {
                log: self.log.len(),
                at: at.clone(),
            });
        }
        let rep = at.rep;
        if at.count == 0 {
            self.log.push(Entry::Open(rep));
        }
        self.log.push(Entry::Next);
        *state = State {
            elems: &rep.body,
            pos: start,
            frame: Some(Rc::new(at)),
        };
        Ok(true)
    }

    /// Ends the repetition at `at` and returns where the match goes on.
    fn stop(&mut self, at: At<'m>) -> State<'m> {
        if at.count == 0 {
            self.log.push(Entry::Open(at.rep));
        }
        self.log.push(Entry::Close);
        State {
            elems: at.rest,
            pos: at.pos,
            frame: at.outer,
        }
    }

    /// Returns where one more iteration's body starts: past the separator
    /// when one is due, or `None` when it is missing.
    fn separator(&mut self, at: &At<'m>, tokens: &[TokenTree]) -> Result<Option<usize>, Failure> {
        let sep = &at.rep.sep;
        if at.count == 0 || sep.is_empty() {
            return Ok(Some(at.pos));
        }
        self.budget.step()?;
        let end = at.pos + sep.len();
        let found = tokens
            .get(at.pos..end)
            .is_some_and(|got| sep.iter().zip(got).all(|(want, got)| same(want, got)));
        Ok(found.then_some(end))
    }

    /// Binds `name` to the fragment of `kind` at the start of `tokens` and
    /// returns how many trees it took, or `None` when none starts there.
    /// The capture's last punctuation turns alone, since what it joined
    /// stays behind.
    fn fragment(
        &mut self,
        name: &'m str,
        kind: Kind,
        tokens: &[TokenTree],
    ) -> Result<Option<usize>, Failure> {
        let Some(len) = fragment_len(kind, tokens, self.budget)? else {
            return Ok(None);
        };
        let mut taken = tokens[..len].to_vec();
        if let Some(TokenTree::Punct(last)) = taken.last_mut() {
            *last = alone(last);
        }
        self.log.push(Entry::Bind(
            name,
            Fragment {
                tokens: taken,
                kind,
            },
        ));
        Ok(Some(len))
    }
}

/// Tells whether the input token `got` is the matcher's literal token
/// `want`: the same identifier, literal text, or punctuation with the same
/// spacing. Both sides are normalized, so a punctuation is joint exactly
/// when it is not the last of a token rustc lexes as one, and a lone `:`
/// never matches half of a `::`.
fn same(want: &TokenTree, got: &TokenTree) -> bool {
    match (want, got) {
        (TokenTree::Ident(want), TokenTree::Ident(got)) => want == got,
        (TokenTree::Literal(want), TokenTree::Literal(got)) => want.to_string() == got.to_string(),
        (TokenTree::Punct(want), TokenTree::Punct(got)) => {
            want.as_char() == got.as_char() && want.spacing() == got.spacing()
        }
        _ => false,
    }
}

/// A repetition being replayed: the captures of its finished iterations by
/// name, and the captures of the iteration in progress.
struct Open {
    done: BTreeMap<String, Vec<Capture>>,
    current: Option<Bindings>,
}

impl Open {
    /// Moves the captures of the iteration in progress, if any, into `done`.
    fn finish(&mut self) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        for (name, captures) in &mut self.done {
            if let Some(capture) = current.remove(name) {
                captures.push(capture);
            }
        }
    }
}

/// Replays a match's log into its captures. A repetition's metavariables
/// get one capture per iteration, none when it had no iterations.
fn bindings(log: Vec<Entry<'_>>) -> Bindings {
    let mut top = Bindings::new();
    let mut open: Vec<Open> = Vec::new();
    for entry in log {
        match entry {
            Entry::Bind(name, fragment) => {
                scope(&mut top, &mut open).insert(name.to_owned(), Capture::One(fragment));
            }
            Entry::Open(rep) => open.push(Open {
                done: rep
                    .names
                    .iter()
                    .map(|name| (name.clone(), Vec::new()))
                    .collect(),
                current: None,
            }),
            Entry::Next => {
                if let Some(innermost) = open.last_mut() {
                    innermost.finish();
                    innermost.current = Some(Bindings::new());
                }
            }
            Entry::Close => {
                if let Some(mut ended) = open.pop() {
                    ended.finish();
                    let scope = scope(&mut top, &mut open);
                    for (name, captures) in ended.done {
                        scope.insert(name, Capture::Many(captures));
                    }
                }
            }
        }
    }
    top
}

/// Returns where a capture goes: the innermost iteration in progress, or
/// the top level outside every repetition.
fn scope<'s>(top: &'s mut Bindings, open: &'s mut [Open]) -> &'s mut Bindings {
    match open
        .last_mut()
        .and_then(|innermost| innermost.current.as_mut())
    {
        Some(current) => current,
        None => top,
    }
}

/// One element of a transcriber.
enum Piece {
    /// An identifier, punctuation, or literal written as it is.
    Token(TokenTree),
    /// A group, written with its delimiter and span around its contents.
    Group(Delimiter, Span, Vec<Piece>),
    /// A metavariable `$name`.
    Var(Ident),
    /// `$crate`, with the span of `crate`.
    Crate(Span),
    /// A repetition `$( ... ) sep? op`.
    Repeat(TranscribeRepeat),
}

/// A repetition in a transcriber.
struct TranscribeRepeat {
    body: Vec<Piece>,
    /// The separator's tokens, empty when there is none.
    sep: Vec<TokenTree>,
    /// Every metavariable named inside the body, at any depth.
    names: BTreeSet<String>,
}

/// Parses a transcriber, or returns why the engine does not handle it.
fn parse_transcriber(stream: &TokenStream) -> Result<Vec<Piece>, String> {
    transcriber_level(stream, &mut BTreeSet::new())
}

/// Parses one level of a transcriber, adding each metavariable it names to
/// `names`.
fn transcriber_level(
    stream: &TokenStream,
    names: &mut BTreeSet<String>,
) -> Result<Vec<Piece>, String> {
    let trees = normalized(stream.clone().into_iter().collect());
    let mut pieces = Vec::new();
    let mut at = 0;
    while let Some(tree) = trees.get(at) {
        at += 1;
        pieces.push(match tree {
            TokenTree::Group(group) => Piece::Group(
                group.delimiter(),
                group.span(),
                transcriber_level(&group.stream(), names)?,
            ),
            TokenTree::Punct(dollar) if dollar.as_char() == '$' && at < trees.len() => {
                let (piece, used) = transcriber_metavariable(&trees[at..], names)?;
                at += used;
                piece
            }
            token => Piece::Token(token.clone()),
        });
    }
    Ok(pieces)
}

/// Parses what follows a `$` in a transcriber, `$crate`, a metavariable, or
/// a repetition, and returns it with how many trees it took.
fn transcriber_metavariable(
    rest: &[TokenTree],
    names: &mut BTreeSet<String>,
) -> Result<(Piece, usize), String> {
    match rest {
        [TokenTree::Ident(ident), ..] if ident == "crate" => Ok((Piece::Crate(ident.span()), 1)),
        [TokenTree::Ident(ident), ..] => {
            names.insert(ident.to_string());
            Ok((Piece::Var(ident.clone()), 1))
        }
        [TokenTree::Group(group), after @ ..] if group.delimiter() == Delimiter::Parenthesis => {
            let mut inner = BTreeSet::new();
            let body = transcriber_level(&group.stream(), &mut inner)?;
            let (sep, _, used) = repetition(after)?;
            names.extend(inner.iter().cloned());
            let names = inner;
            Ok((
                Piece::Repeat(TranscribeRepeat { body, sep, names }),
                1 + used,
            ))
        }
        [TokenTree::Group(group), ..] if group.delimiter() == Delimiter::Brace => {
            Err("a metavariable expression `${...}`".to_owned())
        }
        _ => Err("a `$` that starts neither a metavariable nor a repetition".to_owned()),
    }
}

/// Transcribes `pieces` with the captures of a match. A metavariable the
/// matcher does not bind is written as `$name`, as rustc does, which keeps
/// the metavariables of a `macro_rules!` definition the expansion holds.
fn transcribe(
    pieces: &[Piece],
    bindings: &Bindings,
    budget: &mut Budget,
) -> Result<TokenStream, Failure> {
    let mut out = Vec::new();
    let mut writer = Writer {
        bindings,
        budget,
        path: Vec::new(),
    };
    writer.write(pieces, &mut out)?;
    Ok(out.into_iter().collect())
}

/// A transcription in progress: the captures, the budget, and the index of
/// the current iteration of each repetition it is inside, outermost first.
struct Writer<'a> {
    bindings: &'a Bindings,
    budget: &'a mut Budget,
    path: Vec<usize>,
}

impl<'a> Writer<'a> {
    /// Writes `pieces` onto `out`.
    fn write(&mut self, pieces: &[Piece], out: &mut Vec<TokenTree>) -> Result<(), Failure> {
        for piece in pieces {
            match piece {
                Piece::Token(token) => self.push(token.clone(), out)?,
                Piece::Group(delimiter, span, inner) => {
                    let mut tokens = Vec::new();
                    self.write(inner, &mut tokens)?;
                    let mut group = Group::new(*delimiter, tokens.into_iter().collect());
                    group.set_span(*span);
                    self.push(group.into(), out)?;
                }
                Piece::Var(ident) => self.var(ident, out)?,
                Piece::Crate(span) => self.push(Ident::new("crate", *span).into(), out)?,
                Piece::Repeat(repeat) => self.repeat(repeat, out)?,
            }
        }
        Ok(())
    }

    /// Writes one token tree, spending one output token; the trees inside a
    /// group are spent as they are written.
    fn push(&mut self, tree: TokenTree, out: &mut Vec<TokenTree>) -> Result<(), Failure> {
        self.budget.emit(1)?;
        out.push(tree);
        Ok(())
    }

    /// Writes the capture of `$ident` at the current iterations, or `$ident`
    /// itself when the matcher binds no such name.
    fn var(&mut self, ident: &Ident, out: &mut Vec<TokenTree>) -> Result<(), Failure> {
        match self.capture(&ident.to_string())? {
            Some(Capture::One(fragment)) => self.fragment(fragment, out),
            Some(Capture::Many(_)) => Err(Failure::Unsupported(format!(
                "`${ident}` used at a shallower depth than it repeats"
            ))),
            None => {
                let mut dollar = Punct::new('$', Spacing::Alone);
                dollar.set_span(ident.span());
                self.push(dollar.into(), out)?;
                self.push(ident.clone().into(), out)
            }
        }
    }

    /// Writes a captured fragment: an expression inside an invisible group,
    /// which keeps its precedence, and any other fragment as its tokens.
    fn fragment(&mut self, fragment: &Fragment, out: &mut Vec<TokenTree>) -> Result<(), Failure> {
        spend(self.budget, &fragment.tokens)?;
        let tokens = fragment.tokens.iter().cloned();
        if matches!(fragment.kind, Kind::Expr | Kind::Expr2021) {
            self.push(Group::new(Delimiter::None, tokens.collect()).into(), out)
        } else {
            out.extend(tokens);
            Ok(())
        }
    }

    /// Writes a repetition once per element of the metavariables inside it
    /// that repeat deeper than the current iterations, with the separator
    /// between iterations.
    fn repeat(
        &mut self,
        repeat: &TranscribeRepeat,
        out: &mut Vec<TokenTree>,
    ) -> Result<(), Failure> {
        let count = self.count(repeat)?;
        for index in 0..count {
            if index > 0 {
                for token in &repeat.sep {
                    self.push(token.clone(), out)?;
                }
            }
            self.path.push(index);
            self.write(&repeat.body, out)?;
            self.path.pop();
        }
        Ok(())
    }

    /// Returns how many times `repeat` repeats: the length that all the
    /// metavariables inside it that still repeat at the current iterations
    /// share. Unequal lengths, or no such metavariable, are unsupported.
    fn count(&self, repeat: &TranscribeRepeat) -> Result<usize, Failure> {
        let mut found: Option<(&str, usize)> = None;
        for name in &repeat.names {
            let Some(Capture::Many(captures)) = self.capture(name)? else {
                continue;
            };
            match found {
                None => found = Some((name, captures.len())),
                Some((_, len)) if len == captures.len() => {}
                Some((first, len)) => {
                    return Err(Failure::Unsupported(format!(
                        "`${first}` repeats {len} times but `${name}` repeats {} times",
                        captures.len()
                    )));
                }
            }
        }
        found.map(|(_, len)| len).ok_or_else(|| {
            Failure::Unsupported("a repetition with no metavariable that repeats there".to_owned())
        })
    }

    /// Returns the capture of `name` at the current iterations: its capture
    /// indexed by the current iteration of each repetition it repeats in,
    /// outermost first, or `None` when the matcher binds no such name.
    fn capture(&self, name: &str) -> Result<Option<&'a Capture>, Failure> {
        let Some(mut capture) = self.bindings.get(name) else {
            return Ok(None);
        };
        for &index in &self.path {
            let Capture::Many(captures) = capture else {
                break;
            };
            capture = captures.get(index).ok_or_else(|| {
                Failure::Unsupported(format!("`${name}` repeats fewer times than its repetition"))
            })?;
        }
        Ok(Some(capture))
    }
}

/// Spends one output token from `budget` for each tree in `tokens`, the
/// trees inside groups included, so that a capture counts at its full size.
fn spend(budget: &mut Budget, tokens: &[TokenTree]) -> Result<(), Failure> {
    let mut pending: Vec<TokenStream> = Vec::new();
    for tree in tokens {
        budget.emit(1)?;
        if let TokenTree::Group(group) = tree {
            pending.push(group.stream());
        }
    }
    while let Some(stream) = pending.pop() {
        for tree in stream {
            budget.emit(1)?;
            if let TokenTree::Group(group) = &tree {
                pending.push(group.stream());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "macro_rules-tests.rs"]
mod tests;

#[cfg(test)]
#[path = "macro_rules/matching-tests.rs"]
mod matching_tests;

#[cfg(test)]
#[path = "macro_rules/expand-tests.rs"]
mod expand_tests;
