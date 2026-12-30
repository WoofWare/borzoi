//! Generate MSBuild property values and item metadata ([`Kind::PropertyValue`]).
//!
//! Use [`Value::render`] to vary the value your test would normally write.
//! For example, a template can append text to `true` to check whether a
//! reader accepts the word without checking the rest of the input.
//! Check [`Value::write`] to see whether to restore the original value
//! later in the project.
//!
//! If a property contains a file name or path, also try the names from
//! [`super::name::as_text`] and declare both kinds in the census.

use std::sync::OnceLock;

use super::{Alphabet, Dimension, Entry, Kind};

/// How to produce a property or metadata value from the original text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// Replace every `{}` in the template with the original text.
    Template(&'static str),
    /// Append a string to the original text the specified number of times.
    Repeat(&'static str, usize),
}

/// Whether the project sets the property again later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    /// Leave this value in effect.
    Final,
    /// Restore the original value later. A read between the two assignments
    /// still sees the modified value.
    ThenPlain,
}

/// A template and the sequence of assignments the test should make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Value {
    /// How to vary the original text.
    pub text: Text,
    /// Whether to follow this assignment with the original value.
    pub write: Write,
}

impl Value {
    /// Returns the modified text for a property whose original value is `plain`.
    pub fn render(&self, plain: &str) -> String {
        match self.text {
            Text::Template(template) => template.replace("{}", plain),
            Text::Repeat(unit, n) => {
                let mut out = String::with_capacity(plain.len() + unit.len() * n);
                out.push_str(plain);
                for _ in 0..n {
                    out.push_str(unit);
                }
                out
            }
        }
    }
}

const fn last(template: &'static str) -> Value {
    Value {
        text: Text::Template(template),
        write: Write::Final,
    }
}

const fn reset(template: &'static str) -> Value {
    Value {
        text: Text::Template(template),
        write: Write::ThenPlain,
    }
}

