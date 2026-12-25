//! An evaluation MSBuild rejects, where the walk claims it: a file it loads
//! breaks its loader's schema, or an import it makes names no file (MSB4019,
//! MSB4020/MSB4035). The walk keeps going, for the read set and the
//! diagnostics, and publishes nothing as the build's: every property read is
//! inexact and every item facet uncertain ([`ParsedProject::rejection`]).
//!
//! An import that may fail, or that the walk cannot follow, is no rejection:
//! where MSBuild rejects the project there is no answer to match (#1779).
//! Where it does not, it may have loaded a file the walk did not see, and that
//! doubt is held here ([`assert_doubted`]).

use super::*;
use tempfile::TempDir;

/// A condition conjunct MSBuild finds true and the walk cannot evaluate.
const UNDECIDED_TRUE: &str = "'É' == 'é'";

/// The walk claims no rejection, and that content it did not see may have
/// written a name it holds unset, or an item of any list.
fn assert_doubted(parsed: &ParsedProject) {
    assert_eq!(parsed.rejection, None, "{:#?}", parsed.diagnostics);
    assert!(parsed.hidden_content.is_some(), "{:#?}", parsed.diagnostics);
    let read = parsed.property("NeverWritten");
    assert!(!read.is_exact(), "NeverWritten reads {read:?}");
    assert!(parsed.items_uncertain);
    assert!(parsed.define_constants_uncertain);
    assert!(parsed.project_references_uncertain);
    assert!(parsed.package_references_uncertain);
}

/// The walk claims MSBuild rejects the project, and publishes nothing as the
/// build's.
fn assert_rejected(parsed: &ParsedProject, names: &[&str]) {
    assert!(
        parsed.rejection.is_some(),
        "no rejection: {:#?}",
        parsed.diagnostics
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
    assert!(parsed.define_constants_uncertainties.iter().any(
        |c| matches!(&c.kind, DefineConstantsUncertaintyCauseKind::Diagnostic(k) if rejected(k))
    ));
    assert!(parsed.package_reference_uncertainties.iter().any(
        |c| matches!(&c.kind, PackageReferenceUncertaintyCauseKind::Diagnostic(k) if rejected(k))
    ));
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
fn an_undecided_import_of_a_missing_file_is_a_doubt() {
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
    assert_doubted(&parsed);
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
fn an_undecided_import_of_a_wildcard_is_a_doubt() {
    // Under a gate the walk cannot decide, it does not settle what a wildcard
    // matches, nor whether each match loads (matching by UTF-16 unit, a match
    // a link names, a spelling MSBuild collapses), so even one matching nothing
    // is a doubt.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"none/*.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    assert_doubted(&parse_file(&project_path));
}

#[test]
fn an_undecided_import_of_a_missing_file_skipped_by_the_walk_is_a_doubt() {
    // The walk skips an import whose gate it cannot evaluate; MSBuild may
    // take it.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"missing.props\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    assert_doubted(&parse_file(&project_path));
}

#[test]
fn an_undecided_import_of_a_directory_is_a_doubt() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"sub\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[("proj/sub/x.props", "<Project />")],
    );
    assert_doubted(&parse_file(&project_path));
}

#[test]
fn an_undecided_import_with_an_empty_path_is_a_doubt() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!("  <Import Project=\"$(Nothing)\" Condition=\"{UNDECIDED_TRUE}\" />"),
        &[],
    );
    assert_doubted(&parse_file(&project_path));
}

#[test]
fn an_undecided_import_of_an_untrusted_path_is_a_doubt() {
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
    assert_doubted(&parse_file(&project_path));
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
fn a_decided_import_of_an_untrusted_path_is_a_doubt() {
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        &format!(
            "  <PropertyGroup><Where Condition=\"{UNDECIDED_TRUE}\">there.props</Where></PropertyGroup>\n  \
             <Import Project=\"$(Where)\" />"
        ),
        &[("proj/there.props", "<Project />")],
    );
    assert_doubted(&parse_file(&project_path));
}

