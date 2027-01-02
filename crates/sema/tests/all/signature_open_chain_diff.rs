//! Which modules an `open` means, where the project has signature files and several of
//! its modules share a name (#2467).
//!
//! `open M` opens every module that `M` can be: one at the root, one in an open
//! namespace, and one inside a module that opened itself. F# goes by all of them. An
//! `open` that we read as one module with a signature hides only what that signature
//! spells, so it must not be another one too.
//!
//! [`Library::random`] makes small libraries of two to four files, and one of the files may
//! be in a referenced DLL. Their modules have names from [`MODULES`] and hold values and
//! active patterns with names from [`VALUES`] and [`CASES`]. They stand at the root, in a
//! namespace, in another module, or in one that opens itself. A program then has all
//! those names itself and `open`s up to three paths, and uses every name after each.
//!
//! We answer some of them wrongly even where such an `open` hides every earlier name,
//! so each answer is compared with that too: to answer more may not add a wrong one.
//! For that, every signature gets a declaration that makes it hide everything
//! ([`hiding_all`]). Where we misread an `open` there already, a later one may have
//! hidden that, so a wrong answer that was there after an earlier `open` isn't new, nor is
//! one that is there without an earlier `open`, where F# says the same without it.
//!
//! `BORZOI_OPEN_CHAIN_SEED` and `BORZOI_OPEN_CHAIN_LIBRARIES` say which libraries, and how
//! many, to search others than the suite does.

use std::fmt::Write as _;
use std::ops::Range;
use std::path::PathBuf;

use crate::common::use_grade::{
    FcsVerdict, FileBuilder, OurVerdict, Site, grade_project_with_refs,
};
use crate::common::{ensure_fsharp_core_dll, ensure_open_chain_fixture_built};
use crate::infer_local_let_diff::Rng;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, NestedModuleDecl, SigFile, SyntaxNode, TextRange};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, SourceFile, SyntaxRecovery, qualified_names,
    resolve_project_files,
};

/// The names, each of whose parts is followed by the library's number.
const NAMESPACES: &[&[&str]] = &[&["Near"], &["Far"], &["Near", "M"], &["Far", "P"]];
/// Half of the libraries have names from only the first four.
const MODULES: &[&str] = &["M", "P", "Q", "R", "S", "T", "U", "V", "W", "X"];
const VALUES: &[&str] = &["a", "b", "c"];
const CASES: &[&str] = &["A", "B", "C"];

/// `signature` with an addition that makes it hide every earlier name where any is
/// hidden, as we don't read such a name. It brings in nothing. `file` is the file's
/// number.
fn hiding_all(signature: &str, file: usize) -> String {
    format!("{signature}module Odd{file} =\n    val odd: ``a|b``: int -> int\n")
}

/// Where a library's names come from.
#[derive(Clone, Copy, Debug)]
struct Names {
    number: usize,
    modules: &'static [&'static str],
}

impl Names {
    fn module(&self, random: &mut Rng) -> String {
        let name = self.modules[random.below(self.modules.len())];
        format!("{name}{}", self.number)
    }
}

/// What a module's text is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    Signature,
    Source,
}

#[derive(Debug)]
struct Module {
    name: String,
    opens_itself: bool,
    private: bool,
    needs_path: bool,
    /// Its signature doesn't have it.
    hidden: bool,
    values: Vec<String>,
    cases: Vec<String>,
    inner: Vec<Module>,
    /// Whether the modules inside come before the rest.
    inner_first: bool,
}

impl Module {
    fn random(random: &mut Rng, names: Names, depth: usize) -> Module {
        let number = names.number;
        let mut some = |of: &[&str]| -> Vec<String> {
            let of = of.iter().filter(|_| random.chance(33));
            of.map(|name| format!("{name}{number}")).collect()
        };
        let (values, cases) = (some(VALUES), some(CASES));
        let inner = match depth {
            0 => 0,
            _ => random.below(3),
        };
        Module {
            name: names.module(random),
            opens_itself: random.chance(50),
            private: random.chance(5),
            needs_path: random.chance(5),
            hidden: random.chance(5),
            values,
            cases,
            inner: Module::several(random, names, depth.saturating_sub(1), inner),
            inner_first: random.chance(50),
        }
    }

