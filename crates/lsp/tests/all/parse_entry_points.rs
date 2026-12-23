//! Every parse the LSP's non-test code starts goes through the parse memo,
//! or sits in a function on a closed exemption list (#686,
//! `docs/incremental-lsp-plan.md`, Stage 5).
//!
//! A syn scan of `crates/lsp/src`, from `lib.rs` and `main.rs` through every
//! `mod` not under `#[cfg(test)]`, skipping items under `#[cfg(test)]`. The
//! rule is positive: a path that names `borzoi_cst::parser` is an entry point
//! unless what it names there is on [`NOT_PARSING`]; so is any path through
//! `cst_panic_safe`, and `SourceParse::new` (`Self::new` inside
//! `impl SourceParse`). A glob or a rename of any of those is an entry point
//! too (`borzoi_cst` itself included, and `self` in a `use` group), and so
//! is a later use, anywhere in the file, of a name such a `use` brings in,
//! and a `type` alias of one. Calling an exempt helper that parses afresh
//! ([`PARSING_HELPERS`]) is one as well. Macro arguments are read as
//! expressions where they parse as a comma-separated list; elsewhere their
//! tokens, and an attribute's, are searched for the same names. Lexer calls
//! and parses inside `borzoi-sema` are out of scope.
//!
//! No exemption covers a module-level `use` outside `cst_panic_safe.rs`, which
//! is exempt whole and has no child modules: a name a module imports is
//! visible to its children through `super`, which the scan does not resolve,
//! so the exempt functions name the wrappers by their full paths.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use syn::visit::Visit;

use crate::common::host_fs;

/// What `borzoi_cst::parser` exports that starts no parse.
const NOT_PARSING: [&str; 8] = [
    "FileKind",
    "Parse",
    "ParseOptions",
    "ParseDiagnostic",
    "DiagnosticClass",
    "ident_leads_uppercase",
    "SUCCESSIVE_ARGS_MESSAGE",
    "MAX_TREE_HEIGHT",
];

/// Where an entry point sits: the file, relative to `crates/lsp/src`, and the
/// function (`Type::method` inside an `impl`), or `<module>` outside any.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Site {
    file: String,
    item: String,
}

/// The sites allowed to start a parse, each with why. An item of `*` allows
/// the whole file.
const EXEMPT: [(&str, &str, &str); 6] = [
    (
        "cst_panic_safe.rs",
        "*",
        "the panic-safe wrappers every parse goes through",
    ),
    (
        "parses.rs",
        "SourceParse::new",
        "the memo's own parse: what ParseMemo::parse remembers",
    ),
    (
        "parses.rs",
        "ParseMemo::parse",
        "the memo: a lookup it holds no parse for parses afresh",
    ),
    (
        "semantic.rs",
        "build_parses",
        "the version gate re-parses a flagged file at each other shape band's \
         representative, a parse the memo is not keyed for",
    ),
    (
        "diagnostics.rs",
        "grouped_diagnostics",
        "a fresh parse for tests and the corpus sweep, which hold the memo's \
         diagnostics to it",
    ),
    (
        "diagnostics.rs",
        "parse_diagnostics",
        "a fresh parse for tests and the corpus sweep",
    ),
];

/// Exempt functions whose callers start a parse too: a call of one by name
/// is an entry point wherever it is not itself exempt.
const PARSING_HELPERS: [&str; 2] = ["grouped_diagnostics", "parse_diagnostics"];

/// The entry points in one file's source, `file` naming it in each site.
fn scan_source(file: &str, source: &str) -> Result<(Vec<Site>, Vec<String>), syn::Error> {
    let ast = syn::parse_file(source)?;
    let mut scan = Scan {
        file: file.to_string(),
        binding: true,
        context: Vec::new(),
        impl_self: Vec::new(),
        inline: Vec::new(),
        bound: BTreeSet::new(),
        sites: Vec::new(),
        modules: Vec::new(),
    };
    // A `use` anywhere in the file binds its names for the whole file (an
    // over-approximation of their scopes), so a first pass reads them all.
    scan.visit_file(&ast);
    scan.binding = false;
    scan.sites.clear();
    scan.modules.clear();
    scan.visit_file(&ast);
    Ok((scan.sites, scan.modules))
}

/// Whether `attrs` hold exactly `#[cfg(test)]`. Code a feature can switch
/// on (`cfg(any(test, feature = "test-support"))`) is scanned.
fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg") && {
            let tokens = attr
                .meta
                .require_list()
                .map(|list| list.tokens.to_string())
                .unwrap_or_default();
            tokens == "test"
        }
    })
}

