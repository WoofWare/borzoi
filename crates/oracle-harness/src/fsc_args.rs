//! Read the arguments that MSBuild passes to the F# compiler.
//!
//! [`crate::msbuild_oracle::fsc_args`] captures the response file from a
//! real build. Use [`FscArguments::parse`] if you already have its text.
//! For example, a project can specify several assembly references and
//! override its output path. The compiler keeps all the references in
//! order and uses the last output path.
//!
//! ```
//! use borzoi_oracle_harness::fsc_args::FscArguments;
//!
//! let args = FscArguments::parse("-r:A.dll\n-o:Old.dll\n-r:B.dll\n-o:obj/New.dll\nApp.fs").unwrap();
//! assert_eq!(args.references, ["A.dll", "B.dll"]);
//! assert_eq!(args.assembly_name().as_deref(), Some("New"));
//! assert_eq!(args.sources, ["App.fs"]);
//! ```

/// One compiler option. For example, `--define:DEBUG` has the name
/// `define` and the argument `DEBUG`. Any further colons belong to the
/// argument. An option without a colon has an empty argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FscOption {
    pub name: String,
    pub argument: String,
}

/// Arguments grouped by purpose. Use [`Self::options`] to inspect an
/// option without a dedicated field, or to see every occurrence of an
/// option the compiler can override.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FscArguments {
    /// Last nonempty output path supplied by `-o:` or `--out:`.
    pub output: Option<String>,
    /// `-r:`/`--reference:`, in order.
    pub references: Vec<String>,
    /// `-d:`/`--define:`, in order.
    pub defines: Vec<String>,
    /// Last nonempty value of `--langversion:`.
    pub lang_version: Option<String>,
    /// Target selected by the last `--target:` with a value or by
    /// `-a`, which selects `library`.
    pub target: Option<String>,
    /// Source files in compilation order, with surrounding quotes removed.
    pub sources: Vec<String>,
    /// Every option line, in order.
    pub options: Vec<FscOption>,
}

/// Why the parser couldn't recover a set of compilation arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FscArgsError {
    /// A nested response file such as `@other.rsp`. The parser doesn't
    /// open files referenced by the input.
    ResponseFile(String),
    /// The line looks like a switch but has an invalid option form,
    /// such as `--o:x` or `-out:x`.
    UnrecognisedOption(String),
    /// An assembly such as `Custom.dll` appeared among the source files.
    PositionalAssembly(String),
    /// An unquoted `.resx` file appeared among the source files (FS2023).
    PositionalResource(String),
    /// The compiler would print information and exit without compiling.
    /// Examples include `--version`, `--help`, `-?` and `--langversion:?`.
    Terminal(String),
}

impl FscArguments {
    /// Reads one argument per line. Accepts CRLF, CR and LF line endings.
    /// Skips blank lines and lines beginning with `#`, then trims whitespace
    /// from each remaining line.
    ///
    /// # Errors
    ///
    /// Returns [`FscArgsError`] on unsupported input or an option that
    /// makes the compiler exit without compiling. A successful parse
    /// doesn't guarantee a successful build. For example, the parser can
    /// record an option name that the compiler won't recognise.
    pub fn parse(file: &str) -> Result<FscArguments, FscArgsError> {
        // Follow ResponseFile.parseFile and parseOption in CompilerOptions.fs.
        // The fsc_args_oracle_calibration tests in borzoi-msbuild check the
        // result against files produced by a real compilation.
        let mut args = FscArguments::default();
        for raw in file.split("\r\n").flat_map(|l| l.split(['\r', '\n'])) {
            if raw.trim().is_empty() || raw.starts_with('#') {
                continue;
            }
            let line = raw.trim();
            if line.starts_with('@') {
                return Err(FscArgsError::ResponseFile(line.to_string()));
            }
            // A second slash usually makes this a path. The exception
            // is a one-letter switch that takes a value. For example,
            // `/o:d/B.dll` sets the output but `/a:/src/A.fs` is a path.
            let option = parse_option(line).filter(|option| {
                !line.starts_with('/')
                    || is_slash_option(line)
                    || FSC_ONE_LETTER_OPTIONS_WITH_ARGUMENT.contains(&option.name.as_str())
            });
            let Some(option) = option else {
                if line.starts_with('-') || is_slash_option(line) {
                    return Err(FscArgsError::UnrecognisedOption(line.to_string()));
                }
                // fsc trims a source's quotes after classifying the line
                // (`FileSystemUtils.trimQuotes`), and takes a positional
                // `.dll` for an assembly it rejects (FS2020), not a source.
                let source = line.trim_matches([' ', '"']);
                if source.to_ascii_lowercase().ends_with(".dll") {
                    return Err(FscArgsError::PositionalAssembly(source.to_string()));
                }
                // fsc stops at a positional resource file (FS2023), checking
                // the argument as written, before it trims quotes: a quoted
                // `"data.resx"` is a source.
                if line.to_ascii_lowercase().ends_with(".resx") {
                    return Err(FscArgsError::PositionalResource(source.to_string()));
                }
                args.sources.push(source.to_string());
                continue;
            };
            if FSC_TERMINAL_OPTIONS.contains(&line) {
                return Err(FscArgsError::Terminal(line.to_string()));
            }
            let value = (!option.argument.is_empty()).then(|| option.argument.clone());
            match option.name.as_str() {
                "o" | "out" => args.output = value.or(args.output),
                "r" | "reference" => args.references.extend(value),
                "d" | "define" => args.defines.extend(value),
                "langversion" => args.lang_version = value.or(args.lang_version),
                "target" => args.target = value.or(args.target),
                "a" if option.argument.is_empty() => args.target = Some("library".to_string()),
                _ => {}
            }
            args.options.push(option);
        }
        Ok(args)
    }

