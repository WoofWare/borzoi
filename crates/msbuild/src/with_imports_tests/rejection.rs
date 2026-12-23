//! An evaluation MSBuild may reject (#820, #845): an `<Import>` the build may
//! make names no file it can load, so MSBuild fails the whole project
//! (MSB4019, MSB4025, MSB4020/MSB4035), or a file its loader refuses. The walk
//! claims a rejection only where it is certain (a file the loader certainly
//! refuses, an import it certainly makes of a certain path naming no file)
//! and publishes nothing as the build's there; anywhere else MSBuild may load
//! nothing, the import is content the walk did not see, and its own marks
//! withdraw what it could change ([`ParsedProject::rejection`], #1779). Each
//! MSBuild verdict below was read off the import-graph and property-table
//! differentials' oracle, which grade the same shapes.

use super::*;
use tempfile::TempDir;

/// A condition conjunct MSBuild finds true and the walk cannot evaluate.
const UNDECIDED_TRUE: &str = "'É' == 'é'";

/// Whether the walk published nothing as the build's, by its own marks, and
/// claimed no rejection: an import MSBuild may make that the walk did not
/// follow, or followed and could not load, is content it did not see, which
/// may write any name and hold any item (#820, #845). `names`, written before
/// it, are read inexact; a literal written after it settles its own value.
fn assert_withdrawn(parsed: &ParsedProject, names: &[&str]) {
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
    for name in names {
        let read = parsed.property(name);
        assert!(!read.is_exact(), "{name} reads {read:?}");
    }
    assert!(!parsed.property("NeverWritten").is_exact());
    assert!(parsed.items_uncertain);
    assert!(parsed.define_constants_uncertain);
    assert!(parsed.project_references_uncertain);
    assert!(parsed.package_references_uncertain);
    assert_eq!(parsed.target_name, ItemMetadataValue::Unknown);
    assert!(parsed.hidden_content.is_some(), "{:#?}", parsed.diagnostics);
}

/// Whether the walk claims MSBuild rejects the project, for a file its loader
/// refuses or an import it certainly makes of no file, and published nothing
/// as the build's.
fn assert_rejected(parsed: &ParsedProject, names: &[&str]) {
    let rejection = parsed
        .rejection
        .as_ref()
        .unwrap_or_else(|| panic!("no rejection: {:#?}", parsed.diagnostics));
    assert_eq!(
        rejection.certainty,
        RejectionCertainty::Certain,
        "{rejection:#?}"
    );
    for name in names {
        let read = parsed.property(name);
        assert!(!read.is_exact(), "{name} reads {read:?}");
    }
    assert!(!parsed.property("NeverWritten").is_exact());
    assert!(parsed.items_uncertain);
    assert!(parsed.define_constants_uncertain);
    assert!(parsed.project_references_uncertain);
    assert!(parsed.package_references_uncertain);
    assert_eq!(parsed.target_name, ItemMetadataValue::Unknown);
    assert!(parsed.hidden_content.is_some());
    let rejected = |kind: &DiagnosticKind| matches!(kind, DiagnosticKind::Rejected { .. });
    assert!(
        parsed.compile_item_uncertainties.iter().any(
            |c| matches!(&c.kind, CompileItemUncertaintyCauseKind::Diagnostic(k) if rejected(k))
        )
    );
    assert!(parsed.diagnostics.iter().any(|d| rejected(&d.kind)));
}

/// `proj/p.fsproj` with `body`, after writing `files` beside it.
fn project(tmp: &TempDir, body: &str, files: &[(&str, &str)]) -> PathBuf {
    for (name, text) in files {
        write_at(tmp.path(), name, text);
    }
    write_at(
        tmp.path(),
        "proj/p.fsproj",
        &format!(
            "<Project>\n  <PropertyGroup><Before>1</Before></PropertyGroup>\n{body}\n  \
             <PropertyGroup><After>1</After></PropertyGroup>\n  \
             <ItemGroup><Compile Include=\"body.fs\" /></ItemGroup>\n</Project>\n"
        ),
    )
}

#[test]
fn an_undecided_import_of_a_missing_file_hides_what_follows() {
    // #820's reproduction: MSBuild takes the gate and fails (MSB4019).
    let tmp = TempDir::new().unwrap();
    let props = format!(
        "<Project>\n  <Import Project=\"$(MSBuildProjectDirectory)/missing.props\" \
         Condition=\"{UNDECIDED_TRUE} Or Exists('$(MSBuildProjectDirectory)/missing.props')\" />\n  \
         <PropertyGroup><After>1</After></PropertyGroup>\n</Project>\n"
    );
    let (sdk_dir, props, targets) =
        write_synthetic_sdk(tmp.path(), "Custom", &props, "<Project />");
    let project_path = write_at(
        tmp.path(),
        "proj/p.fsproj",
        "<Project Sdk=\"Custom\">\n  <ItemGroup><Compile Include=\"body.fs\" /></ItemGroup>\n</Project>\n",
    );
    let parsed = parse_file_with_sdk(&project_path, |name| {
        if name == "Custom" {
            Ok(SdkPaths {
                root: sdk_dir.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    });
    assert_withdrawn(&parsed, &[]);
}

#[test]
fn an_undecided_import_that_requires_its_own_file_is_not_rejected() {
    // The gate is false whenever the file is missing, so MSBuild never
    // attempts it.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <Import Project=\"missing.props\" Condition=\"{UNDECIDED_TRUE} And Exists('missing.props')\" />"
        ),
        &[],
    );
    let parsed = parse_file(&project_path);
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
    assert_eq!(parsed.property("After"), PropertyRead::Value("1".into()));
}

#[test]
fn an_undecided_import_of_a_file_that_loads_is_not_rejected() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"there.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[("proj/there.props", "<Project />")],
    );
    let parsed = parse_file(&project_path);
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
}

