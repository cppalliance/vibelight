//! Reads function and initializer bodies: the type names they write (which
//! keep a type out of the HTML's Unconnected types), the fields a method
//! reaches through `self`, and the analysis facts from their syntax, tokens,
//! and comments.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::iter;
use std::mem;
use std::ops::Range;

use proc_macro2::{Delimiter, Literal, Spacing, TokenStream, TokenTree};
use syn::visit::{self, Visit};
use syn::{
    BinOp, Block, Expr, ExprCall, ExprField, ExprPath, FnArg, Lit, Macro, Member, Pat, Path,
    Signature, Stmt, UnOp,
};

use super::{Collector, Here};
use crate::census::is_keyword;
use crate::comments::comment_lines;
use crate::macros;
use crate::model::{BodyName, BodyOwner, Loc, RefId, TypeRef};
use crate::model_body::{
    Body, BodyCommentFact, BodyFacts, BodyKind, CallFact, Counts, Fingerprint, OpChain, Owner,
    ParamUse, PathFact, Placement, Role, Root, Single,
};
use crate::source::{Comment, SourceFile};
use crate::typerefs::{range_of, strip_raw};

/// The version of the shingle hash, its first input byte. A change to how
/// tokens become canonical changes it.
const SHINGLE_VERSION: u8 = 3;
/// How many canonical tokens one shingle holds.
pub(super) const SHINGLE: usize = 5;
/// The fewest canonical tokens a body has shingles for.
pub(super) const MIN_TOKENS: usize = 20;

/// The macros that always panic.
const PANICS: [&str; 4] = ["panic", "todo", "unimplemented", "unreachable"];

impl Collector<'_> {
    /// Records each path `block` writes, and each such path without its last
    /// segment, which names the type of an associated item such as
    /// `Listed::new`. Each resolves like any other name.
    pub(super) fn body_names(&mut self, here: &Here, block: &Block, owner: BodyOwner) {
        let mut paths = Paths::default();
        paths.visit_block(block);
        for (global, path) in paths.found {
            let name = self.analysis_ref(here, global, path, false);
            self.body_names.push(BodyName { name, owner });
        }
    }

    /// Records one body and its facts. Every comment still unused inside
    /// the body goes to its facts, so none of them becomes a note. `sig` is
    /// a function body's signature.
    pub(super) fn body(
        &mut self,
        here: &Here,
        kind: BodyKind,
        owner: Owner,
        code: Code<'_>,
        sig: Option<&Signature>,
    ) {
        let files = self.files;
        let file = &files[here.file];
        let range = code.range(file);
        let comments = self.pools[here.file].take(range.clone());
        let names = sig.map(param_names).unwrap_or_default();
        let read = read(file, code, &names);
        let scan = scan(&file.text[range.clone()], &names);
        let calls = read
            .called
            .into_iter()
            .map(|called| self.call_fact(here, called))
            .collect();
        let constructs = read
            .constructs
            .into_iter()
            .map(|(global, path)| self.path_fact(here, global, path, false))
            .collect();
        let patterns = read
            .patterns
            .into_iter()
            .map(|(global, path)| self.path_fact(here, global, path, true))
            .collect();
        let params = names
            .into_iter()
            .zip(read.param_uses.iter().zip(&scan.param_uses))
            .map(|(name, (syntax, tokens))| ParamUse {
                name,
                uses: syntax + tokens,
            })
            .collect();
        let facts = BodyFacts {
            calls,
            methods: scan.methods,
            constructs,
            patterns,
            macros: read.macros.into_iter().collect(),
            macro_idents: scan.macro_idents,
            counts: read.counts,
            statements: code.statements(),
            stmt_lines: read
                .statements
                .iter()
                .map(|s| (file.line_of(s.range.start), last_line(file, s)))
                .collect(),
            single: code.single(),
            loops: read.loops,
            loop_depth: read.loop_depth,
            chains: read.chains.into_iter().collect(),
            params,
            strings: scan.strings,
            numbers: scan.numbers,
            fingerprint: scan.fingerprint,
            comments: comment_facts(file, &read.statements, &comments),
        };
        self.bodies.push(Body {
            start: range.start,
            loc: Loc {
                file: here.file,
                line: file.line_of(range.start),
            },
            kind,
            owner,
            facts,
        });
    }

    /// Pushes a comment reference for a path kept for analysis, which
    /// resolve fills in and no outline counts or shows.
    pub(super) fn analysis_ref(
        &mut self,
        here: &Here,
        global: bool,
        path: Vec<String>,
        may_be_value: bool,
    ) -> RefId {
        self.refs.push(TypeRef {
            text: path.join("::"),
            path,
            global,
            module: here.module,
            generics: here.generics.clone(),
            comment: true,
            may_be_value,
            res: None,
            written: None,
            foreign: None,
        });
        self.refs.len() - 1
    }

    /// Pushes a reference for a path without its last segment, which names
    /// the type of an associated item or the enum of a variant.
    fn prefix_ref(&mut self, here: &Here, global: bool, path: &[String]) -> Option<RefId> {
        let (_, prefix) = path.split_last()?;
        (!prefix.is_empty()).then(|| self.analysis_ref(here, global, prefix.to_vec(), false))
    }

    fn call_fact(&mut self, here: &Here, called: Called) -> CallFact {
        let full_ref = self.analysis_ref(here, called.global, called.path.clone(), true);
        let prefix_ref = self.prefix_ref(here, called.global, &called.path);
        CallFact {
            path: called.path,
            full_ref,
            prefix_ref,
            args: called.args,
            literal_args: called.literal_args,
            passed_params: called.passed_params,
            role: called.role,
        }
    }

    fn path_fact(
        &mut self,
        here: &Here,
        global: bool,
        path: Vec<String>,
        may_be_value: bool,
    ) -> PathFact {
        let full_ref = self.analysis_ref(here, global, path.clone(), may_be_value);
        let prefix_ref = self.prefix_ref(here, global, &path);
        PathFact {
            path,
            full_ref,
            prefix_ref,
        }
    }
}

/// The paths a body writes, each once. Macro arguments are tokens, so their
/// paths are not read.
#[derive(Default)]
struct Paths {
    found: BTreeSet<(bool, Vec<String>)>,
}