const TABLE: &[(Dimension, Value, &str)] = &[
    // Options, in each spelling fsc reads one, and slash spellings it does not.
    (
        Dimension::Option,
        last("--out:obj/Evil.dll"),
        "fsc's long output switch",
    ),
    (
        Dimension::Option,
        last("-o:Evil.dll"),
        "fsc's short output switch",
    ),
    (
        Dimension::Option,
        last("/o:obj/Evil.dll"),
        "the short switch behind a slash",
    ),
    (
        Dimension::Option,
        last("/out:obj/Evil.dll"),
        "the long switch behind a slash, whose value holds a second slash, so fsc reads no option here: \
         a reader that takes it for the output switch is wrong",
    ),
    (
        Dimension::Option,
        last("--out"),
        "the output switch with no value, which a parser that splits at the colon misreads",
    ),
    (
        Dimension::Option,
        last("-o:"),
        "the output switch with an empty value",
    ),
    (
        Dimension::Option,
        last("--o:Evil.dll"),
        "a switch fsc does not know, which a lenient reader records as a source",
    ),
    (
        Dimension::Option,
        last("-O"),
        "the optimisation switch, which a reader that lowers case takes for the output switch",
    ),
    (
        Dimension::Option,
        last("-a"),
        "fsc's shorthand for a library target",
    ),
    (
        Dimension::Option,
        last("--target:module"),
        "a netmodule target, whose output no assembly reader reads",
    ),
    (
        Dimension::Option,
        last("--refout:obj/Evil.dll"),
        "a second output, written beside the first",
    ),
    (
        Dimension::Option,
        last("--langversion:?"),
        "the switch that makes fsc print its versions and exit, which breaks a resident oracle's protocol",
    ),
    (
        Dimension::Option,
        last("--platform:anycpu32bitpreferred"),
        "a platform fsc rejects for a library",
    ),
    // An option behind padding.
    (
        Dimension::PaddedOption,
        last(" --out:obj/Evil.dll"),
        "an option behind a space",
    ),
    (
        Dimension::PaddedOption,
        last("{} --out:obj/Evil.dll"),
        "an option behind the plain value and a space",
    ),
    (
        Dimension::PaddedOption,
        last("{}\t-o:Evil.dll"),
        "an option behind a tab",
    ),
    // An option behind a line break, and behind breaks fsc does not split at.
    (
        Dimension::OptionAfterLineBreak,
        last("{}\n--out:obj/Evil.dll"),
        "an option on the response file's next line",
    ),
    (
        Dimension::OptionAfterLineBreak,
        last("{}\r-o:Evil.dll"),
        "an option behind a bare carriage return, which fsc's response-file reader splits at",
    ),
    (
        Dimension::OptionAfterLineBreak,
        last("{}\r\n/out:obj/Evil.dll"),
        "a slash spelling behind a carriage return and line feed, whose value holds a second slash, so \
         fsc reads no option here",
    ),
    (
        Dimension::OptionAfterLineBreak,
        last("{}%0A--out%3Aobj/Evil.dll"),
        "the line break and the colon escaped, to be decoded on the way to the compiler",
    ),
    (
        Dimension::OptionAfterLineBreak,
        last("{}\u{85}--out:obj/Evil.dll"),
        "text behind NEL, at which .NET's StreamReader.ReadLine does not split, so behind a non-blank \
         value fsc reads no option here: a reader that splits at NEL is wrong (behind a blank one, \
         fsc's trim strips NEL and reads the option)",
    ),
    (
        Dimension::OptionAfterLineBreak,
        last("{}\u{2028}--out:obj/Evil.dll"),
        "text behind the line separator, at which .NET's StreamReader.ReadLine does not split, so \
         behind a non-blank value fsc reads no option here: a reader that splits at it is wrong \
         (behind a blank one, fsc's trim strips it and reads the option)",
    ),
    // Response files.
    (
        Dimension::ResponseFile,
        last("@evil.rsp"),
        "a response file",
    ),
    (
        Dimension::ResponseFile,
        last("{} @evil.rsp"),
        "a response file behind the plain value: one framework's build silently dropped its compile",
    ),
    (
        Dimension::ResponseFile,
        last("@"),
        "a response file with no name",
    ),
    // Quotes.
    (
        Dimension::QuotedArgument,
        last("--o\"\"ut:Evil.dll"),
        "quotes inside a switch's name, which the command line removes",
    ),
    (
        Dimension::QuotedArgument,
        last("--doc:\"API out docs.xml\""),
        "a quoted argument holding a space and the word `out`, which splitting at spaces breaks",
    ),
    (
        Dimension::QuotedArgument,
        last("\"--out:Evil.dll\""),
        "a whole option inside quotes",
    ),
    (
        Dimension::QuotedArgument,
        last("--doc:\"a\n--out:Evil.dll\""),
        "a line break inside a quoted argument",
    ),
    (
        Dimension::QuotedArgument,
        last("\"{}"),
        "a quote that never closes",
    ),
    // Properties the build sets for itself.
    (
        Dimension::SelfSetProperty,
        last("{}$(_MSBUILDTLENABLED)"),
        "set by MSBuild's command line to 0 or 1, and unset to an evaluation outside a build",
    ),
    (
        Dimension::SelfSetProperty,
        last("{}$(MSBuildLoadMicrosoftTargetsReadOnly)"),
        "set by MSBuild's command line",
    ),
    (
        Dimension::SelfSetProperty,
        last("{}$(MSBUILDUSESERVER)"),
        "set by the dotnet CLI when unset",
    ),
    (
        Dimension::SelfSetProperty,
        last("{}$(MSBuildBinaryLoggerEnabled)"),
        "set when a binary log is asked for: a build that reads it detects its own instrumentation",
    ),
    (
        Dimension::SelfSetProperty,
        last("{}$(MSBUILDLOGTASKINPUTS)"),
        "a variable an oracle sets to read task inputs, which the project can read back",
    ),
    (
        Dimension::SelfSetProperty,
        last("{}$(MSBuildIsRestoring)"),
        "a global of the restore's evaluation alone",
    ),
    (
        Dimension::SelfSetProperty,
        last("{}$(DOTNET_HOST_PATH)"),
        "set by the dotnet CLI to the muxer that runs the build",
    ),
    // Values that read the build itself.
    (
        Dimension::ReadsTheBuild,
        last("{}$([System.Environment]::CommandLine.Length)"),
        "the build's own command line: loggers and switches an oracle adds are visible in it",
    ),
    (
        Dimension::ReadsTheBuild,
        last("{}$([System.IO.Directory]::GetCurrentDirectory().Length)"),
        "the working directory, which a served evaluation does not know",
    ),
    (
        Dimension::ReadsTheBuild,
        last("{}$(MSBuildStartupDirectory.Length)"),
        "the directory MSBuild was started from",
    ),
    (
        Dimension::ReadsTheBuild,
        last("{}$([System.IO.File]::Exists('obj/project.assets.json'))"),
        "a file the restore writes, probed against the working directory: one value before a restore and another after",
    ),
    (
        Dimension::ReadsTheBuild,
        last("{}$([System.DateTime]::Now.Ticks)"),
        "the time: no two evaluations agree",
    ),
    (
        Dimension::ReadsTheBuild,
        last("{}$([System.Environment]::ProcessId)"),
        "the process: an oracle in another process cannot agree",
    ),
    // Padding.
    (Dimension::Padded, last(" {} "), "padded on both sides"),
    (Dimension::Padded, last("{} "), "a trailing space"),
    (Dimension::Padded, last("\t{}"), "a leading tab"),
    (Dimension::Padded, last("{}\n"), "a trailing line feed"),
    (
        Dimension::Padded,
        last("\n    {}\n  "),
        "the value on a line of its own, as an indented element is written",
    ),
    // Separators in what is used as one path component.
    (
        Dimension::PathSeparator,
        last("{}/x"),
        "a separator inside a name: the output lands in another directory",
    ),
    (
        Dimension::PathSeparator,
        last("tmp/{}"),
        "a directory prefix with no trailing separator of its own",
    ),
    (
        Dimension::PathSeparator,
        last("{}/"),
        "a trailing separator",
    ),
    (
        Dimension::PathSeparator,
        last("/{}"),
        "a leading separator: rooted",
    ),
    (
        Dimension::PathSeparator,
        last("{}\\x"),
        "a backslash, which MSBuild may rewrite to a separator",
    ),
    (
        Dimension::PathSeparator,
        last("../{}"),
        "the parent directory",
    ),
    // Blank values.
    (Dimension::Blank, last(""), "set, and empty"),
    (Dimension::Blank, last(" "), "one space"),
    (Dimension::Blank, last("\t\n"), "whitespace alone"),
    // Hostile, then put back.
    (
        Dimension::OverwrittenLater,
        reset("--out:obj/Evil.dll"),
        "an option the SDK captures into another property before the project resets it",
    ),
    (
        Dimension::OverwrittenLater,
        reset("{}%0A--out:obj/Evil.dll"),
        "an escaped line break and an option, reset later",
    ),
    (
        Dimension::OverwrittenLater,
        reset("{}$(_MSBUILDTLENABLED)"),
        "a self-set property read into a value that is reset later",
    ),
    // Spellings .NET's number parse reads at its edge.
    (
        Dimension::NumberSpelling,
        last("NaN"),
        "a number every comparison is false on",
    ),
    (
        Dimension::NumberSpelling,
        last("-Infinity"),
        "an infinity, which MSBuild refuses as a number",
    ),
    (
        Dimension::NumberSpelling,
        last("0x{}"),
        "hex, read as a 32-bit signed number",
    ),
    (
        Dimension::NumberSpelling,
        last("{}%00"),
        "a trailing NUL, escaped, which .NET reads as part of the number",
    ),
    (Dimension::NumberSpelling, last("+{}"), "a leading sign"),
    (Dimension::NumberSpelling, last("-0"), "negative zero"),
    (
        Dimension::NumberSpelling,
        last("1e3"),
        "an exponent, which MSBuild does not read",
    ),
    // Spellings at the edge of a version.
    (
        Dimension::VersionSpelling,
        last("{}.-0"),
        "a `-0` component, which .NET's version parse takes",
    ),
    (
        Dimension::VersionSpelling,
        last("0{}"),
        "a leading zero, which .NET's version parse drops and its host refuses in a pin",
    ),
    (
        Dimension::VersionSpelling,
        last("1.2.3.4.5"),
        "five components",
    ),
    (
        Dimension::VersionSpelling,
        last("v{}.2"),
        "a leading `v`, which MSBuild's version functions strip",
    ),
    (
        Dimension::VersionSpelling,
        last("{}.0-beta"),
        "a prerelease suffix, which MSBuild's version functions drop",
    ),
    (
        Dimension::VersionSpelling,
        last("2147483648.0"),
        "a component past `int`",
    ),
    (
        Dimension::VersionSpelling,
        last(" {} . 2 "),
        "padded components",
    ),
    // Spellings at the edge of MSBuild's boolean vocabulary.
    (
        Dimension::BooleanSpelling,
        last("!false"),
        "a negated boolean",
    ),
    (
        Dimension::BooleanSpelling,
        last("ON"),
        "a boolean in another case",
    ),
    (
        Dimension::BooleanSpelling,
        last(" true"),
        "a padded boolean, which MSBuild does not trim",
    ),
    (
        Dimension::BooleanSpelling,
        last("yeſ"),
        "a boolean only ordinal-ignore-case folds",
    ),
    (
        Dimension::BooleanSpelling,
        last("false%00"),
        "a boolean padded with an escaped NUL, which a property function hands on as a NUL and `Boolean.TryParse` trims as padding",
    ),
    // List separators.
    (Dimension::ItemSeparator, last("{};{}"), "two items"),
    (Dimension::ItemSeparator, last(";"), "a separator alone"),
    (
        Dimension::ItemSeparator,
        last("{};;"),
        "empty items after the value",
    ),
    // Text that forms an item or metadata expression.
    (
        Dimension::ItemExpression,
        last("@"),
        "the start of an item list, completed by what follows",
    ),
    (
        Dimension::ItemExpression,
        last("(I->NoSuchFunction())"),
        "the rest of an item transform, after an `@` spliced before it",
    ),
    (Dimension::ItemExpression, last("@(I)"), "a whole item list"),
    (
        Dimension::ItemExpression,
        last("%(M)"),
        "a whole metadata reference",
    ),
    // Case folding outside ASCII.
    (
        Dimension::CaseFolding,
        last("É"),
        "an accented capital, which folds to its small letter",
    ),
    (
        Dimension::CaseFolding,
        last("{}ſ"),
        "a long s, which folds to `S`",
    ),
    // Long values.
    (
        Dimension::LongValue,
        Value {
            text: Text::Repeat("x", 65_536),
            write: Write::Final,
        },
        "a value of 64 KiB",
    ),
    (
        Dimension::LongValue,
        Value {
            text: Text::Repeat(";x", 20_000),
            write: Write::Final,
        },
        "a list of twenty thousand elements",
    ),
];