#[test]
fn an_undecided_import_of_a_wildcard_hides_what_follows() {
    // Under a gate the walk cannot decide, it does not settle what a wildcard
    // matches, nor whether each match loads (matching by UTF-16 unit, a match
    // a link names, a spelling MSBuild collapses), so even one matching nothing
    // may be rejected.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"none/*.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[test]
fn an_undecided_import_of_a_missing_file_skipped_by_the_walk_hides_what_follows() {
    // The walk skips an import whose gate it cannot evaluate; MSBuild may
    // take it.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"missing.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[test]
fn an_undecided_import_of_a_directory_hides_what_follows() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"sub\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[("proj/sub/x.props", "<Project />")],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[test]
fn an_undecided_import_with_an_empty_path_hides_what_follows() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"$(Nothing)\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[test]
fn an_undecided_import_of_an_untrusted_path_hides_what_follows() {
    // `Where` is written under a gate the walk cannot decide, so the path
    // MSBuild imports may be another, or none.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <PropertyGroup><Where Condition=\"{UNDECIDED_TRUE}\">there.props</Where></PropertyGroup>\n  \
             <Import Project=\"$(Where)\" Condition=\"{UNDECIDED_TRUE}\" />"
        ),
        &[("proj/there.props", "<Project />")],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[test]
fn a_decided_import_of_a_missing_file_is_rejected() {
    // #845: MSB4019. What the walk bound before the import is no more the
    // build's than what it bound after.
    let tmp = TempDir::new().unwrap();
    let project_path = project(&tmp, "  <Import Project=\"missing.props\" />", &[]);
    assert_rejected(&parse_file(&project_path), &["Before", "After"]);
}

#[test]
fn a_decided_import_of_an_untrusted_path_hides_what_follows() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <PropertyGroup><Where Condition=\"{UNDECIDED_TRUE}\">there.props</Where></PropertyGroup>\n  \
             <Import Project=\"$(Where)\" />"
        ),
        &[("proj/there.props", "<Project />")],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[test]
fn a_decided_import_of_malformed_xml_hides_what_follows() {
    // MSB4025.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"bad.props\" />",
        &[("proj/bad.props", "<Project>")],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[cfg(unix)]
#[test]
fn a_decided_import_of_a_dangling_link_is_rejected() {
    // #845's reproduction, imported unconditionally: MSB4019.
    let tmp = TempDir::new().unwrap();
    let project_path = project(&tmp, "  <Import Project=\"alias.targets\" />", &[]);
    std::os::unix::fs::symlink(
        "../Directory.Build.targets",
        tmp.path().join("proj/alias.targets"),
    )
    .unwrap();
    assert_rejected(&parse_file(&project_path), &["Before", "After"]);
}

#[test]
fn an_import_with_an_empty_project_is_rejected() {
    // MSB4035 / MSB4020.
    for import in [
        "<Import Project=\"\" />",
        "<Import Project=\"$(Nothing)\" />",
        "<Import />",
    ] {
        let tmp = TempDir::new().unwrap();
        let project_path = project(&tmp, &format!("  {import}"), &[]);
        assert_rejected(&parse_file(&project_path), &["Before", "After"]);
    }
}

#[test]
fn an_sdk_import_of_a_missing_file_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let (sdk_dir, props, targets) =
        write_synthetic_sdk(tmp.path(), "S", "<Project />", "<Project />");
    let project_path = project(
        &tmp,
        "  <Import Sdk=\"S\" Project=\"missing.props\" />",
        &[],
    );
    let parsed = parse_file_with_sdk(&project_path, |name| {
        if name == "S" {
            Ok(SdkPaths {
                root: sdk_dir.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    });
    assert_rejected(&parsed, &["Before", "After"]);
}

#[test]
fn an_undecided_directory_build_point_of_a_missing_file_hides_what_follows() {
    // The point's `Exists` is a disjunct: MSBuild imports the path whether
    // or not the file exists, and with no `Directory.Build.props` anywhere
    // it names nothing.
    let tmp = TempDir::new().unwrap();
    let block = COMMON_PROPS_BLOCK.replace(
        "exists('$(DirectoryBuildPropsPath)')\"/>",
        &format!("({UNDECIDED_TRUE} Or exists('$(DirectoryBuildPropsPath)'))\"/>"),
    );
    assert_ne!(block, COMMON_PROPS_BLOCK, "the point's condition moved");
    let (sdk_dir, props, targets) = write_synthetic_sdk(
        tmp.path(),
        "S",
        &format!(
            "<Project>\n{block}  <PropertyGroup><After>1</After></PropertyGroup>\n</Project>\n"
        ),
        "<Project />",
    );
    let project_path = write_at(
        tmp.path(),
        "proj/p.fsproj",
        "<Project Sdk=\"S\">\n  <ItemGroup><Compile Include=\"body.fs\" /></ItemGroup>\n</Project>\n",
    );
    let parsed = parse_file_with_sdk(&project_path, |name| {
        if name == "S" {
            Ok(SdkPaths {
                root: sdk_dir.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    });
    assert_withdrawn(&parsed, &[]);
}

#[test]
fn an_undecided_directory_build_point_of_a_file_that_loads_is_not_rejected() {
    let tmp = TempDir::new().unwrap();
    let block = COMMON_PROPS_BLOCK.replace(
        "exists('$(DirectoryBuildPropsPath)')\"/>",
        &format!("({UNDECIDED_TRUE} Or exists('$(DirectoryBuildPropsPath)'))\"/>"),
    );
    let (sdk_dir, props, targets) = write_synthetic_sdk(
        tmp.path(),
        "S",
        &format!("<Project>\n{block}</Project>\n"),
        "<Project />",
    );
    write_at(tmp.path(), "Directory.Build.props", "<Project />");
    let project_path = write_at(tmp.path(), "proj/p.fsproj", "<Project Sdk=\"S\" />\n");
    let parsed = parse_file_with_sdk(&project_path, |name| {
        if name == "S" {
            Ok(SdkPaths {
                root: sdk_dir.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    });
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
}

#[test]
fn an_undecided_import_msbuild_skips_as_a_duplicate_is_not_rejected() {
    // MSBuild compares import paths ignoring case, so it skips the second
    // import without loading it, whether or not `THERE.props` exists.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <Import Project=\"there.props\" />\n  \
             <Import Project=\"THERE.props\" Condition=\"{UNDECIDED_TRUE}\" />"
        ),
        &[("proj/there.props", "<Project />")],
    );
    let parsed = parse_file(&project_path);
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
}

#[test]
fn an_undecided_sdk_import_of_a_property_made_rooted_path_is_judged_under_the_sdk() {
    // `Path.Combine` runs on the attribute as written, so a path a property
    // makes rooted is appended to the SDK's directory, where `x.props` is.
    let tmp = TempDir::new().unwrap();
    let (sdk_dir, props, targets) =
        write_synthetic_sdk(tmp.path(), "S", "<Project />", "<Project />");
    write_at(&sdk_dir, "x.props", "<Project />");
    let project_path = project(
        &tmp,
        &format!(
            "  <PropertyGroup><P>/x.props</P></PropertyGroup>\n  \
             <Import Sdk=\"S\" Project=\"$(P)\" Condition=\"{UNDECIDED_TRUE}\" />"
        ),
        &[],
    );
    let resolver = |name: &str| {
        if name == "S" {
            Ok(SdkPaths {
                root: sdk_dir.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    };
    let parsed = parse_file_with_sdk(&project_path, resolver);
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
    // The same import written rooted names `/x.props` itself, which is
    // missing.
    let project_path = project(
        &tmp,
        &format!("  <Import Sdk=\"S\" Project=\"/x.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    assert_withdrawn(&parse_file_with_sdk(&project_path, resolver), &["Before"]);
}

#[test]
fn an_undecided_sdk_import_under_a_relative_root_is_judged_where_the_walk_follows_it() {
    // A resolver may answer with a relative root; `NormalizePath` makes it
    // absolute against the working directory before collapsing `..`, so a
    // leading `..` still climbs.
    let tmp = TempDir::new().unwrap();
    let (sdk_dir, props, targets) =
        write_synthetic_sdk(tmp.path(), "S", "<Project />", "<Project />");
    write_at(&sdk_dir, "Extra.props", "<Project />");
    let cwd = std::path::absolute(".").unwrap();
    let mut relative = PathBuf::new();
    for _ in cwd.components().skip(1) {
        relative.push("..");
    }
    let relative_root = relative.join(canon(&sdk_dir).strip_prefix("/").unwrap());
    let project_path = project(
        &tmp,
        &format!("  <Import Sdk=\"S\" Project=\"Extra.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    let parsed = parse_file_with_sdk(&project_path, |name| {
        if name == "S" {
            Ok(SdkPaths {
                root: relative_root.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    });
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
}

#[test]
fn a_decided_sdk_import_of_a_property_made_rooted_path_is_rejected() {
    // `Path.Combine` runs on the attribute as written, so the rooted value is
    // appended to the SDK's directory, which holds no such file: MSB4019,
    // though the file the value names exists.
    let tmp = TempDir::new().unwrap();
    let (sdk_dir, props, targets) =
        write_synthetic_sdk(tmp.path(), "S", "<Project />", "<Project />");
    let elsewhere = write_at(tmp.path(), "elsewhere/x.props", "<Project />");
    let project_path = project(
        &tmp,
        &format!(
            "  <PropertyGroup><P>{}</P></PropertyGroup>\n  <Import Sdk=\"S\" Project=\"$(P)\" />",
            elsewhere.display()
        ),
        &[],
    );
    let parsed = parse_file_with_sdk(&project_path, |name| {
        if name == "S" {
            Ok(SdkPaths {
                root: sdk_dir.clone(),
                props: props.clone(),
                targets: targets.clone(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    });
    assert_rejected(&parsed, &["Before", "After"]);
}

#[test]
fn a_missing_import_after_content_the_walk_did_not_see_hides_what_follows() {
    // The undecided import before it may have imported `missing.props`
    // already, which would make this import a duplicate MSBuild skips.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <Import Project=\"there.props\" Condition=\"{UNDECIDED_TRUE}\" />\n  \
             <Import Project=\"missing.props\" />"
        ),
        &[("proj/there.props", "<Project />")],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

#[test]
fn a_missing_import_inside_an_import_of_an_uncertain_path_hides_what_follows() {
    // `Where` may name another file in the build, which need not import
    // `missing.props`.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <PropertyGroup><Where>there.props</Where>\
             <Where Condition=\"{UNDECIDED_TRUE}\">there.props</Where></PropertyGroup>\n  \
             <Import Project=\"$(Where)\" />"
        ),
        &[(
            "proj/there.props",
            "<Project><Import Project=\"missing.props\" /></Project>",
        )],
    );
    let parsed = parse_file(&project_path);
    assert_withdrawn(&parsed, &["Before"]);
}

#[test]
fn a_decided_import_of_a_directory_hides_what_follows() {
    // The walk reads a directory as an I/O failure, which it does not claim.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"sub\" />",
        &[("proj/sub/x.props", "<Project />")],
    );
    assert_withdrawn(&parse_file(&project_path), &["Before"]);
}

/// [`project`] evaluated by both walkers: with imports, and the pure one.
fn both_walkers(body: &str) -> [ParsedProject; 2] {
    let tmp = TempDir::new().unwrap();
    let project_path = project(&tmp, body, &[]);
    let text = host_fs::read_to_string(&project_path).unwrap();
    let pure = parse_fsproj(
        &crate::ProjectFile::buffer(&project_path, &text)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &HashMap::new(),
    )
    .unwrap();
    [parse_file(&project_path), pure]
}

/// A property function that fails on a value the walk holds none of, and
/// MSBuild may hold another of (a write the walk refused to compute, a
/// reserved name it does not seed), is no site: the judgement over the values
/// a name may hold (#1009's second stage). The SDK's own
/// `VersionGreaterThanOrEquals($(MSBuildVersion), '17.0')` is of it.
#[test]
fn a_throw_on_a_value_the_walk_holds_none_of_is_not_yet_judged() {
    for body in [
        "<PropertyGroup><R Condition=\"$([MSBuild]::VersionGreaterThanOrEquals($(MSBuildVersion), '17.0'))\">x</R></PropertyGroup>",
        "<PropertyGroup><Q>$(Configuration.Substring(0,1))</Q><R>$([MSBuild]::VersionLessThan('$(Q)', '18.9'))</R></PropertyGroup>",
        "<PropertyGroup><Q>$(Configuration.Substring(0,1))</Q><R Condition=\"'$(Q.Split(`;`)[3])' == ''\">x</R></PropertyGroup>",
    ] {
        for parsed in both_walkers(&format!("  {body}")) {
            assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
        }
    }
}

#[test]
fn an_operand_msbuild_never_reaches_is_no_cause_to_withdraw() {
    // MSBuild stops at the operand that decides the condition, so it never
    // reads `X`, which the walk is not certain of, in any of these.
    for position in [
        "<PropertyGroup><R Condition=\"{c}\">x</R></PropertyGroup>",
        "<PropertyGroup Condition=\"{c}\"><R>x</R></PropertyGroup>",
        "<ImportGroup Condition=\"{c}\"><Import Project=\"nope.props\" /></ImportGroup>",
        "<Import Project=\"nope.props\" Condition=\"{c}\" />",
        "<ItemGroup Condition=\"{c}\"><I Include=\"x\" /></ItemGroup>",
        "<ItemGroup><I Include=\"x\" Condition=\"{c}\" /></ItemGroup>",
        "<Choose><When Condition=\"{c}\" /></Choose>",
    ] {
        for c in ["false And $(X) &gt; 2", "!(true Or $(X) &gt; 2)"] {
            let body = format!(
                "<PropertyGroup><X>1</X><X Condition=\"{UNDECIDED_TRUE}\">abc</X></PropertyGroup>{}",
                position.replace("{c}", c)
            );
            for parsed in both_walkers(&format!("  {body}")) {
                assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
            }
        }
    }
}

#[test]
fn an_illegal_condition_msbuild_never_evaluates_is_not_rejected() {
    for body in [
        "<PropertyGroup><R Condition=\"false and 1 &lt; abc\">x</R></PropertyGroup>",
        "<PropertyGroup Condition=\"false\"><R Condition=\"tr ue\">x</R></PropertyGroup>",
        "<PropertyGroup Condition=\"false\"><R Condition=\"1 &lt; abc\">x</R></PropertyGroup>",
        "<ItemGroup Condition=\"false and 1 &lt; abc\"><I Include=\"x\" /></ItemGroup>",
        "<ItemDefinitionGroup Condition=\"false\"><I><M Condition=\"tr ue\">m</M></I></ItemDefinitionGroup>",
        "<ItemDefinitionGroup><I Condition=\"false\"><M Condition=\"tr ue\">m</M></I></ItemDefinitionGroup>",
        "<ImportGroup Condition=\"false\"><Import Project=\"nope.props\" Condition=\"tr ue\" /></ImportGroup>",
        "<Choose><When Condition=\"true\" /><When Condition=\"tr ue\" /></Choose>",
        "<Choose><When Condition=\"false\"><ItemGroup><I Include=\"x\" Condition=\"tr ue\" /></ItemGroup></When></Choose>",
        "<Choose><When Condition=\"true\" /><Otherwise><ItemGroup><I Include=\"x\" Condition=\"tr ue\" /></ItemGroup></Otherwise></Choose>",
        "<Target Name=\"T\" Condition=\"tr ue\" />",
        "<Target Name=\"T\"><PropertyGroup><R Condition=\"tr ue\">x</R></PropertyGroup></Target>",
    ] {
        for parsed in both_walkers(&format!("  {body}")) {
            assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
        }
    }
}

/// Neither deciding a gate nor judging a rejection probes an operand past one
/// that settles the question: an operand we cannot evaluate ends a decision,
/// and a condition only possibly reached is Possible however its operands
/// stand. So `tail`, which only such an operand reads, is not in the read set,
/// and a change to it does not invalidate the evaluation.
#[test]
fn an_operand_past_the_one_that_settles_the_question_is_not_probed() {
    for body in [
        // The walk's evaluation stops at `U` (`x`, true); deciding the gate
        // without trusting `U` goes on, and stops at the operand it cannot
        // evaluate.
        format!(
            "<PropertyGroup><P>abc</P><U>x</U><U Condition=\"{UNDECIDED_TRUE}\">y</U></PropertyGroup>\
             <PropertyGroup Condition=\"'$(U)' == 'x' Or ('$(P.Substring(5))' == '' And Exists('tail'))\">\
             <R>x</R></PropertyGroup>"
        ),
        format!(
            "<PropertyGroup><U>1</U><U Condition=\"{UNDECIDED_TRUE}\">true</U></PropertyGroup>\
             <PropertyGroup Condition=\"{UNDECIDED_TRUE}\"><R Condition=\"$(U) And Exists('tail')\">x</R></PropertyGroup>"
        ),
        // Evaluation stops at an operand it cannot evaluate; `Exists` cannot
        // throw, nor gates an operand that can.
        "<PropertyGroup Condition=\"'É' == 'é' And Exists('tail')\">\
         <R>x</R></PropertyGroup>"
            .to_owned(),
        // ... nor a boolean literal after it, quoted or not.
        "<PropertyGroup Condition=\"'É' == 'é' And Exists('tail') \
         And true\"><R>x</R></PropertyGroup>"
            .to_owned(),
        "<PropertyGroup Condition=\"'É' == 'é' And Exists('tail') \
         And 'true'\"><R>x</R></PropertyGroup>"
            .to_owned(),
        // Evaluation stops at an operand it cannot evaluate; whether MSBuild
        // may throw is settled in the `Or`, before `Exists`.
        "<PropertyGroup Condition=\"('É' == 'é' Or 1 &lt; abc) \
         And Exists('tail')\"><R>x</R></PropertyGroup>"
            .to_owned(),
        // Reached for certain, throwing on the value the walk holds (unset)
        // but not certainly on MSBuild's: whether it throws for certain is
        // settled at `U`.
        format!(
            "<PropertyGroup><U Condition=\"{UNDECIDED_TRUE}\">true</U></PropertyGroup>\
             <UsingTask TaskName=\"X\" AssemblyFile=\"y.dll\" Condition=\"$(U) And Exists('tail')\" />"
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let project_path = project(&tmp, &format!("  {body}"), &[]);
        let parsed = parse_file(&project_path);
        let probed: Vec<_> = parsed
            .read_set
            .reads()
            .iter()
            .filter(|read| read.path.ends_with("tail"))
            .collect();
        assert!(probed.is_empty(), "{body}: {probed:#?}");
    }
}

/// A comparison MSBuild reaches, left to right, before a later operand decides
/// the condition, on a value the walk holds legal but is not certain of
/// (`1`, which MSBuild overwrites with `abc`): MSBuild rejects the project. The
/// walk does not yet judge a condition legal on the values it holds (#1009),
/// so it withdraws nothing. Pinned, in every position a condition takes that
/// raises no other doubt, so that judging them shows here.
#[test]
fn a_condition_legal_on_the_values_the_walk_holds_is_not_yet_judged() {
    for position in [
        "<PropertyGroup><R Condition=\"{c}\">x</R></PropertyGroup>",
        "<PropertyGroup Condition=\"{c}\"><R>x</R></PropertyGroup>",
        "<ItemGroup Condition=\"{c}\"><I Include=\"x\" /></ItemGroup>",
        "<ItemGroup><I Include=\"x\" Condition=\"{c}\" /></ItemGroup>",
        "<Choose><When Condition=\"{c}\" /></Choose>",
    ] {
        for c in ["$(X) &gt; 2 And false", "$(X) &gt; 2 Or true"] {
            let body = format!(
                "<PropertyGroup><X>1</X><X Condition=\"{UNDECIDED_TRUE}\">abc</X></PropertyGroup>{}",
                position.replace("{c}", c)
            );
            for parsed in both_walkers(&format!("  {body}")) {
                assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
            }
        }
    }
}

#[test]
fn an_import_through_a_missing_directory_msbuild_collapses_loads() {
    // MSBuild collapses `missing/..` as text and loads `there.props`, through
    // a directory that is not there; so does the walk.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"missing/../there.props\" />",
        &[("proj/there.props", "<Project />")],
    );
    let parsed = parse_file(&project_path);
    assert_eq!(parsed.rejection, None);
    assert_eq!(parsed.property("After"), PropertyRead::Value("1".into()));
}

#[test]
fn an_import_msbuild_fails_before_it_collapses_the_path_is_withdrawn() {
    // A trailing separator names a directory (MSB4019), and a NUL fails the
    // path (MSB4102), though collapsing either away would name `E.props`.
    for import in [
        "<Import Project=\"E.props/\" />",
        "<Import Project=\"E.props/./\" />",
        "<Import Project=\"bad%00/../E.props\" />",
    ] {
        let tmp = TempDir::new().unwrap();
        let project_path = project(
            &tmp,
            &format!("  {import}"),
            &[(
                "proj/E.props",
                "<Project><PropertyGroup><Alpha>1</Alpha></PropertyGroup></Project>",
            )],
        );
        assert_withdrawn(&parse_file(&project_path), &["Before", "Alpha"]);
    }
}

#[test]
fn metadata_evaluated_item_by_item_is_not_claimed() {
    // Metadata that reads `%(…)` is evaluated once per item, so not at all
    // for an `Include` that names none (`where_msbuild_evaluates_a_condition`).
    let body = "<ItemGroup><I Include=\"$(Missing)\"><O>%(Filename)</O>\
                <M Condition=\"tr ue\">m</M></I></ItemGroup>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_ne!(
            parsed.rejection.map(|r| r.certainty),
            Some(RejectionCertainty::Certain)
        );
    }
}

#[test]
fn an_import_a_group_may_not_make_does_not_make_a_later_one_a_duplicate() {
    // In a group MSBuild takes, the first import's own condition is false, so
    // MSBuild never imports `cs/a.props`, and the second, `CS/a.props`, is no
    // duplicate: where names are case-sensitive it is another file, which is
    // malformed. The first import's own condition is undecidable, so it
    // cannot make the second one a duplicate. Each import's spelling is tried
    // plain and as a wildcard. A case-insensitive file system cannot hold the
    // two files, and makes no claim.
    for first in ["cs/a.props", "cs/*.props"] {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("proj/cs")).unwrap();
        if crate::observed::host_fs::symlink_metadata(tmp.path().join("proj/CS")).is_ok() {
            return;
        }
        let project_path = project(
            &tmp,
            &format!(
                "  <ImportGroup Condition=\"{UNDECIDED_TRUE}\">\n    <Import Project=\"{first}\" \
                 Condition=\"'É' == 'Ê'\" />\n    \
                 <Import Project=\"CS/a.props\" />\n  </ImportGroup>"
            ),
            &[
                ("proj/cs/a.props", "<Project />"),
                ("proj/CS/a.props", "<Project"),
            ],
        );
        assert_withdrawn(&parse_file(&project_path), &["Before"]);
    }
}

#[test]
fn an_undecided_import_with_a_written_backslash_is_judged_as_written_with_a_slash() {
    // MSBuild turns the attribute's own `\` into `/` before expanding it, so
    // `sub\..\there.props` is `there.props` beside the project, which loads.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"sub\\..\\there.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[("proj/there.props", "<Project />")],
    );
    let parsed = parse_file(&project_path);
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
}

#[test]
fn an_undecided_import_of_a_backslash_the_working_directory_decides_hides_what_follows() {
    // `sub\x/../there.props` from a property opens `sub/there.props`, which is
    // missing, where `sub/` is a directory under MSBuild's working directory,
    // and `there.props` (its `..` popping `sub\x` whole) where it is not.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <PropertyGroup><P>sub\\x/../there.props</P></PropertyGroup>\n  \
             <Import Project=\"$(P)\" Condition=\"{UNDECIDED_TRUE}\" />"
        ),
        &[("proj/there.props", "<Project />")],
    );
    let parsed = parse_file(&project_path);
    assert_withdrawn(&parsed, &[]);
}

/// Constructs MSBuild refuses when it loads the file holding them (#888),
/// whatever any condition holds; each probed with `dotnet msbuild` 10.0.
const LOAD_TIME_REJECTED: &[&str] = &[
    // MSB4004, a reserved property name in any case, or a reserved element
    // name, anywhere a property is parsed.
    "<PropertyGroup><MSBuildProjectDirectory>x</MSBuildProjectDirectory></PropertyGroup>",
    "<PropertyGroup Condition=\"false\"><msbuildprojectdirectory>x</msbuildprojectdirectory></PropertyGroup>",
    "<PropertyGroup><MSBuildThisFile Condition=\"false\">x</MSBuildThisFile></PropertyGroup>",
    "<PropertyGroup><MSBuildDisableFeaturesFromVersion>x</MSBuildDisableFeaturesFromVersion></PropertyGroup>",
    "<PropertyGroup><When>x</When></PropertyGroup>",
    "<Choose><When Condition=\"false\"><PropertyGroup><MSBuildProjectName>x</MSBuildProjectName></PropertyGroup></When></Choose>",
    "<Target Name=\"T\"><PropertyGroup><MSBuildProjectName>x</MSBuildProjectName></PropertyGroup></Target>",
    // MSB4035 and MSB4232: an item without a usable specification.
    "<ItemGroup Condition=\"false\"><I Include=\"\" /></ItemGroup>",
    "<ItemGroup><I Include=\"\" Condition=\"false\" /></ItemGroup>",
    "<ItemGroup><I Remove=\"\" /></ItemGroup>",
    "<ItemGroup><I Update=\"\" /></ItemGroup>",
    "<ItemGroup><I /></ItemGroup>",
    "<Target Name=\"T\"><ItemGroup><I Include=\"\" /></ItemGroup></Target>",
    "<Choose><When Condition=\"false\"><ItemGroup><I Include=\"\" /></ItemGroup></When></Choose>",
    // MSB4035: an `<Import>` with no `Project`, wherever it sits.
    "<ImportGroup Condition=\"false\"><Import /></ImportGroup>",
    "<ImportGroup Condition=\"false\"><Import Project=\"\" /></ImportGroup>",
    "<Import Condition=\"false\" />",
    // A malformed `<Choose>`, at any depth.
    "<Choose />",
    "<Choose><When Condition=\"true\" /><Otherwise /><Otherwise /></Choose>",
    "<Choose><When Condition=\"false\"><Choose /></When><Otherwise /></Choose>",
];

/// Shapes beside those that MSBuild loads.
const LOAD_TIME_ACCEPTED: &[&str] = &[
    "<PropertyGroup><MSBuildExtensionsPath>x</MSBuildExtensionsPath></PropertyGroup>",
    "<PropertyGroup><choose>x</choose><Import>x</Import><ItemDefinitionGroup>x</ItemDefinitionGroup></PropertyGroup>",
    "<ItemGroup><I Include=\" \" /><J Include=\"$(Nothing)\" /></ItemGroup>",
    "<Target Name=\"T\"><ItemGroup><I /></ItemGroup></Target>",
    "<ImportGroup Condition=\"false\"><Import Project=\"$(Nothing)\" /><Import Project=\" \" /></ImportGroup>",
    "<Choose><When Condition=\"true\" /><When Condition=\" \" /></Choose>",
    "<ProjectExtensions><PropertyGroup><MSBuildThisFile>x</MSBuildThisFile></PropertyGroup></ProjectExtensions>",
];

#[test]
fn a_construct_msbuild_refuses_at_load_time_is_rejected() {
    for body in LOAD_TIME_REJECTED {
        for parsed in both_walkers(&format!("  {body}")) {
            let rejection = parsed
                .rejection
                .as_ref()
                .unwrap_or_else(|| panic!("no rejection for {body}: {:#?}", parsed.diagnostics));
            assert!(
                matches!(rejection.cause, RejectionCause::LoadTime(_)),
                "{body}: {rejection:#?}"
            );
            assert_rejected(&parsed, &["Before", "After"]);
        }
    }
    for body in LOAD_TIME_ACCEPTED {
        for parsed in both_walkers(&format!("  {body}")) {
            assert_eq!(parsed.rejection, None, "{body}");
        }
    }
}

#[test]
fn a_file_msbuild_refuses_at_load_time_rejects_where_it_is_imported() {
    let refused = "<Project><ItemGroup><I Include=\"\" /></ItemGroup></Project>";
    let import =
        |gate: &str| format!("  <Import Project=\"refused.props\" Condition=\"{gate}\" />");
    // Imported for certain: MSBuild loads the file, and refuses it.
    let tmp = TempDir::new().unwrap();
    let project_path = project(&tmp, &import("true"), &[("proj/refused.props", refused)]);
    assert_rejected(&parse_file(&project_path), &["Before", "After"]);
    // Never imported: MSBuild never loads it.
    let tmp = TempDir::new().unwrap();
    let project_path = project(&tmp, &import("false"), &[("proj/refused.props", refused)]);
    assert_eq!(parse_file(&project_path).rejection, None);
    // Imported through a `\` a property supplies that no spelling of MSBuild's
    // Unix adjustment can move (#903): it opens `sub/refused.props` either way.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <PropertyGroup><P>sub\\refused.props</P></PropertyGroup>\n  <Import Project=\"$(P)\" />",
        &[("proj/sub/refused.props", refused)],
    );
    assert_rejected(&parse_file(&project_path), &["Before", "After"]);
    // Imported through a path whose `..` pops `sub\x` whole or `x` alone as
    // MSBuild's working directory holds no `sub` or does (#903). A build started
    // in the project's folder, which holds `sub`, pops `x` alone and opens
    // `proj/sub/refused.props`, not the `proj/refused.props` that would load.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <PropertyGroup><P>sub\\x/../refused.props</P></PropertyGroup>\n  <Import Project=\"$(P)\" />",
        &[
            ("proj/refused.props", "<Project />"),
            ("proj/sub/refused.props", refused),
        ],
    );
    assert_rejected(&parse_file(&project_path), &["Before", "After"]);
}

/// Whether the walk did not enter the entry project, whose load the port is
/// not sure of (`rejection::judge_load_time`): it claims no rejection, and
/// serves none of `names` nor any facet.
fn assert_not_entered(parsed: &ParsedProject, names: &[&str]) {
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
    for name in names {
        let read = parsed.property(name);
        assert!(!read.is_exact(), "{name} reads {read:?}");
    }
    assert!(parsed.items_uncertain);
    assert!(parsed.define_constants_uncertain);
    assert!(parsed.project_references_uncertain);
    assert!(parsed.package_references_uncertain);
    assert!(
        matches!(
            &parsed.hidden_content,
            Some(crate::UntrustedCause::Unentered(what)) if what.contains("FileNotEntered")
        ),
        "{:?}",
        parsed.hidden_content
    );
}

#[test]
fn a_rule_a_parse_configuration_may_relax_is_claimed_only_where_none_can_apply() {
    // MSB4066. A newer MSBuild skips the attribute when a parse configuration
    // lists it (#917): one beside the project, one above it, or one the
    // environment names.
    let relaxable = "  <PropertyGroup X=\"1\"><R>x</R></PropertyGroup>";
    let tmp = TempDir::new().unwrap();
    assert_rejected(
        &parse_file(&project(&tmp, relaxable, &[])),
        &["Before", "After"],
    );
    // Where one may apply, the port is not sure MSBuild refuses the file, so
    // the walk does not enter it ([`assert_not_entered`]).
    for config in ["proj/Directory.Parse.config", "Directory.Parse.config"] {
        let tmp = TempDir::new().unwrap();
        let project_path = project(&tmp, relaxable, &[(config, "<ParseConfig />")]);
        assert_not_entered(&parse_file(&project_path), &["Before", "After"]);
    }
    let tmp = TempDir::new().unwrap();
    let project_path = project(&tmp, relaxable, &[]);
    let environment = HashMap::from([(
        "MSBUILD_PARSE_CONFIG".to_owned(),
        "/elsewhere/parse.config".to_owned(),
    )]);
    let parsed = parse_file_with_sdk_env(
        &project_path,
        |_: &str| Err(SdkResolveError::NotFound),
        HashMap::new(),
        environment,
    );
    assert_not_entered(&parsed, &["Before", "After"]);
    // A rule no configuration relaxes, beside it, is claimed anyway.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <PropertyGroup X=\"1\"><MSBuildProjectName>x</MSBuildProjectName></PropertyGroup>",
        &[("proj/Directory.Parse.config", "<ParseConfig />")],
    );
    assert_rejected(&parse_file(&project_path), &["Before", "After"]);
}

#[test]
fn an_include_beside_an_empty_remove_is_rejected() {
    // MSBuild throws a null reference on it (MSB1025 from `dotnet msbuild`),
    // which the loader differential's oracle cannot report as a rejection.
    for parsed in both_walkers("  <ItemGroup><I Include=\"x\" Remove=\"\" /></ItemGroup>") {
        assert_rejected(&parsed, &["Before", "After"]);
    }
}

/// An unquoted version argument holding an expansion is read as MSBuild
/// reads it: `VersionLessThan($(Major).0, 4.0)` is true for `Major=3`.
#[test]
fn an_unquoted_version_argument_around_an_expansion_is_read() {
    let body = "<PropertyGroup><Major>3</Major><R Condition=\"$([MSBuild]::VersionLessThan($(Major).0,4.0))\">x</R></PropertyGroup>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
        assert_eq!(parsed.property("R").value(), Some("x"), "{body}");
    }
}

/// A typed result spliced among other text in a version argument is the
/// text it renders as: `VersionGreaterThan($(P.Length).0, 0)` is true for
/// `P=1`, quoted or not.
#[test]
fn a_typed_result_among_text_in_a_version_argument_is_its_text() {
    for c in [
        "$([MSBuild]::VersionGreaterThan($(P.Length).0, 0))",
        "$([MSBuild]::VersionGreaterThan('$(P.Length).0', 0))",
    ] {
        let body = format!("<PropertyGroup><P>1</P><R Condition=\"{c}\">x</R></PropertyGroup>");
        for parsed in both_walkers(&format!("  {body}")) {
            assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
            assert_eq!(parsed.property("R").value(), Some("x"), "{body}");
        }
    }
}

/// MSBuild turns a `UsingTask`'s `AssemblyFile`'s own `\` into `/` before it
/// expands it where `\` is no separator: `$(P.Split('\')[1])` splits `a/b`
/// on `/`.
#[cfg(not(windows))]
#[test]
fn a_using_task_assembly_file_is_read_with_its_slashes_turned() {
    let body = "<PropertyGroup><P>a/b</P></PropertyGroup><UsingTask TaskName=\"X\" AssemblyFile=\"$(P.Split('\\')[1])\" />";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
    }
}

/// Whether an item's metadata is evaluated item by item is read from the
/// metadata as MSBuild reads it: `&lt;![CDATA[%]]&gt;(Identity)` in an
/// attribute is `%(Identity)`, so with no item MSBuild evaluates no metadata,
/// and a throw in it is no certain rejection.
#[test]
fn per_item_metadata_is_read_from_its_decoded_value() {
    let body = "<PropertyGroup><Z>abc</Z></PropertyGroup><ItemGroup><I Include=\"$(Empty)\" V=\"&lt;![CDATA[%]]&gt;(Identity)\"><M>$(Z[9])</M></I></ItemGroup>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_ne!(
            parsed.rejection.as_ref().map(|r| r.certainty),
            Some(RejectionCertainty::Certain),
            "{body}: {:#?}",
            parsed.rejection
        );
    }
}

/// An inline task's `Evaluate` holding an item list is one the walk does not
/// expand: `@(Flag)` is `false` to MSBuild, which then skips the body, so a
/// throw in the body is no certain rejection.
#[test]
fn an_evaluate_flag_holding_an_item_list_reaches_the_body_perhaps() {
    let body = "<PropertyGroup><P>a</P></PropertyGroup><ItemGroup><Flag Include=\"false\" /></ItemGroup>\
                <UsingTask TaskName=\"X\" TaskFactory=\"RoslynCodeTaskFactory\" AssemblyFile=\"y.dll\">\
                <Task Evaluate=\"@(Flag)\">$(P[9])</Task></UsingTask>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_ne!(
            parsed.rejection.as_ref().map(|r| r.certainty),
            Some(RejectionCertainty::Certain),
            "{body}: {:#?}",
            parsed.rejection
        );
    }
}

/// A condition of the property pass reads an item list its properties'
/// values form as text: `'$(A)$(B)' != ''` is true, `@(I)` being no empty
/// text (probed, `msbuild-condition-oracle`, SDK 10.0.401).
#[test]
fn an_item_list_formed_in_a_property_condition_is_text() {
    let body = "<PropertyGroup><A>@</A><B>(I)</B><R Condition=\"'$(A)$(B)' != ''\">yes</R></PropertyGroup>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
        assert_eq!(parsed.property("R").value(), Some("yes"), "{body}");
    }
}

/// An inline task's body holding an element is its inner XML as serialized:
/// a plain reference in an attribute (`<Reference Include="$(Lib)" />`) is
/// no throw, as in any declaration that names a library by a property.
#[test]
fn a_plain_reference_in_an_inline_task_attribute_is_no_throw() {
    let body = "<PropertyGroup><Lib>abc.dll</Lib></PropertyGroup>\
                <UsingTask TaskName=\"X\" TaskFactory=\"RoslynCodeTaskFactory\" AssemblyFile=\"y.dll\">\
                <Task><Reference Include=\"$(Lib)\" /><Code Type=\"Fragment\" Language=\"cs\">x</Code></Task></UsingTask>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
    }
}

