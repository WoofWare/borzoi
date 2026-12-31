//! `define_constants_uncertain` and content the walk did not enter (#843,
//! #862).
//!
//! Content the walk could not see may write `DefineConstants`, or import a
//! user file that does. No later read need see it: the hidden write may be the
//! last one, and a `<DefineConstants>$(DefineConstants);B</DefineConstants>`
//! append's read of its own name is exempt from doubting the define set. So
//! once the walk has passed such content the define set is never certain, in
//! an SDK file as in a user's, and the exemption ends there too. Each shape's MSBuild value is in its test's docs (dotnet
//! 10.0.401); `tests/all/fsproj_sdk_import_graph_generative_diff.rs` grades the
//! define set against the oracle on generated import graphs.

use super::*;
use tempfile::TempDir;

/// A gate MSBuild takes and the walk cannot decide: it computes no property
/// function.
const UNDECIDED: &str = "'É' == 'é'";

/// Parse `proj/Demo.fsproj`, whose body is `body`, against the SDK `MySdk`
/// with the given `Sdk.props` and `Sdk.targets`. `user` are further files,
/// relative to `proj`, and `sdk_extra` files beside the SDK's two.
fn parse_project(
    sdk_props: &str,
    sdk_targets: &str,
    sdk_extra: &[(&str, &str)],
    user: &[(&str, &str)],
    body: &str,
) -> ParsedProject {
    let tmp = TempDir::new().unwrap();
    let (root, props, targets) =
        write_synthetic_sdk_with_extras(tmp.path(), "MySdk", sdk_props, sdk_targets, sdk_extra);
    let proj = tmp.path().join("proj");
    for (name, text) in user {
        write_at(&proj, name, text);
    }
    let project_path = write_at(
        &proj,
        "Demo.fsproj",
        &format!("<Project Sdk=\"MySdk\">\n{body}\n</Project>"),
    );
    parse_file_with_sdk(&project_path, |name| {
        if name == "MySdk" {
            Ok(SdkPaths {
                root: root.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    })
}

/// Assert the walk hid content and withdrew the define set for it, with a
/// cause naming the hidden content.
#[track_caller]
fn assert_withdrawn(parsed: &ParsedProject, msbuild: &str) {
    assert!(
        parsed.hidden_content.is_some(),
        "the shape must hide content from the walk"
    );
    assert!(
        parsed.define_constants_uncertain,
        "MSBuild's DefineConstants is `{msbuild}`; the walk published {:?} as certain",
        parsed.define_constants
    );
    assert!(
        parsed
            .define_constants_uncertainties
            .iter()
            .any(|cause| matches!(
                cause.kind,
                DefineConstantsUncertaintyCauseKind::HiddenContent(_)
            )),
        "no cause names the hidden content: {:?}",
        parsed.define_constants_uncertainties
    );
}

const APPEND_FOO: &str = "<Project><PropertyGroup><DefineConstants>$(DefineConstants);FOO</DefineConstants></PropertyGroup></Project>";

/// #843: a user file imported under a gate the walk cannot decide defines `A`,
/// and the body appends `B` to it. MSBuild's value is `A;B`; the self-append's
/// read of `$(DefineConstants)` must not let the walk publish `["B"]`.
#[test]
fn an_undecided_user_import_hides_the_define_the_body_appends_to() {
    let tmp = TempDir::new().unwrap();
    write_at(
        tmp.path(),
        "Other.props",
        "<Project><PropertyGroup><DefineConstants>A</DefineConstants></PropertyGroup></Project>",
    );
    let source = format!(
        r#"<Project>
  <Import Project="Other.props" Condition="{UNDECIDED}" />
  <PropertyGroup><DefineConstants>$(DefineConstants);B</DefineConstants></PropertyGroup>
</Project>"#
    );
    let project_path = write_at(tmp.path(), "Demo.fsproj", &source);
    let parsed = parse(&project_path, &source);
    assert_withdrawn(&parsed, "A;B");
    // The append's own read doubts the set too: it is not the SDK-free view
    // once hidden content may have written the name.
    assert!(
        parsed
            .define_constants_uncertainties
            .iter()
            .any(|cause| cause.kind
                == DefineConstantsUncertaintyCauseKind::Diagnostic(
                    DiagnosticKind::UndefinedProperty {
                        name: "DefineConstants".to_string()
                    }
                )),
        "the append's read was exempted: {:?}",
        parsed.define_constants_uncertainties
    );
}

/// The environment names `DefineConstants` in two spellings with different
/// values, so promotion binds neither, and the walk reads it as undefined.
/// MSBuild holds one of them: with `DefineConstants=A` and
/// `DEFINECONSTANTS=C`, its value is `A;B`. The append's read is not the
/// SDK-free view, so it doubts the set.
#[test]
fn an_append_to_a_define_the_environment_holds_unseen_makes_defines_uncertain() {
    let tmp = TempDir::new().unwrap();
    let source = "<Project><PropertyGroup><DefineConstants>$(DefineConstants);B</DefineConstants></PropertyGroup></Project>";
    let project_path = canon(&write_at(tmp.path(), "Demo.fsproj", source));
    let environment: HashMap<String, String> = [("DefineConstants", "A"), ("DEFINECONSTANTS", "C")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let parsed = sound(&project_path, |through| {
        through
            .evaluate(
                source,
                &project_path,
                &HashMap::new(),
                &environment,
                None,
                None,
            )
            .expect("well-formed XML parses")
    });
    assert!(
        parsed.define_constants_uncertain,
        "MSBuild's DefineConstants is `A;B`; the walk published {:?} as certain",
        parsed.define_constants
    );
}

/// #862: the hidden user file is the last writer, so no later read sees what
/// it wrote. MSBuild's value is `;FOO`.
#[test]
fn an_undecided_user_import_that_appends_a_define_makes_defines_uncertain() {
    let tmp = TempDir::new().unwrap();
    write_at(tmp.path(), "d.props", APPEND_FOO);
    let source = format!(
        r#"<Project>
  <Import Project="$(MSBuildProjectDirectory)/d.props" Condition="{UNDECIDED}" />
</Project>"#
    );
    let project_path = write_at(tmp.path(), "Demo.fsproj", &source);
    let parsed = parse(&project_path, &source);
    assert_withdrawn(&parsed, ";FOO");
}

/// #862 through the SDK: `Sdk.props` imports the user's file under the
/// undecided gate. MSBuild's value is `;FOO`. That the hidden import sits in an
/// SDK file says nothing of the file it reaches.
#[test]
fn an_undecided_sdk_import_of_a_user_file_makes_defines_uncertain() {
    let parsed = parse_project(
        &format!(
            r#"<Project>
  <Import Project="$(MSBuildProjectDirectory)/d.props" Condition="{UNDECIDED}" />
</Project>"#
        ),
        "<Project/>",
        &[],
        &[("d.props", APPEND_FOO)],
        "",
    );
    assert_withdrawn(&parsed, ";FOO");
}

/// The same after the body, from `Sdk.targets`, with the body's own append:
/// MSBuild's value is `;B;FOO`.
#[test]
fn an_undecided_sdk_import_after_the_body_makes_defines_uncertain() {
    let parsed = parse_project(
        "<Project/>",
        &format!(
            r#"<Project>
  <Import Project="$(MSBuildProjectDirectory)/d.props" Condition="{UNDECIDED}" />
</Project>"#
        ),
        &[],
        &[("d.props", APPEND_FOO)],
        "<PropertyGroup><DefineConstants>$(DefineConstants);B</DefineConstants></PropertyGroup>",
    );
    assert_withdrawn(&parsed, ";B;FOO");
}

/// Hidden content inside the SDK withdraws the set too: a file beside the
/// SDK's own may import a user file, so where the hidden import sits proves
/// nothing about what it reaches. Here it writes the define itself, and
/// MSBuild's value is `;FOO`.
#[test]
fn an_undecided_import_of_an_sdk_file_makes_defines_uncertain() {
    let parsed = parse_project(
        &format!(
            r#"<Project>
  <Import Project="$(MSBuildThisFileDirectory)Via.props" Condition="{UNDECIDED}" />
</Project>"#
        ),
        "<Project/>",
        &[("Via.props", APPEND_FOO)],
        &[],
        "",
    );
    assert_withdrawn(&parsed, ";FOO");
}

/// The same with the gate on an `<ImportGroup>`.
#[test]
fn an_undecided_import_group_makes_defines_uncertain() {
    let parsed = parse_project(
        &format!(
            r#"<Project>
  <ImportGroup Condition="{UNDECIDED}">
    <Import Project="$(MSBuildProjectDirectory)/d.props" />
  </ImportGroup>
</Project>"#
        ),
        "<Project/>",
        &[],
        &[("d.props", APPEND_FOO)],
        "",
    );
    assert_withdrawn(&parsed, ";FOO");
}

/// An import the walk cannot follow at all (a missing SDK) hides content as
/// surely as an undecided gate.
#[test]
fn an_unresolved_sdk_import_makes_defines_uncertain() {
    let parsed = parse_project(
        r#"<Project><Import Project="Sdk.props" Sdk="Missing" /></Project>"#,
        "<Project/>",
        &[],
        &[],
        "<PropertyGroup><DefineConstants>$(DefineConstants);B</DefineConstants></PropertyGroup>",
    );
    assert!(parsed.hidden_content.is_some());
    assert!(
        parsed.define_constants_uncertain,
        "the missing SDK may define anything; the walk published {:?} as certain",
        parsed.define_constants
    );
}

/// The append idiom stays certain when the walk saw everything: the self-read
/// of an undefined `DefineConstants` is the project's own view, without the
/// defines the SDK adds in targets (`ParsedProject::define_constants_uncertain`).
/// MSBuild's evaluated value is `;B`.
#[test]
fn the_append_idiom_stays_certain_when_nothing_is_hidden() {
    let parsed = parse_project(
        "<Project/>",
        "<Project/>",
        &[],
        &[],
        "<PropertyGroup><DefineConstants>$(DefineConstants);B</DefineConstants></PropertyGroup>",
    );
    assert!(parsed.hidden_content.is_none());
    assert!(
        !parsed.define_constants_uncertain,
        "{:?}",
        parsed.define_constants_uncertainties
    );
    assert_eq!(parsed.define_constants, vec!["B".to_string()]);
}

/// A list that reads itself is certain only where each read is a whole
/// `;`-separated fragment of the new one: while the list is undefined, and
/// again once an append has written it. What the walk holds lacks the SDK's
/// symbols, so anything else may build a wrong symbol from what is missing.
/// `define_list_generative_diff` holds the rule to MSBuild over the real SDK,
/// and `fsc_defines_grid` to real builds.
#[test]
fn a_list_reads_itself_only_as_whole_fragments() {
    let certain = |writes: &[&str]| {
        let writes: String = writes
            .iter()
            .map(|value| format!("<DefineConstants>{value}</DefineConstants>"))
            .collect();
        let body = format!("<PropertyGroup>{writes}</PropertyGroup>");
        !parse_project("<Project/>", "<Project/>", &[], &[], &body).define_constants_uncertain
    };
    for (value, whole) in [
        ("$(DefineConstants);FOO", true),
        ("FOO;$(defineconstants)", true),
        ("FOO; $(DefineConstants)\n;BAR", true),
        ("$(DefineConstants);$(DefineConstants)", true),
        ("$(DefineConstants)", true),
        ("FOO", true),
        ("", true),
        ("$(DefineConstants)FOO", false),
        ("FOO$(DefineConstants)", false),
        ("$(DefineConstants),FOO", false),
        ("$(DefineConstants) FOO", false),
        ("$(DefineConstants)%3bFOO", false),
        ("$(DefineConstants)%20;FOO", false),
        ("$(DefineConstants)$(DefineConstants)", false),
        ("$( DefineConstants );FOO", false),
        ("$(DefineConstants);$(DefineConstants)FOO", false),
        ("$(DefineConstants.TrimStart(';'));FOO", false),
        ("$(DefineConstants.Split(';')[0])", false),
        (
            "$([MSBuild]::ValueOrDefault('$(DefineConstants)', 'FOO'))",
            false,
        ),
        (
            "$([MSBuild]::ValueOrDefault(';$(DefineConstants);', 'FOO'))",
            false,
        ),
    ] {
        assert_eq!(certain(&[value]), whole, "{value}");
        assert_eq!(
            certain(&["$(DefineConstants);MINE", value]),
            whole,
            "after an append: {value}"
        );
        // A list the project set outright holds nothing of the SDK's. (A
        // padded reference the walk does not read at all.)
        if !value.contains("$( ") {
            assert!(certain(&["MINE", value]), "after an overwrite: {value}");
        }
    }
}

/// A list doubted once is not reported again at each later write that reads
/// it: the root repeated would be as long as the condition it names.
#[test]
fn a_doubted_list_is_reported_once_however_often_it_is_read() {
    let causes = |writes: usize| {
        let gate = format!("{} {UNDECIDED}", " ".repeat(2_000));
        let body = format!(
            "<PropertyGroup><DefineConstants Condition=\"{gate}\">A</DefineConstants>{}\
             </PropertyGroup>",
            "<DefineConstants>$(DefineConstants)X</DefineConstants>".repeat(writes)
        );
        let parsed = parse_project("<Project/>", "<Project/>", &[], &[], &body);
        assert!(parsed.define_constants_uncertain);
        (
            parsed.define_constants_uncertainties.len(),
            parsed.diagnostics.len(),
        )
    };
    assert_eq!(causes(2), causes(200));
}

/// The one undecided write of the list an SDK may make without doubting it is
/// the F# SDK's of `TRACE`, told by its whole shape. Any other `<Choose>` that
/// may write the list, in an SDK's files as in a project's, doubts it: MSBuild
/// may add a symbol the walk does not hold.
#[test]
fn only_the_sdk_s_own_choose_of_trace_leaves_the_list_certain() {
    // Verbatim from `Microsoft.FSharp.NetSdk.props`, SDK 10.0.401.
    const TRACE: &str = r#"<Choose>
    <When Condition="'$(DefineConstants)' == '' ">
      <PropertyGroup>
        <DefineConstants>TRACE</DefineConstants>
      </PropertyGroup>
    </When>
    <Otherwise>
      <PropertyGroup>
        <DefineConstants>$(DefineConstants);TRACE</DefineConstants>
      </PropertyGroup>
    </Otherwise>
  </Choose>"#;
    let otherwise = "<DefineConstants>$(DefineConstants);TRACE</DefineConstants>";
    let gate = "'$(DefineConstants)' == '' ";
    let variants = [
        (TRACE.to_string(), true),
        // Another symbol, in either branch.
        (TRACE.replace(">TRACE<", ">CHECKED<"), false),
        (TRACE.replace(";TRACE<", ";CHECKED<"), false),
        (TRACE.replace(";TRACE<", ";TRACE;CHECKED<"), false),
        // The list dropped, or another write beside it.
        (TRACE.replace("$(DefineConstants);TRACE", "TRACE"), false),
        (
            TRACE.replace(otherwise, &format!("{otherwise}<Other>x</Other>")),
            false,
        ),
        (
            TRACE.replace(otherwise, &format!("{otherwise}{otherwise}")),
            false,
        ),
        // Another gate, on the group, the write or the branch, or another
        // branch.
        (
            TRACE.replace(gate, "$(DefineConstants.Contains('DEBUG'))"),
            false,
        ),
        (
            TRACE.replacen(
                "<PropertyGroup>",
                "<PropertyGroup Condition=\"'$(Configuration)' == 'Debug'\">",
                1,
            ),
            false,
        ),
        (
            TRACE.replace(
                "<DefineConstants>TRACE",
                "<DefineConstants Condition=\"'$(Configuration)' == 'Debug'\">TRACE",
            ),
            false,
        ),
        (
            TRACE.replace(
                "<Otherwise>",
                "<When Condition=\"'$(Configuration)' == 'Debug'\"><PropertyGroup>\
                 <DefineConstants>CHECKED</DefineConstants></PropertyGroup></When><Otherwise>",
            ),
            false,
        ),
        (
            TRACE[..TRACE.find("<Otherwise>").expect("the block has one")].to_string()
                + "</Choose>",
            false,
        ),
    ];
    for (choose, certain) in &variants {
        for (props, targets) in [(choose.as_str(), ""), ("", choose.as_str())] {
            let parsed = parse_project(
                &format!("<Project>{props}</Project>"),
                &format!("<Project>{targets}</Project>"),
                &[],
                &[],
                "<PropertyGroup><DefineConstants>$(DefineConstants);MINE</DefineConstants>\
                 </PropertyGroup>",
            );
            assert_eq!(!parsed.define_constants_uncertain, *certain, "{choose}");
        }
    }
    // The same block of the project's own is a write of the project's.
    let parsed = parse_project("<Project/>", "<Project/>", &[], &[], TRACE);
    assert!(parsed.define_constants_uncertain);
}

/// With `DisableDiagnosticTracing` on, a target rewrites the list before the
/// compile, so what the evaluation holds is withdrawn; off, unset or empty, it
/// stands. MSBuild compares the switch to `true` as a boolean.
#[test]
fn a_list_diagnostic_tracing_is_taken_out_of_is_doubted() {
    for (switch, certain) in [
        ("", true),
        (
            "<DisableDiagnosticTracing>false</DisableDiagnosticTracing>",
            true,
        ),
        (
            "<DisableDiagnosticTracing></DisableDiagnosticTracing>",
            true,
        ),
        (
            "<DisableDiagnosticTracing>true</DisableDiagnosticTracing>",
            false,
        ),
        (
            "<DisableDiagnosticTracing>True</DisableDiagnosticTracing>",
            false,
        ),
        (
            "<DisableDiagnosticTracing>on</DisableDiagnosticTracing>",
            false,
        ),
        (
            "<DisableDiagnosticTracing>!false</DisableDiagnosticTracing>",
            false,
        ),
    ] {
        let parsed = parse_project(
            "<Project/>",
            "<Project/>",
            &[],
            &[],
            &format!(
                "<PropertyGroup>{switch}<DefineConstants>MINE</DefineConstants></PropertyGroup>"
            ),
        );
        assert_eq!(!parsed.define_constants_uncertain, certain, "{switch}");
    }
}

/// A target runs after evaluation. If the project has one that sets
/// `DefineConstants`, or that turns on `DisableDiagnosticTracing`, the compiler
/// may receive different symbols from the ones we evaluated.
#[test]
fn a_target_that_sets_the_symbols_makes_them_uncertain() {
    let target = |property: &str| {
        format!(
            "<Target Name=\"Mine\"><PropertyGroup><{property}>true</{property}>\
             </PropertyGroup></Target>"
        )
    };
    for (property, counts) in [
        ("DefineConstants", true),
        ("DisableDiagnosticTracing", true),
        ("Optimize", false),
    ] {
        let parsed = parse_project("<Project/>", "<Project/>", &[], &[], &target(property));
        let causes: Vec<_> = parsed
            .define_constants_uncertainties
            .iter()
            .filter_map(|cause| match &cause.kind {
                crate::DefineConstantsUncertaintyCauseKind::WrittenByTarget {
                    property, ..
                } => Some(*property),
                _ => None,
            })
            .collect();
        let expected: Vec<_> = counts.then_some(property).into_iter().collect();
        assert_eq!(causes, expected);
        assert_eq!(parsed.define_constants_uncertain, counts, "{property}");
    }
    // A task can also set the property. MSBuild decodes escapes in its name.
    let parsed = parse_project(
        "<Project/>",
        "<Project/>",
        &[],
        &[],
        "<Target Name=\"Mine\"><CreateProperty Value=\"X\">\
         <Output TaskParameter=\"Value\" PropertyName=\"Define%43onstants\" />\
         </CreateProperty></Target>",
    );
    assert!(parsed.define_constants_uncertain);
}

/// A project can replace the SDK's `CoreCompile` target, and then pass any
/// symbols it likes to the compiler. Other targets don't make a difference.
#[test]
fn replacing_core_compile_makes_the_symbols_uncertain() {
    for (name, counts) in [
        ("CoreCompile", true),
        ("corecompile", true),
        ("%43oreCompile", true),
        ("BeforeCompile", false),
    ] {
        let target = format!("<Target Name=\"{name}\" />");
        let parsed = parse_project("<Project/>", "<Project/>", &[], &[], &target);
        let replaced = parsed.define_constants_uncertainties.iter().any(|cause| {
            matches!(
                cause.kind,
                crate::DefineConstantsUncertaintyCauseKind::CompileMaybeReplaced { .. }
            )
        });
        assert_eq!(replaced, counts, "{name}");
        assert_eq!(parsed.define_constants_uncertain, counts, "{name}");
    }
}

/// If the target is in an imported file, the cause must say so.
#[test]
fn a_target_in_an_imported_file_has_an_imported_origin() {
    let targets = "<Target Name=\"Mine\"><PropertyGroup><DefineConstants>X</DefineConstants>\
                   </PropertyGroup></Target><Target Name=\"CoreCompile\" />";
    let import = "<Import Project=\"More.targets\" />";
    let more = format!("<Project>{targets}</Project>");
    for (user, body, origin) in [
        (vec![], targets, DiagnosticOrigin::Buffer),
        (
            vec![("More.targets", more.as_str())],
            import,
            DiagnosticOrigin::Imported,
        ),
    ] {
        let parsed = parse_project("<Project/>", "<Project/>", &[], &user, body);
        let origins: Vec<_> = parsed
            .define_constants_uncertainties
            .iter()
            .map(|cause| cause.origin.clone())
            .collect();
        assert_eq!(origins, [origin.clone(), origin], "{body}");
    }
}

/// A project MSBuild rejects has every read withdrawn, the tracing switch's
/// with them, and is doubted for that alone.
#[test]
fn a_rejection_is_not_laid_to_diagnostic_tracing() {
    let parsed = parse_project(
        "<Project/>",
        "<Project/>",
        &[],
        &[],
        "<PropertyGroup><DisableDiagnosticTracing>false</DisableDiagnosticTracing>\
         <DefineConstants>MINE</DefineConstants></PropertyGroup><Target/>",
    );
    let causes: Vec<_> = parsed
        .define_constants_uncertainties
        .iter()
        .map(|cause| &cause.kind)
        .collect();
    assert!(parsed.rejection.is_some(), "the premise: {causes:?}");
    assert!(!causes.is_empty());
    assert!(
        !causes.contains(&&crate::DefineConstantsUncertaintyCauseKind::DiagnosticTracingDisabled),
        "{causes:?}"
    );
}
