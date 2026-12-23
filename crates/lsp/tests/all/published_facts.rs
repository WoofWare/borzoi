//! Every lookup sema and msbuild publish as `Option` or `bool` has a written
//! reason (#1121).
//!
//! An `Option` or a `bool` cannot say "I can't tell" apart from "no" or
//! "absent", so each one a caller can read is either about something the
//! caller already holds, or one-sided by construction, or a raw read that
//! says nothing about what was not read. This group lists them all, with
//! that class and a reason, in [`ROWS`]; a new one with no row, or a row
//! for one that no longer exists, fails.
//!
//! What is scanned: every function with `pub` or `pub(crate)` visibility in
//! an inherent `impl` of one of [`LISTED`], under the `src` of sema and
//! msbuild, whose return type is `Option<…>` or `bool` (the outermost type,
//! after peeling references and parentheses), and every `pub` field of
//! msbuild's `ParsedProject`, whatever its type. Code under `#[cfg(test)]`
//! is skipped; code under a feature (`test-support`) is not. A file loaded
//! by a `#[cfg(test)] mod tests;` elsewhere is read as product code, which
//! errs towards asking for a row. A function
//! returned through an alias, a `Verdict`, a tuple or a struct is not an
//! `Option` here and needs no row.
//!
//! Nothing is claimed about whether a row's class or reason is right: the
//! table is prose a reviewer reads. The checks are that every scanned item
//! has exactly one row, every row names a scanned item, and a `raw` row
//! names the issue (`#NNNN`) that converts it.
//!
//! A second scan holds sema's published surface to its readers: every `pub`
//! method taking `&self` in an inherent impl of [`READ_BY_PRODUCT`] is named
//! by the product, or exists only under `test` or `test-support`, or has a
//! written exception in [`UNREAD_EXCEPTIONS`]. The product is the `src` of
//! sema and the LSP, without test-only code (an item, impl or module behind a
//! `cfg` that holds only under `test` or `test-support`) and without sema's
//! `test_support` modules; corpus-diff is test-only. A reader is a method
//! call's name, a path's last segment, or a name after `.` or `::` inside a
//! macro's tokens. Readers are matched by name alone, so a common name read
//! elsewhere (or a method calling itself) hides an unread method. Nothing is
//! claimed about msbuild's facts, or about which facts a differential grades.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use syn::ext::IdentExt as _;
use syn::visit::Visit;

use crate::common::host_fs;

/// The types whose inherent methods the scan reads.
const LISTED: &[&str] = &[
    "AssemblyEnv",
    "ExistenceSet",
    "ExtensionView",
    "ResolvedFile",
    "ResolvedProject",
    "InferredFile",
    "InferredProject",
    "ParsedProject",
    "PropertyReads",
    "ForeignDefinitions",
];

/// The struct whose `pub` fields are rows of their own.
const FIELDS_OF: &str = "ParsedProject";

/// What an `Option` or `bool` answer means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// About an entity the caller already holds (a `Def`, a handle, a
    /// range it was given), so there is nothing unread to be unsure of.
    Held,
    /// `true` means "may be"; `false` is proof.
    May,
    /// `None` or `false` is only ever "no answer", never "absent".
    Decline,
    /// Says nothing about what was not read: the reason names the issue
    /// that converts it.
    Raw,
}

use Class::{Decline, Held, May, Raw};