/// An inline task written with Windows line ends is read as MSBuild reads it:
/// its whitespace nodes, carriage returns and all, are dropped, and a plain
/// reference in an attribute is no throw.
#[test]
fn an_inline_task_with_windows_line_ends_is_serialized() {
    let body = "<PropertyGroup><Lib>abc.dll</Lib></PropertyGroup>\r\n\
                <UsingTask TaskName=\"X\" TaskFactory=\"RoslynCodeTaskFactory\" AssemblyFile=\"y.dll\">\r\n\
                <Task>\r\n  <Reference Include=\"$(Lib)\" />\r\n  \
                <Code Type=\"Fragment\" Language=\"cs\"><![CDATA[x]]></Code>\r\n</Task>\r\n</UsingTask>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
    }
}

/// The values an expression on an unheld name is tried as returning include
/// the hyphen a prerelease version joins with: `1$(X)preview` is `1-preview`
/// for MSBuild's `X`, a version, so the walk claims no throw on it.
#[test]
fn a_prerelease_spelling_is_among_the_values_tried() {
    let body = "<PropertyGroup><X>$([System.String]::Copy('-'))</X>\
                <R>$([MSBuild]::VersionLessThan('1$(X)preview', '2.0'))</R></PropertyGroup>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
    }
}

/// An inline task's body in the project's own namespace, as most `.targets`
/// declare it, is serialized with the declaration, which holds no
/// expression: a plain reference in an attribute is no throw.
#[test]
fn an_inline_task_in_the_msbuild_namespace_is_serialized() {
    let tmp = TempDir::new().unwrap();
    let project_path = write_at(
        tmp.path(),
        "proj/p.fsproj",
        "<Project xmlns=\"http://schemas.microsoft.com/developer/msbuild/2003\">\
         <PropertyGroup><Lib>a.dll</Lib></PropertyGroup>\
         <UsingTask TaskName=\"X\" TaskFactory=\"RoslynCodeTaskFactory\" AssemblyFile=\"y.dll\">\
         <Task><Reference Include=\"$(Lib)\" /><Code Type=\"Fragment\" Language=\"cs\">x</Code></Task></UsingTask>\
         <PropertyGroup><After>1</After></PropertyGroup></Project>",
    );
    let parsed = parse_file(&project_path);
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
}

