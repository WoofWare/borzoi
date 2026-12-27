//! A spike: F#'s name environment, replayed. See `src/tree.rs` for the trees
//! and the marks, `src/env.rs` for the log, `src/read.rs` for the readers and
//! `src/walk.rs` for the order of additions.
pub mod env;
pub mod grade;
pub mod order;
pub mod read;
pub mod tables;
pub mod tree;
pub mod walk;

use borzoi_cst::syntax::{AstNode as _, Attribute, Expr, SyntaxNode};
use borzoi_sema::{AssemblyEnv, ProjectFile, SourceFile};
use std::path::{Path, PathBuf};
use tree::{Ctx, LibInput};
use walk::Walk;

/// What the signature of an F# library says of each type and module.
fn facts(dll: &[u8]) -> borzoi_sema::hash::HashMap<(Vec<String>, usize, bool), borzoi_assembly::SpikeFact> {
    use borzoi_assembly::{EcmaView as _, ResourceKind::*};
    let mut out = borzoi_sema::hash::HashMap::default();
    let Ok(asm) = borzoi_assembly::Ecma335Assembly::parse(dll) else { return out };
    let found = asm.fsharp_resources().unwrap_or_default();
    let is = |k| matches!(k, SignatureData | SignatureCompressedData | SignatureDataFSharpCore);
    let is_b = |k| matches!(k, SignatureDataB | SignatureCompressedDataB);
    let Some(a) = found.iter().find(|r| is(r.kind)) else { return out };
    let b = found.iter().find(|r| is_b(r.kind)).map(|r| r.payload.as_slice());
    let Ok(ccu) = borzoi_assembly::unpickle_signature(&a.payload, b) else { return out };
    for f in borzoi_assembly::spike_facts(&ccu).unwrap_or_default() {
        out.entry((f.path.clone(), f.arity, f.is_module)).or_insert(f);
    }
    out
}

/// The references as the replay takes them, in F#'s order of import.
pub fn libraries(asm: &AssemblyEnv, refs: &[PathBuf], own_name: &str) -> Vec<LibInput> {
    let order = order::import_order(refs);
    let as_is = std::env::var_os("NAME_ENV_READER").is_some_and(|v| v == "as-is");
    // What the reader has an entity for.
    let mut have = borzoi_sema::hash::HashSet::default();
    for h in asm.all_handles() {
        let (Some(chain), Some(at)) = (asm.enclosing_chain_from_root(h), asm.assembly_path(h)) else { continue };
        let mut path = asm.entity(chain[0]).namespace.clone();
        path.extend(chain.iter().map(|h| asm.entity(*h).name.clone()));
        let e = asm.entity(h);
        have.insert((at, (path, e.generic_parameters.len(), e.kind == borzoi_assembly::EntityKind::Module)));
    }
    order
        .iter()
        .filter_map(|p| {
            let l = asm.spike_libs().iter().find(|l| l.path == *p)?;
            let bytes = std::fs::read(p).unwrap_or_default();
            let attributes = borzoi_assembly::Ecma335Assembly::parse(&bytes).map(|a| a.spike_assembly_attributes()).unwrap_or_default();
            // `[<assembly: InternalsVisibleTo("Name, PublicKey=...")>]`.
            let friend = attributes.iter().any(|(_, n, arg)| {
                n == "InternalsVisibleToAttribute" && arg.as_ref().is_some_and(|a| a.split(',').next().is_some_and(|a| a.trim().eq_ignore_ascii_case(own_name)))
            });
            // CompilerImports.fs:2014.
            let provider = attributes.iter().any(|(_, n, _)| n == "TypeProviderAssemblyAttribute");
            let core = if l.name.as_deref() == Some("FSharp.Core") { {
                // A pickled string follows its length.
                let mut s = vec![0u8];
                tree::core_types(|n| {
                    s.clear();
                    s.push(n.len() as u8);
                    s.extend(n.as_bytes());
                    bytes.windows(s.len()).any(|w| w == s)
                })
            } } else { Vec::new() };
            let facts = if as_is { Default::default() } else { facts(&bytes) };
            let mut missing: Vec<_> = facts.iter().filter(|(k, f)| !f.is_namespace && !have.contains(&(p.as_path(), (*k).clone()))).map(|(_, f)| f.clone()).collect();
            missing.sort_by_key(|f| f.place);
            if std::env::var_os("NAME_ENV_MISSING").is_some() && !missing.is_empty() {
                eprintln!("{} lacks {} of {}: {:?}", p.display(), missing.len(), facts.len(), missing.iter().map(|f| format!("{}`{} public {} ns {} mod {}", f.path.join("."), f.arity, f.public, f.namespaces, f.is_module)).collect::<Vec<_>>());
            }
            Some(LibInput {
                // As the reader is, it has their names and nothing more.
                extension_names: if as_is {
                    let own = asm.all_handles().filter(|h| asm.assembly_path(*h) == Some(p.as_path()));
                    own.flat_map(|h| asm.entity(h).static_extension_member_names.iter().map(|n| (n.clone(), None))).collect()
                } else {
                    facts.values().flat_map(|f| f.static_extensions.iter().cloned()).collect()
                },
                missing,
                namespaces: facts.values().filter(|f| f.is_namespace).map(|f| f.path.clone()).collect(),
                facts,
                core,
                name: l.name.clone().unwrap_or_default(),
                path: p.clone(),
                auto_opens: l.auto_opens.clone(),
                unread: l.unread,
                friend,
                provider,
            })
        })
        .collect()
}