/// One row per scanned item: `Type::name` (a field is `Type.name`), its
/// class and why. Sorted by key.
const ROWS: &[(&str, Class, &str)] = &[
    (
        "AssemblyEnv::abbreviation_direct_tycon",
        Decline,
        "`None` for a chained alias and every target the chase declines.",
    ),
    (
        "AssemblyEnv::abbreviation_target_is_structural",
        Decline,
        "`false` for an undecoded target as well as a named one: only `true` is read as an answer.",
    ),
    (
        "AssemblyEnv::alias_has_companion_module",
        Raw,
        "Reads the siblings the projection kept for a module of the alias's name; a dropped sibling is not seen. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::alias_rooting_collides_across_dlls",
        Raw,
        "Counts the DLLs with a surviving public type at the rooting key; another DLL's dropped or non-public root answers `false`. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::any_split_of_a_module_path_has_a_dropped_type",
        May,
        "`namespace_has_dropped_type` over every split the lookup walks.",
    ),
    (
        "AssemblyEnv::any_split_under_has_a_dropped_type",
        May,
        "`any_split_of_a_module_path_has_a_dropped_type` by key.",
    ),
    (
        "AssemblyEnv::assembly_bare_value_surface_could_supply",
        May,
        "`true` whenever a bare-visible surface could supply the value, name-blind arms included.",
    ),
    (
        "AssemblyEnv::assembly_bare_value_surface_supplies",
        Decline,
        "`true` only where a surface provably supplies the value; for the decline census, which names only a cause it can show.",
    ),
    (
        "AssemblyEnv::assembly_names_type",
        Held,
        "Whether a named assembly declares or forwards the handle's path; only the FCS comparator asks.",
    ),
    (
        "AssemblyEnv::assembly_names_unique",
        Decline,
        "`true` only when every identity was read and none repeats; `false` includes an unread identity.",
    ),
    (
        "AssemblyEnv::assembly_path",
        Held,
        "The held handle's source DLL; `None` for an env built without paths.",
    ),
    (
        "AssemblyEnv::authoritative_union_case",
        Decline,
        "`false` on a non-authoritative assembly whatever its heuristic says.",
    ),
    (
        "AssemblyEnv::auto_open_module_shadows_type_named",
        Raw,
        "A shadowing guard over the children the projection kept; a dropped child is not seen. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::auto_open_modules_in_namespace_shadow_type_named",
        Raw,
        "`auto_open_module_shadows_type_named` over a namespace's auto-open modules (#1778).",
    ),
    (
        "AssemblyEnv::auto_open_modules_in_namespace_shadow_type_named_at",
        Raw,
        "`auto_open_modules_in_namespace_shadow_type_named` by key; read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::bare_expr_constructible",
        Decline,
        "Commits only on the shapes FCS was probed to resolve to the type itself; `false` defers.",
    ),
    (
        "AssemblyEnv::contested_auto_open_is_uncertain",
        Raw,
        "Reads drops and unreadable pickles in a target's namespace, not `extension_surface_unknowable`, so a target that was never read (a dropped auto-open module, an unreadable `AutoOpen` list) answers `false`. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::contested_auto_open_surface_declares",
        Decline,
        "`true` only where the surface demonstrably declares the name; the name-blind uncertainty is a separate `may`.",
    ),
    (
        "AssemblyEnv::declares_type_at_any_arity_at",
        Raw,
        "Public top-level types the index read, at any arity, by keys; a dropped type is not seen. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::declares_type_below_arity",
        Raw,
        "Reads the surviving top-level types of any accessibility; a dropped lower-arity type is not seen, which its one caller under `resolve/` checks beside it (#1778).",
    ),
    (
        "AssemblyEnv::doc_id_dialect",
        Held,
        "The held handle's doc-file dialect; `None` for an env built without it.",
    ),
    (
        "AssemblyEnv::dropped_any_type",
        May,
        "`true`: a drop anywhere may be the type asked about; `false`: nothing was dropped.",
    ),
    (
        "AssemblyEnv::enclosing_chain_from_root",
        Held,
        "`None` only for a handle that is not this env's.",
    ),
    (
        "AssemblyEnv::entity_class",
        Held,
        "The class of the held handle; `None` claims no class.",
    ),
    (
        "AssemblyEnv::extension_named_in_scope",
        May,
        "The extension gate: `true` whenever an in-scope source could contribute the name.",
    ),
    (
        "AssemblyEnv::generic_type_at_compiled_path",
        Decline,
        "`None` unless exactly one type has the compiled path and none there was dropped.",
    ),
    (
        "AssemblyEnv::has_authoritative_fsharp_signature",
        Held,
        "A fact of the held handle's assembly.",
    ),
    (
        "AssemblyEnv::has_heuristic_fsharp_kind",
        Held,
        "A fact of the held handle's projection.",
    ),
    (
        "AssemblyEnv::has_namespace",
        Raw,
        "Whether a public type the index read lives at or under the namespace; a dropped or unread type is not seen. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::has_public_abbreviation_child",
        Raw,
        "A guard over the children the projection kept; a dropped child is not seen. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::head_hides_no_measure",
        Decline,
        "`true` only for a head provably hiding no measure; an undecoded target answers `false`.",
    ),
    (
        "AssemblyEnv::identities_incomplete",
        Raw,
        "`false` is the host's word, not a reading: the env claims a complete identity set until the host marks it otherwise (#1782).",
    ),
    (
        "AssemblyEnv::implicit_surface_could_supply_slot_type",
        May,
        "The closure-wide half of `namespace_could_supply_slot_type`, `true` when the auto-open list is unknown.",
    ),
    (
        "AssemblyEnv::instance_data_member",
        Decline,
        "`None` (defer) unless exactly one public instance field or property is reachable through a complete base chain.",
    ),
    (
        "AssemblyEnv::instance_method",
        Decline,
        "`None` unless the method is the single non-overloaded, non-generic public instance one.",
    ),
    (
        "AssemblyEnv::instance_method_group",
        Decline,
        "`None` when the group is not provably complete.",
    ),
    (
        "AssemblyEnv::is_abbreviation",
        Held,
        "The held handle is a marker.",
    ),
    (
        "AssemblyEnv::is_authoritative_exception",
        Decline,
        "`false` for an exception whose kind is only an IL heuristic.",
    ),
    (
        "AssemblyEnv::is_authoritative_module",
        Decline,
        "`false` for a module whose kind is only an IL heuristic.",
    ),
    (
        "AssemblyEnv::is_auto_open_attribute",
        Held,
        "The held handle's metadata identity.",
    ),
    (
        "AssemblyEnv::is_compilation_representation_attribute",
        Held,
        "The held handle's metadata identity.",
    ),
    (
        "AssemblyEnv::is_compiled_name_attribute",
        Held,
        "The held handle's metadata identity.",
    ),
    (
        "AssemblyEnv::is_core_library",
        Decline,
        "`None` when it cannot be told; `Some(false)` is proof.",
    ),
    (
        "AssemblyEnv::is_empty",
        Held,
        "Whether the env holds any entity.",
    ),
    (
        "AssemblyEnv::is_entry_point_attribute",
        Held,
        "The held handle's metadata identity.",
    ),
    (
        "AssemblyEnv::is_extension_attribute",
        Held,
        "The held handle's metadata identity.",
    ),
    (
        "AssemblyEnv::is_module",
        Held,
        "The held handle's projected kind; acting on it goes through `is_authoritative_module`.",
    ),
    (
        "AssemblyEnv::is_public",
        Held,
        "The held handle's accessibility.",
    ),
    (
        "AssemblyEnv::lookup_type",
        Raw,
        "The first type filed at the path and arity: nothing about a second assembly's type there, a dropped one, or the compiled-name bucket. Read under `resolve/` (#1778) and by the overload matcher's `lookup_canon` and `lookup_path`. The overload matcher's own check, `ty_named_unprovable`, sits on `must_apply`'s affirmation path alone: it catches two public types at an argument's path and a dropped type in its namespace, not an internal type listed first nor a type compiled to that name under another source name. `may_apply`'s eliminations read `lookup_canon` (through `op_implicit_exists` and `resolve_super_handle`) with no check at all, so a type filed first at a primitive's canonical path hides the real one's conversions.",
    ),
    (
        "AssemblyEnv::lookup_type_at",
        Raw,
        "`lookup_type` by keys; read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::lookup_type_if_certain",
        Decline,
        "`None` wherever another type, dropped, internal or compiled to the name, could have the path. A signature naming an assembly outside the reference list is not detected.",
    ),
    (
        "AssemblyEnv::manifest_auto_open_module_could_supply_entity_named",
        Raw,
        "The surface declares the name, or projection uncertainty in a target it can see could hide it; a target that was never read answers `false` (see `manifest_auto_open_target_is_uncertain`). Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::manifest_auto_open_surface_declares",
        Decline,
        "`true` only where the surface demonstrably declares the name; the name-blind uncertainty is a separate `may`.",
    ),
    (
        "AssemblyEnv::manifest_auto_open_target_is_uncertain",
        Raw,
        "Reads drops and unreadable pickles in a target's namespace, not `extension_surface_unknowable`, so a target that was never read (a dropped auto-open module, an unreadable `AutoOpen` list) answers `false`. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::may_apply",
        May,
        "The over-approximation, meant so that `false` is a sound elimination. The overload matcher's own check, `ty_named_unprovable`, sits on `must_apply`'s affirmation path alone: it catches two public types at an argument's path and a dropped type in its namespace, not an internal type listed first nor a type compiled to that name under another source name. `may_apply`'s eliminations read `lookup_canon` (through `op_implicit_exists` and `resolve_super_handle`) with no check at all, so a type filed first at a primitive's canonical path hides the real one's conversions.",
    ),
    (
        "AssemblyEnv::may_apply_in",
        May,
        "`may_apply` over a type table.",
    ),
    (
        "AssemblyEnv::member",
        Raw,
        "The first member of that display name among the projected members; `None` is not proof of absence. Read in `resolve/path_set.rs` (#1778) and by XML-doc rendering.",
    ),
    (
        "AssemblyEnv::member_class",
        Held,
        "The class of the held member; `None` claims no class.",
    ),
    (
        "AssemblyEnv::member_types_keep_their_measures",
        Decline,
        "`true` only where no measure can have been erased; `false` withholds the IL type.",
    ),
    (
        "AssemblyEnv::module_may_hide_nested_modules",
        May,
        "`true`: a drop or an unknowable pickle may hide a nested module.",
    ),
    (
        "AssemblyEnv::must_apply",
        Decline,
        "The under-approximation: `true` implies FCS applicability, `false` defers. The overload matcher's own check, `ty_named_unprovable`, sits on `must_apply`'s affirmation path alone: it catches two public types at an argument's path and a dropped type in its namespace, not an internal type listed first nor a type compiled to that name under another source name. `may_apply`'s eliminations read `lookup_canon` (through `op_implicit_exists` and `resolve_super_handle`) with no check at all, so a type filed first at a primitive's canonical path hides the real one's conversions.",
    ),
    (
        "AssemblyEnv::must_apply_in",
        Decline,
        "`must_apply` over a type table.",
    ),
    (
        "AssemblyEnv::namespace_could_supply_slot_type",
        May,
        "`true` whenever a bare-visible surface could put a constructible type in the slot.",
    ),
    (
        "AssemblyEnv::namespace_has_dropped_type",
        May,
        "`true`: a dropped type may share the path. Read by the overload matcher's check.",
    ),
    (
        "AssemblyEnv::namespace_surface_could_supply_value",
        May,
        "The per-file half of `assembly_bare_value_surface_could_supply`.",
    ),
    (
        "AssemblyEnv::nested",
        Raw,
        "The nested type of that name and arity among the children the projection kept, first match winning; read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::nested_module",
        Raw,
        "The public nested module among the children the projection kept; read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::pattern_lookup_in_type_finds_nothing",
        May,
        "Inverted: `true` is proof that the lookup finds nothing; `false` is that it may find something.",
    ),
    (
        "AssemblyEnv::prefixes_a_dropped_type_namespace",
        May,
        "`namespace_has_dropped_type` over every namespace the path prefixes.",
    ),
    (
        "AssemblyEnv::primitive_binds",
        Decline,
        "`false` also when no core library can be shown; every reader (XML-doc candidates) declines on it.",
    ),
    (
        "AssemblyEnv::resolve_abbreviation_target",
        Decline,
        "`None` for every target the chase does not resolve to one loaded entity.",
    ),
    (
        "AssemblyEnv::resolve_abbreviation_tycon",
        Decline,
        "`None` for every target the chase does not resolve to one loaded tycon.",
    ),
    (
        "AssemblyEnv::resolve_overload",
        Decline,
        "`None` unless exactly one candidate `must_apply` and every other fails `may_apply`. The overload matcher's own check, `ty_named_unprovable`, sits on `must_apply`'s affirmation path alone: it catches two public types at an argument's path and a dropped type in its namespace, not an internal type listed first nor a type compiled to that name under another source name. `may_apply`'s eliminations read `lookup_canon` (through `op_implicit_exists` and `resolve_super_handle`) with no check at all, so a type filed first at a primitive's canonical path hides the real one's conversions.",
    ),
    (
        "AssemblyEnv::retained_auto_open_could_supply_entity_named",
        May,
        "A retained surface could supply the name, name-blind uncertainty included.",
    ),
    (
        "AssemblyEnv::retained_auto_open_is_uncertain",
        May,
        "Name-blind: licenses deferral only.",
    ),
    (
        "AssemblyEnv::sole_generic_type_referenced",
        Decline,
        "`sole_type_referenced` for a generic type: `None` where the reference's scope or any other type at the compiled path leaves doubt.",
    ),
    (
        "AssemblyEnv::sole_type_referenced",
        Decline,
        "Read through the reference's own scope, and `None` where any other type could have the path.",
    ),
    (
        "AssemblyEnv::static_method_group",
        Decline,
        "`None` when the static group is not provably complete.",
    ),
    (
        "AssemblyEnv::terminal_constructor_inaccessible",
        Raw,
        "Reads the projected constructors without the skipped members, so an undecodable constructor can flip it. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::terminal_expression_value",
        Raw,
        "Reads the projected constructors without the skipped members, so an undecodable constructor can flip it. Read under `resolve/` (#1778).",
    ),
    (
        "AssemblyEnv::union_case_index",
        Decline,
        "`None` unless an authoritative pickle names the case exactly once.",
    ),
    (
        "AssemblyEnv::union_case_use_may_be_rejected",
        May,
        "`true` when F# may reject the case, unread signature data included.",
    ),
    (
        "AssemblyEnv::unknowable_abbreviations_in_namespace",
        May,
        "`true`: an unreadable pickle may hold an abbreviation there.",
    ),
    (
        "AssemblyEnv::use_rejected_on_path",
        Raw,
        "Reads the projected attributes, which read an attribute in an unreadable-attribute namespace as absent; no reader consults that set here. No issue converts it yet beyond #1121.",
    ),
    (
        "ExistenceSet::extension_named",
        May,
        "`true` whenever a container's tree may declare an extension of the name.",
    ),
    (
        "ExistenceSet::extension_named_anywhere",
        May,
        "An unknowable or synthetic set, or an extension abbreviation, may hold every name.",
    ),
    (
        "ExistenceSet::extensions_from_entities",
        Held,
        "How the held set was built.",
    ),
    (
        "ExistenceSet::holds_nothing_at",
        May,
        "Inverted: `true` is proof that nothing of any accessibility is there.",
    ),
    (
        "ExistenceSet::lends_a_short_name_under",
        May,
        "`true` whenever an auto-open chain may lend the name, an abbreviation's unknown target included.",
    ),
    (
        "ExistenceSet::lends_extensions_through_an_abbreviation",
        May,
        "`true` whenever an extension or auto-open abbreviation may lend extensions.",
    ),
    (
        "ExistenceSet::names_namespaces_only",
        May,
        "Inverted: `true` is proof that no entity sits at any split.",
    ),
    (
        "ExtensionView::extension_named_anywhere",
        May,
        "`ExistenceSet::extension_named_anywhere`.",
    ),
    (
        "ExtensionView::extension_named_in_scope",
        May,
        "`AssemblyEnv::extension_named_in_scope`, abbreviations of any accessibility included.",
    ),
    (
        "ForeignDefinitions::defines_build_code",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "ForeignDefinitions::defines_item",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "ForeignDefinitions::defines_metadata",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "ForeignDefinitions::defines_property",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "ForeignDefinitions::defines_property_where",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "ForeignDefinitions::defines_target",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "ForeignDefinitions::defines_task",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "ForeignDefinitions::names_item",
        Decline,
        "Only an item spelled out counts, so `false` is not absence; `defines_item` is the `may`.",
    ),
    (
        "ForeignDefinitions::names_property_at_build_time",
        Decline,
        "Only a property spelled out counts, so `false` is not absence; `writes_property_at_build_time` is the `may`.",
    ),
    (
        "ForeignDefinitions::writes_property_at_build_time",
        May,
        "Read off the text whatever the conditions say; complete only when `ParsedProject::hidden_content` is `None`, which every reader checks.",
    ),
    (
        "InferredFile::def_type",
        Decline,
        "`None` wherever inference was not certain.",
    ),
    (
        "InferredFile::is_empty",
        Held,
        "Whether the held file recorded anything.",
    ),
    (
        "InferredFile::member_resolution_at",
        Decline,
        "`None` for a deferred, ambiguous or open receiver: D5 silence.",
    ),
    (
        "InferredFile::module_value",
        Decline,
        "`None` when the walk did not meet the def as a module-level binder.",
    ),
    (
        "InferredFile::parameter_annotation",
        Decline,
        "`None` when there is no annotation to read; the caller falls back to `def_type`.",
    ),
    (
        "InferredFile::receiver_type_at",
        Decline,
        "`None` wherever inference was not certain.",
    ),
    (
        "InferredFile::type_at",
        Decline,
        "`None` wherever inference was not certain; all four callers decline on it.",
    ),
    (
        "InferredFile::type_budget_exceeded",
        Held,
        "Which bound the held file's own inference reached.",
    ),
    (
        "InferredProject::file",
        Held,
        "`None` for a signature slot or a repeated identity in the held project.",
    ),
    (
        "InferredProject::is_empty",
        Held,
        "Whether the fold covered any Compile item.",
    ),
    (
        "ParsedProject.auto_response_file",
        Held,
        "The response file the walk found beside the project, its own enum.",
    ),
    (
        "ParsedProject.diagnostics",
        Held,
        "The evaluation's own record.",
    ),
    (
        "ParsedProject.foreign_definitions",
        May,
        "Read off the text whatever the conditions say; complete only when `hidden_content` is `None`.",
    ),
    (
        "ParsedProject.foreign_write_failures",
        Decline,
        "Each value is `None` when the walk is not certain of the write.",
    ),
    (
        "ParsedProject.framework_references",
        Raw,
        "Trust is the separate `package_references_uncertain` flag; the capture goes in #1781.",
    ),
    (
        "ParsedProject.global_package_references",
        Raw,
        "Trust is the separate `package_references_uncertain` flag; the capture goes in #1781.",
    ),
    (
        "ParsedProject.hidden_content",
        May,
        "`Some`: the walk may have missed content; `None`: it entered everything the build imports.",
    ),
    (
        "ParsedProject.imported_sdk_files",
        Held,
        "What the walk imported.",
    ),
    (
        "ParsedProject.is_partial",
        May,
        "`true`: some diagnostic, so the result may diverge; the Compile list has its own verdict.",
    ),
    (
        "ParsedProject.lang_version",
        Raw,
        "Trust-blind property value; reading it through `property_reads` is #1112's rest.",
    ),
    (
        "ParsedProject.lang_version_untrimmed",
        Raw,
        "Trust-blind property value; reading it through `property_reads` is #1112's rest.",
    ),
    (
        "ParsedProject.locally_overridable_properties",
        Held,
        "What the documents the walk entered declare.",
    ),
    (
        "ParsedProject.other_flags",
        Raw,
        "Trust-blind property value; reading it through `property_reads` is #1112's rest.",
    ),
    (
        "ParsedProject.package_reference_uncertainties",
        Raw,
        "The causes behind `package_references_uncertain`; goes in #1781.",
    ),
    (
        "ParsedProject.package_references",
        Raw,
        "Trust is the separate `package_references_uncertain` flag; the capture goes in #1781.",
    ),
    (
        "ParsedProject.package_references_uncertain",
        May,
        "`true`: the package capture may diverge; goes in #1781.",
    ),
    (
        "ParsedProject.package_versions",
        Raw,
        "Trust is the separate `package_references_uncertain` flag; the capture goes in #1781.",
    ),
    (
        "ParsedProject.properties",
        Raw,
        "Trust-blind: the walk's values whether or not the build holds them (#1112's rest).",
    ),
    (
        "ParsedProject.property_reads",
        Decline,
        "`PropertyRead` keeps absent and can't-tell apart in its own enum.",
    ),
    (
        "ParsedProject.read_counts",
        Held,
        "What the evaluation did.",
    ),
    ("ParsedProject.read_set", Held, "What the evaluation read."),
    (
        "ParsedProject.rejection",
        May,
        "`Some`: MSBuild rejects the project, or may; `None`: nothing the walk passed could.",
    ),
    (
        "ParsedProject.resolved_sdk_root",
        Decline,
        "`None` also for an SDK reached only through a nested import or `Directory.Build.props`, resolved but not recorded; the LSP falls back to discovery on it.",
    ),
    (
        "ParsedProject.sdk_files_imported_from_outside",
        Held,
        "What the walk imported.",
    ),
    (
        "ParsedProject.target_frameworks",
        Raw,
        "The split of a trust-blind value; reading it through `property_reads` is #1112's rest.",
    ),
    (
        "ParsedProject.target_name",
        Decline,
        "`ItemMetadataValue` keeps absent and can't-tell apart in its own enum.",
    ),
    (
        "ParsedProject.workload_definitions",
        May,
        "Read off the manifests' text whatever the conditions say.",
    ),
    (
        "ParsedProject.workload_manifest_files",
        Held,
        "What the walk read.",
    ),
    (
        "ParsedProject.workload_manifests_outside_install",
        Held,
        "What the walk loaded.",
    ),
    (
        "ParsedProject::is_outer_build",
        Decline,
        "`None` when the walk does not trust the property; `Some(false)` is proof.",
    ),
    (
        "ResolvedFile::active_pattern_shape",
        Held,
        "The shape of the held resolution's recognizer; `None` when it names none of this file's.",
    ),
    (
        "ResolvedFile::attribute_may_be",
        Raw,
        "`may` for an attribute the walk reached; one it never reached answers `false`, which the type's own caller guards and the inference wrappers in `infer/facts.rs` and `infer/project_types.rs` do not. No issue converts it yet beyond #1121.",
    ),
    (
        "ResolvedFile::attribute_resolution_at",
        Decline,
        "`None` where the resolver made no claim.",
    ),
    (
        "ResolvedFile::classification_at",
        Decline,
        "`None` where we decline to classify.",
    ),
    (
        "ResolvedFile::committed_resolution_at",
        Decline,
        "`None` where the file commits nothing.",
    ),
    (
        "ResolvedFile::decline_site",
        Decline,
        "A site is a claim; its absence is not.",
    ),
    (
        "ResolvedFile::declines_everywhere",
        Held,
        "A fact of the spelling the caller holds.",
    ),
    (
        "ResolvedFile::field_label_on_unknown_receiver",
        Decline,
        "`None` declines.",
    ),
    (
        "ResolvedFile::field_label_under",
        Decline,
        "`field_label_on_unknown_receiver` under a built scope.",
    ),
    (
        "ResolvedFile::in_opaque_region",
        Held,
        "Whether the held file's walk skipped the range.",
    ),
    (
        "ResolvedFile::is_or_pattern_alias",
        Decline,
        "`true` is the walk's claim; an unwalked occurrence answers `false`.",
    ),
    (
        "ResolvedFile::opens_unenumerated",
        May,
        "`true`: an open may bring a surface the resolver does not enumerate, so the gate declines.",
    ),
    (
        "ResolvedFile::owns_item",
        Held,
        "Whether the held handle is in this file's range.",
    ),
    (
        "ResolvedFile::placed_type_index",
        Held,
        "The held def's place; `None` when the walk placed no such type.",
    ),
    (
        "ResolvedFile::resolution_at",
        Decline,
        "`None` where no occurrence was resolved; a deferral is a `Resolution` of its own.",
    ),
    (
        "ResolvedFile::resolved_def",
        Held,
        "The def the held resolution names in this file; `None` for any other.",
    ),
    (
        "ResolvedFile::resolved_def_id",
        Held,
        "The id the held resolution names in this file; `None` for any other.",
    ),
    (
        "ResolvedProject::is_empty",
        Held,
        "Whether the fold covered any Compile item.",
    ),
    (
        "ResolvedProject::item_def",
        Held,
        "The def the held item handle names; `None` for a non-item resolution.",
    ),
];