impl<'ast> Visit<'ast> for Paths {
    fn visit_path(&mut self, path: &'ast Path) {
        let (global, segments) = segments(path);
        if segments.first().is_some_and(|s| s != "Self" && s != "self") {
            if segments.len() > 1 {
                self.found
                    .insert((global, segments[..segments.len() - 1].to_vec()));
            }
            self.found.insert((global, segments));
        }
        visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, _: &'ast Macro) {}
}

/// Returns the fields a method body reaches through `self`, such as `tasks`
/// in `self.tasks.len()`, sorted, each once. Macro arguments are not read.
pub(super) fn self_fields(block: &Block) -> Vec<String> {
    let mut fields = SelfFields::default();
    fields.visit_block(block);
    fields.found.into_iter().collect()
}

#[derive(Default)]
struct SelfFields {
    found: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for SelfFields {
    fn visit_expr_field(&mut self, node: &'ast ExprField) {
        if let (true, Member::Named(ident)) = (is_self(&node.base), &node.member) {
            self.found.insert(strip_raw(&ident.to_string()).to_owned());
        }
        visit::visit_expr_field(self, node);
    }

    fn visit_macro(&mut self, _: &'ast Macro) {}
}

/// Returns the names a signature binds, in order, each once: `self` for a
/// receiver, then each name its parameter patterns bind.
fn param_names(sig: &Signature) -> Vec<String> {
    let mut names = Vec::new();
    for arg in &sig.inputs {
        match arg {
            FnArg::Receiver(_) => bind("self".to_owned(), &mut names),
            FnArg::Typed(typed) => bound(&typed.pat, &mut names),
        }
    }
    names
}

fn bind(name: String, names: &mut Vec<String>) {
    if !names.contains(&name) {
        names.push(name);
    }
}

/// Adds the names a parameter pattern binds.
fn bound(pat: &Pat, names: &mut Vec<String>) {
    match pat {
        Pat::Ident(ident) => {
            bind(strip_raw(&ident.ident.to_string()).to_owned(), names);
            if let Some((_, sub)) = &ident.subpat {
                bound(sub, names);
            }
        }
        Pat::Tuple(tuple) => tuple.elems.iter().for_each(|p| bound(p, names)),
        Pat::TupleStruct(tuple) => tuple.elems.iter().for_each(|p| bound(p, names)),
        Pat::Slice(slice) => slice.elems.iter().for_each(|p| bound(p, names)),
        Pat::Or(or) => or.cases.iter().for_each(|p| bound(p, names)),
        Pat::Struct(fields) => fields.fields.iter().for_each(|f| bound(&f.pat, names)),
        Pat::Reference(reference) => bound(&reference.pat, names),
        Pat::Paren(paren) => bound(&paren.pat, names),
        Pat::Type(typed) => bound(&typed.pat, names),
        _ => {}
    }
}

/// A path in expression position, before it has references.
struct Called {
    global: bool,
    path: Vec<String>,
    role: Role,
    args: usize,
    literal_args: Vec<(usize, String)>,
    passed_params: Vec<(usize, String)>,
}

/// One statement: its bytes, and how many statements hold it.
struct Statement {
    range: Range<usize>,
    depth: usize,
}

/// What reading a body's syntax finds.
#[derive(Default)]
struct Read {
    called: Vec<Called>,
    /// Each struct literal's path, with whether it starts with `::`.
    constructs: Vec<(bool, Vec<String>)>,
    /// Each path a pattern names, with whether it starts with `::`.
    patterns: Vec<(bool, Vec<String>)>,
    macros: BTreeSet<String>,
    counts: Counts,
    /// Every statement at every depth, in source order.
    statements: Vec<Statement>,
    loops: usize,
    loop_depth: usize,
    chains: BTreeSet<OpChain>,
    /// How often the syntax names each parameter, in the order of `params`.
    param_uses: Vec<usize>,
}

/// The code of one body.
#[derive(Clone, Copy)]
pub(super) enum Code<'a> {
    /// A function's block.
    Block(&'a Block),
    /// An initializer or a discriminant.
    Expr(&'a Expr),
}

impl<'a> Code<'a> {
    /// Returns the bytes the body covers.
    fn range(self, file: &SourceFile) -> Range<usize> {
        match self {
            Code::Block(block) => range_of(block, file),
            Code::Expr(expr) => range_of(expr, file),
        }
    }

    /// Returns the statements directly in a block body, or `None` for an
    /// initializer that is not a block.
    fn stmts(self) -> Option<&'a [Stmt]> {
        match self {
            Code::Block(block) => Some(&block.stmts),
            Code::Expr(Expr::Block(expr)) => Some(&expr.block.stmts),
            Code::Expr(_) => None,
        }
    }

    /// Returns how many statements are directly in the body; an initializer
    /// that is not a block is one.
    fn statements(self) -> usize {
        self.stmts().map_or(1, <[Stmt]>::len)
    }

    /// Returns what the body does when it is one statement that calls a
    /// path or a method or reads a field.
    fn single(self) -> Option<Single> {
        let ((_, Some([Stmt::Expr(expr, _)])) | (Code::Expr(expr), None)) = (self, self.stmts())
        else {
            return None;
        };
        match peel(expr) {
            Expr::Call(call) => {
                let Expr::Path(path) = peel(&call.func) else {
                    return None;
                };
                path.qself
                    .is_none()
                    .then(|| Single::Call(segments(&path.path).1))
            }
            Expr::MethodCall(call) => Some(Single::Method(
                strip_raw(&call.method.to_string()).to_owned(),
            )),
            Expr::Field(field) => Some(Single::Field(member_name(&field.member))),
            _ => None,
        }
    }
}

/// Returns a path's segments without `r#`, and whether it starts with `::`.
fn segments(path: &Path) -> (bool, Vec<String>) {
    let names = path
        .segments
        .iter()
        .map(|s| strip_raw(&s.ident.to_string()).to_owned())
        .collect();
    (path.leading_colon.is_some(), names)
}

/// Returns an expression past `return`, `?`, `.await`, `&`, `*`, and
/// parentheses.
fn peel(mut expr: &Expr) -> &Expr {
    loop {
        expr = match expr {
            Expr::Return(ret) => match &ret.expr {
                Some(value) => value,
                None => return expr,
            },
            Expr::Try(try_) => &try_.expr,
            Expr::Await(await_) => &await_.base,
            Expr::Reference(reference) => &reference.expr,
            Expr::Unary(unary) if matches!(unary.op, UnOp::Deref(_)) => &unary.expr,
            Expr::Paren(paren) => &paren.expr,
            Expr::Group(group) => &group.expr,
            _ => return expr,
        };
    }
}

/// Returns a field's name, or a tuple field's index.
fn member_name(member: &Member) -> String {
    match member {
        Member::Named(ident) => strip_raw(&ident.to_string()).to_owned(),
        Member::Unnamed(index) => index.index.to_string(),
    }
}

/// Tells whether an expression is `self`.
fn is_self(expr: &Expr) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none() && path.path.is_ident("self"))
}

/// Returns a literal argument as written, a negated number included.
fn literal(expr: &Expr, file: &SourceFile) -> Option<String> {
    let number =
        |e: &Expr| matches!(e, Expr::Lit(lit) if matches!(lit.lit, Lit::Int(_) | Lit::Float(_)));
    let is_literal = match expr {
        Expr::Lit(_) => true,
        Expr::Unary(unary) => matches!(unary.op, UnOp::Neg(_)) && number(&unary.expr),
        _ => false,
    };
    is_literal.then(|| file.text[range_of(expr, file)].to_owned())
}

/// Returns the name an argument passes on unchanged: a bare name, or one
/// behind `&` or `&mut`.
fn passed(arg: &Expr) -> Option<String> {
    let arg = match arg {
        Expr::Reference(reference) => &*reference.expr,
        other => other,
    };
    let Expr::Path(path) = arg else {
        return None;
    };
    let ident = path.path.get_ident().filter(|_| path.qself.is_none())?;
    Some(strip_raw(&ident.to_string()).to_owned())
}

/// Tells whether an operator assigns, such as `+=`.
fn is_assign(op: &BinOp) -> bool {
    matches!(
        op,
        BinOp::AddAssign(_)
            | BinOp::SubAssign(_)
            | BinOp::MulAssign(_)
            | BinOp::DivAssign(_)
            | BinOp::RemAssign(_)
            | BinOp::BitXorAssign(_)
            | BinOp::BitAndAssign(_)
            | BinOp::BitOrAssign(_)
            | BinOp::ShlAssign(_)
            | BinOp::ShrAssign(_)
    )
}

/// Where an expression sits in its parent, which gives a path there its
/// role.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pos {
    /// Where a value may leave: an argument, an initializer, or a returned
    /// or stored value.
    Value,
    /// The callee of a call.
    Callee,
    /// A link inside a chain: a receiver, or the base of a field or index.
    Place,
    /// Read in place: an operand, a condition, or a subscript.
    Operand,
    /// Assigned to, or borrowed as `&mut`.
    Write,
}

