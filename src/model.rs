//! The data model every step shares: modules, declarations, impls and the
//! special members they become, the kill list's macro uses, and text, and
//! where a crate's locations are written.

use std::cmp::Ordering;
use std::ops::Range;

use crate::access::{ImplAccess, Stamp};
use crate::model_body::{AttrPath, Body};
pub(crate) use crate::model_body::{BodyName, BodyOwner};
use crate::source::{self, SourceFile};
use crate::typerefs::strip_raw;

/// Index into [`Crate::files`].
pub(crate) type FileId = usize;
/// Index into [`Crate::modules`]; the root module is 0.
pub(crate) type ModId = usize;
/// Index into [`Crate::decls`].
pub(crate) type DeclId = usize;
/// Index into [`Crate::refs`].
pub(crate) type RefId = usize;

/// A file and a 1-based line, the target of a source link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Loc {
    pub(crate) file: FileId,
    pub(crate) line: u32,
}

/// One run of text: plain characters or a type name to resolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seg {
    Plain(String),
    Ref(RefId),
}

/// Text assembled from source slices, with type names split out. The first
/// list is the C++ spelling, with each reference's and pointer's sigil
/// after its type, as in `T mut& 'a`; the second is the Rust spelling, as
/// in `&'a mut T`, kept only when the two differ.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Text(pub(crate) Vec<Seg>, pub(crate) Option<Vec<Seg>>);

impl Text {
    /// Builds text with no type names.
    pub(crate) fn plain(text: impl Into<String>) -> Text {
        let text = text.into();
        if text.is_empty() {
            Text(Vec::new(), None)
        } else {
            Text(vec![Seg::Plain(text)], None)
        }
    }

    /// Appends plain characters, merging with a plain run at the end.
    pub(crate) fn push_str(&mut self, text: &str) {
        push_plain(&mut self.0, text);
        if let Some(rust) = &mut self.1 {
            push_plain(rust, text);
        }
    }

    pub(crate) fn push_ref(&mut self, id: RefId) {
        self.0.push(Seg::Ref(id));
        if let Some(rust) = &mut self.1 {
            rust.push(Seg::Ref(id));
        }
    }

    /// Appends another text, in both spellings.
    pub(crate) fn append(&mut self, other: &Text) {
        if self.1.is_none() && other.1.is_some() {
            self.1 = Some(self.0.clone());
        }
        extend(&mut self.0, &other.0);
        if let Some(rust) = &mut self.1 {
            extend(rust, other.rust());
        }
    }

    /// Returns the segments as Rust spells them.
    pub(crate) fn rust(&self) -> &[Seg] {
        self.1.as_deref().unwrap_or(&self.0)
    }

    /// Gives the text a Rust spelling of its own, such as a re-export's
    /// `path as Alias` for the C++ `Alias = path`.
    pub(crate) fn spelled(mut self, rust: Vec<Seg>) -> Text {
        self.1 = (rust != self.0).then_some(rust);
        self
    }

    /// Returns the ids of the type names in the text, in order.
    pub(crate) fn refs(&self) -> impl Iterator<Item = RefId> + '_ {
        self.0.iter().filter_map(|seg| match seg {
            Seg::Ref(id) => Some(*id),
            Seg::Plain(_) => None,
        })
    }

    /// Returns the text as printed, with type names as written.
    pub(crate) fn visible(&self, refs: &[TypeRef]) -> String {
        joined(&self.0, refs)
    }

    /// Returns the text as Rust spells it, with type names as written.
    pub(crate) fn rust_visible(&self, refs: &[TypeRef]) -> String {
        joined(self.rust(), refs)
    }
}

/// Joins segments, each type name as written.
fn joined(segs: &[Seg], refs: &[TypeRef]) -> String {
    let mut out = String::new();
    for seg in segs {
        match seg {
            Seg::Plain(text) => out.push_str(text),
            Seg::Ref(id) => out.push_str(&refs[*id].text),
        }
    }
    out
}

/// Appends plain characters to a list, merging with a plain run at its end.
fn push_plain(segs: &mut Vec<Seg>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Seg::Plain(last)) = segs.last_mut() {
        last.push_str(text);
    } else {
        segs.push(Seg::Plain(text.to_owned()));
    }
}

fn extend(segs: &mut Vec<Seg>, other: &[Seg]) {
    for seg in other {
        match seg {
            Seg::Plain(text) => push_plain(segs, text),
            Seg::Ref(id) => segs.push(Seg::Ref(*id)),
        }
    }
}

