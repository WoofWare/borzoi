//! The extension-absence gate an overloaded call consults ([`ExtensionScope`]).

use super::*;
use crate::assembly_env::ExtensionView;
use crate::resolve::{ExtensionNames, NamesUnknowable};

/// The OV-6 overload engine's **extension-absence gate** (see
/// `docs/overload-resolution-plan.md` §4.1(4) and
/// `docs/extension-scope-enumeration-plan.md`). An overloaded call `recv.M(args)`
/// may commit an *intrinsic* winner only when no in-scope F#-style or C#-style
/// extension member **named `M`** could join FCS's method group (the P15 landmine:
/// an applicable extension can beat an applicable intrinsic on any betterness rule
/// before rule 10).
///
/// An in-scope extension competes only within its own name's group (probed —
/// the enumeration plan §1), so each source is asked about the name:
///
/// - **Project side — [`Self::project`].** The extension-member names this file
///   and every preceding Compile-order file declare
///   ([`ResolvedFile::extension_names`], [`ResolvedFile::preceding_extension_names`]):
///   augmentation members, members under an attribute that may be
///   `[<Extension>]`, or every name when a file declares something whose names
///   cannot be read (an attributed type abbreviation, a recovered parse, a `#r`).
///   Scope-blind: a project extension in a module nobody opens still names its
///   call, and position-blind: a name a file's damaged text spells names every
///   call in it.
/// - **Assembly side — name-keyed (EX-1/EX-2).** The env's auto-open surfaces,
///   the file's in-scope namespace chain, and its explicit `open <namespace>`
///   targets ([`Self::in_scope_namespaces`]), asked through
///   [`AssemblyEnv::extension_named_in_scope`] by call shape (`is_static`).
/// - **`open`s.** An `open` inside the certified domain (see the resolver's
///   open classification) is enumerated: an opened namespace joins the
///   assembly side above, and a project module or namespace brings nothing
///   the project side does not already hold. Every other `open`
///   ([`Self::unenumerated_open`]: an assembly module, an `open type`, a
///   relative or shortened reading, a module abbreviation, an unresolved or
///   uncertain path) declines every call.
///   An `open` in text the parser recovered from counts as both kinds, since
///   FCS may recover it to either.
///
/// A source whose names cannot be computed is a wholesale defer, so no
/// refinement can license a commit a full name enumeration would not. The
/// [`Default`] scope (no source, no opened namespace, nothing unknowable) is used
/// by in-crate unit tests that drive [`Gen`] without a file.
#[derive(Default)]
pub(crate) struct ExtensionScope {
    /// The project's extension-member names: what this file and every
    /// preceding file may declare, their damaged text included.
    project: ExtensionNames,
    /// Some explicit `open` in the file brings an extension surface the resolver
    /// does not enumerate ([`ResolvedFile::opens_unenumerated`]).
    unenumerated_open: bool,
    /// The file's **in-scope namespace chain plus its explicit `open <namespace>`
    /// targets**: the always-in-scope root `[]`, each declared namespace and its
    /// ancestors, and every assembly namespace an `open` brought in (EX-2,
    /// [`ResolvedFile::open_extension_namespaces`]). A referenced-assembly extension
    /// declared in any of these is in scope — an enclosing namespace needs no
    /// `open`, an `open`ed one is opened — so the assembly-side gate is asked the
    /// same query about all of them per call.
    in_scope_namespaces: Vec<Vec<String>>,
}

/// Why an extension member could affect overload resolution for this call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateInput {
    /// A project file may declare extensions whose names we couldn't determine.
    ProjectUnknowable(NamesUnknowable),
    /// A possible extension in the project has the requested name.
    ProjectName,
    /// An `open` could introduce extensions we can't list.
    OpenNotEnumerated,
    /// A referenced assembly may supply an extension with this name in the
    /// current scope.
    AssemblyInScope,
}