    /// Modules to stand side by side, each with a name of its own.
    fn several(random: &mut Rng, names: Names, depth: usize, count: usize) -> Vec<Module> {
        let mut modules: Vec<Module> = Vec::new();
        for _ in 0..count {
            let module = Module::random(random, names, depth);
            if modules.iter().all(|other| other.name != module.name) {
                modules.push(module);
            }
        }
        modules
    }

    fn write(&self, indent: &str, text: Text, out: &mut String) {
        if self.opens_itself {
            writeln!(out, "{indent}[<AutoOpen>]").unwrap();
        }
        if self.needs_path {
            writeln!(out, "{indent}[<RequireQualifiedAccess>]").unwrap();
        }
        let private = if self.private { "private " } else { "" };
        writeln!(out, "{indent}module {private}{} =", self.name).unwrap();
        self.write_body(&format!("{indent}    "), text, out);
    }

    fn write_body(&self, indent: &str, text: Text, out: &mut String) {
        let mut lines = String::new();
        let mut inner = String::new();
        for module in &self.inner {
            if !(module.hidden && text == Text::Signature) {
                module.write(indent, text, &mut inner);
            }
        }
        for name in &self.values {
            match text {
                Text::Signature => writeln!(lines, "{indent}val {name}: int"),
                Text::Source => writeln!(lines, "{indent}let {name} = 1"),
            }
            .unwrap();
        }
        for name in &self.cases {
            match text {
                Text::Signature => writeln!(lines, "{indent}val (|{name}|_|): int -> unit option"),
                Text::Source => writeln!(
                    lines,
                    "{indent}let (|{name}|_|) (x: int) = if x > 1 then Some () else None"
                ),
            }
            .unwrap();
        }
        if lines.is_empty() && inner.is_empty() {
            let other = match text {
                Text::Signature => "val other: int",
                Text::Source => "let other = 1",
            };
            writeln!(lines, "{indent}{other}").unwrap();
        }
        match self.inner_first {
            true => out.extend([inner, lines]),
            false => out.extend([lines, inner]),
        }
    }

    /// The paths of this module and all inside it, in `container`.
    fn paths(&self, container: &[String], out: &mut Vec<Vec<String>>) {
        let path = [container, std::slice::from_ref(&self.name)].concat();
        for module in &self.inner {
            module.paths(&path, out);
        }
        out.push(path);
    }
}

/// A file with one module by itself, or a namespace's modules.
#[derive(Debug)]
struct LibraryFile {
    namespace: Vec<String>,
    modules: Vec<Module>,
    place: Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    WithSignature,
    WithoutSignature,
    Referenced,
}

impl LibraryFile {
    fn random(random: &mut Rng, names: Names, place: Place) -> LibraryFile {
        let number = names.number;
        let namespace = match random.chance(60) {
            true => NAMESPACES[random.below(NAMESPACES.len())],
            false => &[],
        };
        let modules = match namespace {
            [] => 1,
            _ => 1 + random.below(2),
        };
        let mut modules = Module::several(random, names, 2, modules);
        // Of a DLL's module at the root that opens itself, we don't know that the ones
        // in it are in scope by their names, with or without a signature.
        if place == Place::Referenced && namespace.is_empty() {
            modules.iter_mut().for_each(|m| m.opens_itself = false);
        }
        LibraryFile {
            namespace: namespace
                .iter()
                .map(|part| format!("{part}{number}"))
                .collect(),
            modules,
            place,
        }
    }

    fn paths(&self) -> Vec<Vec<String>> {
        let mut paths = Vec::new();
        for module in &self.modules {
            module.paths(&self.namespace, &mut paths);
        }
        paths
    }

    /// Whether F# takes both files together: in one project, a path can't be two
    /// modules, or a module and a namespace.
    fn goes_with(&self, other: &LibraryFile) -> bool {
        if (self.place == Place::Referenced) != (other.place == Place::Referenced) {
            return true;
        }
        let clash = |one: &LibraryFile, two: &LibraryFile| {
            let (paths, others) = (one.paths(), two.paths());
            paths.iter().any(|path| {
                others.contains(path)
                    || one.namespace.starts_with(path)
                    || two.namespace.starts_with(path)
            })
        };
        !clash(self, other) && !clash(other, self)
    }