#[test]
fn a_decided_import_of_malformed_xml_is_a_doubt() {
    // MSB4025.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"bad.props\" />",
        &[("proj/bad.props", "<Project>")],
    );
    assert_doubted(&parse_file(&project_path));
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
fn an_undecided_directory_build_point_of_a_missing_file_is_a_doubt() {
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
    assert_doubted(&parsed);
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
fn an_undecided_sdk_import_of_a_property_made_rooted_path_is_a_doubt() {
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
    assert_doubted(&parse_file_with_sdk(&project_path, resolver));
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
fn a_missing_import_after_content_the_walk_did_not_see_is_a_doubt() {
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
    assert_doubted(&parse_file(&project_path));
}

#[test]
fn a_missing_import_inside_an_import_of_an_uncertain_path_is_a_doubt() {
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
    assert_doubted(&parsed);
}

#[test]
fn a_decided_import_of_a_directory_is_a_doubt() {
    // The walk reads a directory as an I/O failure, which it does not claim.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"sub\" />",
        &[("proj/sub/x.props", "<Project />")],
    );
    assert_doubted(&parse_file(&project_path));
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
fn an_import_msbuild_fails_before_it_collapses_the_path_is_a_doubt() {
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
        assert_doubted(&parse_file(&project_path));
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
        assert_doubted(&parse_file(&project_path));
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
fn an_undecided_import_of_a_backslash_the_working_directory_decides_is_a_doubt() {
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
    assert_doubted(&parsed);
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
    // Imported through a path the walk does not name for certain: whether the
    // `..` pops `sub\x` whole depends on MSBuild's working directory (#903), so
    // MSBuild may load another file.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <PropertyGroup><P>sub\\x/../refused.props</P></PropertyGroup>\n  <Import Project=\"$(P)\" />",
        &[
            ("proj/refused.props", refused),
            ("proj/sub/refused.props", refused),
        ],
    );
    assert_doubted(&parse_file(&project_path));
}

/// Whether the walk did not enter the entry project, of which a parse
/// configuration may skip some (`rejection::judge_load_time`): it claims no
/// rejection, and serves none of `names` nor any facet.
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
            Some(crate::HiddenContent {
                construct: crate::HidingConstruct::Skipped(
                    crate::StructuralCompileItemUncertainty::FileNotEntered { .. }
                ),
                ..
            })
        ),
        "{:?}",
        parsed.hidden_content
    );
}

#[test]
fn a_rule_a_parse_configuration_may_relax_is_claimed_only_where_none_can_apply() {
    // MSB4066. SDK 11 skips the attribute when a parse configuration lists it
    // (#917): one beside the project, one above it, or one the environment
    // names.
    let relaxable = "  <PropertyGroup X=\"1\"><R>x</R></PropertyGroup>";
    let tmp = TempDir::new().unwrap();
    assert_rejected(
        &parse_file(&project(&tmp, relaxable, &[])),
        &["Before", "After"],
    );
    // Where one may apply, it may skip the attribute, so the walk does not
    // enter the file ([`assert_not_entered`]).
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

/// Text MSBuild may throw on, and does not here: whether it may is no reason
/// to withdraw the project (#1779). Each body leaves every facet as it is
/// without it, in both walkers.
#[test]
fn text_msbuild_may_throw_on_withdraws_nothing() {
    let answers = |body: &str| {
        both_walkers(&format!("  {body}")).map(|parsed| {
            assert_eq!(parsed.rejection, None, "{body}");
            (
                parsed.property("Before"),
                parsed.property("After"),
                parsed.property("NeverWritten"),
                parsed.items_uncertain,
                parsed.project_references_uncertain,
                parsed.define_constants_uncertain,
                parsed.hidden_content,
            )
        })
    };
    let without = answers("");
    for body in [
        // #1779's own example, a common idiom.
        "<ItemGroup><None Include=\"notes.txt\"><Link>docs\\%(Filename)%(Extension)</Link></None></ItemGroup>",
        "<ItemGroup><None Include=\"notes.txt\" Link=\"$([System.String]::Copy('x'))\" /></ItemGroup>",
        "<ItemDefinitionGroup><Other><Meta>$(Before)\\%(Filename).rsp</Meta></Other></ItemDefinitionGroup>",
        "<ItemGroup><Other Include=\"@(None->'%(Filename)')\" /></ItemGroup>",
        "<UsingTask TaskName=\"$([System.String]::Copy('$(Before)'))\" AssemblyFile=\"y.dll\" />",
        "<Target Name=\"T\"><PropertyGroup><R Condition=\"tr ue\">x</R></PropertyGroup></Target>",
    ] {
        assert_eq!(answers(body), without, "{body}");
    }
}

/// An SDK import dropped for a rooted path that keeps a `\` says so: nothing
/// else in the project does, and content the walk did not see must have a cause a
/// user can read.
#[test]
#[cfg(not(windows))]
fn an_sdk_import_dropped_for_a_rooted_backslash_is_explained() {
    let tmp = TempDir::new().unwrap();
    let project = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <PropertyGroup><Where>sub\../a.props</Where></PropertyGroup>
  <Import Sdk="My.Locator" Project="/$(Where)" />
</Project>"#,
    );
    let parsed = parse_file_with_sdk_resolution(
        &project,
        super::locators::roots_resolver("My.Locator", vec![tmp.path().to_path_buf()]),
    );
    assert_doubted(&parsed);
    assert!(parsed.is_partial);
    assert!(
        matches!(
            parsed.diagnostics.as_slice(),
            [Diagnostic {
                kind: DiagnosticKind::UnsupportedConstruct { element },
                ..
            }] if element.starts_with("Import Sdk=\"My.Locator\"") && element.contains("keeps a `\\`")
        ),
        "{:#?}",
        parsed.diagnostics
    );
}