struct Scan {
    file: String,
    /// The first pass, which only binds the names `use`s bring in.
    binding: bool,
    /// The enclosing function names, outermost first.
    context: Vec<String>,
    /// The self types of the enclosing `impl`s, innermost last.
    impl_self: Vec<String>,
    /// The enclosing inline modules (`mod a { … }`), outermost first.
    inline: Vec<String>,
    /// Names a `use` of an entry point brings in.
    bound: BTreeSet<String>,
    sites: Vec<Site>,
    /// The `mod name;` declarations this file makes outside test code, each
    /// under the inline modules it sits in (`a/name`).
    modules: Vec<String>,
}

impl Scan {
    fn site(&mut self) {
        if self.binding {
            return;
        }
        let item = match (self.context.first(), self.impl_self.first()) {
            (None, _) => "<module>".to_string(),
            (Some(function), None) => function.clone(),
            (Some(function), Some(self_ty)) => format!("{self_ty}::{function}"),
        };
        self.sites.push(Site {
            file: self.file.clone(),
            item,
        });
    }

    /// Record the names `tree` brings in, when what it imports is an entry
    /// point, `prefix` being the path above it.
    fn bind(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>) {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.bind(&path.tree, prefix);
                prefix.pop();
            }
            syn::UseTree::Name(name) => {
                let full = use_path(prefix, &name.ident);
                if names_entry(&full, None) || (name.ident == "self" && touches_entry(&full)) {
                    self.bound.insert(full.last().cloned().unwrap_or_default());
                }
            }
            syn::UseTree::Rename(rename) => {
                let full = use_path(prefix, &rename.ident);
                if names_entry(&full, None) || touches_entry(&full) || names_helper(&full) {
                    self.bound.insert(rename.rename.to_string());
                }
            }
            syn::UseTree::Glob(_) => {}
            syn::UseTree::Group(group) => {
                for tree in &group.items {
                    self.bind(tree, prefix);
                }
            }
        }
    }

    /// Whether a `use` tree imports an entry point, renames anything on the
    /// way to one, or globs one's module.
    fn use_is_entry(tree: &syn::UseTree, prefix: &mut Vec<String>) -> bool {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                let entry = Self::use_is_entry(&path.tree, prefix);
                prefix.pop();
                entry
            }
            syn::UseTree::Name(name) => {
                let full = use_path(prefix, &name.ident);
                names_entry(&full, None)
                    || names_helper(&full)
                    || (name.ident == "self" && touches_entry(&full))
            }
            syn::UseTree::Rename(rename) => {
                let full = use_path(prefix, &rename.ident);
                names_entry(&full, None) || touches_entry(&full) || names_helper(&full)
            }
            syn::UseTree::Glob(_) => touches_entry(prefix),
            syn::UseTree::Group(group) => group
                .items
                .iter()
                .any(|tree| Self::use_is_entry(tree, prefix)),
        }
    }

    fn path_segments(path: &syn::Path) -> Vec<String> {
        path.segments.iter().map(|s| s.ident.to_string()).collect()
    }

    fn check_path(&mut self, segments: &[String]) {
        let impl_self = self.impl_self.last().map(String::as_str);
        if names_entry(segments, impl_self)
            || segments
                .first()
                .is_some_and(|first| self.bound.contains(first))
            || names_helper(segments)
        {
            self.site();
        }
    }
}

/// Whether the path `segments` ends in a [`PARSING_HELPERS`] name.
fn names_helper(segments: &[String]) -> bool {
    segments
        .last()
        .is_some_and(|last| PARSING_HELPERS.contains(&last.as_str()))
}

/// The path a `use` names: `prefix` then `ident`, where `self` names the
/// prefix itself.
fn use_path(prefix: &[String], ident: &syn::Ident) -> Vec<String> {
    let mut full = prefix.to_vec();
    if ident != "self" {
        full.push(ident.to_string());
    }
    full
}

/// Whether `segments` pass through a module or type whose mention is an entry
/// point whatever follows: `cst_panic_safe`, or `borzoi_cst::parser` followed
/// by nothing on [`NOT_PARSING`].
fn touches_entry(segments: &[String]) -> bool {
    segments.last().is_some_and(|last| last == "borzoi_cst")
        || segments.iter().any(|s| s == "cst_panic_safe")
        || segments
            .windows(2)
            .any(|w| w[0] == "borzoi_cst" && w[1] == "parser")
        || segments.iter().any(|s| s == "SourceParse")
}