    /// Parse the argument list as MSBuild writes it to the response
    /// file. An embedded newline starts a new argument.
    pub fn parse_arguments(args: &[String]) -> Result<FscArguments, FscArgsError> {
        FscArguments::parse(&args.join("\n"))
    }

    /// Returns the assembly name derived from [`Self::output`], or `None`
    /// if no output path was supplied.
    pub fn assembly_name(&self) -> Option<String> {
        self.output.as_deref().map(assembly_name_of)
    }
}

/// Returns the file name without its final extension. For example,
/// `obj/Acme.App.dll` gives `Acme.App`. Only `/` separates directories.
pub fn assembly_name_of(path: &str) -> String {
    // DecideNames in CompilerConfig.fs calls GetFileName followed by
    // GetFileNameWithoutExtension on the hosts used for these tests.
    let file = path.rsplit('/').next().unwrap_or(path);
    match file.rfind('.') {
        Some(dot) => file[..dot].to_string(),
        None => file.to_string(),
    }
}

/// Exact options that make the compiler exit successfully without
/// compiling, checked against SDK 10.0.401. For example, `--version`
/// exits but `--version:1.2.3.4` compiles with warning FS0075.
const FSC_TERMINAL_OPTIONS: &[&str] = &[
    "--version",
    "/version",
    "--help",
    "/help",
    "--full-help",
    "/full-help",
    "-?",
    "/?",
    "--langversion:?",
    "/langversion:?",
];

/// Single-letter options that take arguments in `CompilerOptions.fs`.
/// The compiler accepts a list for `I` and a string for `d`, `o` and `r`.
const FSC_ONE_LETTER_OPTIONS_WITH_ARGUMENT: &[&str] = &["I", "d", "o", "r"];

/// fsc's `isSlashOpt`: a leading `/` with no other `/` after it, which fsc
/// reads as a switch.
fn is_slash_option(line: &str) -> bool {
    line.starts_with('/') && !line[1..].contains('/')
}