/// A file holding something a parse configuration may skip is content the
/// walk does not enter, where a configuration may apply (#1128). With one
/// beside the project, SDK 10 refuses each of these files (MSB4067), and SDK
/// 11, where the configuration names the prefixed element, loads the file and
/// skips the element, which the walk, reading elements by local name, would
/// evaluate. So nothing in the file is served, no rejection is claimed, and
/// the hidden content names the file: for the entry project and for an
/// imported file, through both walkers (the pure walker cannot look for a
/// configuration, so for it one may apply anyway). The skipped element may
/// follow a violation the port is not sure of, which MSBuild may read past.
#[test]
fn a_file_a_parse_configuration_may_skip_some_of_is_not_entered() {
    let child = |child: &str| LoadTimeError::UnrecognizedChild {
        parent: "Project".to_owned(),
        child: child.to_owned(),
    };
    let files = [
        (
            "<Project xmlns:ext=\"urn:x\"><ext:PropertyGroup><P>wrong</P></ext:PropertyGroup>\
             <PropertyGroup><After>1</After></PropertyGroup></Project>",
            child("ext:PropertyGroup"),
        ),
        (
            "<Project xmlns:ext=\"urn:x\" xml:space=\"preserve\"><ext:ItemGroup><Compile Include=\"wrong.fs\"/></ext:ItemGroup>\
             <ItemGroup><Compile Include=\"a.fs\"/></ItemGroup></Project>",
            child("ext:ItemGroup"),
        ),
        (
            "<Project xmlns:ext=\"urn:x\"><ItemDefinitionGroup><Compile><Meta>a@(b</Meta></Compile></ItemDefinitionGroup>\
             <ext:PropertyGroup><P>wrong</P></ext:PropertyGroup><PropertyGroup><After>1</After></PropertyGroup></Project>",
            child("ext:PropertyGroup"),
        ),
        (
            "<Project><PropertyGroup ext:Condition=\"false\" xmlns:ext=\"urn:x\"><P>wrong</P></PropertyGroup>\
             <PropertyGroup><After>1</After></PropertyGroup></Project>",
            LoadTimeError::UnrecognizedAttribute {
                element: "PropertyGroup".to_owned(),
                attribute: "ext:Condition".to_owned(),
            },
        ),
    ];
    let not_entered = |parsed: &ParsedProject,
                       file: &Path,
                       names: &[&str],
                       construct: &LoadTimeError,
                       what: &str| {
        assert_eq!(parsed.rejection, None, "{what}: {:#?}", parsed.diagnostics);
        // The construct a configuration may skip is named, the attribute
        // where it is one.
        assert!(
            parsed.diagnostics.iter().any(|d| d.kind
                == DiagnosticKind::MaySkipUnderParseConfiguration {
                    construct: construct.clone()
                }),
            "{what}: {:#?}",
            parsed.diagnostics
        );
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
    for (text, construct) in &files {
        let text = *text;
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
            construct,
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
            construct,
            &format!("entry, pure: {text}"),
        );
        // An imported file. The entry project's own `After`, written after
        // the import, is served; its `Before` the file may rewrite.
        let tmp = TempDir::new().unwrap();
        write_at(tmp.path(), "proj/Directory.Parse.config", "<ParseConfig />");
        let imported = write_at(tmp.path(), "proj/unsure.props", text);
        let project_path = project(&tmp, "  <Import Project=\"unsure.props\" />", &[]);
        let parsed = parse_file(&project_path);
        not_entered(
            &parsed,
            &imported,
            &["P"],
            construct,
            &format!("imported: {text}"),
        );
        assert_eq!(
            parsed.property("After"),
            PropertyRead::Value("1".to_owned()),
            "imported: {text}"
        );
    }
}