/// Whether the path `segments` names an entry point: through
/// `borzoi_cst::parser` to anything but a [`NOT_PARSING`] name, through
/// `cst_panic_safe`, or `SourceParse::new` (`Self::new` inside
/// `impl SourceParse`, `impl_self` naming the innermost `impl`).
fn names_entry(segments: &[String], impl_self: Option<&str>) -> bool {
    let through_parser = segments
        .windows(2)
        .position(|w| w[0] == "borzoi_cst" && w[1] == "parser")
        .is_some_and(|at| {
            segments
                .get(at + 2)
                .is_none_or(|name| !NOT_PARSING.contains(&name.as_str()))
        });
    let new_source_parse = segments
        .windows(2)
        .any(|w| w[0] == "SourceParse" && w[1] == "new")
        || (impl_self == Some("SourceParse") && segments == ["Self", "new"]);
    through_parser || segments.iter().any(|s| s == "cst_panic_safe") || new_source_parse
}

/// The text of a macro's tokens holds an entry point's name: the fallback for
/// a macro whose arguments are not a list of expressions.
fn tokens_name_entry(tokens: &str) -> bool {
    tokens.contains("borzoi_cst :: parser")
        || tokens.contains("cst_panic_safe")
        || tokens.contains("SourceParse")
        || tokens
            .split(' ')
            .any(|token| PARSING_HELPERS.contains(&token))
}

fn last_segment_type(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs = match item {
            syn::Item::Fn(i) => &i.attrs,
            syn::Item::Impl(i) => &i.attrs,
            syn::Item::Mod(i) => &i.attrs,
            syn::Item::Use(i) => &i.attrs,
            syn::Item::Const(i) => &i.attrs,
            syn::Item::Static(i) => &i.attrs,
            syn::Item::Struct(i) => &i.attrs,
            syn::Item::Enum(i) => &i.attrs,
            syn::Item::Trait(i) => &i.attrs,
            syn::Item::Macro(i) => &i.attrs,
            syn::Item::Type(i) => &i.attrs,
            _ => return syn::visit::visit_item(self, item),
        };
        if is_cfg_test(attrs) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    /// `extern crate borzoi_cst as c;` is a rename of the crate.
    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        if item.ident == "borzoi_cst" {
            if self.binding {
                if let Some((_, rename)) = &item.rename {
                    self.bound.insert(rename.to_string());
                }
            } else {
                self.site();
            }
        }
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let name = module.ident.to_string();
        // The walk finds a module's file by its name alone, so a `#[path]`
        // module is reported rather than scanned at the wrong file.
        if module.attrs.iter().any(|attr| attr.path().is_ident("path")) {
            self.site();
            return;
        }
        if module.content.is_none() {
            let mut path = self.inline.clone();
            path.push(name);
            self.modules.push(path.join("/"));
            return;
        }
        self.inline.push(name);
        syn::visit::visit_item_mod(self, module);
        self.inline.pop();
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if self.binding {
            self.bind(&item.tree, &mut Vec::new());
        } else if Self::use_is_entry(&item.tree, &mut Vec::new()) {
            self.site();
        }
    }

    /// An alias of `SourceParse` (or of anything a `use` may not rename)
    /// would hide `::new` from the path rule.
    fn visit_item_type(&mut self, item: &'ast syn::ItemType) {
        if let syn::Type::Path(path) = &*item.ty
            && touches_entry(&Self::path_segments(&path.path))
        {
            self.site();
        }
        syn::visit::visit_item_type(self, item);
    }

    /// `<SourceParse>::new`: syn holds the type apart from the path.
    fn visit_expr_path(&mut self, expr: &'ast syn::ExprPath) {
        if let Some(qself) = &expr.qself {
            let mut segments = vec![last_segment_type(&qself.ty)];
            segments.extend(Self::path_segments(&expr.path));
            self.check_path(&segments);
        }
        syn::visit::visit_expr_path(self, expr);
    }

    /// An attribute's arguments are tokens: searched as a macro's are.
    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        if let syn::Meta::List(list) = &attr.meta
            && tokens_name_entry(&list.tokens.to_string())
        {
            self.site();
        }
        syn::visit::visit_attribute(self, attr);
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        self.context.push(function.sig.ident.to_string());
        syn::visit::visit_item_fn(self, function);
        self.context.pop();
    }

    fn visit_item_impl(&mut self, block: &'ast syn::ItemImpl) {
        self.impl_self.push(last_segment_type(&block.self_ty));
        syn::visit::visit_item_impl(self, block);
        self.impl_self.pop();
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        if is_cfg_test(&function.attrs) {
            return;
        }
        self.context.push(function.sig.ident.to_string());
        syn::visit::visit_impl_item_fn(self, function);
        self.context.pop();
    }

    fn visit_trait_item_fn(&mut self, function: &'ast syn::TraitItemFn) {
        self.context.push(function.sig.ident.to_string());
        syn::visit::visit_trait_item_fn(self, function);
        self.context.pop();
    }

    fn visit_stmt(&mut self, stmt: &'ast syn::Stmt) {
        if let syn::Stmt::Local(local) = stmt
            && is_cfg_test(&local.attrs)
        {
            return;
        }
        syn::visit::visit_stmt(self, stmt);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.check_path(&Self::path_segments(path));
        syn::visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        use syn::parse::Parser as _;
        let args = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated
            .parse2(mac.tokens.clone());
        match args {
            Ok(args) => {
                for arg in &args {
                    self.visit_expr(arg);
                }
            }
            Err(_) => {
                let tokens = mac.tokens.to_string();
                if tokens_name_entry(&tokens)
                    || self
                        .bound
                        .iter()
                        .any(|name| tokens.split(' ').any(|t| t == name))
                {
                    self.site();
                }
            }
        }
        syn::visit::visit_macro(self, mac);
    }
}