/// Split an option into its name and argument. Return `None` for
/// source paths and for switches the compiler can't parse.
fn parse_option(line: &str) -> Option<FscOption> {
    let chars: Vec<char> = line.chars().collect();
    let argument = line.split(':').skip(1).collect::<Vec<_>>().join(":");
    let is_slash_opt = is_slash_option(line);
    let opt: String = if chars.is_empty() || (chars[0] != '-' && chars[0] != '/') {
        String::new()
    } else if line != "--" {
        if chars.len() == 2 || is_slash_opt || (chars.len() >= 3 && chars[2] == ':') {
            chars[1..].iter().collect()
        } else if line.starts_with("--") {
            if chars.len() >= 4 && chars[3] == ':' {
                String::new()
            } else if chars.len() > 3 {
                chars[2..].iter().collect()
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else {
        line.to_string()
    };
    let name = opt.split(':').next().unwrap_or("").to_string();
    (!name.is_empty()).then_some(FscOption { name, argument })
}

#[cfg(test)]
mod tests {
    use super::{FscArgsError, FscArguments};

    fn parsed_assembly_name(lines: &[&str]) -> Result<Option<String>, FscArgsError> {
        Ok(FscArguments::parse(&lines.join("\n"))?.assembly_name())
    }

    #[test]
    fn assembly_name_comes_from_the_last_output_option() {
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "x.fs"]),
            Ok(Some("A".into()))
        );
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "--out:B.x.dll"]),
            Ok(Some("B.x".into()))
        );
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "/out:B.dll"]),
            Ok(Some("B".into()))
        );
        // Not a switch (a second `/`), so a positional assembly fsc rejects.
        assert!(parsed_assembly_name(&["-o:obj/A.dll", "/out:d/B.dll"]).is_err());
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "/o:d/B.dll"]),
            Ok(Some("B".into()))
        );
        // No option of fsc's is named `x`, and another `/` makes it no
        // switch: a source.
        for line in ["/x:/folder/Example.fs", "/a:/src/A.fs", "/O:/src/A.fs"] {
            assert_eq!(
                FscArguments::parse(&format!("-o:obj/A.dll\n{line}")).map(|a| a.sources),
                Ok(vec![line.to_string()]),
                "{line}"
            );
        }
        assert!(parsed_assembly_name(&["-o:obj/A.dll", "--o:B.dll"]).is_err());
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "--OUT:B.dll"]),
            Ok(Some("A".into()))
        );
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "#--out:B.dll"]),
            Ok(Some("A".into()))
        );
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", " --out:B.dll"]),
            Ok(Some("B".into()))
        );
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "--warnon:1\n--out:B.dll"]),
            Ok(Some("B".into()))
        );
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "-o"]),
            Ok(Some("A".into()))
        );
        assert_eq!(parsed_assembly_name(&["-o:obj/.dll"]), Ok(Some("".into())));
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A..dll"]),
            Ok(Some("A.".into()))
        );
        assert!(parsed_assembly_name(&["-o:obj/A.dll", "@x.rsp"]).is_err());
        assert!(parsed_assembly_name(&["-o:obj/A.dll", "-out:B.dll"]).is_err());
        assert_eq!(
            parsed_assembly_name(&["-o:obj/A.dll", "/abs/x.fs"]),
            Ok(Some("A".into()))
        );
    }

    #[test]
    fn the_short_library_switch_sets_the_target() {
        let args = FscArguments::parse("--target:exe\n-a\nA.fs").unwrap();
        assert_eq!(args.target.as_deref(), Some("library"));
        let args = FscArguments::parse("-a\n--target:exe\nA.fs").unwrap();
        assert_eq!(args.target.as_deref(), Some("exe"));
    }

    #[test]
    fn references_defines_and_sources_preserve_argument_order() {
        let args = FscArguments::parse(
            "-o:obj/A.dll\n-r:/p/FSharp.Core.dll\n--define:DEBUG\n-r:/p/System.Runtime.dll\n\
             --langversion:preview\n--target:library\n--define:NET\nA.fs\nB.fs",
        )
        .unwrap();
        assert_eq!(
            args.references,
            ["/p/FSharp.Core.dll", "/p/System.Runtime.dll"]
        );
        assert_eq!(args.defines, ["DEBUG", "NET"]);
        assert_eq!(args.lang_version.as_deref(), Some("preview"));
        assert_eq!(args.target.as_deref(), Some("library"));
        assert_eq!(args.sources, ["A.fs", "B.fs"]);
        let quoted = FscArguments::parse("-o:A.dll\n\"B.fs\"").unwrap();
        assert_eq!(quoted.sources, ["B.fs"]);
        assert!(FscArguments::parse("-o:A.dll\nCustom.DLL\nA.fs").is_err());
        assert!(FscArguments::parse("-o:A.dll\nbogus.resx\n--out:B.dll").is_err());
        // Quoted, fsc takes it for a source (FS0226, its extension) and reads
        // on: measured with the SDK 10.0.401 fsc, where unquoted stops (FS2023).
        let quoted_resx = FscArguments::parse("-o:A.dll\n\"data.resx\"\n--out:B.dll").unwrap();
        assert_eq!(quoted_resx.sources, ["data.resx"]);
        assert_eq!(quoted_resx.assembly_name().as_deref(), Some("B"));
        // fsc prints its version, or its help, and exits 0 without compiling:
        // there is no assembly to name (SDK 10.0.401).
        for terminal in super::FSC_TERMINAL_OPTIONS {
            assert!(matches!(
                FscArguments::parse(&format!("{terminal}\n-o:Later.dll\nMissing.fs")),
                Err(FscArgsError::Terminal(_))
            ));
        }
        // A near miss is no terminal option: `--version:1.2.3.4` compiles.
        let versioned = FscArguments::parse("--version:1.2.3.4\n-o:Later.dll\nA.fs").unwrap();
        assert_eq!(versioned.assembly_name().as_deref(), Some("Later"));
        assert_eq!(args.options.len(), 7);
    }
}