/// Whether `attrs` hold `#[cfg(test)]` exactly.
fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr
                .parse_args::<syn::Ident>()
                .is_ok_and(|ident| ident == "test")
    })
}

/// Whether `vis` is `pub`, `pub(crate)` or `pub(in crate)`.
fn is_published(vis: &syn::Visibility) -> bool {
    match vis {
        syn::Visibility::Public(_) => true,
        syn::Visibility::Restricted(r) => r.path.is_ident("crate"),
        syn::Visibility::Inherited => false,
    }
}

/// The outermost type of `ty`, past references, parentheses and groups.
fn peeled(mut ty: &syn::Type) -> &syn::Type {
    loop {
        ty = match ty {
            syn::Type::Reference(r) => &r.elem,
            syn::Type::Paren(p) => &p.elem,
            syn::Type::Group(g) => &g.elem,
            _ => return ty,
        };
    }
}

/// Whether `output` is `Option<…>` or `bool`, outermost.
fn returns_option_or_bool(output: &syn::ReturnType) -> bool {
    let syn::ReturnType::Type(_, ty) = output else {
        return false;
    };
    let syn::Type::Path(path) = peeled(ty) else {
        return false;
    };
    path.qself.is_none()
        && path
            .path
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "Option" || seg.ident == "bool")
}