/// A metadatum's value substituted into another's text may move where an
/// expression starts (`%(M)` holding `$(`), so a throw in such text is no
/// certain rejection.
#[test]
fn a_throw_beside_a_metadata_reference_is_no_certain_rejection() {
    let body = "<PropertyGroup><P>abc</P></PropertyGroup>\
                <ItemDefinitionGroup><I><M>$(</M><N>%(M)abc$(P[9])</N></I></ItemDefinitionGroup>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_ne!(
            parsed.rejection.as_ref().map(|r| r.certainty),
            Some(RejectionCertainty::Certain),
            "{body}: {:#?}",
            parsed.rejection
        );
    }
}

/// Under `xml:space="preserve"` MSBuild keeps the whitespace the walk would
/// drop from an inline task's inner text, so the walk declines that reading
/// rather than claim a throw it would form without the space.
#[test]
fn a_task_body_under_xml_space_is_no_certain_rejection() {
    let body = "<PropertyGroup><P>abc</P></PropertyGroup>\
                <UsingTask TaskName=\"X\" TaskFactory=\"RoslynCodeTaskFactory\" AssemblyFile=\"y.dll\">\
                <Task><![CDATA[$]]><Code xml:space=\"preserve\"> </Code><![CDATA[(P[9])]]></Task></UsingTask>";
    for parsed in both_walkers(&format!("  {body}")) {
        assert_ne!(
            parsed.rejection.as_ref().map(|r| r.certainty),
            Some(RejectionCertainty::Certain),
            "{body}: {:#?}",
            parsed.rejection
        );
    }
}

