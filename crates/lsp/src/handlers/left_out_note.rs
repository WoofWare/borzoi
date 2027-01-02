//! What an explanation says of a referenced project's build that we found and
//! didn't read.

use std::path::Path;

use super::hover::code_span;
use crate::semantic::PerhapsOldBuild;

/// The note for the build of a referenced project that we found and didn't read.
/// It can be understood without the server's log or the project itself.
pub(super) fn left_out_note(build: &PerhapsOldBuild) -> String {
    format!(
        "_The analyzer didn't read {}. It may be an old build, because the {} of {} may send the \
         build to another folder. Building again doesn't help._",
        code_span(&path_text(&build.dll)),
        code_span(build.sign.property()),
        code_span(&path_text(&build.project))
    )
}

/// `path` on one line: each control character, and each character that Unicode
/// has to separate lines or paragraphs, is written as its escape (a line feed as
/// a backslash and an `n`).
fn path_text(path: &Path) -> String {
    let mut out = String::new();
    for c in path.display().to_string().chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handlers::hover::quotes_are_fenced;
    use crate::project_graph::BuildsElsewhere;
    use borzoi_oracle_harness::hostile::{Dimension, coverage, mixes, name};
    use proptest::test_runner::{Config, TestCaseError, TestRunner};
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    use std::collections::BTreeSet;

    /// `text` as the note is to show it.
    fn on_one_line(text: &str) -> String {
        text.chars()
            .map(|c| match c {
                '\n' => r"\n".to_owned(),
                '\r' => r"\r".to_owned(),
                '\t' => r"\t".to_owned(),
                '\u{2028}' | '\u{2029}' => format!(r"\u{{{:x}}}", u32::from(c)),
                c if c.is_control() => format!(r"\u{{{:x}}}", u32::from(c)),
                c => c.to_string(),
            })
            .collect()
    }

    /// The note for a build in the folder `folder`, whose DLL is `dll`, is one
    /// emphasised line that shows both paths, as Markdown reads it. Returns
    /// whether a path had to be escaped.
    fn check(folder: &str, dll: &str) -> Result<&'static str, String> {
        let build = PerhapsOldBuild {
            project: format!("/w/{folder}").into(),
            sign: BuildsElsewhere::OutputPath,
            dll: format!("/w/{folder}/{dll}").into(),
        };
        let note = left_out_note(&build);
        if note.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
            return Err(format!("{note:?} isn't one line"));
        }
        if !quotes_are_fenced(&note) {
            return Err(format!("{note:?} trips the hover's assertion"));
        }
        let events: Vec<Event> = Parser::new(&note).collect();
        let code = |text: String| Event::Code(text.into());
        let want = [
            Event::Start(Tag::Paragraph),
            Event::Start(Tag::Emphasis),
            Event::Text("The analyzer didn't read ".into()),
            code(on_one_line(&format!("/w/{folder}/{dll}"))),
            Event::Text(". It may be an old build, because the ".into()),
            code("OutputPath".to_owned()),
            Event::Text(" of ".into()),
            code(on_one_line(&format!("/w/{folder}"))),
            Event::Text(
                " may send the build to another folder. Building again doesn't help.".into(),
            ),
            Event::End(TagEnd::Emphasis),
            Event::End(TagEnd::Paragraph),
        ];
        if events != want {
            return Err(format!("{note:?} is read as {events:?}"));
        }
        let whole = format!("{folder}/{dll}");
        Ok(if on_one_line(&whole) == whole {
            "as it is"
        } else {
            "escaped"
        })
    }

    /// The note shows any two names: each hostile one as the folder and as the
    /// DLL, and random ones over what matters to Markdown, with a hostile one
    /// mixed in.
    #[test]
    fn the_note_shows_any_path_on_one_line() {
        let census = coverage::open(
            file!(),
            "left_out_note_paths",
            &[(
                Dimension::NonUtf8,
                "the note is text, which shows such a path with replacement characters",
            )],
        );
        let hostile = name::as_text("Lib", ".dll");
        let run = |drawn: &[Dimension], folder: &str, dll: &str| -> Result<(), String> {
            let outcome = check(folder, dll)?;
            census.reached(&drawn.iter().copied().collect::<BTreeSet<_>>(), outcome);
            Ok(())
        };
        for entry in &hostile {
            run(&[entry.dimension], &entry.value, "Lib.dll").unwrap_or_else(|why| panic!("{why}"));
            run(&[entry.dimension], "Lib", &entry.value).unwrap_or_else(|why| panic!("{why}"));
        }
        for c in (0..=0x9f)
            .chain([0x2028, 0x2029])
            .filter_map(char::from_u32)
        {
            run(&[], &format!("a`{c}`"), "Lib.dll").unwrap_or_else(|why| panic!("{why}"));
        }
        let config = Config {
            cases: 1024,
            failure_persistence: None,
            ..Config::default()
        };
        let text = || proptest::string::string_regex("[`\n\r a]{1,8}").expect("a pattern");
        let entropy = (proptest::num::u64::ANY, proptest::num::u64::ANY);
        TestRunner::new(config)
            .run(&(text(), text(), entropy), |(folder, dll, (mix, pick))| {
                let drawn = mixes(mix).then(|| &hostile[(pick % hostile.len() as u64) as usize]);
                let result = match drawn {
                    Some(entry) => run(&[entry.dimension], &folder, &entry.value),
                    None => run(&[], &folder, &dll),
                };
                result.map_err(TestCaseError::fail)
            })
            .unwrap_or_else(|why| panic!("{why}"));
        census.finish(
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
             handlers::left_out_note::tests::the_note_shows_any_path_on_one_line",
        );
    }
}