/// The name of the type an inherent `impl` is for, if it is one of
/// [`LISTED`].
fn listed_self(item: &syn::ItemImpl) -> Option<String> {
    if item.trait_.is_some() {
        return None;
    }
    let syn::Type::Path(path) = peeled(&item.self_ty) else {
        return None;
    };
    let name = path.path.segments.last()?.ident.to_string();
    LISTED.contains(&name.as_str()).then_some(name)
}

/// Collects the scanned items of one file.
#[derive(Default)]
struct Scan {
    items: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !is_cfg_test(&item.attrs) {
            syn::visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if is_cfg_test(&item.attrs) {
            return;
        }
        if let Some(ty) = listed_self(item) {
            for member in &item.items {
                if let syn::ImplItem::Fn(f) = member
                    && !is_cfg_test(&f.attrs)
                    && is_published(&f.vis)
                    && returns_option_or_bool(&f.sig.output)
                {
                    self.items.insert(format!("{ty}::{}", f.sig.ident));
                }
            }
        }
        syn::visit::visit_item_impl(self, item);
    }

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        if !is_cfg_test(&item.attrs)
            && item.ident == FIELDS_OF
            && let syn::Fields::Named(fields) = &item.fields
        {
            for field in &fields.named {
                if matches!(field.vis, syn::Visibility::Public(_)) && !is_cfg_test(&field.attrs) {
                    let name = field.ident.as_ref().expect("a named field");
                    self.items.insert(format!("{FIELDS_OF}.{name}"));
                }
            }
        }
        syn::visit::visit_item_struct(self, item);
    }
}