struct Reader<'r> {
    file: &'r SourceFile,
    params: &'r [String],
    /// The names the body's patterns bind, which hide functions of the
    /// same name.
    locals: BTreeSet<String>,
    /// The position of the next expression visited.
    next: Pos,
    /// How many loops hold the expression being visited.
    in_loops: usize,
    /// How many statements hold the statement being visited.
    depth: usize,
    read: Read,
}

/// Reads a body's syntax. `params` are the names its function binds.
fn read(file: &SourceFile, code: Code<'_>, params: &[String]) -> Read {
    let mut reader = Reader {
        file,
        params,
        locals: BTreeSet::new(),
        next: Pos::Value,
        in_loops: 0,
        depth: 0,
        read: Read {
            param_uses: vec![0; params.len()],
            ..Read::default()
        },
    };
    if let Some(stmts) = code.stmts() {
        for stmt in stmts {
            reader.visit_stmt(stmt);
        }
    } else if let Code::Expr(expr) = code {
        reader.read.statements.push(Statement {
            range: range_of(expr, file),
            depth: 0,
        });
        reader.depth = 1;
        reader.visit_expr(expr);
    }
    reader
        .read
        .statements
        .sort_by_key(|s| (s.range.start, s.depth));
    reader.read
}

impl Reader<'_> {
    /// Visits an expression at a position.
    fn at(&mut self, expr: &Expr, pos: Pos) {
        self.next = pos;
        self.visit_expr(expr);
    }

    /// Starts the part of a loop that runs on every pass.
    fn enter_loop(&mut self) {
        self.in_loops += 1;
        self.read.loop_depth = self.read.loop_depth.max(self.in_loops);
    }

    /// Counts a parameter's use and passes over a local. Any other path
    /// without a qualified self type becomes a call fact of the role its
    /// position gives it.
    fn path_fact(&mut self, node: &ExprPath, pos: Pos) -> Option<Called> {
        if node.qself.is_some() {
            return None;
        }
        let (global, path) = segments(&node.path);
        match path.last().map(String::as_str) {
            Some("Err") => self.read.counts.errs += 1,
            Some("None") => self.read.counts.nones += 1,
            _ => {}
        }
        if let (false, [name]) = (global, path.as_slice()) {
            if let Some(at) = self.params.iter().position(|p| p == name) {
                self.read.param_uses[at] += 1;
                return None;
            }
            if name == "self" || self.locals.contains(name) {
                return None;
            }
        }
        let role = match pos {
            Pos::Callee => Role::Call,
            Pos::Value => Role::ValueEscape,
            Pos::Place | Pos::Operand | Pos::Write => Role::OtherReference,
        };
        Some(Called {
            global,
            path,
            role,
            args: 0,
            literal_args: Vec::new(),
            passed_params: Vec::new(),
        })
    }

    /// Reads a call: its callee, then its arguments as values.
    fn call(&mut self, node: &ExprCall) {
        let called = match &*node.func {
            Expr::Path(path) => self.path_fact(path, Pos::Callee),
            func => {
                self.at(func, Pos::Callee);
                None
            }
        };
        if let Some(mut called) = called {
            called.args = node.args.len();
            for (i, arg) in node.args.iter().enumerate() {
                if let Some(text) = literal(arg, self.file) {
                    called.literal_args.push((i, text));
                }
                if let Some(name) = passed(arg).filter(|name| self.params.contains(name)) {
                    called.passed_params.push((i, name));
                }
            }
            self.read.called.push(called);
        }
        for arg in &node.args {
            self.at(arg, Pos::Value);
        }
    }

    /// Records the chain an expression is when it starts at a field of
    /// `self` or at a parameter, and tells whether it is one.
    fn chain(&mut self, node: &Expr, write: bool) -> bool {
        let write = write || matches!(node, Expr::Reference(r) if r.mutability.is_some());
        // Each link from the outside in: a method and its first literal
        // argument, or `None` for a field access or an index.
        let mut links: Vec<Option<(String, Option<String>)>> = Vec::new();
        let mut at = node;
        let root = loop {
            at = match at {
                Expr::MethodCall(call) => {
                    let first = call.args.first().and_then(|a| literal(a, self.file));
                    links.push(Some((
                        strip_raw(&call.method.to_string()).to_owned(),
                        first,
                    )));
                    &call.receiver
                }
                Expr::Field(field) if is_self(&field.base) => {
                    break Root::Field(member_name(&field.member));
                }
                Expr::Field(field) => {
                    links.push(None);
                    &field.base
                }
                Expr::Index(index) => {
                    links.push(None);
                    &index.expr
                }
                Expr::Paren(paren) => &paren.expr,
                Expr::Group(group) => &group.expr,
                Expr::Reference(reference) => &reference.expr,
                Expr::Try(try_) => &try_.expr,
                Expr::Await(await_) => &await_.base,
                Expr::Unary(unary) if matches!(unary.op, UnOp::Deref(_)) => &unary.expr,
                Expr::Path(_) => {
                    let param = passed(at).filter(|n| n != "self" && self.params.contains(n));
                    let Some(name) = param else {
                        return false;
                    };
                    break Root::Param(name);
                }
                _ => return false,
            };
        };
        let mut methods = Vec::new();
        let mut first_literal = None;
        for link in links.into_iter().rev() {
            let Some((name, literal)) = link else {
                break;
            };
            if methods.is_empty() {
                first_literal = literal;
            }
            methods.push(name);
        }
        self.read.chains.insert(OpChain {
            root,
            methods,
            first_literal,
            in_loop: self.in_loops > 0,
            write,
        });
        true
    }
}