/// The names that `[<CustomOperation("name")>]` gives, in the project and its
/// references.
pub fn custom_operations(ctx: &Ctx<'_>, files: &[&SyntaxNode], walk: &mut Walk<'_, '_, '_>) {
    for f in files {
        for a in f.descendants().filter_map(Attribute::cast) {
            let Some(li) = a.type_name() else { continue };
            let last = li.idents().last().map(|t| t.text().to_owned()).unwrap_or_default();
            if last != "CustomOperation" && last != "CustomOperationAttribute" {
                continue;
            }
            match a.arg().map(|arg| arg.syntax().text().to_string()) {
                Some(text) if text.contains('"') => {
                    walk.custom_operations.insert(ctx.syms.intern(text.split('"').nth(1).expect("quoted")));
                }
                // By a constant's name, or by the member's.
                _ => {
                    let m = a.syntax().ancestors().find_map(borzoi_cst::syntax::MemberDefn::cast);
                    if let Some(n) = m.and_then(|m| walk::member_text(&m)) {
                        walk.custom_operations.insert(ctx.syms.intern(&n));
                    }
                }
            }
        }
    }
    for h in ctx.asm.all_handles() {
        for m in &ctx.asm.entity(h).members {
            if let borzoi_assembly::Member::Method(m) = m
                && let Some(op) = &m.custom_operation
            {
                let name = match &op.name {
                    borzoi_assembly::CustomOperationName::Named(n) => n.as_str(),
                    _ => m.source_name.as_deref().unwrap_or(&m.name),
                };
                walk.custom_operations.insert(ctx.syms.intern(name));
            }
        }
    }
}

pub fn walk_file(walk: &mut Walk<'_, '_, '_>, path: &Path, of: &ProjectFile) {
    let (file, qualified) = (&of.file, of.qnof.text());
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    match file {
        SourceFile::Impl(f) => walk.file(&stem, qualified, f.modules().collect(), false),
        SourceFile::Sig(f) => walk.file(&stem, qualified, f.modules().collect(), true),
    }
}
/// Every file of a project, in order; each file's paths.
pub fn walk_project(walk: &mut Walk<'_, '_, '_>, paths: &[PathBuf], files: &[ProjectFile]) -> Vec<Vec<walk::Use>> {
    let mut out = Vec::new();
    for (i, (p, f)) in paths.iter().zip(files).enumerate() {
        walk.file = i as u32;
        walk_file(walk, p, f);
        out.push(std::mem::take(&mut walk.uses));
    }
    out
}
#[allow(unused)]
fn _shape(_: Expr) {}