/// The scanned items of one source file.
fn scan_source(source: &str) -> BTreeSet<String> {
    let file = syn::parse_file(source).expect("a source file parses");
    let mut scan = Scan::default();
    scan.visit_file(&file);
    scan.items
}

/// Every `.rs` file under `dir`, recursively. Panics on any directory or
/// entry it cannot read, so no file is skipped silently.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = host_fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("read an entry of {}: {e}", dir.display()));
        let path = entry.path();
        let kind = entry
            .file_type()
            .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()));
        if kind.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The `src` directory of the sibling crate `name`.
fn crate_src(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(name)
        .join("src")
}

/// The scanned items of sema's and msbuild's sources.
fn scan_tree() -> BTreeSet<String> {
    let mut files = Vec::new();
    rust_files(&crate_src("sema"), &mut files);
    rust_files(&crate_src("msbuild"), &mut files);
    files.sort();
    let mut items = BTreeSet::new();
    for file in &files {
        let source = host_fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        items.extend(scan_source(&source));
    }
    items
}

/// What is wrong with `rows` against the scanned `items`: an item with no
/// row, a row naming no item, a repeated or misordered row, and a `raw` row
/// that names no issue.
fn table_faults(items: &BTreeSet<String>, rows: &[(&str, Class, &str)]) -> Vec<String> {
    let mut faults = Vec::new();
    for pair in rows.windows(2) {
        if pair[0].0 >= pair[1].0 {
            faults.push(format!(
                "rows out of order or repeated: {} then {}",
                pair[0].0, pair[1].0
            ));
        }
    }
    let keys: BTreeSet<&str> = rows.iter().map(|(key, _, _)| *key).collect();
    for item in items {
        if !keys.contains(item.as_str()) {
            faults.push(format!("no row: {item}"));
        }
    }
    for (key, class, reason) in rows {
        if !items.contains(*key) {
            faults.push(format!("row for nothing scanned: {key}"));
        }
        if reason.trim().is_empty() {
            faults.push(format!("row with no reason: {key}"));
        }
        if *class == Raw && !names_an_issue(reason) {
            faults.push(format!("raw row names no issue: {key}"));
        }
    }
    faults
}

/// Whether `reason` holds `#` followed by a digit.
fn names_an_issue(reason: &str) -> bool {
    reason
        .as_bytes()
        .windows(2)
        .any(|w| w[0] == b'#' && w[1].is_ascii_digit())
}

#[test]
fn every_published_option_or_bool_has_a_row() {
    let items = scan_tree();
    // The scan sees the crates at all: an empty scan would pass vacuously.
    assert!(
        items.iter().any(|item| item.starts_with("AssemblyEnv::")),
        "the scan found nothing on AssemblyEnv"
    );
    let faults = table_faults(&items, ROWS);
    assert!(
        faults.is_empty(),
        "the published-facts table does not match the source:\n{}",
        faults.join("\n")
    );
}

/// A method added to a listed type is seen, as is a `pub(crate)` one, a
/// referenced `Option` and a field; a private, a trait, a `cfg(test)` and
/// an unlisted one are not.
#[test]
fn the_scan_sees_what_it_claims() {
    let source = r"
        impl AssemblyEnv {
            pub fn f(&self) -> Option<u8> { None }
            pub(crate) fn g(&self) -> bool { false }
            pub fn h(&self) -> &Option<u8> { todo!() }
            pub fn not_option(&self) -> Vec<u8> { Vec::new() }
            fn private(&self) -> bool { false }
            pub(super) fn sup(&self) -> bool { false }
            pub(in crate) fn in_crate(&self) -> bool { false }
            #[cfg(test)]
            pub fn tested(&self) -> bool { false }
        }
        #[cfg(test)]
        impl AssemblyEnv {
            pub fn test_impl(&self) -> bool { false }
        }
        impl Default for AssemblyEnv {
            pub fn default() -> Option<u8> { None }
        }
        impl Unlisted {
            pub fn u(&self) -> bool { false }
        }
        #[cfg(test)]
        mod tests {
            impl AssemblyEnv {
                pub fn in_tests(&self) -> bool { false }
            }
        }
        mod inner {
            impl super::ResolvedFile {
                pub fn nested(&self) -> core::option::Option<u8> { None }
            }
        }
        pub struct ParsedProject {
            pub items: Vec<u8>,
            hidden: bool,
            pub(crate) crate_only: bool,
            #[cfg(test)]
            pub tested: bool,
        }
    ";
    let found: Vec<String> = scan_source(source).into_iter().collect();
    assert_eq!(
        found,
        [
            "AssemblyEnv::f",
            "AssemblyEnv::g",
            "AssemblyEnv::h",
            "AssemblyEnv::in_crate",
            "ParsedProject.items",
            "ResolvedFile::nested",
        ]
    );
}