/// All property and metadata templates to try.
pub fn alphabet() -> &'static Alphabet<Value> {
    static ALPHABET: OnceLock<Alphabet<Value>> = OnceLock::new();
    ALPHABET.get_or_init(|| {
        Alphabet::new(
            Kind::PropertyValue,
            TABLE
                .iter()
                .map(|(dimension, value, why)| Entry {
                    dimension: *dimension,
                    value: *value,
                    why,
                })
                .collect(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Check the order and contents of the table as well as coverage of
    /// every property dimension.
    #[test]
    fn the_alphabet_covers_every_value_dimension() {
        let alphabet = alphabet();
        assert_eq!(alphabet.kind(), Kind::PropertyValue);
        let entries: Vec<_> = alphabet
            .entries()
            .iter()
            .map(|e| (e.dimension, e.value, e.why))
            .collect();
        assert_eq!(entries, TABLE.to_vec());
        let covered: BTreeSet<_> = entries.iter().map(|(d, _, _)| *d).collect();
        assert_eq!(covered, Kind::PropertyValue.dimensions().collect());
    }

    /// Reference model for [`Value::render`]. Split templates at `{}` and
    /// join the parts with the original value.
    fn model(value: &Value, plain: &str) -> String {
        match value.text {
            Text::Template(template) => template.split("{}").collect::<Vec<_>>().join(plain),
            Text::Repeat(unit, n) => format!("{plain}{}", unit.repeat(n)),
        }
    }

    /// Include a value like `a{}b` to detect repeated substitution.
    /// Replacing `{}` inside the original value would change the result.
    const PLAINS: &[&str] = &["", "Demo", "{}", "a{}b", "a;b"];

    #[test]
    fn rendering_substitutes_the_original_value_once_per_placeholder() {
        // Templates holding no `{}`, one at each end, and two, apart and
        // together.
        let templates = [
            "", "x", "{}", "{}x", "x{}", "{}{}", "{};{}", "a{}b{}c", "{{}}",
        ];
        // Units of none, one and two characters, and holding the text of a
        // placeholder, which a unit appends as it is; each none to three
        // times.
        let repeats = ["", "x", ";x", "{}", "a{}"]
            .into_iter()
            .flat_map(|unit| (0..=3).map(move |n| Text::Repeat(unit, n)));
        let grid = templates
            .into_iter()
            .map(Text::Template)
            .chain(repeats)
            .map(|text| Value {
                text,
                write: Write::Final,
            });
        let table = alphabet().entries().iter().map(|e| e.value);
        for value in grid.chain(table) {
            for plain in PLAINS {
                assert_eq!(
                    value.render(plain),
                    model(&value, plain),
                    "{value:?} around {plain:?}"
                );
            }
        }

        // The model's answers, pinned where it could share a mistake.
        assert_eq!(
            last("{} --out:obj/Evil.dll").render("true"),
            "true --out:obj/Evil.dll"
        );
        assert_eq!(last("{};{}").render("Demo"), "Demo;Demo");
        assert_eq!(last("{}").render("{}"), "{}");
        let repeat = |unit, n| Value {
            text: Text::Repeat(unit, n),
            write: Write::Final,
        };
        assert_eq!(repeat(";x", 0).render("a"), "a");
        assert_eq!(repeat(";x", 2).render("a"), "a;x;x");
        assert_eq!(repeat("{}", 1).render("Demo"), "Demo{}");
        let long: Vec<_> = alphabet()
            .of(Dimension::LongValue)
            .map(|e| e.value.render("Demo"))
            .collect();
        assert_eq!(
            long,
            [
                format!("Demo{}", "x".repeat(65_536)),
                format!("Demo{}", ";x".repeat(20_000)),
            ]
        );
    }

    /// Phrase indicating that the compiler reads no option in this example.
    const READS_NONE: &str = "fsc reads no option here";

    /// The single-letter option names this model recognises after `/`.
    const KNOWN_NAMES: &[&str] = &["o"];

    /// Predicts whether the F# compiler will read an option from a response
    /// file containing `text`. This model covers the examples in the table
    /// and recognises only the option names in [`KNOWN_NAMES`].
    fn fsc_reads_an_option(text: &str) -> bool {
        // MSBuild's EscapingUtilities.UnescapeAll decodes each %XX
        // as the character with that code.
        let chars: Vec<char> = text.chars().collect();
        let mut decoded = String::with_capacity(text.len());
        let mut i = 0;
        while i < chars.len() {
            let hex = |c: Option<&char>| c.and_then(|c| c.to_digit(16));
            match (chars[i], hex(chars.get(i + 1)), hex(chars.get(i + 2))) {
                ('%', Some(high), Some(low)) => {
                    decoded.push(char::from_u32(high * 16 + low).expect("a code below 256"));
                    i += 3;
                }
                (c, _, _) => {
                    decoded.push(c);
                    i += 1;
                }
            }
        }
        // ResponseFile.parseFile uses StreamReader.ReadLine (CR,
        // LF and CRLF), then trims each line. Rust and .NET both
        // trim NEL and U+2028 even though neither splits there.
        decoded
            .replace("\r\n", "\n")
            .split(['\r', '\n'])
            .map(str::trim)
            .any(|line| {
                if line.starts_with('-') {
                    return true;
                }
                let Some(rest) = line.strip_prefix('/') else {
                    return false;
                };
                // isSlashOpt accepts a leading slash with no later
                // slash. With a second slash, parseOption recognises
                // a known single-letter option followed by a colon.
                !rest.contains('/')
                    || rest
                        .split_once(':')
                        .is_some_and(|(name, _)| KNOWN_NAMES.contains(&name))
            })
    }

    /// Compare each entry's description with the compiler model, both
    /// for an empty property and for a property whose value is `Demo`.
    #[test]
    fn option_descriptions_agree_with_the_compiler_model() {
        for e in alphabet().entries() {
            if !matches!(
                e.dimension,
                Dimension::Option | Dimension::OptionAfterLineBreak
            ) {
                continue;
            }
            let text = e.value.render("Demo");
            assert_eq!(
                fsc_reads_an_option(&text),
                !e.why.contains(READS_NONE),
                "{text:?}: {}",
                e.why
            );
            // Around a blank value, fsc's trim takes away a break it does not
            // split at: the reason says so exactly where that reading differs.
            let blank = e.value.render("");
            assert_eq!(
                fsc_reads_an_option(&blank) != fsc_reads_an_option(&text),
                e.why.contains("behind a blank one"),
                "{blank:?}: {}",
                e.why
            );
            if e.why.contains("behind a blank one") {
                assert!(fsc_reads_an_option(&blank), "{blank:?}: {}", e.why);
            }
        }
        // The model's answers, pinned where it could share a mistake.
        assert!(fsc_reads_an_option("/o:obj/Evil.dll"));
        assert!(!fsc_reads_an_option("/q:a/b"));
        assert!(!fsc_reads_an_option("//"));
        assert!(fsc_reads_an_option("/"));
        assert!(fsc_reads_an_option("Demo%0A%2Do:x"));
        assert!(!fsc_reads_an_option("Demo%+a-o:x"));
        assert!(fsc_reads_an_option("/out:Evil.dll"));
        assert!(!fsc_reads_an_option("/out:obj/Evil.dll"));
        assert!(fsc_reads_an_option("Demo\r-o:x"));
        assert!(fsc_reads_an_option("Demo%0d%0A -o:x"));
        assert!(!fsc_reads_an_option("Demo\u{85}-o:x"));
        assert!(!fsc_reads_an_option("Demo%zz-o:x"));
    }

    #[test]
    fn only_the_overwritten_dimension_is_reset() {
        for e in alphabet().entries() {
            assert_eq!(
                e.value.write == Write::ThenPlain,
                e.dimension == Dimension::OverwrittenLater,
                "{}",
                e.why
            );
            // No rendered value is the plain one: each is hostile in itself,
            // around a name, a boolean, a number or a version.
            for plain in ["Demo", "true", "false", "1", "1.0"] {
                assert_ne!(e.value.render(plain), plain, "{}", e.why);
            }
            // A blank value is whitespace alone, whatever the plain one.
            if e.dimension == Dimension::Blank {
                for plain in PLAINS {
                    let blank = e.value.render(plain);
                    assert!(blank.trim().is_empty(), "{blank:?}: {}", e.why);
                }
            }
        }
    }
}