/// Every entry point in the crate's non-test code: the files reached from
/// `lib.rs` and `main.rs` by `mod` declarations outside test code.
fn scan_crate(src: &Path) -> BTreeSet<Site> {
    let mut sites = BTreeSet::new();
    let mut pending: Vec<(PathBuf, PathBuf)> = vec![
        (src.join("lib.rs"), src.to_path_buf()),
        (src.join("main.rs"), src.to_path_buf()),
    ];
    let mut seen = BTreeSet::new();
    while let Some((file, dir)) = pending.pop() {
        if !seen.insert(file.clone()) {
            continue;
        }
        let source = host_fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("reading {}: {e}", file.display()));
        let rel = file
            .strip_prefix(src)
            .expect("under src")
            .to_string_lossy()
            .replace('\\', "/");
        let (found, modules) =
            scan_source(&rel, &source).unwrap_or_else(|e| panic!("parsing {rel}: {e}"));
        sites.extend(found);
        // A module's children sit in the directory named after it, beside
        // it, except for a crate root's and a `mod.rs`'s, which sit beside
        // the file.
        let stem = file.file_stem().expect("a file").to_string_lossy();
        let child_dir = if matches!(stem.as_ref(), "lib" | "main" | "mod") {
            dir.clone()
        } else {
            dir.join(stem.as_ref())
        };
        for module in modules {
            let flat = child_dir.join(format!("{module}.rs"));
            let nested = child_dir.join(&module).join("mod.rs");
            let found = if host_fs::metadata(&flat).is_ok() {
                flat
            } else if host_fs::metadata(&nested).is_ok() {
                nested
            } else {
                panic!("module {module} of {rel} has no file");
            };
            let parent = found.parent().expect("a directory").to_path_buf();
            pending.push((found, parent));
        }
    }
    sites
}

/// The sites [`EXEMPT`] does not allow, and the entries no site uses.
fn unexempt(sites: &BTreeSet<Site>) -> (Vec<&Site>, Vec<(&str, &str)>) {
    let allows = |(file, item, _): &(&str, &str, &str), site: &Site| {
        site.file == *file && (*item == "*" || site.item == *item)
    };
    let stray = sites
        .iter()
        .filter(|site| !EXEMPT.iter().any(|entry| allows(entry, site)))
        .collect();
    let stale = EXEMPT
        .iter()
        .filter(|entry| !sites.iter().any(|site| allows(entry, site)))
        .map(|(file, item, _)| (*file, *item))
        .collect();
    (stray, stale)
}

/// The entry points of one planted source, by function.
fn planted(source: &str) -> BTreeSet<String> {
    let (sites, _) = scan_source("planted.rs", source).expect("parses");
    sites.into_iter().map(|site| site.item).collect()
}