impl ExtensionScope {
    pub(crate) fn of(resolved: &ResolvedFile) -> ExtensionScope {
        // The root must be included explicitly — `namespace_paths` omits it, and it
        // is always in scope (so `module M` sees a global `[<Extension>]`). The
        // file's explicit `open <namespace>` targets (EX-2) join it: opening a
        // namespace makes its extensions in-scope exactly as an enclosing namespace
        // does, so the same per-namespace query serves both.
        let in_scope_namespaces = std::iter::once(Vec::new())
            .chain(resolved.namespace_paths().iter().cloned())
            .chain(resolved.open_extension_namespaces().iter().cloned())
            .collect();
        let mut project = resolved.preceding_extension_names().clone();
        project.absorb(&resolved.extension_names());
        ExtensionScope {
            project,
            unenumerated_open: resolved.opens_unenumerated(),
            in_scope_namespaces,
        }
    }

    /// Which input, if any, declines a call of an extension member **named
    /// `name`** in the file: `None` exactly when every source
    /// provably lacks the name, the precondition for committing an intrinsic
    /// overload of that name. `is_static` selects the call shape, since FCS
    /// takes only *instance* extensions into a value receiver's group and only
    /// *static* ones into a type-qualified call's.
    pub(crate) fn decline(
        &self,
        assemblies: ExtensionView<'_>,
        name: &str,
        is_static: bool,
    ) -> Option<GateInput> {
        if let Some(why) = self.project.unknowable() {
            return Some(GateInput::ProjectUnknowable(why));
        }
        if self.project.may_have(name, is_static) {
            return Some(GateInput::ProjectName);
        }
        // An `open` the gate cannot enumerate may bring any extension the
        // assemblies declare (the project's are bounded above), so it
        // declines only a name some assembly may declare somewhere.
        if self.unenumerated_open && assemblies.extension_named_anywhere(name, is_static) {
            return Some(GateInput::OpenNotEnumerated);
        }
        if assemblies.extension_named_in_scope(&self.in_scope_namespaces, name, is_static) {
            return Some(GateInput::AssemblyInScope);
        }
        None
    }

