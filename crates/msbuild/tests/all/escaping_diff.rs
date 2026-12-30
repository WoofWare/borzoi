//! Check whether decoding MSBuild escapes produces the same text as
//! reading the value of a property. For example, `A%3bB` should give `A;B`.
//! Every answer from the MSBuild `expand` operation must match
//! `unescape` byte for byte.
//!
//! The generated bodies exclude expressions, leading and trailing spaces,
//! and backslashes. Those can trigger property expansion, XML whitespace
//! handling or Unix path rewriting, each tested separately. For example,
//! MSBuild may turn `obj\Debug` into `obj/Debug` depending on its working
//! directory. The result of decoding `%XX` alone doesn't depend on that
//! directory.

use crate::common;

use borzoi_msbuild::test_support::{escape, unescape};
use common::{Oracle, SplitMix64};

/// Characters that make the decoder work for its living: the `%` itself, hex
/// digits in both cases, near-miss non-hex, the other eight reserved
/// characters (so `escape`'s output alphabet is in the space too), and
/// non-ASCII (the UTF-16-char-not-UTF-8-byte question).
const ALPHABET: &[&str] = &[
    "%", "%", "%", // over-represented: escapes are what we are testing
    "0", "1", "2", "5", "a", "b", "e", "f", "A", "F", "9", "3", "c", //
    "z", "g", "x", "-", "_", ".", "/", " ", "#", "&", // NB: no `\` — see above
    "*", "?", "@", "$", "(", ")", ";", "'", // the other eight reserved chars
    "é", "â", "→", // non-ASCII
];

fn gen_value(rng: &mut SplitMix64) -> String {
    let len = 1 + rng.below(12);
    (0..len).map(|_| *rng.pick(ALPHABET)).collect()
}

/// A body MSBuild would read as an expansion (or as malformed) engages a layer
/// this differential is not about. Everything else — including bare `$`, `@`,
/// `%`, `(` and `)` — stays in the space.
fn engages_expansion(s: &str) -> bool {
    s.contains("$(") || s.contains("@(") || s.contains("%(")
}

/// The XML layer trims nothing, but the `expand` op cannot see it; keep the
/// space clear of the edges where the two layers are confusable.
fn touches_xml_layer(s: &str) -> bool {
    s.trim() != s
}

#[track_caller]
fn check(oracle: &mut Oracle, value: &str) {
    let Some(msbuild) = oracle.expand(value, &[]) else {
        panic!(
            "MSBuild refused to evaluate the literal property body {value:?}; \
             a body with no expansion in it cannot fail, so either the \
             generator has drifted into the expansion space or this is a real \
             surprise worth pinning"
        );
    };
    assert_eq!(
        unescape(value),
        msbuild,
        "decoder disagrees with MSBuild on {value:?}"
    );
}

/// The corners the port's source reading turns on, each an assertion about a
/// specific line of `EscapingUtilities.cs` — confirmed here against the real
/// evaluator rather than against my reading of it.
#[test]
fn hand_picked_corners() {
    let mut oracle = Oracle::spawn();
    let corners = [
        // Plain decoding, both hex cases (`TryDecodeHexDigit`, line 31).
        "a%20b",
        "%3B",
        "%3b",
        "B%65ta",
        "1%2E0",
        // Decoded output is never re-scanned (the `UnescapeAll` append loop).
        "%2525",
        "%252520",
        // The next-`%` scan resumes one past the previous `%`, so a failed
        // decode leaves a literal `%` that the next char can follow into an
        // escape.
        "%%41",
        "%zz",
        "%2",
        "%",
        "100%",
        // The composed escape the walker differential caught: `100%` + `100%`.
        "100%100%",
        // One `%XX` is one UTF-16 char, not a UTF-8 byte (line 112).
        "%e2",
        "%E2",
        "%c3%a2",
        // Escaped metacharacters are inert as *text* (their inertness in item
        // specs is E4's differential; here we pin only what they decode to).
        "a%3Bb",
        "a%2Ab",
        "a%2ab",
        "%24(NotAProperty)",
        // An *escaped* backslash is invisible to the unix path fixup, which
        // proves the fixup runs on the escaped text, before unescaping: `.\x`
        // would be rewritten to `./x` (the directory `.` exists), but `.%5cx`
        // comes back with the backslash intact. E1 relies on this ordering —
        // the escaped domain is upstream of every other transformation.
        ".%5cx",
        "%5cx",
        // Decoded control characters and the NUL corner.
        "%09",
        "%0A",
        // Non-ASCII either side of an escape.
        "é%20â",
    ];
    for value in corners {
        assert!(!engages_expansion(value) && !touches_xml_layer(value));
        check(&mut oracle, value);
    }
}

/// Every string `escape` can produce must decode back to the input — the law,
/// but asserted against *MSBuild's* decoder rather than our own, which is the
/// part the in-module proptest cannot do.
#[test]
fn escape_output_round_trips_through_msbuild() {
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(0x5c1c_e5ca_9ed0_1234);
    let mut checked = 0usize;
    for _ in 0..200 {
        let raw = gen_value(&mut rng);
        let escaped = escape(&raw);
        if engages_expansion(&escaped) || touches_xml_layer(&escaped) {
            continue;
        }
        let msbuild = oracle
            .expand(&escaped, &[])
            .expect("an escaped literal body cannot fail to evaluate");
        assert_eq!(
            raw, msbuild,
            "escape({raw:?}) = {escaped:?} did not round-trip through MSBuild"
        );
        checked += 1;
    }
    // `escape` never emits `$(`/`@(`/`%(` (it escapes all three sigils *and*
    // the parens), so nothing should have been filtered out. If this bound ever
    // trips, the filter is eating the space the test is meant to cover.
    assert!(
        checked >= 190,
        "only {checked}/200 escaped values reached the oracle"
    );
}

/// The generated sweep: arbitrary strings over the decoder's working alphabet.
#[test]
fn generated_values_decode_exactly() {
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(0x0e5c_a9ed_2026_0712);
    let mut checked = 0usize;
    let mut skipped = 0usize;
    for _ in 0..600 {
        let value = gen_value(&mut rng);
        if engages_expansion(&value) || touches_xml_layer(&value) {
            skipped += 1;
            continue;
        }
        check(&mut oracle, &value);
        checked += 1;
    }
    // A sanity bound in the mould of the other harnesses' certain-fraction
    // floors: if the filters were to swallow most of the space the test would
    // pass by testing nothing.
    assert!(
        checked >= 400,
        "only {checked} of 600 generated values reached the oracle ({skipped} filtered)"
    );
}