/// A `where` clause: each predicate as written, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Where(pub(crate) Vec<Text>);

impl Where {
    /// Returns the clause on one line: `where` and the predicates joined
    /// by `, `.
    pub(crate) fn joined(&self) -> Text {
        let mut text = Text::plain("where ");
        for (i, predicate) in self.0.iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            text.append(predicate);
        }
        text
    }
}

/// Where a name is written: its line, and its byte offset, which tells two
/// slices of one written name apart from two names on one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Written {
    pub(crate) loc: Loc,
    pub(crate) offset: usize,
}

/// A module-level function, constant, or static: the module that holds it
/// and its index in that module's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ValueRef {
    pub(crate) module: ModId,
    pub(crate) item: usize,
}

/// What a name reaches in another crate of the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reach {
    Decl(DeclId),
    Value(ValueRef),
}

/// An item in another crate of the run: the crate's index in the run and
/// what the name reaches there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CrossRef {
    pub(crate) krate: usize,
    pub(crate) reach: Reach,
}

/// What a type name resolves to, filled in by resolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Res {
    /// The declaration the name resolves to.
    Decl(DeclId),
    /// The function, constant, or static of this crate the name resolves
    /// to, when no declaration of that name is found.
    Value(ValueRef),
    /// The full path of a name outside the crate: through `use` items, or
    /// the bare name of a prelude item.
    Outside(Vec<String>),
}

/// A type name found in a declaration, or a comment reference kept for
/// analysis, which `comment` marks.
#[derive(Clone, Debug)]
pub(crate) struct TypeRef {
    /// The name as written, such as `std::result::Result` or `Block`.
    pub(crate) text: String,
    /// The path segments, such as `["crate", "prompt", "Prompt"]`.
    pub(crate) path: Vec<String>,
    /// True when the path starts with `::`.
    pub(crate) global: bool,
    /// The module the name is written in.
    pub(crate) module: ModId,
    /// Generic parameter names in scope where the name is written.
    pub(crate) generics: Vec<String>,
    /// True for a comment reference: a name from a comment, a re-export, a
    /// derive, a function body, a trait impl member, or a `serde` attribute
    /// path, which never counts for naming, toward the unresolved tally, or
    /// for spellings.
    pub(crate) comment: bool,
    /// True for a name that may also be a function, constant, or static: one
    /// in a comment, a re-export, a function body's call or pattern path, or
    /// a `serde` attribute path. Never a derive, a type name, a struct
    /// literal's path, or a path prefix.
    pub(crate) may_be_value: bool,
    /// What the name resolves to, filled in by resolve.
    pub(crate) res: Option<Res>,
    /// Where the name is written, for a name sliced from the source.
    pub(crate) written: Option<Written>,
    /// The item in another crate of the run that the name reaches, filled
    /// in after every crate of the run is resolved.
    pub(crate) foreign: Option<CrossRef>,
}

impl TypeRef {
    /// Returns the declaration the name resolves to.
    pub(crate) fn decl(&self) -> Option<DeclId> {
        match self.res {
            Some(Res::Decl(id)) => Some(id),
            _ => None,
        }
    }

    /// Returns the function, constant, or static of this crate the name
    /// resolves to.
    pub(crate) fn value(&self) -> Option<ValueRef> {
        match self.res {
            Some(Res::Value(at)) => Some(at),
            _ => None,
        }
    }

    /// Returns the full path of a name outside the crate.
    pub(crate) fn outside(&self) -> Option<&[String]> {
        match &self.res {
            Some(Res::Outside(path)) => Some(path),
            _ => None,
        }
    }
}

/// One comment printed above a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Note {
    /// A doc comment, flattened, one entry per line.
    Doc(Vec<Text>),
    /// An ordinary comment as written, one entry per line, re-indented
    /// relative to its first line.
    Plain(Vec<String>),
}