/// A file whose first violation the loader port is not sure of is content the
/// walk does not enter (#1128). With a parse configuration beside the
/// project, an MSBuild that ignores the configuration refuses each of these
/// files (MSB4067 or MSB4068), and one that reads it skips the prefixed
/// element, which the walk, reading elements by local name, would evaluate.
/// So nothing in the file is served, no rejection is claimed, and the hidden
/// content names the file: for the entry project and for an imported file,
/// through both walkers (the pure walker cannot look for a configuration, so
/// for it one may apply anyway).
#[test]
fn a_file_the_port_is_unsure_of_is_not_entered() {
    let files = [
        "<Project xmlns:ext=\"urn:x\"><ext:PropertyGroup><P>wrong</P></ext:PropertyGroup>\
         <PropertyGroup><After>1</After></PropertyGroup></Project>",
        "<Project xmlns:ext=\"urn:x\" xml:space=\"preserve\"><ext:ItemGroup><Compile Include=\"wrong.fs\"/></ext:ItemGroup>\
         <ItemGroup><Compile Include=\"a.fs\"/></ItemGroup></Project>",
    ];
    let not_entered = |parsed: &ParsedProject, file: &Path, names: &[&str], what: &str| {
        assert_eq!(parsed.rejection, None, "{what}: {:#?}", parsed.diagnostics);
        assert!(parsed.is_partial, "{what}");
        for name in names {
            let read = parsed.property(name);
            assert!(!read.is_exact(), "{what}: {name} reads {read:?}");
        }
        assert!(parsed.items_uncertain, "{what}");
        assert!(
            parsed
                .items
                .iter()
                .all(|item| !item.include.ends_with("wrong.fs")),
            "{what}: {:?}",
            paths_of(&parsed.items)
        );
        assert!(parsed.define_constants_uncertain, "{what}");
        assert!(parsed.project_references_uncertain, "{what}");
        assert!(parsed.package_references_uncertain, "{what}");
        let hidden = format!("{:?}", parsed.hidden_content);
        assert!(
            hidden.contains("FileNotEntered")
                && hidden.contains(file.file_name().unwrap().to_str().unwrap()),
            "{what}: {hidden}"
        );
    };
    for text in files {
        // The entry project.
        let tmp = TempDir::new().unwrap();
        write_at(tmp.path(), "proj/Directory.Parse.config", "<ParseConfig />");
        let project_path = write_at(tmp.path(), "proj/p.fsproj", text);
        let project_path = canon(&project_path);
        let parsed = parse_file(&project_path);
        not_entered(
            &parsed,
            &project_path,
            &["P", "After"],
            &format!("entry, imports: {text}"),
        );
        let pure = parse_fsproj(
            &crate::ProjectFile::buffer(&project_path, text)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
        )
        .unwrap();
        not_entered(
            &pure,
            &project_path,
            &["P", "After"],
            &format!("entry, pure: {text}"),
        );
        // An imported file. The entry project's own `After`, written after
        // the import, is served; its `Before` the file may rewrite.
        let tmp = TempDir::new().unwrap();
        write_at(tmp.path(), "proj/Directory.Parse.config", "<ParseConfig />");
        let imported = write_at(tmp.path(), "proj/unsure.props", text);
        let project_path = project(&tmp, "  <Import Project=\"unsure.props\" />", &[]);
        let parsed = parse_file(&project_path);
        not_entered(&parsed, &imported, &["P"], &format!("imported: {text}"));
        assert_eq!(
            parsed.property("After"),
            PropertyRead::Value("1".to_owned()),
            "imported: {text}"
        );
    }
}