    fn text(&self, text: Text) -> String {
        let mut out = String::new();
        match (self.namespace.as_slice(), self.modules.as_slice()) {
            ([], [module]) if self.place != Place::Referenced => {
                writeln!(out, "module {}", module.name).unwrap();
                module.write_body("", text, &mut out);
            }
            (namespace, modules) => {
                let namespace = match namespace {
                    [] => "global".to_string(),
                    path => path.join("."),
                };
                writeln!(out, "namespace {namespace}").unwrap();
                for module in modules {
                    module.write("", text, &mut out);
                }
            }
        }
        out
    }
}

#[derive(Debug)]
struct Library {
    names: Names,
    files: Vec<LibraryFile>,
}

impl Library {
    fn random(random: &mut Rng, number: usize) -> Library {
        let modules = match random.chance(50) {
            true => &MODULES[..4],
            false => MODULES,
        };
        let names = Names { number, modules };
        let mut files: Vec<LibraryFile> = Vec::new();
        if random.chance(30) {
            files.push(LibraryFile::random(random, names, Place::Referenced));
        }
        let count = files.len() + 2 + random.below(2);
        while files.len() < count {
            let place = match random.chance(80) {
                true => Place::WithSignature,
                false => Place::WithoutSignature,
            };
            let file = LibraryFile::random(random, names, place);
            if files.iter().all(|other| file.goes_with(other)) {
                files.push(file);
            }
        }
        Library { names, files }
    }

    /// Every file of the project, with its name.
    fn write(&self, out: &mut Vec<(String, String)>) {
        for (i, file) in self.files.iter().enumerate() {
            let name = format!("Lib{}x{i}", self.names.number);
            match file.place {
                Place::Referenced => continue,
                Place::WithSignature => {
                    out.push((format!("{name}.fsi"), file.text(Text::Signature)));
                }
                Place::WithoutSignature => {}
            }
            out.push((format!("{name}.fs"), file.text(Text::Source)));
        }
    }

    /// A path that an `open` may have: the end of a module's, or a namespace.
    fn path(&self, random: &mut Rng) -> String {
        let file = &self.files[random.below(self.files.len())];
        let whole = match file.namespace.is_empty() || random.chance(70) {
            true => {
                let mut paths = file.paths();
                paths.swap_remove(random.below(paths.len()))
            }
            false => file.namespace.clone(),
        };
        if random.chance(5) {
            return format!("global.{}", whole.join("."));
        }
        whole[random.below(whole.len())..].join(".")
    }

    /// A module of the program that opens some of the library, and uses every name
    /// after each `open`, in the order of [`names`]. Returns the module's signature.
    fn use_it(
        &self,
        random: &mut Rng,
        use_: usize,
        file: &mut FileBuilder,
        sites: &mut Vec<UseSite>,
    ) -> String {
        let number = self.names.number;
        let mut library = Vec::new();
        self.write(&mut library);
        let referenced = self.files.iter().filter(|f| f.place == Place::Referenced);
        library.extend(referenced.map(|f| ("the DLL".to_string(), f.text(Text::Source))));
        let library: String = library
            .iter()
            .filter(|(name, _)| !name.ends_with(".fs"))
            .map(|(name, text)| format!("-- {name}\n{text}"))
            .collect();

        let mut lines = vec![format!("module Use{number}x{use_} =")];
        for name in VALUES {
            lines.push(format!("    let {name}{number} = 0"));
        }
        let cases: Vec<String> = CASES.iter().map(|c| format!("{c}{number}")).collect();
        lines.push(format!("    type Before = {}", cases.join(" | ")));
        lines.iter().for_each(|line| file.line(line));
        let mut signature = format!("{}\n    val of_a{number}x0: int\n", lines[0]);
        let mut declared = false;
        let mut opens: Vec<Range<usize>> = Vec::new();
        for step in 0..1 + random.below(3) {
            let mut added = Vec::new();
            if random.chance(10) {
                let mut own = String::new();
                let module = Module::random(random, self.names, 2);
                if !std::mem::replace(&mut declared, true) {
                    module.write("    ", Text::Source, &mut own);
                    module.write("    ", Text::Signature, &mut signature);
                }
                added.extend(own.lines().map(str::to_string));
            }
            let path = self.path(random);
            if random.chance(10) {
                let alias = self.names.module(random);
                added.push(format!("    module {alias} = {path}"));
                added.push(format!("    open {alias}"));
            } else {
                added.push(format!("    open {path}"));
            }
            added.iter().for_each(|line| file.line(line));
            let end = file.text.trim_end().len();
            opens.push(end - added.last().unwrap().trim_start().len()..end);
            lines.extend(added);
            let program = lines.join("\n");
            for name in names(number) {
                let line = match name.starts_with(|c: char| c.is_uppercase()) {
                    true => {
                        format!("    let of{name}x{step} v = match v with {name} -> 1 | _ -> 0")
                    }
                    false => format!("    let of_{name}x{step} = {name}"),
                };
                let label = format!("{name} in\n{library}-- the program\n{program}");
                let site = file.site_in_next(&line, &name, label);
                file.line(&line);
                sites.push(UseSite {
                    site,
                    opens: opens.clone(),
                    earlier: (step > 0).then(|| sites.len() - VALUES.len() - CASES.len()),
                });
            }
        }
        signature
    }
}