/// What every shown node carries besides its own text.
#[derive(Clone, Debug, Default)]
pub(crate) struct Meta {
    /// Comments above the node, in written order.
    pub(crate) notes: Vec<Note>,
    /// An ordinary comment at the end of the node's last line.
    pub(crate) trailing: Option<String>,
    /// One entry per `cfg` that is not test-only, sorted.
    pub(crate) cfgs: Vec<String>,
    /// The attributes that shape an API or its wire format, as written,
    /// sorted; each prints as a `[[...]]` line after the `cfg` lines.
    pub(crate) attrs: Vec<String>,
    /// Macro marks printed directly above the node inside a block.
    pub(crate) marks: Vec<String>,
    /// The visibility as written, such as `pub(crate)`; empty for none.
    pub(crate) vis: String,
    /// The doc text before flattening, for analysis: each doc line without
    /// the one space after `///`, block docs beautified.
    pub(crate) raw_doc: Option<String>,
    /// The lint attributes as written, such as `allow(dead_code)`, sorted.
    pub(crate) lints: Vec<String>,
    /// How far the node reaches, stamped after analysis and before attach
    /// for the HTML; `None` before, and for a node analysis does not see.
    pub(crate) access: Option<Stamp>,
}

/// A node's visibility as written, with the module a `pub(in path)` names.
/// It has no order: how far two visibilities reach depends on the modules
/// that declare them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Vis {
    /// `pub`.
    Public,
    /// `pub(crate)` or `pub(in crate)`.
    Crate,
    /// `pub(super)` or `pub(in super)`.
    Super,
    /// `pub(in path)` for any other path, with the module it names.
    In(ModId),
    /// `pub(self)`, `pub(in self)`, or no keyword.
    Private,
}

/// How a function takes its object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Receiver {
    /// No receiver.
    None,
    /// `&self`, dropped with nothing in its place, and the receiver as
    /// written, such as `&'a self`.
    Shared(String),
    /// `&mut self`, dropped and marked by a trailing `mut` after the
    /// parameters in the HTML, and the receiver as written, such as
    /// `&'a mut self`.
    Mutable(String),
    /// Any other receiver, kept as the first parameter.
    Value,
}

/// A function signature split at the places the long-line rule breaks.
#[derive(Clone, Debug)]
pub(crate) struct Sig {
    /// A free function marked directly with `#[test]` or `#[bench]`.
    pub(crate) test_or_bench: bool,
    /// Qualifiers in print order, such as `constexpr` or `extern "C"`.
    pub(crate) quals: Vec<String>,
    /// The name as written.
    pub(crate) name: String,
    /// The generic parameter list, `<...>`, or empty.
    pub(crate) generics: Text,
    pub(crate) receiver: Receiver,
    /// The parameters, a kept receiver first.
    pub(crate) params: Vec<Param>,
    /// The return type, without the arrow.
    pub(crate) ret: Option<Text>,
    pub(crate) where_clause: Option<Where>,
}

impl Sig {
    /// Returns the texts of a signature that can name types: its generics,
    /// parameters, return type, and where predicates.
    pub(crate) fn texts(&self) -> Vec<&Text> {
        let mut texts = vec![&self.generics];
        texts.extend(self.params.iter().map(|p| &p.text));
        texts.extend(self.ret.iter());
        texts.extend(self.where_clause.iter().flat_map(|clause| clause.0.iter()));
        texts
    }
}

/// One parameter, tuple field, or named variant field and the comments above
/// it.
#[derive(Clone, Debug)]
pub(crate) struct Param {
    pub(crate) text: Text,
    pub(crate) meta: Meta,
    /// A tuple field's visibility; a parameter is private and a variant's
    /// field is public.
    pub(crate) vis: Vis,
}

/// One entry inside a type's block.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    /// The name members are sorted by.
    pub(crate) name: String,
    pub(crate) vis: Vis,
    pub(crate) kind: MemberKind,
    pub(crate) meta: Meta,
    pub(crate) loc: Loc,
    /// A trait declaration supplies this item. Track it on the declaration,
    /// since two cfg alternatives can have the same name and source line.
    pub(crate) has_default: bool,
    /// For a method of an inherent impl, the fields its body reaches
    /// through `self`, sorted, each once, which the detectors group.
    pub(crate) self_fields: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) enum MemberKind {
    /// An associated type: the text after `using`, such as `Item: Clone`.
    Type(Text),
    /// An associated constant.
    Const {
        ty: Text,
        value: Option<String>,
    },
    /// A named field and its type.
    Field(Text),
    Fn(Sig),
    /// A macro invocation inside an impl or trait body, such as `name!`.
    Mark(String),
    /// A construct syn reports but the collector does not know.
    Unsupported(String),
}