impl<'ast> Visit<'ast> for Reader<'_> {
    fn visit_stmt(&mut self, node: &'ast Stmt) {
        self.read.statements.push(Statement {
            range: range_of(node, self.file),
            depth: self.depth,
        });
        self.depth += 1;
        match node {
            Stmt::Local(local) => {
                self.visit_pat(&local.pat);
                if let Some(init) = &local.init {
                    self.at(&init.expr, Pos::Value);
                    if let Some((_, diverge)) = &init.diverge {
                        self.at(diverge, Pos::Value);
                    }
                }
            }
            Stmt::Item(item) => self.visit_item(item),
            Stmt::Expr(expr, _) => self.at(expr, Pos::Value),
            Stmt::Macro(call) => self.visit_macro(&call.mac),
        }
        self.depth -= 1;
    }

    fn visit_expr(&mut self, node: &'ast Expr) {
        let pos = mem::replace(&mut self.next, Pos::Value);
        let chained = pos != Pos::Place && self.chain(node, pos == Pos::Write);
        // Inside a recorded chain, or inside a place, the inner expression is
        // a place too, so no chain inside a chain is recorded again.
        let inner = |own: Pos| {
            if chained || pos == Pos::Place {
                Pos::Place
            } else {
                own
            }
        };
        match node {
            Expr::Path(path) => {
                if let Some(called) = self.path_fact(path, pos) {
                    self.read.called.push(called);
                }
            }
            Expr::Call(call) => self.call(call),
            Expr::MethodCall(call) => {
                self.at(&call.receiver, Pos::Place);
                for arg in &call.args {
                    self.at(arg, Pos::Value);
                }
            }
            Expr::Field(field) => self.at(&field.base, Pos::Place),
            Expr::Index(index) => {
                self.at(&index.expr, Pos::Place);
                self.at(&index.index, Pos::Operand);
            }
            Expr::Paren(paren) => self.at(&paren.expr, inner(pos)),
            Expr::Group(group) => self.at(&group.expr, inner(pos)),
            Expr::Reference(reference) => {
                let own = if reference.mutability.is_some() {
                    Pos::Write
                } else {
                    pos
                };
                self.at(&reference.expr, inner(own));
            }
            Expr::Unary(unary) => {
                let own = if matches!(unary.op, UnOp::Deref(_)) {
                    inner(pos)
                } else {
                    Pos::Operand
                };
                self.at(&unary.expr, own);
            }
            Expr::Try(try_) => {
                self.read.counts.tries += 1;
                self.at(&try_.expr, inner(pos));
            }
            Expr::Await(await_) => {
                self.read.counts.awaits += 1;
                self.at(&await_.base, inner(pos));
            }
            Expr::Assign(assign) => {
                self.at(&assign.left, Pos::Write);
                self.at(&assign.right, Pos::Value);
            }
            Expr::Binary(binary) => {
                let left = if is_assign(&binary.op) {
                    Pos::Write
                } else {
                    Pos::Operand
                };
                self.at(&binary.left, left);
                self.at(&binary.right, Pos::Operand);
            }
            Expr::Range(range) => {
                for end in range.start.iter().chain(&range.end) {
                    self.at(end, Pos::Operand);
                }
            }
            Expr::If(if_) => {
                self.at(&if_.cond, Pos::Operand);
                self.visit_block(&if_.then_branch);
                if let Some((_, other)) = &if_.else_branch {
                    self.at(other, Pos::Value);
                }
            }
            Expr::Match(match_) => {
                self.at(&match_.expr, Pos::Operand);
                for arm in &match_.arms {
                    self.visit_pat(&arm.pat);
                    self.at(&arm.body, Pos::Value);
                }
            }
            Expr::Let(let_) => {
                self.visit_pat(&let_.pat);
                self.at(&let_.expr, Pos::Operand);
            }
            Expr::ForLoop(for_) => {
                self.read.loops += 1;
                self.visit_pat(&for_.pat);
                self.at(&for_.expr, Pos::Operand);
                self.enter_loop();
                self.visit_block(&for_.body);
                self.in_loops -= 1;
            }
            Expr::While(while_) => {
                self.read.loops += 1;
                self.enter_loop();
                self.at(&while_.cond, Pos::Operand);
                self.visit_block(&while_.body);
                self.in_loops -= 1;
            }
            Expr::Loop(loop_) => {
                self.read.loops += 1;
                self.enter_loop();
                self.visit_block(&loop_.body);
                self.in_loops -= 1;
            }
            Expr::Closure(closure) => {
                for input in &closure.inputs {
                    self.visit_pat(input);
                }
                self.at(&closure.body, Pos::Value);
            }
            Expr::Struct(literal) => {
                if literal.qself.is_none() {
                    self.read.constructs.push(segments(&literal.path));
                }
                for field in &literal.fields {
                    self.at(&field.expr, Pos::Value);
                }
                if let Some(rest) = &literal.rest {
                    self.at(rest, Pos::Value);
                }
            }
            Expr::Macro(call) => self.visit_macro(&call.mac),
            _ => visit::visit_expr(self, node),
        }
    }

    /// Binds the names a pattern introduces, and records the paths it
    /// names. A bare name that starts with a capital, such as `None`, is
    /// read as a path rather than a binding.
    fn visit_pat(&mut self, node: &'ast Pat) {
        match node {
            Pat::Ident(ident) => {
                let name = strip_raw(&ident.ident.to_string()).to_owned();
                let bare = ident.by_ref.is_none() && ident.mutability.is_none();
                if bare && ident.subpat.is_none() && name.starts_with(char::is_uppercase) {
                    self.read.patterns.push((false, vec![name]));
                } else {
                    self.locals.insert(name);
                }
                if let Some((_, sub)) = &ident.subpat {
                    self.visit_pat(sub);
                }
            }
            Pat::Path(path) if path.qself.is_none() => {
                self.read.patterns.push(segments(&path.path));
            }
            Pat::TupleStruct(tuple) => {
                if tuple.qself.is_none() {
                    self.read.patterns.push(segments(&tuple.path));
                }
                for elem in &tuple.elems {
                    self.visit_pat(elem);
                }
            }
            Pat::Struct(fields) => {
                if fields.qself.is_none() {
                    self.read.patterns.push(segments(&fields.path));
                }
                for field in &fields.fields {
                    self.visit_pat(&field.pat);
                }
            }
            Pat::Guard(guard) => {
                self.visit_pat(&guard.pat);
                self.at(&guard.guard, Pos::Operand);
            }
            Pat::Macro(call) => self.visit_macro(&call.mac),
            _ => visit::visit_pat(self, node),
        }
    }

    /// Records the macro; its arguments are tokens, left to the token scan.
    fn visit_macro(&mut self, node: &'ast Macro) {
        if node
            .path
            .segments
            .last()
            .is_some_and(|s| PANICS.iter().any(|p| s.ident == *p))
        {
            self.read.counts.panics += 1;
        }
        self.read.macros.insert(macros::path_text(&node.path));
    }
}

/// Builds the facts of a body's comments, given the body's statements in
/// source order.
fn comment_facts(
    file: &SourceFile,
    statements: &[Statement],
    comments: &[Comment],
) -> Vec<BodyCommentFact> {
    comments
        .iter()
        .map(|comment| {
            let (placement, statement) = place(file, statements, comment);
            let mut fingerprint = Vec::new();
            if let Some(at) = statement {
                push_words(&file.text[statements[at].range.clone()], &mut fingerprint);
                if placement == Placement::Leading {
                    let end = statements[at].range.end;
                    for next in statements.iter().filter(|s| s.range.start >= end).take(2) {
                        push_words(&file.text[next.range.clone()], &mut fingerprint);
                    }
                }
            }
            fingerprint.sort();
            fingerprint.dedup();
            BodyCommentFact {
                text: comment_lines(file, comment),
                line: file.line_of(comment.range.start),
                placement,
                stmt: statement,
                fingerprint,
            }
        })
        .collect()
}

/// Returns the line a statement ends on.
fn last_line(file: &SourceFile, statement: &Statement) -> u32 {
    let range = &statement.range;
    file.line_of(range.end.saturating_sub(1).max(range.start))
}

/// Places a comment. It trails the innermost statement that ends before
/// it on its line. Else it leads the first statement after it inside the
/// innermost statement that holds it, or anywhere in the body when none
/// holds it. Else it is inside that holding statement. Else it trails the
/// last statement before it, and with no statement at all it is inside the
/// body.
fn place(
    file: &SourceFile,
    statements: &[Statement],
    comment: &Comment,
) -> (Placement, Option<usize>) {
    let line = file.line_of(comment.range.start);
    let at = &comment.range;
    let trailing = statements
        .iter()
        .enumerate()
        .filter(|(_, s)| s.range.end <= at.start && last_line(file, s) == line)
        .max_by_key(|(i, s)| (s.depth, s.range.end, *i));
    if let Some((i, _)) = trailing {
        return (Placement::Trailing, Some(i));
    }
    let holder = statements
        .iter()
        .enumerate()
        .filter(|(_, s)| s.range.start <= at.start && at.end <= s.range.end)
        .max_by_key(|(i, s)| (s.depth, *i));
    let inside = holder.map_or(0..usize::MAX, |(_, s)| s.range.clone());
    let leading = statements.iter().position(|s| {
        s.range.start >= at.end && inside.start <= s.range.start && s.range.end <= inside.end
    });
    if let Some(i) = leading {
        return (Placement::Leading, Some(i));
    }
    if let Some((i, _)) = holder {
        return (Placement::Inner, Some(i));
    }
    let before = statements
        .iter()
        .enumerate()
        .filter(|(_, s)| s.range.end <= at.start)
        .max_by_key(|(i, s)| (s.range.end, Reverse(s.depth), *i));
    match before {
        Some((i, _)) => (Placement::Trailing, Some(i)),
        None => (Placement::Inner, None),
    }
}