/// A removed, repeated or misordered row, a row for something that no
/// longer exists, an added function and a raw row with no issue each fail.
#[test]
fn the_table_check_fails_each_way() {
    let items = scan_tree();
    assert_eq!(table_faults(&items, ROWS), Vec::<String>::new());

    let first = ROWS.first().expect("the table has rows");
    let removed: Vec<_> = ROWS[1..].to_vec();
    assert_eq!(
        table_faults(&items, &removed),
        [format!("no row: {}", first.0)]
    );

    let mut stale = ROWS.to_vec();
    stale.push(("ZZZ::gone", Held, "gone"));
    assert_eq!(
        table_faults(&items, &stale),
        ["row for nothing scanned: ZZZ::gone"]
    );

    let mut repeated = ROWS.to_vec();
    repeated.insert(1, *first);
    assert_eq!(
        table_faults(&items, &repeated),
        [format!(
            "rows out of order or repeated: {0} then {0}",
            first.0
        )]
    );

    let mut misordered = ROWS.to_vec();
    misordered.swap(0, 1);
    assert_eq!(
        table_faults(&items, &misordered),
        [format!(
            "rows out of order or repeated: {} then {}",
            ROWS[1].0, ROWS[0].0
        )]
    );

    let mut added = items.clone();
    added.extend(scan_source(
        "impl AssemblyEnv { pub fn f(&self) -> Option<u8> { None } }",
    ));
    assert_eq!(table_faults(&added, ROWS), ["no row: AssemblyEnv::f"]);

    let unnamed: Vec<_> = ROWS
        .iter()
        .map(|&(key, class, reason)| {
            if key == first.0 {
                (key, Raw, "no issue")
            } else {
                (key, class, reason)
            }
        })
        .collect();
    assert_eq!(
        table_faults(&items, &unnamed),
        [format!("raw row names no issue: {}", first.0)]
    );
}

#[test]
fn each_class_is_used() {
    for class in [Held, May, Decline, Raw] {
        assert!(
            ROWS.iter().any(|(_, c, _)| *c == class),
            "no row is {class:?}"
        );
    }
}

// The unread-method scan.

/// The types whose `pub` methods taking `&self` need a reader in the product.
const READ_BY_PRODUCT: &[&str] = &[
    "AssemblyEnv",
    "ResolvedFile",
    "ResolvedProject",
    "InferredFile",
    "InferredProject",
];

/// The `pub` methods of [`READ_BY_PRODUCT`] the product does not name, with
/// why each stays public. Sorted by key.
const UNREAD_EXCEPTIONS: &[(&str, &str)] = &[
    (
        "AssemblyEnv::implicit_open_namespace_paths",
        "The manifest-derived auto-open list, which the env's public docs link to \
         as the base of `effective_implicit_open_namespace_paths`; tests read it.",
    ),
    (
        "AssemblyEnv::may_apply",
        "The overload matcher's over-approximation: the matcher's docs link to it \
         throughout, and its `_in` twin is what the product calls.",
    ),
    (
        "AssemblyEnv::must_apply",
        "The overload matcher's under-approximation: the matcher's docs link to it \
         throughout, and its `_in` twin is what the product calls.",
    ),
    (
        "InferredFile::deepest_expression_walk",
        "A measurement of the walk the stack-bound tests and the corpus dump read; \
         gating it would leave the walk's depth counter unread in the product build.",
    ),
    (
        "InferredFile::incompleteness",
        "Why the file's inference declined, which `Incomplete`'s public docs link \
         to; tests and corpus-diff read it.",
    ),
    (
        "InferredFile::type_budget_exceeded",
        "The type budget's verdict, which the public docs of `infer_file`, the \
         `TypeBudget` gap and `MAX_TYPE_NODES` link to; tests read it.",
    ),
    (
        "ResolvedFile::opaque_binders",
        "The binders the walk declines, which `OpaqueBinder`'s public docs link \
         to; binder completeness in `test_support` reads it.",
    ),
    (
        "ResolvedFile::resolution_trace",
        "The resolution-explain trace the corpus-diff tool and sema's tests read; \
         gating it would leave the trace the walk records unread in the product build.",
    ),
];

/// The features no serving build turns on: `test-support`; `walk-audit`,
/// which implies it; and `surface-reference`, which sema's manifest keeps to
/// tests and the whole-project gate.
const TEST_FEATURES: &[&str] = &["test-support", "walk-audit", "surface-reference"];

/// Whether the configuration predicate `meta` can hold only under `test` or
/// one of [`TEST_FEATURES`].
fn cfg_is_test_only(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::NameValue(nv) => {
            nv.path.is_ident("feature")
                && matches!(
                    &nv.value,
                    syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. })
                        if TEST_FEATURES.contains(&s.value().as_str())
                )
        }
        syn::Meta::List(list) => {
            let Ok(args) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                args.iter().any(cfg_is_test_only)
            } else if list.path.is_ident("any") {
                !args.is_empty() && args.iter().all(cfg_is_test_only)
            } else {
                false
            }
        }
    }
}

/// Whether `attrs` hold a `cfg` that can hold only under `test` or the
/// `test-support` feature.
fn is_test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr
                .parse_args::<syn::Meta>()
                .is_ok_and(|meta| cfg_is_test_only(&meta))
    })
}

/// Whether `f` takes `&self`.
/// `&self`, `&'a self`, `self: &Self` and `self: &'a Self` all do; `self`,
/// `&mut self` and `self: Box<Self>` do not.
fn takes_shared_self(f: &syn::ImplItemFn) -> bool {
    matches!(
        f.sig.inputs.first(),
        Some(syn::FnArg::Receiver(r))
            if matches!(&*r.ty, syn::Type::Reference(t) if t.mutability.is_none())
    )
}