impl MemberKind {
    /// Tells whether a member is a static function: one with no receiver. A
    /// function that takes `self` by value is a member function that keeps
    /// `self` as its first parameter.
    pub(crate) fn is_static_fn(&self) -> bool {
        matches!(self, MemberKind::Fn(sig) if sig.receiver == Receiver::None)
    }

    /// Returns the references a function, constant, or type member writes,
    /// or `None` for any other member.
    pub(crate) fn refs(&self) -> Option<Vec<RefId>> {
        let texts: Vec<&Text> = match self {
            MemberKind::Fn(sig) => sig.texts(),
            MemberKind::Const { ty, .. } | MemberKind::Type(ty) => vec![ty],
            MemberKind::Field(_) | MemberKind::Mark(_) | MemberKind::Unsupported(_) => return None,
        };
        Some(texts.into_iter().flat_map(Text::refs).collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeclKind {
    Struct,
    Enum,
    Union,
    Trait,
    TraitAlias,
    Alias,
}

/// The body of a declaration.
#[derive(Clone, Debug)]
pub(crate) enum Shape {
    /// A struct or union with named fields, which live in the members.
    Named,
    /// A tuple struct's fields.
    Tuple(Vec<Param>),
    Unit,
    Enum(Vec<Variant>),
    /// A trait: the keyword prefix (`unsafe `, `auto `) and supertraits,
    /// with the supertraits as written for the Rust spelling.
    Trait {
        prefix: String,
        supertraits: Vec<Base>,
        bounds: String,
    },
    /// A type alias target, or a trait alias's bounds.
    Alias(Text),
}

#[derive(Clone, Debug)]
pub(crate) struct Variant {
    pub(crate) name: String,
    pub(crate) fields: VariantFields,
    /// The discriminant expression after `=`.
    pub(crate) discriminant: Option<String>,
    pub(crate) meta: Meta,
    pub(crate) loc: Loc,
}

#[derive(Clone, Debug)]
pub(crate) enum VariantFields {
    Unit,
    Tuple(Vec<Param>),
    /// Named fields: each `name: Type` with its comments.
    Named(Vec<Param>),
}

/// A trait in a type's base list, or the trait of an impl.
#[derive(Clone, Debug, Default)]
pub(crate) struct Base {
    /// The entry as printed, such as `unsafe Send` or `From<String>`.
    pub(crate) text: Text,
    /// The trait's own name, which base lists sort by.
    pub(crate) name: String,
    /// The reference to the trait's path, which routing classifies.
    pub(crate) path_ref: Option<RefId>,
    /// The type argument of a one-argument trait such as `From<T>`.
    pub(crate) arg: Option<Text>,
    /// Whether the impl has its own generic parameters or a `where`
    /// clause, which keeps it out of the special members.
    pub(crate) generic: bool,
    /// Whether routing put the entry in the long list.
    pub(crate) long: bool,
}

/// A struct, enum, union, trait, trait alias, or type alias.
#[derive(Clone, Debug)]
pub(crate) struct Decl {
    pub(crate) kind: DeclKind,
    pub(crate) name: String,
    pub(crate) module: ModId,
    /// The definition's line.
    pub(crate) loc: Loc,
    pub(crate) generics: Text,
    /// Number of declared parameters, including those with defaults.
    pub(crate) arity: usize,
    pub(crate) where_clause: Option<Where>,
    pub(crate) shape: Shape,
    /// Fields, trait items, and the members of attached inherent impls.
    pub(crate) members: Vec<Member>,
    /// The type's own comments and `cfg` lines.
    pub(crate) meta: Meta,
    /// Traits from every derive attribute, merged and sorted; after routing,
    /// only the ones the `derive:` mark still shows.
    pub(crate) derives: Vec<String>,
    /// Every derived trait as written, merged and sorted, which routing
    /// leaves alone.
    pub(crate) written_derives: Vec<String>,
    /// A reference for each name in `derives` as collected, for routing.
    pub(crate) derive_refs: Vec<RefId>,
    /// The special members routing builds from standard traits.
    pub(crate) special: Vec<Special>,
    /// Attribute macros on the type, sorted.
    pub(crate) attributes: Vec<String>,
    /// Macro marks printed at the end of the block.
    pub(crate) end_marks: Vec<String>,
    /// Comments with nothing after them in the body.
    pub(crate) dangling: Vec<Note>,
    /// Base-list entries from trait impls.
    pub(crate) bases: Vec<Base>,
    /// Comments above impl lines, one group per impl, in print order.
    pub(crate) impl_notes: Vec<ImplNotes>,
    /// Impl blocks that add members or base-list entries.
    pub(crate) impl_locs: Vec<ImplLoc>,
    /// The declaration's own visibility, which the public surface reads and
    /// a line above the header shows when it is not public.
    pub(crate) vis: Vis,
    /// Whether it is test support (`test_support::mark`), which keeps it
    /// out of the levels.
    pub(crate) test_support: bool,
}

impl Decl {
    /// Tells whether a declaration is a wire type: a written derive ends in
    /// `Deserialize` or `Serialize`, or an attribute starts with `serde`.
    pub(crate) fn is_wire(&self) -> bool {
        let derived = (self.written_derives.iter())
            .any(|name| matches!(name.rsplit("::").next(), Some("Deserialize" | "Serialize")));
        derived || self.meta.attrs.iter().any(|attr| attr.starts_with("serde"))
    }
}

/// One entry in a module's trailing block.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    /// The name the entry sorts by.
    pub(crate) name: String,
    pub(crate) vis: Vis,
    pub(crate) kind: ItemKind,
    pub(crate) meta: Meta,
    pub(crate) loc: Loc,
}

#[derive(Clone, Debug)]
pub(crate) enum ItemKind {
    /// A re-export, the text after `using`: `path::Item`, `Alias =
    /// path::Item`, or `path::*`. Names
    /// from one commented `use` share a group, keyed by where the `use`
    /// starts, and print together.
    Reexport {
        text: Text,
        group: Option<usize>,
    },
    /// A macro definition (`macro_rules! name`) or invocation (`name!`).
    Mark(String),
    Const {
        ty: Text,
        value: Option<String>,
    },
    Static {
        mutable: bool,
        ty: Text,
        value: Option<String>,
    },
    Fn(Sig),
    /// An item of an extern block with the given ABI string, such as `"C"`.
    Foreign {
        abi: String,
        item: Foreign,
    },
    /// A construct syn reports but the collector does not know, or a
    /// module file that is missing or cannot be parsed.
    Unsupported(String),
}

/// What an extern block declares.
#[derive(Clone, Debug)]
pub(crate) enum Foreign {
    Fn(Sig),
    Static {
        mutable: bool,
        ty: Text,
    },
    /// An opaque type.
    Type,
}

/// Returns the texts of a module item that can name types: a function's
/// signature, a constant's or static's type, and a re-export's path.
pub(crate) fn item_texts(kind: &ItemKind) -> Vec<&Text> {
    match kind {
        ItemKind::Fn(sig)
        | ItemKind::Foreign {
            item: Foreign::Fn(sig),
            ..
        } => sig.texts(),
        ItemKind::Const { ty, .. }
        | ItemKind::Static { ty, .. }
        | ItemKind::Foreign {
            item: Foreign::Static { ty, .. },
            ..
        } => vec![ty],
        ItemKind::Reexport { text, .. } => vec![text],
        ItemKind::Foreign { .. } | ItemKind::Mark(_) | ItemKind::Unsupported(_) => Vec::new(),
    }
}

/// A name a `use` item binds, for name resolution.
#[derive(Clone, Debug)]
pub(crate) struct Use {
    /// The bound name, or `None` for a glob.
    pub(crate) name: Option<String>,
    /// The path the name comes from; for a glob, the module path.
    pub(crate) path: Vec<String>,
    /// True when the path starts with `::`.
    pub(crate) global: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Module {
    /// The path below the crate root; empty for the root.
    pub(crate) path: Vec<String>,
    /// The file holding the module's items.
    pub(crate) file: FileId,
    /// The `mod` line of an inline module.
    pub(crate) inline: Option<Loc>,
    /// Outer docs and comments on the `mod` line, then inner docs.
    pub(crate) docs: Vec<Note>,
    pub(crate) cfgs: Vec<String>,
    /// The trailing block's entries.
    pub(crate) items: Vec<Item>,
    /// Every name a `use` binds here.
    pub(crate) uses: Vec<Use>,
    /// Comments with nothing after them in the module.
    pub(crate) dangling: Vec<Note>,
    /// The visibility on the `mod` line; the root module is public.
    pub(crate) vis: Vis,
    /// How far the module reaches, stamped after analysis for the HTML.
    pub(crate) access: Option<Stamp>,
    /// The module whose `mod` item declares this one; `None` for the root.
    pub(crate) parent: Option<ModId>,
    /// Whether it, or a module around it, is test support.
    pub(crate) test_support: bool,
    /// The raw doc text of the `mod` line, then of the module's inner docs.
    pub(crate) raw_doc: Option<String>,
    /// The lint attributes of the `mod` line and the inner ones, sorted.
    pub(crate) lints: Vec<String>,
    /// The bytes of `file` that hold the module's items: the whole file, or
    /// the inside of an inline module's braces; empty for a missing file.
    pub(crate) scope: Range<usize>,
}

/// A problem reported on stderr.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Warning {
    /// The crate-relative file, with forward slashes.
    pub(crate) file: String,
    pub(crate) line: u32,
    pub(crate) message: String,
}

/// Everything collected from one target.
#[derive(Debug)]
pub(crate) struct Crate {
    /// The crate name ids use.
    pub(crate) name: String,
    /// The target name the H1 shows.
    pub(crate) title: String,
    pub(crate) files: Vec<SourceFile>,
    pub(crate) modules: Vec<Module>,
    pub(crate) decls: Vec<Decl>,
    pub(crate) impls: Vec<Impl>,
    pub(crate) refs: Vec<TypeRef>,
    pub(crate) body_names: Vec<BodyName>,
    pub(crate) macros: Vec<MacroUse>,
    /// Each `#[macro_export]` macro's name and the module that defines it;
    /// such a macro is named at the crate root.
    pub(crate) exported_macros: Vec<(String, ModId)>,
    pub(crate) warnings: Vec<Warning>,
    /// Every body of the outlined items, for analysis.
    pub(crate) bodies: Vec<Body>,
    /// The bytes of each test-only node collect skips, sorted, which the
    /// census reads as test code.
    pub(crate) test_ranges: Vec<(FileId, Range<usize>)>,
    /// The files that test-only `mod` items load, crate-relative, sorted;
    /// they are never part of the tree.
    pub(crate) test_files: Vec<String>,
    /// The paths `serde` attributes name, in collection order.
    pub(crate) attr_paths: Vec<AttrPath>,
}

impl Crate {
    /// Returns a declaration's path below the root, such as
    /// `["prompt", "Prompt"]`.
    pub(crate) fn decl_path(&self, id: DeclId) -> Vec<String> {
        let decl = &self.decls[id];
        let mut path = self.modules[decl.module].path.clone();
        path.push(decl.name.clone());
        path
    }

    /// Returns the module whose `mod` item declares module `m`, or `None`
    /// for the root.
    pub(crate) fn parent_module(&self, m: ModId) -> Option<ModId> {
        self.modules[m].parent
    }

    /// Returns where a location is written in a real file: its own place,
    /// or the macro invocation that wrote its virtual file.
    pub(crate) fn real_loc(&self, loc: Loc) -> Loc {
        source::real(&self.files, loc)
    }

    /// Returns the macro, such as `events!`, that wrote a virtual file, or
    /// `None` for a real file.
    pub(crate) fn via(&self, file: FileId) -> Option<&str> {
        (self.files[file].origin.as_ref()).map(|origin| origin.via.as_str())
    }
}

/// The standard trait behind a C++ special member function, a constructor
/// or the destructor, in print order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SpecialKind {
    /// The default constructor, `Type();`
    Default,
    /// A converting constructor, `Type(T&);`
    From,
    /// The destructor, `~Type();`
    Drop,
}

/// One special member of a type.
#[derive(Clone, Debug)]
pub(crate) struct Special {
    pub(crate) kind: SpecialKind,
    /// The argument of a converting constructor, already ending in a
    /// reference.
    pub(crate) arg: Option<Text>,
    /// Whether a derive wrote it, which prints `= default`.
    pub(crate) derived: bool,
    /// Comments above the impl it came from.
    pub(crate) notes: Vec<Note>,
    pub(crate) loc: Loc,
}

/// An attached impl block that adds members or base-list entries, for the
/// HTML's `Source:` line.
#[derive(Clone, Debug)]
pub(crate) struct ImplLoc {
    /// The `impl` line.
    pub(crate) loc: Loc,
    /// The names of the members an inherent impl adds, sorted and without
    /// repeats; a trait impl adds none.
    pub(crate) members: Vec<String>,
}

/// The comments above one attached impl line, kept together so the outline
/// can print them with what the impl adds to the type.
#[derive(Clone, Debug)]
pub(crate) struct ImplNotes {
    /// The index of the impl's entry in the type's base list, which the
    /// comments print above, or `None` for an inherent impl, whose comments
    /// open the type's body.
    pub(crate) base: Option<usize>,
    pub(crate) notes: Vec<Note>,
}

/// One impl block.
#[derive(Clone, Debug)]
pub(crate) struct Impl {
    /// The `impl` line.
    pub(crate) loc: Loc,
    /// The module the impl is written in, which its members' restricted
    /// visibilities are relative to.
    pub(crate) module: ModId,
    /// The header as written, from `unsafe` or `impl` to the brace.
    pub(crate) header: String,
    /// Number of parameters passed through unbounded and unchanged, or
    /// `None` if the impl specializes an argument or adds a constraint.
    pub(crate) unbounded_arity: Option<usize>,
    /// Whether the impl is public, stamped before attachment.
    pub(crate) access: Option<ImplAccess>,
    /// The self type as written.
    pub(crate) self_text: Text,
    /// The self type's path when it is a plain path, generic arguments
    /// left out.
    pub(crate) self_ref: Option<RefId>,
    /// The trait of a trait impl.
    pub(crate) trait_: Option<Base>,
    /// An inherent impl's members; a trait impl shows none.
    pub(crate) members: Vec<Member>,
    /// A trait impl's functions, constants, and types, for analysis only:
    /// attach never moves them and no outline shows them, and every
    /// reference they write is a comment reference.
    pub(crate) trait_members: Vec<Member>,
    /// Macro invocations in the impl's body.
    pub(crate) marks: Vec<String>,
    /// Attribute macros on the impl, sorted.
    pub(crate) attributes: Vec<String>,
    /// Comments above the impl line.
    pub(crate) notes: Vec<Note>,
    /// Comments with nothing after them in an inherent impl's body.
    pub(crate) dangling: Vec<Note>,
    /// The declaration this impl attached to, filled in by attach.
    pub(crate) attached: Option<DeclId>,
}

/// The kind of a macro, in kill list order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MacroKind {
    Definition,
    Invocation,
    Derive,
    Attribute,
}