/// One token, with each group flattened into its delimiters.
#[derive(Clone, Debug)]
enum Tok {
    Ident(String),
    /// A punctuation character, and whether another one follows at once.
    Punct(char, bool),
    Lit(Literal),
    Open(Delimiter),
    Close(Delimiter),
}

/// What a body's tokens hold.
struct Scan {
    fingerprint: Fingerprint,
    /// Method-call names, sorted, repeats kept.
    methods: Vec<String>,
    /// The identifiers inside macro arguments, sorted, each once.
    macro_idents: Vec<String>,
    /// String literal values, sorted, each once.
    strings: Vec<String>,
    /// Number literals as base 10 digits, sorted, each once.
    numbers: Vec<String>,
    /// How often macro arguments name each parameter, in the order of
    /// `params`.
    param_uses: Vec<usize>,
}

/// Scans the tokens of a body's text; text that does not lex has none.
fn scan(text: &str, params: &[String]) -> Scan {
    let toks = tokens(text);
    let (canonical, in_macro) = canonical(&toks);
    let mut methods = Vec::new();
    let mut idents = BTreeSet::new();
    let mut strings = BTreeSet::new();
    let mut numbers = BTreeSet::new();
    let mut param_uses = vec![0; params.len()];
    for (i, tok) in toks.iter().enumerate() {
        match tok {
            Tok::Ident(name) if in_macro[i] => {
                let name = strip_raw(name);
                if let Some(at) = params.iter().position(|p| p == name) {
                    param_uses[at] += 1;
                }
                idents.insert(name.to_owned());
            }
            Tok::Punct('.', false) => methods.extend(method_after(&toks, i)),
            Tok::Lit(literal) => match Lit::new(literal.clone()) {
                Lit::Str(s) => {
                    strings.insert(s.value());
                }
                Lit::Int(n) => {
                    numbers.insert(n.base10_digits().to_owned());
                }
                Lit::Float(f) => {
                    numbers.insert(f.base10_digits().to_owned());
                }
                _ => {}
            },
            _ => {}
        }
    }
    methods.sort();
    Scan {
        fingerprint: fingerprint(&canonical),
        methods,
        macro_idents: idents.into_iter().collect(),
        strings: strings.into_iter().collect(),
        numbers: numbers.into_iter().collect(),
        param_uses,
    }
}

/// Pushes the words of a statement's text onto `out` for a comment's
/// fingerprint: each identifier in lowercase and each run of punctuation,
/// but no literal, `,`, `;`, or lifetime quote.
fn push_words(text: &str, out: &mut Vec<String>) {
    let mut run = String::new();
    for tok in tokens(text) {
        if let Tok::Punct(c, joint) = tok {
            if c == '\'' {
                end_run(out, &mut run);
                continue;
            }
            run.push(c);
            if !joint {
                end_run(out, &mut run);
            }
            continue;
        }
        end_run(out, &mut run);
        if let Tok::Ident(name) = tok {
            out.push(strip_raw(&name).to_lowercase());
        }
    }
    end_run(out, &mut run);
}

fn end_run(out: &mut Vec<String>, run: &mut String) {
    let run = mem::take(run);
    if !matches!(run.as_str(), "" | "," | ";") {
        out.push(run);
    }
}

/// Returns the canonical tokens, each macro invocation folded into
/// `MACRO`, and for each token whether it is inside macro arguments. What
/// rustfmt adds or drops with the line width is left out, so a body's
/// layout never changes its fingerprint: every comma, and the braces of a
/// block right after a match arm's `=>` or a closure's `|`.
fn canonical(toks: &[Tok]) -> (Vec<Cow<'_, str>>, Vec<bool>) {
    let closes = closes(toks);
    let mut canonical = Vec::new();
    let mut in_macro = vec![false; toks.len()];
    let mut dropped = vec![false; toks.len()];
    let mut i = 0;
    while i < toks.len() {
        if let Some(end) = macro_end(toks, &closes, i) {
            canonical.push(Cow::Borrowed("MACRO"));
            in_macro[i + 2..=end].fill(true);
            i = end + 1;
        } else {
            let comma = matches!(toks[i], Tok::Punct(',', _));
            let block = matches!(toks[i], Tok::Open(Delimiter::Brace)) && after_arm_or_bar(toks, i);
            if block {
                dropped[closes[i]] = true;
            }
            if !comma && !block && !dropped[i] {
                canonical.extend(canonical_token(&toks[i]));
            }
            i += 1;
        }
    }
    (canonical, in_macro)
}

/// Tells whether the token at `at` follows a match arm's `=>` or a `|`.
fn after_arm_or_bar(toks: &[Tok], at: usize) -> bool {
    match at.checked_sub(1).map(|before| &toks[before]) {
        Some(Tok::Punct('|', _)) => true,
        Some(Tok::Punct('>', _)) => at >= 2 && matches!(toks[at - 2], Tok::Punct('=', true)),
        _ => false,
    }
}

/// Lexes text into flat tokens, without doc attributes, which is what
/// doc comments lex to; text that does not lex gives none.
fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    if let Ok(stream) = text.parse::<TokenStream>() {
        flatten(stream, &mut out);
    }
    out
}

fn flatten(stream: TokenStream, out: &mut Vec<Tok>) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut i = 0;
    while i < trees.len() {
        if let Some(len) = doc_attribute(&trees[i..]) {
            i += len;
            continue;
        }
        match &trees[i] {
            TokenTree::Group(group) => {
                let delimiter = group.delimiter();
                let marked = delimiter != Delimiter::None;
                if marked {
                    out.push(Tok::Open(delimiter));
                }
                flatten(group.stream(), out);
                if marked {
                    out.push(Tok::Close(delimiter));
                }
            }
            TokenTree::Ident(ident) => out.push(Tok::Ident(ident.to_string())),
            TokenTree::Punct(punct) => out.push(Tok::Punct(
                punct.as_char(),
                punct.spacing() == Spacing::Joint,
            )),
            TokenTree::Literal(literal) => out.push(Tok::Lit(literal.clone())),
        }
        i += 1;
    }
}

/// Returns how many trees a doc attribute at the start of `trees` takes:
/// `#`, an optional `!`, and a bracket group that starts with `doc`.
fn doc_attribute(trees: &[TokenTree]) -> Option<usize> {
    let Some(TokenTree::Punct(hash)) = trees.first() else {
        return None;
    };
    if hash.as_char() != '#' {
        return None;
    }
    let bang = matches!(trees.get(1), Some(TokenTree::Punct(p)) if p.as_char() == '!');
    let at = 1 + usize::from(bang);
    let Some(TokenTree::Group(group)) = trees.get(at) else {
        return None;
    };
    let first = group.stream().into_iter().next();
    let doc = matches!(first, Some(TokenTree::Ident(ident)) if ident == "doc");
    (group.delimiter() == Delimiter::Bracket && doc).then_some(at + 1)
}