/// A file the walk does not enter may import one whose root opts any global
/// out, as `<Project TreatAsLocalProperty="TargetFramework">` lets a write beat
/// the caller's `TargetFramework`: every global's opt-out is left undecided,
/// the caller's own included, where a file it walks would have named none.
#[test]
fn a_file_the_walk_does_not_enter_leaves_every_globals_opt_out_undecided() {
    let extras = || {
        HashMap::from([
            ("TargetFramework".to_owned(), "net10.0".to_owned()),
            ("Configuration".to_owned(), "Debug".to_owned()),
        ])
    };
    let nested = (
        "proj/local.props",
        "<Project TreatAsLocalProperty=\"TargetFramework\"><PropertyGroup>\
         <TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>",
    );
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"i.props\" />",
        &[
            ("proj/Directory.Parse.config", "<ParseConfig />"),
            (
                "proj/i.props",
                "<Project xmlns:ext=\"urn:x\"><ext:PropertyGroup />\
                 <Import Project=\"local.props\" /></Project>",
            ),
            nested,
        ],
    );
    let parsed = parse_file_with_extras(&project_path, extras());
    assert!(
        format!("{:?}", parsed.hidden_content).contains("FileNotEntered"),
        "{:?}",
        parsed.hidden_content
    );
    assert_eq!(
        parsed.opt_outs_undecided_by,
        Some(tmp.path().join("proj/i.props"))
    );
    // No document named an opt-out the walk read.
    assert!(parsed.locally_overridable_properties.is_empty());
    // A walked file that opts nothing out leaves the globals read-only.
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <Import Project=\"i.props\" />",
        &[
            ("proj/Directory.Parse.config", "<ParseConfig />"),
            ("proj/i.props", "<Project><PropertyGroup /></Project>"),
        ],
    );
    let parsed = parse_file_with_extras(&project_path, extras());
    assert_eq!(parsed.hidden_content, None);
    assert_eq!(parsed.opt_outs_undecided_by, None);
    assert!(parsed.locally_overridable_properties.is_empty());
}

/// A file that breaks no rule of the loader costs it one pass, and no query of
/// the disk for a parse configuration, whether one stands beside the project,
/// above it, or nowhere: as many passes as files, and no
/// `Directory.Parse.config` in the read set.
#[test]
fn a_file_that_breaks_no_rule_costs_one_loader_pass_and_no_configuration_query() {
    for config in [
        None,
        Some("proj/Directory.Parse.config"),
        Some("Directory.Parse.config"),
    ] {
        let tmp = TempDir::new().unwrap();
        let mut files = vec![
            (
                "proj/a.props",
                "<Project><Import Project=\"b.props\" />\
                 <PropertyGroup><A>1</A></PropertyGroup></Project>",
            ),
            (
                "proj/b.props",
                "<Project><PropertyGroup><B>1</B></PropertyGroup></Project>",
            ),
        ];
        files.extend(config.map(|config| (config, "<ParseConfig />")));
        let project_path = canon(&project(&tmp, "  <Import Project=\"a.props\" />", &files));
        let before = crate::evaluator::loader::passes();
        let parsed = Through::Reference
            .evaluate(
                &host_fs::read_to_string(&project_path).unwrap(),
                &project_path,
                &HashMap::new(),
                &HashMap::new(),
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            crate::evaluator::loader::passes() - before,
            3,
            "{config:?}: one pass for each of three files"
        );
        assert_eq!(parsed.property("B"), PropertyRead::Value("1".to_owned()));
        let queried: Vec<_> = parsed
            .read_set
            .reads()
            .iter()
            .filter(|read| read.path.ends_with("Directory.Parse.config"))
            .collect();
        assert!(queried.is_empty(), "{config:?}: {queried:?}");
    }
}

/// Where a parse configuration may apply, a file holding nothing one may skip
/// is walked as where none may: a violation the port is not sure of withdraws
/// nothing (#1779), and a rule no configuration relaxes, after an element one
/// may skip, is claimed, since MSBuild refuses the file whatever the
/// configuration skips.
#[test]
fn a_file_a_parse_configuration_cannot_change_is_walked() {
    let entered = [
        "  <ItemDefinitionGroup><Compile><Meta>a@(b</Meta></Compile></ItemDefinitionGroup>",
        "  <ItemDefinitionGroup><Compile><Meta>@(Compile, ',')</Meta></Compile></ItemDefinitionGroup>",
    ];
    for body in entered {
        let tmp = TempDir::new().unwrap();
        let project_path = project(
            &tmp,
            body,
            &[("proj/Directory.Parse.config", "<ParseConfig />")],
        );
        let parsed = parse_file(&project_path);
        assert_eq!(parsed.rejection, None, "{body}: {:#?}", parsed.diagnostics);
        assert_eq!(parsed.hidden_content, None, "{body}");
        assert_eq!(
            parsed.property("After"),
            PropertyRead::Value("1".to_owned()),
            "{body}"
        );
    }
    let tmp = TempDir::new().unwrap();
    let project_path = project(
        &tmp,
        "  <ext:PropertyGroup xmlns:ext=\"urn:x\"><P>x</P></ext:PropertyGroup>\n  \
         <PropertyGroup><MSBuildProjectName>x</MSBuildProjectName></PropertyGroup>",
        &[("proj/Directory.Parse.config", "<ParseConfig />")],
    );
    assert_rejected(&parse_file(&project_path), &["Before", "After"]);
}