/// Where a macro mark is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    Decl(DeclId),
    Module(ModId),
    Impl(usize),
}

/// One kill list entry.
#[derive(Clone, Debug)]
pub(crate) struct MacroUse {
    pub(crate) kind: MacroKind,
    /// The mark text, such as `macro_rules! name`, `name!`, or
    /// `derive: Clone, Debug`.
    pub(crate) text: String,
    pub(crate) holder: Holder,
    pub(crate) loc: Loc,
}

/// Compares names as members sort: an `r#` prefix ignored, then case
/// ignored, then exact spelling.
pub(crate) fn name_order(a: &str, b: &str) -> Ordering {
    let (x, y) = (strip_raw(a), strip_raw(b));
    x.to_lowercase()
        .cmp(&y.to_lowercase())
        .then_with(|| x.cmp(y))
        .then_with(|| a.cmp(b))
}

/// Compares paths segment by segment with [`name_order`]; a prefix sorts
/// first.
pub(crate) fn path_order(a: &[String], b: &[String]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        let order = name_order(x, y);
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_without_raw_prefix_and_case() {
        let mut names = vec!["title", "Entry", "r#type", "entry", "h1_blocks"];
        names.sort_by(|a, b| name_order(a, b));
        assert_eq!(names, ["Entry", "entry", "h1_blocks", "title", "r#type"]);
    }

    #[test]
    fn paths_sort_by_segment_with_prefixes_first() {
        let p = |s: &str| -> Vec<String> {
            s.split("::")
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let mut paths = vec![p("b::A"), p("a::b"), p(""), p("a"), p("A::z")];
        paths.sort_by(|a, b| path_order(a, b));
        assert_eq!(paths, [p(""), p("A::z"), p("a"), p("a::b"), p("b::A")]);
    }

    #[test]
    fn text_merges_plain_runs() {
        let mut text = Text::plain("Vec<");
        text.push_ref(0);
        text.push_str(">");
        text.push_str(",");
        assert_eq!(text.0.len(), 3);
        let refs = vec![TypeRef {
            text: "Block".into(),
            path: vec!["Block".into()],
            global: false,
            module: 0,
            generics: Vec::new(),
            comment: false,
            may_be_value: false,
            res: None,
            written: None,
            foreign: None,
        }];
        assert_eq!(text.visible(&refs), "Vec<Block>,");
    }
}