/// A `<UsingTask>` child the loader does not take, beside a
/// `Directory.Parse.config` a newer MSBuild may read and skip it by: an
/// unknown element, or a `<Task>` or the `<UsingTask>` itself under a prefix,
/// which the loader reads by its name as written. SDK 10 reads no such file
/// and refuses the project (MSB4067); one that reads it skips the child. The
/// loader port is not sure which, so the walk does not enter the file.
#[test]
fn a_using_task_child_a_parse_configuration_may_skip_is_not_entered() {
    const INLINE: &str = "TaskName=\"X\" TaskFactory=\"RoslynCodeTaskFactory\" \
                          AssemblyFile=\"$(MSBuildToolsPath)/Microsoft.Build.Tasks.Core.dll\"";
    for using_task in [
        "<UsingTask TaskName=\"X\" AssemblyFile=\"y.dll\"><Extension /></UsingTask>".to_owned(),
        format!(
            "<UsingTask {INLINE}><ext:Task xmlns:ext=\"urn:x\" Evaluate=\"off\">x</ext:Task>\
             </UsingTask>"
        ),
        "<ext:UsingTask xmlns:ext=\"urn:x\" TaskName=\"$(Missing)\" AssemblyFile=\"y.dll\" />"
            .to_owned(),
    ] {
        let tmp = TempDir::new().unwrap();
        let project_path = project(
            &tmp,
            &format!("  {using_task}"),
            &[("proj/Directory.Parse.config", "<Configuration />")],
        );
        assert_not_entered(&parse_file(&project_path), &["Before", "After"]);
    }
}