/// Returns, for each open delimiter, the index of its close; any other
/// token maps to itself.
fn closes(toks: &[Tok]) -> Vec<usize> {
    let mut out: Vec<usize> = (0..toks.len()).collect();
    let mut open = Vec::new();
    for (i, tok) in toks.iter().enumerate() {
        match tok {
            Tok::Open(_) => open.push(i),
            Tok::Close(_) => {
                if let Some(start) = open.pop() {
                    out[start] = i;
                }
            }
            _ => {}
        }
    }
    out
}

/// Returns where a macro invocation that starts at `at` ends: a name that
/// is not a keyword, a `!`, and a delimited group.
fn macro_end(toks: &[Tok], closes: &[usize], at: usize) -> Option<usize> {
    let Tok::Ident(name) = &toks[at] else {
        return None;
    };
    let bang = matches!(toks.get(at + 1), Some(Tok::Punct('!', false)));
    let group = matches!(toks.get(at + 2), Some(Tok::Open(_)));
    (!is_keyword(name) && bang && group).then(|| closes[at + 2])
}

/// Returns the name of the method a `.` at `dot` calls: an identifier
/// that is not a keyword, an optional turbofish, and parentheses. The
/// second dot of `..` calls nothing.
fn method_after(toks: &[Tok], dot: usize) -> Option<String> {
    if dot > 0 && matches!(toks[dot - 1], Tok::Punct('.', true)) {
        return None;
    }
    let Some(Tok::Ident(name)) = toks.get(dot + 1) else {
        return None;
    };
    if is_keyword(name) {
        return None;
    }
    let mut at = dot + 2;
    let turbofish = matches!(toks.get(at), Some(Tok::Punct(':', true)))
        && matches!(toks.get(at + 1), Some(Tok::Punct(':', _)))
        && matches!(toks.get(at + 2), Some(Tok::Punct('<', _)));
    if turbofish {
        at = angles_end(toks, at + 2)?;
    }
    matches!(toks.get(at), Some(Tok::Open(Delimiter::Parenthesis)))
        .then(|| strip_raw(name).to_owned())
}