fn names(number: usize) -> impl Iterator<Item = String> {
    let names = VALUES.iter().chain(CASES);
    names.map(move |name| format!("{name}{number}"))
}

/// A use of a name after one of a program's `open`s.
struct UseSite {
    site: Site,
    /// The use of the same name after the `open` before that.
    earlier: Option<usize>,
    /// The program's `open`s before that, each by its place in the file.
    opens: Vec<Range<usize>>,
}

/// What we say that a name is: a declaration in the project, by file and place, or
/// something in a DLL.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Project(usize, TextRange),
    Referenced(Resolution),
}

/// Our answer at each of `sites`.
fn answers(files: &[(String, String)], sites: &[Site], env: &AssemblyEnv) -> Vec<Option<Answer>> {
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = files
        .iter()
        .map(|(name, text)| {
            if name.ends_with(".fsi") {
                let parsed = parse_sig(text);
                let recovery = SyntaxRecovery::of(&parsed);
                let file = SigFile::cast(parsed.root).expect("a signature");
                (SourceFile::Sig(file), recovery)
            } else {
                let parsed = parse(text);
                let recovery = SyntaxRecovery::of(&parsed);
                let file = ImplFile::cast(parsed.root).expect("a source file");
                (SourceFile::Impl(file), recovery)
            }
        })
        .collect();
    let sources: Vec<SourceFile> = parsed.iter().map(|(file, _)| file.clone()).collect();
    let paths: Vec<PathBuf> = files.iter().map(|(name, _)| PathBuf::from(name)).collect();
    let project: Vec<ProjectFile> = parsed
        .into_iter()
        .zip(qualified_names(&sources, &paths))
        .map(|((file, recovery), name)| ProjectFile::new(file, name, recovery))
        .collect();
    let resolved = resolve_project_files(&project, env);
    let answer = |site: &Site| {
        let file = resolved.file(site.file);
        match file.resolution_at(site.range)? {
            Resolution::Deferred(_) | Resolution::Unresolved => None,
            res @ Resolution::Local(_) => {
                let def = file.resolved_def(res).expect("a local's definition");
                Some(Answer::Project(site.file, def.range))
            }
            res @ (Resolution::Item(_) | Resolution::EarlierFileType { .. }) => {
                let (declared, def) = resolved.item_def(res).expect("an item's definition");
                Some(Answer::Project(declared, def.range))
            }
            res => Some(Answer::Referenced(res)),
        }
    };
    sites.iter().map(answer).collect()
}

/// The nested modules around `range` in a file with this syntax, the outermost first.
fn modules_around(root: &SyntaxNode, range: TextRange) -> Vec<NestedModuleDecl> {
    let token = root.token_at_offset(range.start()).right_biased();
    let around = token.into_iter().flat_map(|token| token.parent_ancestors());
    let mut modules: Vec<_> = around.filter_map(NestedModuleDecl::cast).collect();
    modules.reverse();
    modules
}

/// Whether `theirs` is in a module inside the one that `ours` is directly in, both in
/// the signature with this text. Where such a module opens itself, what it has comes last,
/// and we don't see that (`signature_module_open_grid` has these as known to be wrong).
/// Another module that the same `open` brings in may hide it, or not.
fn is_further_in(signature: &str, ours: TextRange, theirs: TextRange) -> bool {
    let root = parse_sig(signature).root;
    let (ours, theirs) = (modules_around(&root, ours), modules_around(&root, theirs));
    theirs.len() > ours.len() && theirs.starts_with(&ours)
}

const LIBRARIES: usize = 60;