/// A file MSBuild's loader refuses (`<I Include=""/>`, MSB4035), imported as
/// itself and again through a link to it: each `<Import>` loads it, and the
/// walk reports the refusal at each. Both are true; MSBuild refuses the
/// project at the first.
#[cfg(unix)]
#[test]
fn a_refused_file_imported_under_two_spellings_is_reported_at_each_import() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"bad.props\" />\n  <Import Project=\"link.props\" />",
        &[(
            "proj/bad.props",
            "<Project><ItemGroup><I Include=\"\" /></ItemGroup></Project>",
        )],
    );
    std::os::unix::fs::symlink("bad.props", tmp.path().join("proj/link.props")).unwrap();
    let parsed = parse_file(&project_path);
    assert_rejected(&parsed, &["Before", "After"]);
    let source = host_fs::read_to_string(&project_path).unwrap();
    let at: Vec<&str> = parsed
        .diagnostics
        .iter()
        .filter(|d| matches!(d.kind, DiagnosticKind::Rejected { .. }))
        .map(|d| &source[d.span.clone()])
        .collect();
    assert_eq!(
        at,
        [
            "<Import Project=\"bad.props\" />",
            "<Import Project=\"link.props\" />"
        ],
        "{:#?}",
        parsed.diagnostics
    );
}