/// Each way a handler could start a parse of its own is reported, and the
/// names that start none are not.
#[test]
fn the_scanner_reports_every_planted_entry_point() {
    let cases: [(&str, &[&str]); 23] = [
        (
            "use crate::diagnostics::parse_diagnostics as fresh;\n\
             fn f(t: &str) { fresh(t, &s, k, l); }",
            &["<module>", "f"],
        ),
        (
            "use borzoi_cst::parser::{self, FileKind};\nfn f(t: &str) { parser::parse(t); }",
            &["<module>", "f"],
        ),
        (
            "use borzoi_cst as cst;\nfn f(t: &str) { cst::parser::parse(t); }",
            &["<module>", "f"],
        ),
        ("use borzoi_cst::{self as cst};", &["<module>"]),
        (
            "mod a { use crate::cst_panic_safe::parse_with_symbols; }\n\
             fn g(t: &str) { parse_with_symbols(t, &s, l); }",
            &["<module>", "g"],
        ),
        (
            "fn f(t: &str) { crate::diagnostics::grouped_diagnostics(t, &s, k, l); }",
            &["f"],
        ),
        ("type Sp = crate::parses::SourceParse;", &["<module>"]),
        (
            "extern crate borzoi_cst as c;\nfn f(t: &str) { c::parser::parse(t); }",
            &["<module>", "f"],
        ),
        ("#[path = \"elsewhere.rs\"]\nmod x;", &["<module>"]),
        (
            "fn f(t: Arc<str>) { <SourceParse>::new(t, k, &s, l); }",
            &["f"],
        ),
        (
            "#[tracing::instrument(fields(x = ?borzoi_cst::parser::parse(t)))]\nfn f(t: &str) {}",
            &["f"],
        ),
        (
            "pub fn handle(text: &str) { let _ = borzoi_cst::parser::parse(text); }",
            &["handle"],
        ),
        ("use borzoi_cst::parser::parse_with_options;", &["<module>"]),
        (
            "use borzoi_cst::parser as p;\nfn f(t: &str) { p::parse(t); }",
            &["<module>", "f"],
        ),
        (
            "use borzoi_cst::parser::*;\nfn f(t: &str) { parse(t); }",
            &["<module>"],
        ),
        ("use borzoi_cst::*;", &["<module>"]),
        (
            "fn f(t: &str) { println!(\"{:?}\", borzoi_cst::parser::parse(t).root); }",
            &["f"],
        ),
        (
            "fn f(t: &str) { tracing::info!(n = %t, \"{:?}\", borzoi_cst::parser::parse(t)); }",
            &["f"],
        ),
        (
            "use crate::cst_panic_safe::parse_with_symbols;\nfn f(t: &str) { parse_with_symbols(t, &s, l); }",
            &["<module>", "f"],
        ),
        (
            "struct H;\nimpl H { fn go(&self) { crate::parses::SourceParse::new(t, k, &s, l); } }",
            &["H::go"],
        ),
        (
            "use borzoi_cst::parser::{FileKind, Parse, ParseOptions};\n\
             use borzoi_cst::syntax::{AstNode, ImplFile};\n\
             use crate::parses::SourceParse;\n\
             fn f(k: FileKind, s: &SourceParse) -> Option<Parse> {\n\
                 borzoi_cst::parser::ident_leads_uppercase(\"A\");\n\
                 let _ = borzoi_cst::parser::SUCCESSIVE_ARGS_MESSAGE;\n\
                 let _ = borzoi_cst::parser::MAX_TREE_HEIGHT;\n\
                 None\n\
             }",
            &[],
        ),
        ("use borzoi_cst::parser::FileKind as Kind;", &["<module>"]),
        (
            "fn f(t: &str) { let n: u8 = t.parse().unwrap(); }\n\
             #[cfg(test)]\nmod tests { fn g() { borzoi_cst::parser::parse(\"\"); } }",
            &[],
        ),
    ];
    let mut failures = Vec::new();
    for (source, want) in cases {
        let want: BTreeSet<String> = want.iter().map(|s| s.to_string()).collect();
        let got = planted(source);
        if got != want {
            failures.push(format!("{source:?}: reported {got:?}, want {want:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A `mod name;` inside an inline module is found under that module's path,
/// and one under `#[cfg(test)]` is not followed.
#[test]
fn the_scanner_follows_file_modules_under_inline_ones() {
    let (_, modules) = scan_source(
        "x.rs",
        "mod a { mod b; mod c { mod d; } }\nmod e;\n#[cfg(test)]\nmod t;",
    )
    .expect("parses");
    assert_eq!(modules, ["a/b", "a/c/d", "e"]);
}

/// The crate's own non-test code starts a parse exactly where [`EXEMPT`]
/// says, and every exemption is used.
#[test]
fn every_parse_outside_the_memo_is_exempt() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sites = scan_crate(&src);
    let (stray, stale) = unexempt(&sites);
    let by_file: BTreeMap<&str, Vec<&str>> = sites.iter().fold(BTreeMap::new(), |mut acc, site| {
        acc.entry(site.file.as_str())
            .or_default()
            .push(site.item.as_str());
        acc
    });
    assert!(
        stray.is_empty() && stale.is_empty(),
        "parses outside the memo with no exemption: {stray:?}\n\
         exemptions no site uses: {stale:?}\nevery site: {by_file:?}"
    );
}