    /// Whether an extension member named `name` is provably absent from the
    /// file's in-scope extension surface ([`Self::decline`] finds no input).
    pub(crate) fn absent(
        &self,
        assemblies: ExtensionView<'_>,
        name: &str,
        is_static: bool,
    ) -> bool {
        self.decline(assemblies, name, is_static).is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::{ExtensionScope, GateInput};
    use crate::AssemblyEnv;
    use crate::assembly_env::{AbbreviationVisibility, AssemblyProjectionInput, ExistenceInput};
    use crate::resolve::{ExtensionNames, NamesUnknowable};
    use borzoi_assembly::{
        ExistenceIndex, ExtensionRow, IlTypeRow, IlVisibility, IndexLayer, PickleLayer,
        PickledEntityKind, PickledEntityRow,
    };
    use proptest::prelude::*;

    #[test]
    fn extension_scope_decline_decision_logic() {
        // With an empty env (no referenced assembly can contribute anything)
        // and no project source, every name is absent.
        let env = AssemblyEnv::default();
        let extension_free = ExtensionScope::default();
        assert_eq!(
            extension_free.decline(env.extension_view(), "Substring", false),
            None
        );
        assert_eq!(
            extension_free.decline(env.extension_view(), "Compare", true),
            None
        );

        // Project names decline their own name, and only it.
        let mut instance = crate::hash::HashSet::default();
        instance.insert("Substring".to_string());
        let named = ExtensionScope {
            project: ExtensionNames::Known {
                instance,
                statics: crate::hash::HashSet::default(),
            },
            ..ExtensionScope::default()
        };
        assert_eq!(
            named.decline(env.extension_view(), "Substring", false),
            Some(GateInput::ProjectName)
        );
        assert_eq!(
            named.decline(env.extension_view(), "Substring", true),
            None,
            "an instance name"
        );
        assert_eq!(named.decline(env.extension_view(), "Trim", false), None);

        // Unknowable project names decline every name, saying why.
        let unknowable = ExtensionScope {
            project: ExtensionNames::Unknowable(NamesUnknowable::HashReference),
            ..ExtensionScope::default()
        };
        assert_eq!(
            unknowable.decline(env.extension_view(), "NoSourceDeclaresThis", false),
            Some(GateInput::ProjectUnknowable(NamesUnknowable::HashReference))
        );

        // An `open` the resolver does not enumerate declines a name some
        // assembly may declare an extension of, and only that: with no
        // assembly the universe is empty, and a synthetic env (its entities
        // the truth, no index) may hold any name.
        let unenumerated = ExtensionScope {
            unenumerated_open: true,
            ..ExtensionScope::default()
        };
        assert_eq!(
            unenumerated.decline(env.extension_view(), "NoSourceDeclaresThis", false),
            None
        );
        let synthetic = AssemblyEnv::from_entities(Vec::new());
        assert_eq!(
            unenumerated.decline(synthetic.extension_view(), "NoSourceDeclaresThis", false),
            Some(GateInput::OpenNotEnumerated)
        );
    }

    /// The names a project may declare an extension member of: each spelling
    /// is its own name there, accessor prefix and all.
    const PROJECT_NAMES: [&str; 3] = ["Alpha", "Beta", "get_Alpha"];

    /// The spellings an assembly row may list: plain names and each accessor
    /// spelling of them, each of which a call may reach by the others.
    const ROW_NAMES: [&str; 6] = [
        "Alpha",
        "get_Alpha",
        "set_Alpha",
        "Beta",
        "add_Beta",
        "remove_Beta",
    ];

    /// The names a call asks about: each row spelling, and a name nothing
    /// declares in any spelling.
    const QUERIED: [&str; 7] = [
        "Alpha",
        "get_Alpha",
        "set_Alpha",
        "Beta",
        "add_Beta",
        "remove_Beta",
        "Gamma",
    ];

    /// The accessor spellings F# compiles a property or event to.
    const ACCESSORS: [&str; 4] = ["get_", "set_", "add_", "remove_"];

    /// The namespaces an assembly row may declare its member in. None is one
    /// of the FSharp.Core namespaces the env opens implicitly.
    const ROW_NAMESPACES: [&[&str]; 4] = [&[], &["X"], &["X", "Y"], &["Z"]];

    /// The enclosing entities, by logical name, a pickle row's val may sit
    /// in: directly in a namespace fragment, in an entity `T`, in an entity
    /// `Inner` nested in it, or in an `Inner` nested in a module whose source
    /// name is `TModule`.
    const PICKLE_ENCLOSINGS: [&[&str]; 4] = [&[], &["T"], &["T", "Inner"], &["TModule", "Inner"]];

    /// The enclosing types, by metadata name, a `TypeDef` row's method may
    /// sit in: `T`, `Inner` nested in it, `Inner` nested in a module's
    /// compiled class `TModule`, or a generic ``T`1``.
    const TYPEDEF_ENCLOSINGS: [&[&str]; 4] =
        [&["T"], &["T", "Inner"], &["TModule", "Inner"], &["T`1"]];

    /// The paths a scope may hold: every row namespace, the containers `T`
    /// and `T.Inner` in `X` (each of which reaches only the rows inside it),
    /// `T` by its compiled module name, and a namespace no row declares in.
    const SCOPE_PATHS: [&[&str]; 8] = [
        &[],
        &["X"],
        &["X", "Y"],
        &["Z"],
        &["X", "T"],
        &["X", "TModule"],
        &["X", "T", "Inner"],
        &["W"],
    ];

    const REASONS: [NamesUnknowable; 6] = [
        NamesUnknowable::AugmentationMemberName,
        NamesUnknowable::AttributedMemberName,
        NamesUnknowable::AttributeShape,
        NamesUnknowable::AttributedAbbreviation,
        NamesUnknowable::Recovered,
        NamesUnknowable::HashReference,
    ];

    fn segments(path: &[&str]) -> Vec<String> {
        path.iter().map(|s| (*s).to_string()).collect()
    }

    /// `path` with each segment as the gate compares it: without a generic
    /// arity, and a module's compiled name (`TModule`) read as its source
    /// name.
    fn canonical(path: &[String]) -> Vec<String> {
        path.iter()
            .map(|segment| {
                let bare = segment.split('`').next().unwrap_or(segment);
                match bare.strip_suffix("Module") {
                    Some(stem) if !stem.is_empty() => stem.to_string(),
                    _ => bare.to_string(),
                }
            })
            .collect()
    }

    /// Every spelling a call of `name` may reach a member by: the name, the
    /// name without an accessor prefix, and each accessor spelling of that.
    fn spellings(name: &str) -> Vec<String> {
        let bare = ACCESSORS
            .iter()
            .find_map(|p| name.strip_prefix(p))
            .unwrap_or(name);
        let mut all = vec![name.to_string(), bare.to_string()];
        all.extend(ACCESSORS.iter().map(|p| format!("{p}{bare}")));
        all
    }

    /// One member an assembly's index marks as a possible extension.
    #[derive(Clone, Debug)]
    struct Row {
        layer: IndexLayer,
        namespace: &'static [&'static str],
        enclosing: &'static [&'static str],
        names: Vec<&'static str>,
        /// `Some(true)` instance, `Some(false)` static, `None` C#-style (and
        /// every `TypeDef` row).
        instance: Option<bool>,
    }

    impl Row {
        fn extension_row(&self) -> ExtensionRow {
            let mut names = segments(&self.names);
            names.sort();
            names.dedup();
            ExtensionRow {
                layer: self.layer,
                namespace: segments(self.namespace),
                enclosing: segments(self.enclosing),
                names,
                instance: self.instance,
            }
        }

        /// The namespace followed by the enclosing entities.
        fn container(&self) -> Vec<String> {
            let mut path = segments(self.namespace);
            path.extend(segments(self.enclosing));
            path
        }

        /// Whether a call of `name` and shape `is_static` may reach it.
        fn joins(&self, name: &str, is_static: bool) -> bool {
            let spellings = spellings(name);
            self.names.iter().any(|n| spellings.iter().any(|s| s == n))
                && self.instance.is_none_or(|i| i != is_static)
        }

        /// Whether `path` in a scope brings it: the namespace itself, or a
        /// container under the namespace that holds the row, each compared
        /// by its canonical spelling.
        fn in_scope_through(&self, path: &[String]) -> bool {
            let path = canonical(path);
            let namespace = canonical(&segments(self.namespace));
            path == namespace
                || (path.len() > namespace.len() && canonical(&self.container()).starts_with(&path))
        }
    }

    /// What the referenced assemblies are.
    #[derive(Clone, Debug)]
    enum Assemblies {
        /// One F# assembly whose index reads, holding these rows of either
        /// layer.
        Index(Vec<Row>),
        /// One F# assembly whose metadata reads, holding these `TypeDef`
        /// rows, but whose signature does not: what it declares beyond them
        /// is unknown, so it may hold anything.
        SignatureUnread(Vec<Row>),
        /// One assembly whose index could not be read: it may hold anything.
        Unread,
        /// A synthetic env with no entities: it may hold anything anywhere,
        /// and nothing in scope.
        Synthetic,
    }

    impl Assemblies {
        fn build(&self) -> AssemblyEnv {
            let existence = match self {
                Assemblies::Synthetic => return AssemblyEnv::from_entities(Vec::new()),
                Assemblies::Unread => ExistenceInput::Unread,
                Assemblies::Index(rows) => ExistenceInput::Read(ExistenceIndex {
                    il: Self::type_defs(rows),
                    pickle: PickleLayer::Read {
                        rows: Self::pickled_entities(rows),
                        strings: Default::default(),
                    },
                    extensions: rows.iter().map(Row::extension_row).collect(),
                    may_have_unlisted_types: false,
                }),
                Assemblies::SignatureUnread(rows) => {
                    assert!(rows.iter().all(|row| row.layer == IndexLayer::TypeDef));
                    // An unreadable pickle contributes no rows.
                    ExistenceInput::Read(ExistenceIndex {
                        il: Self::type_defs(rows),
                        pickle: PickleLayer::Unreadable("no signature resource".to_string()),
                        extensions: rows.iter().map(Row::extension_row).collect(),
                        may_have_unlisted_types: false,
                    })
                }
            };
            AssemblyEnv::from_assemblies_with_projection_knowability(vec![
                AssemblyProjectionInput {
                    existence,
                    path: std::path::PathBuf::from("Lib.dll"),
                    roots: Vec::new(),
                    abbreviation_visibility: AbbreviationVisibility::Modelled,
                    extension_index_unknowable: false,
                    signature_non_authoritative: false,
                    auto_opens: Vec::new(),
                    manifest_identity: None,
                    type_forwarders: Vec::new(),
                    doc_id_dialect: None,
                    has_assembly_references: None,
                    qualified_names: None,
                    grants: Vec::new(),
                },
            ])
        }

        /// The `TypeDef` rows that declare the `TypeDef` layer's rows: each
        /// enclosing type, public, the innermost marked `[<Extension>]`.
        fn type_defs(rows: &[Row]) -> Vec<IlTypeRow> {
            let mut types = Vec::new();
            for row in rows.iter().filter(|row| row.layer == IndexLayer::TypeDef) {
                for k in 1..=row.enclosing.len() {
                    types.push(IlTypeRow {
                        namespace: segments(row.namespace),
                        enclosing: segments(&row.enclosing[..k - 1]),
                        name: row.enclosing[k - 1].to_string(),
                        visibility: if k == 1 {
                            IlVisibility::Public
                        } else {
                            IlVisibility::NestedPublic
                        },
                        auto_open: false,
                        extension: k == row.enclosing.len(),
                        unreadable_attribute: false,
                    });
                }
            }
            types.sort();
            types.dedup();
            types
        }

        /// The pickle's entities that declare the pickle layer's rows: each
        /// namespace fragment and each enclosing entity (all modules, the
        /// gate reading a row's container by its path alone), none of them
        /// an auto-open or an abbreviation.
        fn pickled_entities(rows: &[Row]) -> Vec<PickledEntityRow> {
            let mut entities = Vec::new();
            for row in rows.iter().filter(|row| row.layer == IndexLayer::Pickle) {
                for k in 1..=row.namespace.len() {
                    entities.push(PickledEntityRow {
                        namespace: segments(&row.namespace[..k - 1]),
                        enclosing: Vec::new(),
                        logical_name: row.namespace[k - 1].to_string(),
                        compiled_name: row.namespace[k - 1].to_string(),
                        kind: PickledEntityKind::Namespace,
                        public: true,
                        auto_open: false,
                        extension: false,
                        union_cases: Vec::new(),
                        values: Vec::new(),
                    });
                }
                for k in 1..=row.enclosing.len() {
                    entities.push(PickledEntityRow {
                        namespace: segments(row.namespace),
                        enclosing: segments(&row.enclosing[..k - 1]),
                        logical_name: row.enclosing[k - 1].to_string(),
                        compiled_name: row.enclosing[k - 1].to_string(),
                        kind: PickledEntityKind::Module,
                        public: true,
                        auto_open: false,
                        extension: false,
                        union_cases: Vec::new(),
                        values: Vec::new(),
                    });
                }
            }
            entities.sort();
            entities.dedup();
            entities
        }

        /// Whether some assembly may declare an extension `name` of the
        /// shape anywhere.
        fn anywhere(&self, name: &str, is_static: bool) -> bool {
            match self {
                Assemblies::Index(rows) => rows.iter().any(|r| r.joins(name, is_static)),
                Assemblies::SignatureUnread(_) | Assemblies::Unread | Assemblies::Synthetic => true,
            }
        }

        /// Whether one is in scope through `paths`.
        fn in_scope(&self, paths: &[Vec<String>], name: &str, is_static: bool) -> bool {
            match self {
                Assemblies::Index(rows) => rows.iter().any(|r| {
                    r.joins(name, is_static) && paths.iter().any(|p| r.in_scope_through(p))
                }),
                Assemblies::SignatureUnread(_) | Assemblies::Unread => true,
                Assemblies::Synthetic => false,
            }
        }
    }

    /// The gate's design: the first input, in the order project reasons,
    /// project names, an unenumerated `open`, the assemblies in scope, that
    /// declines a call of `name`.
    fn expected(
        scope: &ExtensionScope,
        assemblies: &Assemblies,
        name: &str,
        is_static: bool,
    ) -> Option<GateInput> {
        match &scope.project {
            ExtensionNames::Unknowable(why) => Some(GateInput::ProjectUnknowable(*why)),
            ExtensionNames::Known { instance, statics } => {
                let declared = if is_static { statics } else { instance };
                if declared.contains(name) {
                    Some(GateInput::ProjectName)
                } else if scope.unenumerated_open && assemblies.anywhere(name, is_static) {
                    Some(GateInput::OpenNotEnumerated)
                } else if assemblies.in_scope(&scope.in_scope_namespaces, name, is_static) {
                    Some(GateInput::AssemblyInScope)
                } else {
                    None
                }
            }
        }
    }

    /// A pickle row: a val of either shape, or C#-style, by logical names.
    fn pickle_row() -> impl Strategy<Value = Row> {
        (
            proptest::sample::select(ROW_NAMESPACES.to_vec()),
            proptest::sample::select(PICKLE_ENCLOSINGS.to_vec()),
            proptest::sample::subsequence(ROW_NAMES.to_vec(), 1..=2),
            proptest::sample::select(vec![Some(true), Some(false), None]),
        )
            .prop_map(|(namespace, enclosing, names, instance)| Row {
                layer: IndexLayer::Pickle,
                namespace,
                enclosing,
                names,
                instance,
            })
    }

    /// A `TypeDef` row: a method in a type, by metadata names, of no known
    /// shape.
    fn type_def_row() -> impl Strategy<Value = Row> {
        (
            proptest::sample::select(ROW_NAMESPACES.to_vec()),
            proptest::sample::select(TYPEDEF_ENCLOSINGS.to_vec()),
            proptest::sample::subsequence(ROW_NAMES.to_vec(), 1..=2),
        )
            .prop_map(|(namespace, enclosing, names)| Row {
                layer: IndexLayer::TypeDef,
                namespace,
                enclosing,
                names,
                instance: None,
            })
    }

    fn assemblies() -> impl Strategy<Value = Assemblies> {
        prop_oneof![
            8 => prop::collection::vec(prop_oneof![pickle_row(), type_def_row()], 0..4)
                .prop_map(Assemblies::Index),
            1 => prop::collection::vec(type_def_row(), 0..3).prop_map(Assemblies::SignatureUnread),
            1 => Just(Assemblies::Unread),
            1 => Just(Assemblies::Synthetic),
        ]
    }

    fn project() -> impl Strategy<Value = ExtensionNames> {
        let set = || {
            proptest::sample::subsequence(PROJECT_NAMES.to_vec(), 0..=PROJECT_NAMES.len()).prop_map(
                |n| {
                    n.into_iter()
                        .map(str::to_string)
                        .collect::<crate::hash::HashSet<String>>()
                },
            )
        };
        prop_oneof![
            3 => (set(), set()).prop_map(|(instance, statics)| ExtensionNames::Known {
                instance,
                statics,
            }),
            1 => proptest::sample::select(REASONS.to_vec()).prop_map(ExtensionNames::Unknowable),
        ]
    }

    /// The fields of an [`ExtensionScope`], which has no `Debug` of its own.
    fn scope() -> impl Strategy<Value = (ExtensionNames, bool, Vec<Vec<String>>)> {
        (
            project(),
            any::<bool>(),
            proptest::sample::subsequence(SCOPE_PATHS.to_vec(), 0..=SCOPE_PATHS.len())
                .prop_map(|paths| paths.into_iter().map(segments).collect()),
        )
    }

    proptest! {
        /// [`ExtensionScope::decline`] names the first input, in the gate's
        /// order, that declines a call of the name and shape asked, and
        /// [`ExtensionScope::absent`] holds exactly when none does: over
        /// every kind of project source (names of either shape, each reason
        /// none is known), an unenumerated `open` or none, and assemblies
        /// whose index holds pickle extensions of each shape and `TypeDef`
        /// ones, by plain and every accessor spelling, in and out of the
        /// scope's namespaces and the entities nested in them (each spelled
        /// plainly, with a generic arity or by a module's compiled name), or
        /// whose signature is unread beside readable `TypeDef` extensions, or
        /// whose whole index is unread, or a synthetic env with no entities.
        #[test]
        fn the_gate_declines_on_the_first_input_that_may_hold_the_name(
            (project, unenumerated_open, in_scope_namespaces) in scope(),
            assemblies in assemblies(),
        ) {
            let scope = ExtensionScope {
                project,
                unenumerated_open,
                in_scope_namespaces,
            };
            let env = assemblies.build();
            for name in QUERIED {
                for is_static in [false, true] {
                    let want = expected(&scope, &assemblies, name, is_static);
                    prop_assert_eq!(
                        scope.decline(env.extension_view(), name, is_static),
                        want,
                        "{} (static: {})", name, is_static
                    );
                    prop_assert_eq!(
                        scope.absent(env.extension_view(), name, is_static),
                        want.is_none(),
                        "{} (static: {})", name, is_static
                    );
                }
            }
        }
    }
}