#[test]
fn an_open_of_one_signature_adds_no_wrong_answer() {
    let env_number = |name: &str, or: usize| {
        std::env::var(name).map_or(or, |number| number.parse().expect("a number"))
    };
    let mut random = Rng(env_number("BORZOI_OPEN_CHAIN_SEED", 2467) as u64);
    let libraries: Vec<Library> = (0..env_number("BORZOI_OPEN_CHAIN_LIBRARIES", LIBRARIES))
        .map(|number| Library::random(&mut random, number))
        .collect();
    let mut referenced = String::new();
    let mut files: Vec<(String, String)> = Vec::new();
    for library in &libraries {
        library.write(&mut files);
        for file in library
            .files
            .iter()
            .filter(|f| f.place == Place::Referenced)
        {
            referenced.push_str(&file.text(Text::Source));
        }
    }
    let mut uses = Vec::new();
    // Some programs are in a namespace of the library, half of them with a signature.
    for library in &libraries {
        let Some(file) = library.files.iter().find(|f| !f.namespace.is_empty()) else {
            continue;
        };
        let number = library.names.number;
        let has_signature = random.chance(50);
        let mut program = FileBuilder::new(files.len() + usize::from(has_signature));
        let mut signature = format!("namespace {}\n", file.namespace.join("."));
        program.text.push_str(&signature);
        for use_ in 0..2 {
            signature.push_str(&library.use_it(&mut random, use_, &mut program, &mut uses));
        }
        if has_signature {
            files.push((format!("In{number}.fsi"), signature));
        }
        files.push((format!("In{number}.fs"), program.text));
    }
    let mut program = FileBuilder::new(files.len());
    program.line("module App");
    for library in &libraries {
        for use_ in 2..10 {
            library.use_it(&mut random, use_, &mut program, &mut uses);
        }
    }
    files.push(("App.fs".to_string(), program.text));

    let sites: Vec<Site> = uses.iter().map(|use_| use_.site.clone()).collect();

    let dll = ensure_open_chain_fixture_built(&referenced);
    let env = env_of(&[ensure_fsharp_core_dll().as_path(), dll]);
    let hiding: Vec<(String, String)> = files
        .iter()
        .enumerate()
        .map(|(i, (name, text))| match name.ends_with(".fsi") {
            true => (name.clone(), hiding_all(text, i)),
            false => (name.clone(), text.clone()),
        })
        .collect();
    let before = answers(&hiding, &sites, &env);
    let borrowed: Vec<(&str, String)> =
        files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
    let graded = grade_project_with_refs(
        "signature_open_chains",
        &borrowed,
        &sites,
        &[],
        &env,
        &[dll],
    );

    let is_right = |at: usize, answer: Answer| {
        let site = &graded.sites[at];
        match answer {
            Answer::Project(file, range) => {
                !matches!(site.fcs, FcsVerdict::Inaccessible) && site.record == Some((file, range))
            }
            Answer::Referenced(res) => site.record_use.as_ref().is_some_and(|theirs| {
                let (proj, paths) = (&graded.proj, &graded.paths);
                agrees(&env, proj, paths, sites[at].file, res, theirs)
            }),
        }
    };
    let (mut right, mut more, mut wrong_before) = (0, 0, 0);
    let mut wrong = Vec::new();
    // The last answer that was wrong with every earlier name hidden, for each use.
    let mut misread: Vec<Option<Answer>> = Vec::new();
    for (at, site) in graded.sites.iter().enumerate() {
        let earlier = uses[at].earlier.and_then(|earlier| misread[earlier]);
        misread.push(before[at].filter(|&b| !is_right(at, b)).or(earlier));
        let ours = match site.ours {
            OurVerdict::Declined => continue,
            OurVerdict::Committed(file, range) => Answer::Project(file, range),
            OurVerdict::Assembly(res) => Answer::Referenced(res),
        };
        if is_right(at, ours) {
            right += 1;
            more += usize::from(before[at].is_none());
        } else if misread[at] == Some(ours)
            || matches!((ours, site.record), (Answer::Project(ours, at), Some((theirs, there)))
                if ours == theirs && files[ours].0.ends_with(".fsi")
                    && is_further_in(&files[ours].1, at, there))
        {
            wrong_before += 1;
        } else {
            wrong.push((at, ours));
        }
    }
    // An earlier `open` may have hidden that the last one was misread already. Then the
    // answer is the same, and so wrong, where that earlier one is missing and the last one
    // hides everything. A next `open` may leave it as it is.
    let mut old: Vec<Option<Answer>> = vec![None; uses.len()];
    for missing in [&[1][..], &[2], &[1, 2]] {
        if wrong.is_empty() {
            break;
        }
        let without = |files: &[(String, String)]| {
            let mut files = files.to_vec();
            for (at, _) in &wrong {
                for (i, open) in uses[*at].opens.iter().rev().enumerate() {
                    if missing.contains(&i) {
                        let blank = " ".repeat(open.len());
                        files[sites[*at].file].1.replace_range(open.clone(), &blank);
                    }
                }
            }
            files
        };
        let ours = answers(&without(&hiding), &sites, &env);
        let files = without(&files);
        let files: Vec<(&str, String)> =
            files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
        let theirs = grade_project_with_refs(
            "signature_open_chains_without_one",
            &files,
            &sites,
            &[],
            &env,
            &[dll],
        );
        wrong.retain(|&(at, answer)| {
            let (now, then) = (&theirs.sites[at], &graded.sites[at]);
            let is_old = ours[at] == Some(answer)
                && render_fcs(now.record_use.as_ref()) == render_fcs(then.record_use.as_ref());
            if is_old {
                old[at] = Some(answer);
            }
            !is_old
        });
    }
    wrong_before += old.iter().flatten().count();
    wrong.retain(|&(at, answer)| {
        let is_old = uses[at].earlier.is_some_and(|e| old[e] == Some(answer));
        if is_old {
            old[at] = Some(answer);
            wrong_before += 1;
        }
        !is_old
    });
    let wrong: Vec<String> = wrong
        .into_iter()
        .map(|(at, ours)| {
            let site = &graded.sites[at];
            let ours = match ours {
                Answer::Project(file, range) => format!("{} {range:?}", files[file].0),
                Answer::Referenced(res) => format!("{res:?}"),
            };
            format!(
                "F# says {} (errors {:?}), ours {ours}: {}",
                render_fcs(site.record_use.as_ref()),
                site.errors,
                site.label
            )
        })
        .collect();
    eprintln!(
        "{} uses: {right} right answers, {more} of them only as an `open` hides less; \
         {wrong_before} wrong ones in any case, {} new",
        sites.len(),
        wrong.len()
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(more > 100, "only {more} more answers");
}

/// Another module with the name of the one that we read, wherever it stands, and whatever
/// it has: an `open` of a module with a signature hides every earlier name then. `@`
/// stands for the case's number.
#[test]
fn an_open_hides_every_name_if_another_module_has_its_name() {
    let inner = "module Lib@\n[<AutoOpen>]\nmodule Inner =\n    module M@ =\n        ";
    let signature = |start: &str| format!("{start}val size: int\n");
    let source = |start: &str| format!("{start}let size = 1\n");
    // The project's other file, and how the program opens the module.
    type Files = Vec<(&'static str, String)>;
    let cases: [(&str, Files, &str); 11] = [
        ("no other", vec![], "open Near@.M@"),
        (
            "no other, after an abbreviation",
            vec![],
            "module P = Near@.M@\n    open Near@.M@",
        ),
        (
            "in a signature",
            vec![("Lib@.fsi", signature(inner)), ("Lib@.fs", source(inner))],
            "open Lib@\n    open Near@.M@",
        ),
        (
            "without a signature",
            vec![("Lib@.fs", source(inner))],
            "open Lib@\n    open Near@.M@",
        ),
        (
            "a whole file",
            vec![("Far@.fs", source("module Far@.M@\n"))],
            "open Near@.M@",
        ),
        (
            "a whole file with a signature",
            vec![
                ("Far@.fsi", signature("module Far@.M@\n")),
                ("Far@.fs", source("module Far@.M@\n")),
            ],
            "open Near@.M@",
        ),
        (
            "a file's own name",
            vec![("M@.fs", source(""))],
            "open Near@.M@",
        ),
        (
            "a file's own name, with a signature",
            vec![("M@.fsi", signature("")), ("M@.fs", source(""))],
            "open Near@.M@",
        ),
        (
            "in the program",
            vec![],
            "[<AutoOpen>]\n    module Inner =\n        module M@ =\n            let size = 1\n    open Near@.M@",
        ),
        (
            "by an abbreviation",
            vec![],
            "module P = Near@.M@\n    open P",
        ),
        (
            "by an abbreviation with the module's own name",
            vec![],
            "module M@ = Near@.M@\n    open M@",
        ),
    ];
    // What the module has: something that the walk doesn't list, and only what it does.
    let contents = [
        (
            "val (|Known|_|): int -> unit option",
            "let (|Known|_|) x = if x > 1 then Some () else None",
        ),
        ("val known: int", "let known = 1"),
    ];
    let mut files: Vec<(String, String)> = Vec::new();
    let mut programs: Vec<(String, String)> = Vec::new();
    for (label, others, opens) in &cases {
        for (signature, source) in contents {
            let number = programs.len().to_string();
            let named = |text: &str| text.replace('@', &number);
            let mut add = |path: &str, text: &str| files.push((named(path), named(text)));
            add("Near@.fsi", &format!("module Near@.M@\n{signature}\n"));
            add("Near@.fs", &format!("module Near@.M@\n{source}\n"));
            others.iter().for_each(|(path, text)| add(path, text));
            let program = format!("module Use@ =\n    let other = 0\n    {opens}");
            programs.push((format!("{label}: {signature}"), named(&program)));
        }
    }
    let mut program = FileBuilder::new(files.len());
    let mut sites = Vec::new();
    program.line("module App");
    for (label, text) in programs {
        text.lines().for_each(|line| program.line(line));
        program.probe("    let used = other", "other", label, &mut sites);
    }
    files.push(("App.fs".to_string(), program.text));
    let files: Vec<(&str, String)> = files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
    let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let graded = grade_project_with_refs("signature_same_name", &files, &sites, &[], &env, &[]);
    for site in &graded.sites {
        let FcsVerdict::Resolved(file, range) = site.fcs else {
            panic!("{}: F# says {:?}", site.label, site.fcs);
        };
        let ours = match site.label.starts_with("no other") {
            true => OurVerdict::Committed(file, range),
            false => OurVerdict::Declined,
        };
        assert_eq!(site.ours, ours, "{}", site.label);
    }
}

/// Inside a file, its source counts and not its signature, so an `open` of one of its own
/// modules hides nothing that only the signature spells.
#[test]
fn an_open_of_a_files_own_module_does_not_go_by_its_signature() {
    let signature =
        "module App\nval other: int\nmodule Inner =\n    val size: int\nval used: int\n";
    let mut program = FileBuilder::new(1);
    let mut sites = Vec::new();
    for line in [
        "module App",
        "let other = 0",
        "module Inner =",
        "    let size = 1",
        "open Inner",
    ] {
        program.line(line);
    }
    program.probe("let used = other", "other", "other".to_string(), &mut sites);
    let files = [("App.fsi", signature.to_string()), ("App.fs", program.text)];
    let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let graded = grade_project_with_refs("signature_own_module", &files, &sites, &[], &env, &[]);
    let FcsVerdict::Resolved(file, range) = graded.sites[0].fcs else {
        panic!("F# says {:?}", graded.sites[0].fcs);
    };
    assert_eq!(graded.sites[0].ours, OurVerdict::Committed(file, range));
}

/// A module that has only another one, which opens itself. We don't list what that one
/// has, and nothing says so, whether or not another module has the outer one's name.
#[test]
fn an_open_hides_what_a_module_inside_spells() {
    let text = |line: &str| {
        format!("module Near.T\nmodule M =\n    [<AutoOpen>]\n    module Inner =\n        {line}\n")
    };
    for other in [None, Some(("Far.fs", "module Far.M\nlet size = 1\n"))] {
        let mut files = vec![
            ("T.fsi", text("val other: int")),
            ("T.fs", text("let other = 1")),
        ];
        files.extend(other.map(|(path, text)| (path, text.to_string())));
        let mut program = FileBuilder::new(files.len());
        let mut sites = Vec::new();
        for line in ["module App", "let other = 0", "open Near.T.M"] {
            program.line(line);
        }
        let label = format!("{other:?}");
        program.probe("let used = other", "other", label, &mut sites);
        files.push(("App.fs", program.text));
        let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
        let graded =
            grade_project_with_refs("signature_inner_module", &files, &sites, &[], &env, &[]);
        let site = &graded.sites[0];
        assert!(
            matches!(site.fcs, FcsVerdict::Resolved(0, _)),
            "{}: F# says {:?}",
            site.label,
            site.fcs
        );
        assert_eq!(site.ours, OurVerdict::Declined, "{}", site.label);
    }
}