/// The `pub` methods taking `&self` in inherent impls of
/// [`READ_BY_PRODUCT`], outside test-only code.
#[derive(Default)]
struct PublicMethods {
    methods: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for PublicMethods {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !is_test_only(&item.attrs) {
            syn::visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if is_test_only(&item.attrs) {
            return;
        }
        if let Some(ty) = listed_self(item).filter(|ty| READ_BY_PRODUCT.contains(&ty.as_str())) {
            for member in &item.items {
                if let syn::ImplItem::Fn(f) = member
                    && !is_test_only(&f.attrs)
                    && matches!(f.vis, syn::Visibility::Public(_))
                    && takes_shared_self(f)
                {
                    self.methods.insert(format!("{ty}::{}", f.sig.ident));
                }
            }
        }
        syn::visit::visit_item_impl(self, item);
    }
}

/// The names the product calls a method or function by, outside test-only
/// code: a method call's name, a path's last segment, and, inside a macro's
/// tokens, a name after `.` or `::`. A definition's own name is not a read.
#[derive(Default)]
struct Readers {
    names: BTreeSet<String>,
}

impl Readers {
    /// A name after `::`, or after `.` and before a parenthesised group (a
    /// method call, not a field).
    fn tokens(&mut self, tokens: proc_macro2::TokenStream) {
        let trees: Vec<proc_macro2::TokenTree> = tokens.into_iter().collect();
        for (i, tree) in trees.iter().enumerate() {
            match tree {
                proc_macro2::TokenTree::Group(group) => self.tokens(group.stream()),
                proc_macro2::TokenTree::Ident(ident) => {
                    let before = i.checked_sub(1).and_then(|j| trees.get(j));
                    let after = trees.get(i + 1);
                    let after_colon = matches!(
                        before,
                        Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == ':'
                    );
                    let called_after_dot = matches!(
                        before,
                        Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '.'
                    ) && matches!(
                        after,
                        Some(proc_macro2::TokenTree::Group(g))
                            if g.delimiter() == proc_macro2::Delimiter::Parenthesis
                    );
                    if after_colon || called_after_dot {
                        self.names.insert(ident.to_string());
                    }
                }
                proc_macro2::TokenTree::Punct(_) | proc_macro2::TokenTree::Literal(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for Readers {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs = match item {
            syn::Item::Mod(m) => &m.attrs,
            syn::Item::Impl(i) => &i.attrs,
            syn::Item::Fn(f) => &f.attrs,
            syn::Item::Const(c) => &c.attrs,
            syn::Item::Static(s) => &s.attrs,
            syn::Item::Struct(s) => &s.attrs,
            syn::Item::Enum(e) => &e.attrs,
            syn::Item::Trait(t) => &t.attrs,
            syn::Item::Use(u) => &u.attrs,
            syn::Item::Macro(m) => &m.attrs,
            _ => return syn::visit::visit_item(self, item),
        };
        if !is_test_only(attrs) {
            syn::visit::visit_item(self, item);
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let attrs = match item {
            syn::ImplItem::Fn(f) => &f.attrs,
            syn::ImplItem::Const(c) => &c.attrs,
            syn::ImplItem::Type(t) => &t.attrs,
            syn::ImplItem::Macro(m) => &m.attrs,
            _ => return syn::visit::visit_impl_item(self, item),
        };
        if !is_test_only(attrs) {
            syn::visit::visit_impl_item(self, item);
        }
    }

    fn visit_stmt(&mut self, stmt: &'ast syn::Stmt) {
        let attrs: &[syn::Attribute] = match stmt {
            syn::Stmt::Local(local) => &local.attrs,
            syn::Stmt::Macro(mac) => &mac.attrs,
            syn::Stmt::Expr(expr, _) => expr_attrs(expr),
            syn::Stmt::Item(_) => &[],
        };
        if !is_test_only(attrs) {
            syn::visit::visit_stmt(self, stmt);
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.names.insert(call.method.to_string());
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        // A one-segment path is a local, a field shorthand or a free
        // function, never a method.
        if path.path.segments.len() >= 2
            && let Some(last) = path.path.segments.last()
        {
            self.names.insert(last.ident.to_string());
        }
        syn::visit::visit_expr_path(self, path);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.tokens(mac.tokens.clone());
        syn::visit::visit_macro(self, mac);
    }
}

/// The attributes of the expression kinds a statement-level `cfg` sits on;
/// none for the rest, whose readers then count as product.
fn expr_attrs(expr: &syn::Expr) -> &[syn::Attribute] {
    match expr {
        syn::Expr::MethodCall(e) => &e.attrs,
        syn::Expr::Call(e) => &e.attrs,
        syn::Expr::Macro(e) => &e.attrs,
        syn::Expr::Block(e) => &e.attrs,
        syn::Expr::If(e) => &e.attrs,
        syn::Expr::Assign(e) => &e.attrs,
        syn::Expr::ForLoop(e) => &e.attrs,
        syn::Expr::Match(e) => &e.attrs,
        syn::Expr::Path(e) => &e.attrs,
        syn::Expr::Unsafe(e) => &e.attrs,
        _ => &[],
    }
}

/// The `pub` methods named in `definitions` that nothing in `readers`
/// names, less `exceptions`.
fn unread_methods(definitions: &[String], readers: &[String], exceptions: &[&str]) -> Vec<String> {
    let mut methods = PublicMethods::default();
    for source in definitions {
        methods.visit_file(&syn::parse_file(source).expect("a source file parses"));
    }
    let mut read = Readers::default();
    for source in readers {
        read.visit_file(&syn::parse_file(source).expect("a source file parses"));
    }
    methods
        .methods
        .into_iter()
        .filter(|key| {
            let name = key.rsplit("::").next().expect("a key has a name");
            !read.names.contains(name) && !exceptions.contains(&key.as_str())
        })
        .collect()
}

/// The directory a file's out-of-line child modules live in.
fn child_module_dir(file: &Path) -> PathBuf {
    let parent = file.parent().expect("a source file has a directory");
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .expect("source file names are UTF-8");
    if matches!(stem, "mod" | "lib" | "main") {
        parent.to_owned()
    } else {
        parent.join(stem)
    }
}

/// The out-of-line modules `file` declares behind a test-only `cfg`, each as
/// the path its file would have with no extension (`dir/name`): its file is
/// that path with `.rs` or `/mod.rs`, and its descendants live under it.
/// Panics on a `#[path]` attribute, which the scan does not follow.
fn test_only_module_stems(file: &Path, source: &str) -> Vec<PathBuf> {
    fn walk(items: &[syn::Item], dir: &Path, in_test: bool, out: &mut Vec<PathBuf>) {
        for item in items {
            let syn::Item::Mod(m) = item else { continue };
            assert!(
                !m.attrs.iter().any(|a| a.path().is_ident("path")),
                "the scan does not follow `#[path]` on `mod {}`",
                m.ident
            );
            let here = dir.join(m.ident.unraw().to_string());
            let test = in_test || is_test_only(&m.attrs);
            match &m.content {
                None if test => out.push(here),
                None => {}
                Some((_, inner)) => walk(inner, &here, test, out),
            }
        }
    }
    let parsed = syn::parse_file(source).expect("a source file parses");
    let mut out = Vec::new();
    walk(&parsed.items, &child_module_dir(file), false, &mut out);
    out
}

/// The text of every `.rs` file under `dir`, but those under `skip`
/// (relative to `dir`) and the files of modules declared behind a test-only
/// `cfg`, with their descendants.
fn sources_under(dir: &Path, skip: &[&str]) -> Vec<String> {
    let mut files = Vec::new();
    rust_files(dir, &mut files);
    files.sort();
    let texts: Vec<(PathBuf, String)> = files
        .into_iter()
        .map(|file| {
            let text = host_fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
            (file, text)
        })
        .collect();
    let test_stems: Vec<PathBuf> = texts
        .iter()
        .flat_map(|(file, text)| test_only_module_stems(file, text))
        .collect();
    let is_test_module = |file: &Path| {
        test_stems
            .iter()
            .any(|stem| file == stem.with_extension("rs") || file.starts_with(stem))
    };
    texts
        .into_iter()
        .filter(|(file, _)| {
            let relative = file.strip_prefix(dir).expect("walked under dir");
            !skip.iter().any(|s| relative.starts_with(s)) && !is_test_module(file)
        })
        .map(|(_, text)| text)
        .collect()
}

#[test]
fn a_test_only_module_file_is_not_product() {
    let stems = test_only_module_stems(
        Path::new("/src/infer/mod.rs"),
        r#"
        #[cfg(test)]
        mod tests;
        mod live;
        #[cfg(any(test, feature = "test-support"))]
        mod support;
        mod inline {
            #[cfg(test)]
            mod deep;
        }
        #[cfg(test)]
        mod tested {
            mod fixtures;
        }
        "#,
    );
    assert_eq!(
        stems,
        [
            PathBuf::from("/src/infer/tests"),
            PathBuf::from("/src/infer/support"),
            PathBuf::from("/src/infer/inline/deep"),
            PathBuf::from("/src/infer/tested/fixtures"),
        ]
    );
    let stems = test_only_module_stems(Path::new("/src/ty.rs"), "#[cfg(test)] mod reference;");
    assert_eq!(stems, [PathBuf::from("/src/ty/reference")]);
    // The tree's own test modules are found: `infer/tests.rs` is one.
    let sema = crate_src("sema");
    let product = sources_under(&sema, &[]);
    let tests = host_fs::read_to_string(sema.join("infer/tests.rs")).expect("infer/tests.rs");
    assert!(
        !product.contains(&tests),
        "infer/tests.rs is read as product"
    );
}

/// Sema's product sources: its `src` without the `test-support` modules.
fn sema_product_sources() -> Vec<String> {
    sources_under(&crate_src("sema"), &["test_support.rs", "test_support"])
}

#[test]
fn every_public_sema_method_has_a_product_reader() {
    let definitions = sema_product_sources();
    let mut readers = definitions.clone();
    readers.extend(sources_under(&crate_src("lsp"), &[]));
    let exceptions: Vec<&str> = UNREAD_EXCEPTIONS.iter().map(|(key, _)| *key).collect();
    assert!(
        UNREAD_EXCEPTIONS.windows(2).all(|w| w[0].0 < w[1].0),
        "UNREAD_EXCEPTIONS is not sorted"
    );
    let unread = unread_methods(&definitions, &readers, &exceptions);
    assert!(
        unread.is_empty(),
        "these public sema methods have no reader in the product (sema's and the \
         LSP's src, test code and `test_support` aside): delete each, gate it on \
         `any(test, feature = \"test-support\")`, or write an exception:\n{}",
        unread.join("\n")
    );
    // Every exception is a method that exists and is still unread: one that
    // gained a reader, or went, needs its row removed.
    let all = unread_methods(&definitions, &readers, &[]);
    for key in &exceptions {
        assert!(
            all.iter().any(|m| m == key),
            "the exception {key} names no unread public method"
        );
    }
}

/// An unread method is named, as is one read only by test-only code (an
/// item, an impl's function, a statement) and one taking `self: &Self`; a
/// called one, one called inside a macro or through a path, a test-only
/// one, a `pub(crate)` one, one taking `self` or `&mut self`, a trait
/// impl's, and one of a type outside [`READ_BY_PRODUCT`] are not.
#[test]
fn the_unread_scan_sees_what_it_claims() {
    let definitions = vec![
        r#"
        impl ResolvedFile {
            pub fn unread(&self) -> Vec<u8> { Vec::new() }
            pub fn called(&self) -> u8 { 0 }
            pub fn in_macro(&self) -> u8 { 0 }
            pub fn by_path(&self) -> u8 { 0 }
            pub fn only_in_tests(&self) -> u8 { 0 }
            pub fn only_under_test_support(&self) -> u8 { 0 }
            #[cfg(any(test, feature = "test-support"))]
            pub fn gated(&self) -> u8 { 0 }
            pub(crate) fn crate_only(&self) -> u8 { 0 }
            pub fn owned(self) -> u8 { 0 }
            pub fn mutable(&mut self) -> u8 { 0 }
            pub fn typed(self: &Self) -> u8 { 0 }
            pub fn excepted(&self) -> u8 { 0 }
            pub fn only_in_gated_impl_fn(&self) -> u8 { 0 }
            pub fn only_in_test_statement(&self) -> u8 { 0 }
            pub fn shorthand(&self) -> u8 { 0 }
            pub fn local(&self) -> u8 { 0 }
            pub fn field_in_macro(&self) -> u8 { 0 }
        }
        #[cfg(test)]
        impl ResolvedFile {
            pub fn test_impl(&self) -> u8 { 0 }
        }
        #[cfg(test)]
        mod tests {
            impl super::ResolvedFile {
                pub fn test_mod(&self) -> u8 { 0 }
            }
        }
        impl Default for ResolvedFile {
            pub fn default(&self) -> u8 { 0 }
        }
        impl ExistenceSet {
            pub fn listed_but_not_read_by_product(&self) -> u8 { 0 }
        }
        impl Unlisted {
            pub fn other(&self) -> u8 { 0 }
        }
        "#
        .to_owned(),
    ];
    let readers = vec![
        r#"
        fn product(f: &ResolvedFile) {
            f.called();
            assert!(f.in_macro() == 0);
            let _ = [f].map(ResolvedFile::by_path);
        }
        #[cfg(test)]
        mod tests {
            fn t(f: &ResolvedFile) { f.only_in_tests(); }
        }
        #[cfg(feature = "test-support")]
        fn support(f: &ResolvedFile) { f.only_under_test_support(); }
        impl Other {
            #[cfg(any(test, feature = "test-support"))]
            fn gated(f: &ResolvedFile) { f.only_in_gated_impl_fn(); }
            fn live(f: &ResolvedFile) {
                #[cfg(test)]
                f.only_in_test_statement();
                let local = 1;
                let _ = Built { shorthand: 0, local };
                let shorthand = 2;
                let _ = Built { shorthand };
                assert!(f.field_in_macro == 0);
            }
        }
        "#
        .to_owned(),
    ];
    assert_eq!(
        unread_methods(&definitions, &readers, &["ResolvedFile::excepted"]),
        [
            "ResolvedFile::field_in_macro",
            "ResolvedFile::local",
            "ResolvedFile::only_in_gated_impl_fn",
            "ResolvedFile::only_in_test_statement",
            "ResolvedFile::only_in_tests",
            "ResolvedFile::only_under_test_support",
            "ResolvedFile::shorthand",
            "ResolvedFile::typed",
            "ResolvedFile::unread",
        ]
    );
}

/// A `cfg` is test-only when it cannot hold without `test` or
/// `test-support`.
#[test]
fn test_only_cfgs() {
    let only = [
        "test",
        "feature = \"test-support\"",
        "any(test, feature = \"test-support\")",
        "all(test, unix)",
        "all(test, not(feature = \"otel\"))",
        "feature = \"walk-audit\"",
        "feature = \"surface-reference\"",
    ];
    let not_only = [
        "unix",
        "not(test)",
        "any(test, debug_assertions)",
        "feature = \"fold-counts\"",
        "not(feature = \"test-support\")",
    ];
    for cfg in only {
        let meta: syn::Meta = syn::parse_str(cfg).expect("a cfg parses");
        assert!(cfg_is_test_only(&meta), "{cfg} is test-only");
    }
    for cfg in not_only {
        let meta: syn::Meta = syn::parse_str(cfg).expect("a cfg parses");
        assert!(!cfg_is_test_only(&meta), "{cfg} is not test-only");
    }
}