/// Returns the index after the `>` that closes the `<` at `open`, passing
/// over the `>` of each `->`.
fn angles_end(toks: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, tok) in toks.iter().enumerate().skip(open) {
        match tok {
            Tok::Punct('<', _) => depth += 1,
            Tok::Punct('>', _) if !matches!(toks[i - 1], Tok::Punct('-', true)) => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Returns a token's canonical form; the delimiters of an invisible group
/// have none.
fn canonical_token(tok: &Tok) -> Option<Cow<'_, str>> {
    let text = match tok {
        Tok::Ident(name) if name == "true" || name == "false" => "LIT",
        Tok::Ident(name) if is_keyword(name) => name.as_str(),
        Tok::Ident(_) => "ID",
        Tok::Punct(c, _) => return Some(Cow::Owned(c.to_string())),
        Tok::Lit(_) => "LIT",
        Tok::Open(delimiter) => match delimiter {
            Delimiter::Parenthesis => "(",
            Delimiter::Brace => "{",
            Delimiter::Bracket => "[",
            Delimiter::None => return None,
        },
        Tok::Close(delimiter) => match delimiter {
            Delimiter::Parenthesis => ")",
            Delimiter::Brace => "}",
            Delimiter::Bracket => "]",
            Delimiter::None => return None,
        },
    };
    Some(Cow::Borrowed(text))
}

/// Builds the fingerprint of a body's canonical tokens.
fn fingerprint(canonical: &[Cow<'_, str>]) -> Fingerprint {
    let mut shingles: Vec<u64> = if canonical.len() < MIN_TOKENS {
        Vec::new()
    } else {
        canonical.windows(SHINGLE).map(shingle).collect()
    };
    shingles.sort_unstable();
    shingles.dedup();
    Fingerprint {
        tokens: canonical.len(),
        shingles,
    }
}

/// Hashes one shingle with the current version of the shingle hash:
/// FNV-1a 64 over the version byte, then each token's bytes, each followed
/// by `0xFF`, which no UTF-8 text holds.
fn shingle(tokens: &[impl AsRef<str>]) -> u64 {
    let bytes = tokens
        .iter()
        .flat_map(|token| token.as_ref().bytes().chain(iter::once(0xFF)));
    fnv1a64(iter::once(SHINGLE_VERSION).chain(bytes))
}

/// The 64-bit FNV-1a hash.
fn fnv1a64(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::tests::collected;
    use crate::model::{Crate, Member as ModelMember, MemberKind, Text, ValueRef};
    use crate::model_body::{
        BodyCommentFact, BodyFacts, BodyKind, Counts, OpChain, Owner, Placement, Role, Root, Single,
    };

    /// The facts of the body that belongs to `owner`.
    fn facts<'k>(krate: &'k Crate, owner: &Owner) -> &'k BodyFacts {
        &krate
            .bodies
            .iter()
            .find(|b| b.owner == *owner)
            .expect("the body exists")
            .facts
    }

    fn words(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        push_words(text, &mut out);
        out
    }

    fn item(module: usize, item: usize) -> Owner {
        Owner::Item(ValueRef { module, item })
    }

    /// The comments of the first body, as (text, placement, the statement's
    /// first line, fingerprint).
    fn comments(lib: &str) -> Vec<(String, Placement, Option<u32>, Vec<String>)> {
        let krate = collected(lib);
        let facts = &krate.bodies[0].facts;
        facts
            .comments
            .iter()
            .map(|c: &BodyCommentFact| {
                (
                    c.text.join("\n"),
                    c.placement,
                    c.stmt.map(|s| facts.stmt_lines[s].0),
                    c.fingerprint.clone(),
                )
            })
            .collect()
    }

    #[test]
    fn every_body_kind_gets_one_body_with_its_owner() {
        let krate = collected(
            "pub fn free() -> u8 { 1 }\n\
             pub const LIMIT: u8 = 2 + 1;\n\
             pub static TOTAL: u8 = 3;\n\
             const _: () = { let _ = 4; };\n\
             pub enum Level { Low = 1, High = 2 }\n\
             pub struct Gauge;\n\
             impl Gauge { pub const MAX: u8 = 9; pub fn read(&self) -> u8 { Self::MAX } }\n\
             impl Default for Gauge { fn default() -> Self { Gauge } }\n\
             pub trait Probe { const DEPTH: u8 = 5; fn probe(&self) -> u8 { Self::DEPTH } fn bare(&self); }\n\
             impl Probe for Gauge { const DEPTH: u8 = 6; fn bare(&self) { let _ = || self.probe(); } }\n",
        );
        let s = str::to_owned;
        let found: Vec<(BodyKind, Owner)> = krate
            .bodies
            .iter()
            .map(|b| (b.kind, b.owner.clone()))
            .collect();
        assert_eq!(
            found,
            [
                (BodyKind::Fn, item(0, 0)),
                (BodyKind::Const, item(0, 1)),
                (BodyKind::Static, item(0, 2)),
                (BodyKind::AnonConst, Owner::Anon(0)),
                (BodyKind::Discriminant, Owner::Variant(0, s("Low"))),
                (BodyKind::Discriminant, Owner::Variant(0, s("High"))),
                (BodyKind::AssocConst, Owner::Impl(0, s("MAX"))),
                (BodyKind::Method, Owner::Impl(0, s("read"))),
                (BodyKind::TraitImplMethod, Owner::Impl(1, s("default"))),
                (BodyKind::AssocConst, Owner::Trait(2, s("DEPTH"))),
                (BodyKind::TraitDefault, Owner::Trait(2, s("probe"))),
                (BodyKind::AssocConst, Owner::Impl(2, s("DEPTH"))),
                (BodyKind::TraitImplMethod, Owner::Impl(2, s("bare"))),
            ]
        );
        let mut keys: Vec<_> = krate
            .bodies
            .iter()
            .map(|b| (b.loc.file, b.start, b.kind))
            .collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), krate.bodies.len(), "body keys are unique");
        let bare = facts(&krate, &Owner::Impl(2, s("bare")));
        assert_eq!(bare.methods, ["probe"], "the closure is part of its body");
        assert_eq!(
            krate.bodies[3].facts.numbers,
            ["4"],
            "const _ has facts but no item"
        );
    }

    #[test]
    fn trait_impl_members_are_kept_apart_with_comment_references() {
        let krate = collected(
            "pub struct Gauge;\n\
             impl Gauge { pub fn new() -> Gauge { Gauge } }\n\
             impl std::fmt::Display for Gauge {\n\
             /// Shows it.\n\
             fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, \"g\") }\n\
             }\n\
             impl Iterator for Gauge {\n\
             type Item = u8;\n\
             // the next one\n\
             fn next(&mut self) -> Option<u8> { None }\n\
             }\n",
        );
        let names = |members: &[ModelMember]| -> Vec<String> {
            members.iter().map(|m| m.name.clone()).collect()
        };
        assert_eq!(names(&krate.impls[0].members), ["new"]);
        assert!(krate.impls[0].trait_members.is_empty());
        assert!(krate.impls[1].members.is_empty());
        assert_eq!(names(&krate.impls[1].trait_members), ["fmt"]);
        assert_eq!(names(&krate.impls[2].trait_members), ["Item", "next"]);
        let fmt = &krate.impls[1].trait_members[0];
        assert_eq!(fmt.meta.raw_doc.as_deref(), Some("Shows it."));
        assert!(
            fmt.meta.notes.is_empty(),
            "no doc note, so no doc reference"
        );
        let next = &krate.impls[2].trait_members[1];
        assert_eq!(next.meta.notes.len(), 1, "the plain comment is kept");
        let MemberKind::Fn(sig) = &fmt.kind else {
            panic!("fmt is a function");
        };
        let refs: Vec<usize> = sig
            .params
            .iter()
            .flat_map(|p| p.text.refs())
            .chain(sig.ret.iter().flat_map(Text::refs))
            .collect();
        assert!(!refs.is_empty(), "the signature names types");
        assert!(refs.iter().all(|&r| krate.refs[r].comment));
    }

    #[test]
    fn calls_keep_paths_roles_arguments_and_resolve() {
        let krate = collected(
            "pub mod tools { pub fn run(_n: u8, _s: &str) -> u8 { 1 } pub fn helper() -> u8 { 0 } }\n\
             pub struct Table;\n\
             impl Table { pub fn new() -> Table { Table } pub fn make() -> Self { Self::new() } }\n\
             pub fn caller(limit: u8, name: &str) -> u8 {\n\
             let pick = tools::helper;\n\
             let _table = Table::new();\n\
             let local = 3;\n\
             tools::run(7, &name) + limit + local + pick()\n\
             }\n",
        );
        let caller = facts(&krate, &item(0, 0));
        let found: Vec<(String, Role, usize)> = caller
            .calls
            .iter()
            .map(|c| (c.path.join("::"), c.role, c.args))
            .collect();
        let s = str::to_owned;
        assert_eq!(
            found,
            [
                (s("tools::helper"), Role::ValueEscape, 0),
                (s("Table::new"), Role::Call, 0),
                (s("tools::run"), Role::Call, 2),
            ]
        );
        let run = &caller.calls[2];
        assert_eq!(run.literal_args, [(0, s("7"))]);
        assert_eq!(run.passed_params, [(1, s("name"))]);
        let reached = krate.refs[run.full_ref].value().expect("run resolves");
        assert_eq!(
            krate.modules[reached.module].items[reached.item].name,
            "run"
        );
        let table = caller.calls[1].prefix_ref.expect("a prefix");
        assert_eq!(
            krate.refs[table]
                .decl()
                .map(|d| krate.decls[d].name.as_str()),
            Some("Table")
        );
        let uses: Vec<(String, usize)> = caller
            .params
            .iter()
            .map(|p| (p.name.clone(), p.uses))
            .collect();
        assert_eq!(uses, [(s("limit"), 1), (s("name"), 1)]);
        let make = facts(&krate, &Owner::Impl(0, s("make")));
        let via_self = &make.calls[0];
        assert_eq!(via_self.path, ["Self", "new"]);
        assert_eq!(
            krate.refs[via_self.full_ref].decl(),
            None,
            "Self waits for analysis"
        );
        for call in caller.calls.iter().chain(&make.calls) {
            assert!(krate.refs[call.full_ref].comment);
            assert!(krate.body_names.iter().all(|b| b.name != call.full_ref));
        }
    }

    #[test]
    fn chains_loops_counts_and_single_statements() {
        let krate = collected(
            "pub struct Queue { items: Vec<u8>, seen: u8 }\n\
             impl Queue {\n\
             pub fn drain(&mut self, extra: &mut Vec<u8>) -> Option<u8> {\n\
             for x in self.items.iter() { if extra.contains(x) { extra.remove(0); } }\n\
             self.items.push(1);\n\
             self.seen += 1;\n\
             let first = self.items.first().copied()?;\n\
             if first == 0 { return None; }\n\
             Err::<u8, u8>(2).ok();\n\
             todo!()\n\
             }\n\
             pub fn len(&self) -> usize { self.items.len() }\n\
             pub fn seen(&self) -> &u8 { &self.seen }\n\
             }\n\
             pub async fn wait(fut: std::future::Ready<u8>) -> u8 { fut.await }\n",
        );
        let s = str::to_owned;
        let drain = facts(&krate, &Owner::Impl(0, s("drain")));
        let chain = |root: Root, methods: &[&str], first: Option<&str>, in_loop, write| OpChain {
            root,
            methods: methods.iter().map(|m| (*m).to_owned()).collect(),
            first_literal: first.map(str::to_owned),
            in_loop,
            write,
        };
        let field = |name: &str| Root::Field(name.to_owned());
        let param = |name: &str| Root::Param(name.to_owned());
        assert_eq!(
            drain.chains,
            [
                chain(field("items"), &["first", "copied"], None, false, false),
                chain(field("items"), &["iter"], None, false, false),
                chain(field("items"), &["push"], Some("1"), false, false),
                chain(field("seen"), &[], None, false, true),
                chain(param("extra"), &["contains"], None, true, false),
                chain(param("extra"), &["remove"], Some("0"), true, false),
            ]
        );
        let counts = Counts {
            tries: 1,
            errs: 1,
            nones: 1,
            awaits: 0,
            panics: 1,
        };
        assert_eq!(drain.counts, counts);
        assert_eq!((drain.loops, drain.loop_depth, drain.statements), (1, 1, 7));
        assert_eq!(drain.macros, ["todo"]);
        assert_eq!(drain.single, None);
        let uses: Vec<usize> = drain.params.iter().map(|p| p.uses).collect();
        assert_eq!(uses, [4, 2], "self, then extra");
        let len = facts(&krate, &Owner::Impl(0, s("len")));
        assert_eq!(len.single, Some(Single::Method(s("len"))));
        let seen = facts(&krate, &Owner::Impl(0, s("seen")));
        assert_eq!(seen.single, Some(Single::Field(s("seen"))));
        let wait = facts(&krate, &item(0, 0));
        assert_eq!((wait.counts.awaits, wait.single.clone()), (1, None));
    }

    #[test]
    fn parameter_patterns_bind_each_name_once() {
        let krate = collected(
            "pub struct P { pub x: u8, pub y: u8 }\n\
             pub fn f((a, b): (u8, u8), P { x, .. }: P, _: u8, mut c: u8, r#type: u8) -> u8 {\n\
             a + b + x + c + r#type\n\
             }\n",
        );
        let names: Vec<&str> = krate.bodies[0]
            .facts
            .params
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["a", "b", "x", "c", "type"]);
        assert!(krate.bodies[0].facts.params.iter().all(|p| p.uses == 1));
        assert!(krate.bodies[0].facts.calls.is_empty());
    }

    #[test]
    fn comments_lead_trail_and_sit_inside_statements() {
        let found = comments(
            "pub fn run(items: &mut Vec<u8>, step: u8) {\n\
             // grow the list\n\
             items.push(step);\n\
             let total = items.len(); // count them\n\
             if total > 3 {\n\
             /* too many */\n\
             items.clear();\n\
             }\n\
             match total { 0 => {}\n\
             // nothing after this one\n\
             _ => {} }\n\
             // the end\n\
             }\n",
        );
        let lines: Vec<(&str, Placement, Option<u32>)> = found
            .iter()
            .map(|(text, placement, line, _)| (text.as_str(), *placement, *line))
            .collect();
        assert_eq!(
            lines,
            [
                ("// grow the list", Placement::Leading, Some(3)),
                ("// count them", Placement::Trailing, Some(4)),
                ("/* too many */", Placement::Leading, Some(7)),
                ("// nothing after this one", Placement::Inner, Some(9)),
                ("// the end", Placement::Trailing, Some(9)),
            ]
        );
        let leading = [
            ".", "=", ">", "clear", "if", "items", "len", "let", "push", "step", "total",
        ];
        assert_eq!(found[0].3, leading, "the statement and the next two");
        assert_eq!(found[1].3, [".", "=", "items", "len", "let", "total"]);
    }

    #[test]
    fn a_comment_in_an_empty_body_goes_with_no_statement() {
        let found = comments("pub fn idle() {\n    // nothing yet\n}\n");
        assert_eq!(
            found,
            [(
                "// nothing yet".to_owned(),
                Placement::Inner,
                None,
                Vec::new()
            )]
        );
    }

    #[test]
    fn body_comments_never_become_notes() {
        let krate =
            collected("/// Runs.\npub fn run() {\n    // inside\n    go();\n}\nfn go() {}\n");
        let item = &krate.modules[0].items[0];
        assert_eq!(item.meta.notes.len(), 1, "only the doc comment is a note");
        assert_eq!(krate.bodies[0].facts.comments[0].text, ["// inside"]);
    }

    #[test]
    fn fnv1a64_matches_the_published_vectors() {
        assert_eq!(fnv1a64(*b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(*b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(*b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn a_shingle_hashes_the_version_and_its_tokens() {
        assert_eq!(
            shingle(&["let", "ID", "=", "LIT", ";"]),
            0x9911_5bf0_c184_646e
        );
    }

    #[test]
    fn the_layout_rustfmt_picks_by_width_leaves_the_canonical_tokens_alone() {
        let wide =
            tokens("{ v.iter().find_map(|b| match b { A { t } => Some(t), _ => None }).f(x, y) }");
        let narrow = tokens(
            "{ v.iter().find_map(|b| { match b { A { t, } => { Some(t,) } _ => None, } }).f(x, y,) }",
        );
        let (wide, _) = canonical(&wide);
        let (narrow, _) = canonical(&narrow);
        assert_eq!(wide, narrow);
        assert!(!wide.contains(&Cow::Borrowed(",")));
        assert_eq!(
            canonical(&tokens("{ if a { b } }")).0.len(),
            7,
            "other braces stay"
        );
    }

    #[test]
    fn canonical_tokens_drop_comments_and_docs_and_fold_macros() {
        let text = "{ let x = foo!(a, b); /// doc\n /* c */ x.len() == r#type || !(y) }";
        let toks = tokens(text);
        let (found, in_macro) = canonical(&toks);
        let expected = "{ let ID = MACRO ; ID . ID ( ) = = ID | | ! ( ID ) }";
        assert_eq!(found.join(" "), expected);
        assert_eq!(in_macro.iter().filter(|inside| **inside).count(), 5);
        assert_eq!(scan(text, &[]).fingerprint.tokens, 21);
    }

    #[test]
    fn bodies_of_one_shape_share_shingles_and_short_ones_have_none() {
        let a = "{ let total = items.iter().map(|x| x * 2).sum::<u32>(); total + 1 }";
        let b = "{ let sum = values.iter().map(|v| v * 9).sum::<u64>(); sum + 7 }";
        let c = "{ let sum = values.iter().filter(|v| v > 9).count(); sum }";
        let (a, b, c) = (scan(a, &[]), scan(b, &[]), scan(c, &[]));
        assert!(a.fingerprint.tokens >= MIN_TOKENS);
        assert!(
            !a.fingerprint.shingles.is_empty(),
            "a long body has shingles"
        );
        assert_eq!(a.fingerprint, b.fingerprint);
        assert_ne!(a.fingerprint.shingles, c.fingerprint.shingles);
        let short = scan("{ f(x) }", &[]);
        assert_eq!(short.fingerprint.tokens, 6);
        assert!(
            short.fingerprint.shingles.is_empty(),
            "too short for shingles"
        );
        let mut sorted = a.fingerprint.shingles.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, a.fingerprint.shingles);
    }

    #[test]
    fn method_names_come_from_tokens_and_macro_arguments() {
        let text = "{ a.len() + b.iter().map(f).count() + c.collect::<Vec<fn() -> u8>>() \
                    + (0..n()).sum() + x.y + d.r#match() + w.await; format!(\"{}\", z.to_string()) }";
        let expected = [
            "collect",
            "count",
            "iter",
            "len",
            "map",
            "match",
            "sum",
            "to_string",
        ];
        assert_eq!(scan(text, &[]).methods, expected);
        assert_eq!(scan("{ x.gen() }", &[]).methods, ["gen"]);
    }

    #[test]
    fn literals_and_macro_identifiers_are_kept_and_parameters_counted() {
        let text = "{ let s = \"a\"; let t = r#\"b\"#; let n = 0x10 + 1_000u32; \
                    println!(\"{} {}\", x, 2.5f64); y }";
        let params = ["x".to_owned(), "y".to_owned()];
        let found = scan(text, &params);
        assert_eq!(found.strings, ["a", "b", "{} {}"]);
        assert_eq!(found.numbers, ["1000", "16", "2.5"]);
        assert_eq!(found.macro_idents, ["x"]);
        assert_eq!(found.param_uses, [1, 0]);
    }

    #[test]
    fn statement_words_keep_identifiers_and_operators() {
        let found = words("self.count += step * 2; // note\nlet x: &'a T = y;");
        let expected = [
            "self", ".", "count", "+=", "step", "*", "let", "x", ":", "&", "a", "t", "=", "y",
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn text_that_does_not_lex_has_no_tokens() {
        let found = scan("{ \"open", &[]);
        assert_eq!(found.fingerprint, Fingerprint::default());
        assert!(words("\"open").is_empty(), "an open string does not lex");
    }
}
