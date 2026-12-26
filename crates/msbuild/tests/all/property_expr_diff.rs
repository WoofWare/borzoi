//! Differential tests: our `$(…)` property-value expansion
//! ([`substitute`](borzoi_msbuild::test_support::substitute)) vs the real
//! MSBuild evaluator via the `tools/msbuild-condition-oracle` `expand` op.
//!
//! The asserted property is *certain-implies-exact*, the expansion analogue of
//! the condition differential: whenever our `substitute` reports **zero
//! issues** it has committed to the expanded string, and MSBuild must produce
//! that byte-identical string (and not error). Any
//! [`Issue`](borzoi_msbuild::test_support::Issue) — an undefined reference
//! or an unsupported expression — withdraws the claim; partiality is the
//! fail-safe superset over both MSBuild errors and legal-but-unmodelled shapes.
//! See [`check_expand_certain_implies_exact`](common::check_expand_certain_implies_exact).
//!
//! This is Stage 1 of `docs/completed/property-expression-plan.md`: the harness runs
//! against *today's* string-prefix evaluator. Every D2 row from that plan gets
//! a corner here, tagged with the verdict today's evaluator lands in —
//! `Exact` for shapes it already reduces, `Partial` for the ones the general
//! parser (Stages 2–3) will light up. Those `Partial` rows flip to `Exact` as
//! their evaluators land; a reviewer sees exactly which corner each stage
//! turns on.
//!
//! Inputs are deterministic (fixed-seed SplitMix64 plus the hand corner list),
//! and the oracle evaluates in-process, so a failure reproduces exactly.

use crate::common;

use borzoi_msbuild::test_support::{PropertyMap, substitute, substitute_with_fs};
use common::case_axis::{CaseContext, non_ascii_lookalike, respell_case, respell_keys};
use common::{
    CONTROLLED_PROPERTY_NAMES, ExpandVerdict, Oracle, SplitMix64, breaks_inside_quote,
    check_expand_certain_implies_exact, gen_expand_props, gen_expand_value, gen_grammar_value,
    gen_grammar_value_spelled, respell_whitespace, soak_parameters,
};
use tempfile::TempDir;

fn props(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

/// Hand-picked corners covering `docs/completed/property-expression-plan.md` §D2. Each
/// pins the verdict today's evaluator commits to; the internal oracle
/// round-trip pins MSBuild's agreement on the `Exact` ones.
#[test]
fn hand_picked_corners() {
    let mut oracle = Oracle::spawn();

    // `[MSBuild]::EnsureTrailingSlash` is pinned on unix hosts only; the
    // evaluator declines on Windows (separator semantics unverified against the
    // oracle), landing those corners in `Partial` there.
    let ets = if cfg!(windows) {
        ExpandVerdict::Partial
    } else {
        ExpandVerdict::Exact
    };
    // Same unix-only pin for `[System.IO.Path]::IsPathRooted`.
    let ipr = ets;
    // `[MSBuild]::IsOSPlatform` declines on hosts outside the verified
    // mapping (macOS/linux/windows/freebsd); every CI/dev host is in it.
    let osp = ExpandVerdict::Exact;

    type Case = (&'static str, Vec<(String, String)>, ExpandVerdict);
    let cases: &[Case] = &[
        // --- Plain literals and property references (supported today) --------
        ("hello world", props(&[]), ExpandVerdict::Exact),
        ("x$(Foo)y", props(&[("Foo", "Z")]), ExpandVerdict::Exact),
        (
            "$(Foo)/$(Bar)",
            props(&[("Foo", "a"), ("Bar", "b")]),
            ExpandVerdict::Exact,
        ),
        // An undefined reference expands to "" on both sides — but the `Undefined`
        // issue withdraws our claim, so it is `Partial`, not `Exact`.
        ("$(Undefined)", props(&[]), ExpandVerdict::Partial),
        ("x$(Undefined)y", props(&[]), ExpandVerdict::Partial),
        // --- Scanning: quoted parens don't close the expression (D2) ---------
        // `find_balanced_close` is quote-aware today; these already commit.
        (
            "$(Foo.Contains(')'))",
            props(&[("Foo", "ab)c")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(Foo.Contains(')'))",
            props(&[("Foo", "abc")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(Foo.Contains('('))",
            props(&[("Foo", "a(b")]),
            ExpandVerdict::Exact,
        ),
        // A marker delivered only via a nested `$()` in the argument is an
        // ordinary substring — extent + recursion into the arg both exercised.
        (
            "$(Foo.Contains('$(N)'))",
            props(&[("Foo", "a-b"), ("N", "-")]),
            ExpandVerdict::Exact,
        ),
        // --- String bool methods (supported today) ---------------------------
        (
            "$(Foo.StartsWith('a'))",
            props(&[("Foo", "a1c")]),
            ExpandVerdict::Exact,
        ),
        // A literal `$(` inside a quoted argument is not a (failed) reference —
        // the call still evaluates. Regression for the scanner over-abort.
        (
            "$(Foo.Contains('$('))",
            props(&[("Foo", "a$(b")]),
            ExpandVerdict::Exact,
        ),
        // --- `[MSBuild]::Version*` comparison family (supported today) -------
        // Missing components read as 0 (`1.0` == `1.0.0`), leading `v` stripped,
        // and both literal and `$(…)`-expanded / unquoted-literal args commit.
        // Malformed args (empty/non-numeric/>4 components) error in MSBuild, so
        // they are covered by the decline unit test, not here.
        (
            "$([MSBuild]::VersionEquals('1.0','1.0.0'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([MSBuild]::VersionEquals('v1.2','1.2'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([MSBuild]::VersionGreaterThanOrEquals('$(V)','10.0'))",
            props(&[("V", "10.0.1")]),
            ExpandVerdict::Exact,
        ),
        (
            "$([MSBuild]::VersionLessThan('9.0','10.0'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        // Prerelease/metadata suffix dropped at the first `-`/`+`.
        (
            "$([MSBuild]::VersionEquals('10.0.100-preview.1','10.0.100'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        // A nested property function/member in a needle stays Unsupported —
        // MSBuild's handling is byzantine (these error). Covers inner-quote and
        // no-inner-quote (static function) forms. A bare `$(N)` ref still works.
        (
            "$(Foo.Contains('$(Bar.Contains('a'))'))",
            props(&[("Foo", "xTruey"), ("Bar", "a")]),
            ExpandVerdict::Partial,
        ),
        (
            "$(Foo.TrimStart('x').Contains('$([MSBuild]::IsRunningFromVisualStudio())'))",
            props(&[("Foo", "xabc")]),
            ExpandVerdict::Partial,
        ),
        (
            "$(Foo.Contains('$(Bar)'))",
            props(&[("Foo", "xyesz"), ("Bar", "yes")]),
            ExpandVerdict::Exact,
        ),
        // Same bare-ref rule for path-function args: a nested function is
        // declined (MSBuild rejects it); a bare `$(Dir)` ref still combines.
        (
            "$([System.IO.Path]::Combine('$([MSBuild]::IsRunningFromVisualStudio())','b'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([System.IO.Path]::Combine('$(Dir)','b'))",
            props(&[("Dir", "/a")]),
            ExpandVerdict::Exact,
        ),
        // `IsRunningFromVisualStudio()` is a bool → renders `False`; a chained
        // string member is a type error MSBuild rejects, so we must not commit.
        (
            "$([MSBuild]::IsRunningFromVisualStudio())",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([MSBuild]::IsRunningFromVisualStudio().Contains('f'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // `( )` is one whitespace arg → a zero-arg intrinsic rejects it.
        (
            "$([MSBuild]::IsRunningFromVisualStudio( ))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // Empty `TrimStart('')` trims whitespace in .NET; we decline (never
        // commit to the no-op that would diverge on a whitespace-led value).
        (
            "$(Ws.TrimStart(''))",
            props(&[("Ws", "  abc")]),
            ExpandVerdict::Partial,
        ),
        (
            "$(Foo.EndsWith('c'))",
            props(&[("Foo", "a1c")]),
            ExpandVerdict::Exact,
        ),
        // --- TFM-inference intrinsics (supported today) ----------------------
        (
            "$([MSBuild]::GetTargetFrameworkVersion('net8.0'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([MSBuild]::GetTargetFrameworkIdentifier('net8.0'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        // A line break inside a compact version: NuGet gives the TFM up as
        // `Unsupported`.
        (
            "$([MSBuild]::GetTargetFrameworkIdentifier('net47\n2'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([MSBuild]::GetTargetFrameworkIdentifier('net472'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$(TargetFramework.TrimStart('vV'))",
            props(&[("TargetFramework", "v8.0")]),
            ExpandVerdict::Exact,
        ),
        // --- Dotted property names are member access, never names (D2) -------
        // MSBuild *errors* on these (MSB4184/MSB5016); today we mis-read `A.B`
        // as a property name → `Undefined` → `Partial` (Stage 2 re-parses it as
        // member access, still `Partial`). Either way no over-commit.
        ("$(A.B)", props(&[]), ExpandVerdict::Partial),
        // --- Stage 3: the new pinned evaluators (now Exact) ------------------
        // Paren-less instance property `.Length` → int.
        (
            "$(Foo.Length)",
            props(&[("Foo", "abc")]),
            ExpandVerdict::Exact,
        ),
        // Non-ASCII receiver declines `.Length` (UTF-16 vs scalar) → Partial.
        (
            "$(Foo.Length)",
            props(&[("Foo", "café")]),
            ExpandVerdict::Partial,
        ),
        // String `.Split(char-set)[index]`.
        (
            "$(V.Split('-')[0])",
            props(&[("V", "10.1.300-beta.1")]),
            ExpandVerdict::Exact,
        ),
        // Quoted-paren separator inside Split (scanning + Split together).
        (
            "$(V.Split(')')[0])",
            props(&[("V", "a)b")]),
            ExpandVerdict::Exact,
        ),
        // Multi-char set (empty entries kept) and array `.Length`.
        (
            "$(V.Split('-_')[1])",
            props(&[("V", "a-b_c")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(V.Split('--')[1])",
            props(&[("V", "a--b")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(V.Split('-').Length)",
            props(&[("V", "a-b-c")]),
            ExpandVerdict::Exact,
        ),
        // Terminal array (`System.String[]`) → declined; an out-of-range index
        // → a throw MSBuild makes.
        (
            "$(V.Split('-'))",
            props(&[("V", "a-b")]),
            ExpandVerdict::Partial,
        ),
        (
            "$(V.Split('-')[9])",
            props(&[("V", "a-b")]),
            ExpandVerdict::Throws,
        ),
        // String indexer → char; out-of-range → a throw; `Char.Length` declined.
        ("$(Foo[0])", props(&[("Foo", "abc")]), ExpandVerdict::Exact),
        ("$(Foo[9])", props(&[("Foo", "abc")]), ExpandVerdict::Throws),
        (
            "$(Foo[0].Length)",
            props(&[("Foo", "abc")]),
            ExpandVerdict::Partial,
        ),
        // `[System.Version]::Parse(x).Major/.Minor/.Build`.
        (
            "$([System.Version]::Parse('10.1.300').Major)",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.Version]::Parse('10.1.300').Minor)",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.Version]::Parse('10.1.300').Build)",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        // An absent Build is -1, whose sign is the culture's in other text, so it
        // is declined; a terminal Version renders the joined components.
        (
            "$([System.Version]::Parse('1.2').Build)",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([System.Version]::Parse('1.02.3'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        // MSBuild-error version shapes stay Partial (declined, not committed).
        (
            "$([System.Version]::Parse('10').Major)",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([System.Version]::Parse('1.2.3.4.5').Major)",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([System.Version]::Parse('2147483648.1').Major)",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([System.Version]::Parse('1.2').Revision)",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // `[MSBuild]::EnsureTrailingSlash`, incl. backslash normalisation.
        // Unix-only: the evaluator declines on Windows (unverified separator
        // semantics), so the verdict is `Partial` there.
        ("$([MSBuild]::EnsureTrailingSlash('/a/b'))", props(&[]), ets),
        (
            "$([MSBuild]::EnsureTrailingSlash('/a/b/'))",
            props(&[]),
            ets,
        ),
        ("$([MSBuild]::EnsureTrailingSlash('a\\b'))", props(&[]), ets),
        ("$([MSBuild]::EnsureTrailingSlash(''))", props(&[]), ets),
        // A nested string-yielding `$(…)` in a string arg is admitted; a nested
        // non-string (int/array) is declined (MSBuild errors — no coercion).
        (
            "$([System.Version]::Parse('$(V.TrimStart('v'))').Major)",
            props(&[("V", "v8.0")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(P.Contains('$(V.Length)'))",
            props(&[("P", "z"), ("V", "abc")]),
            ExpandVerdict::Partial,
        ),
        (
            "$(P.Contains('$(V.Split('-'))'))",
            props(&[("P", "z"), ("V", "a-b")]),
            ExpandVerdict::Partial,
        ),
        // The F# SDK's FSharpCoreMaximumMajorVersion derivation, verbatim.
        (
            "$([System.Version]::Parse('$(FSCorePackageVersion.Split('-')[0])').Major)",
            props(&[("FSCorePackageVersion", "10.1.300")]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.Version]::Parse('$(FSCorePackageVersion.Split('-')[0])').Major)",
            props(&[("FSCorePackageVersion", "10.1.300-beta.1")]),
            ExpandVerdict::Exact,
        ),
        // `[System.IO.Path]::IsPathRooted` — unix-only pin (declined on
        // Windows, hence `ipr`), incl. the surprising MSBuild-level
        // backslash rooting and the leading-space defeat.
        ("$([System.IO.Path]::IsPathRooted('/a/b'))", props(&[]), ipr),
        ("$([System.IO.Path]::IsPathRooted('a/b'))", props(&[]), ipr),
        ("$([System.IO.Path]::IsPathRooted(''))", props(&[]), ipr),
        ("$([System.IO.Path]::IsPathRooted(' /a'))", props(&[]), ipr),
        // A *leading* backslash reaching `IsPathRooted` declines: MSBuild's path
        // fixup runs on the *escaped* text, so a live `\a` is adjusted to `/a`
        // and rooted (True) while an escaped `%5ca` stays `\a` and is not (False)
        // — a split we cannot reproduce, since both arrive as `\a` in our value
        // model. Declining is fail-safe; the escaped forms are in the sweep.
        (
            "$([System.IO.Path]::IsPathRooted('\\a'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // A *non-leading* backslash does not change rootedness — the unix fixup
        // and the escaped-vs-live split only ever flip the leading character —
        // so these commit `False` (oracle 2026-07-13, both cwds). Path-fixup
        // keystone (`docs/msbuild-unix-path-fixup-plan.md` P3).
        (
            "$([System.IO.Path]::IsPathRooted('obj\\'))",
            props(&[]),
            ipr,
        ),
        ("$([System.IO.Path]::IsPathRooted('a\\b'))", props(&[]), ipr),
        (
            "$([System.IO.Path]::IsPathRooted('C:\\a'))",
            props(&[]),
            ipr,
        ),
        (
            "$([System.IO.Path]::IsPathRooted('//server/share'))",
            props(&[]),
            ipr,
        ),
        // The SDK's own shape: an *unquoted* property-reference argument
        // (`Microsoft.Common.props` gates MSBuildProjectExtensionsPath
        // handling on exactly this). The `obj\` default is the keystone case —
        // a non-leading backslash arriving through a `$(…)` boundary.
        (
            "$([System.IO.Path]::IsPathRooted($(Dir)))",
            props(&[("Dir", "obj/")]),
            ipr,
        ),
        (
            "$([System.IO.Path]::IsPathRooted($(Dir)))",
            props(&[("Dir", "obj\\")]),
            ipr,
        ),
        (
            "$([System.IO.Path]::IsPathRooted($(Dir)))",
            props(&[("Dir", "/abs/obj/")]),
            ipr,
        ),
        // `[MSBuild]::IsOSPlatform` — the host mapping is compile-time,
        // so both sides answer for the same machine.
        ("$([MSBuild]::IsOSPlatform('osx'))", props(&[]), osp),
        ("$([MSBuild]::IsOSPlatform('OSX'))", props(&[]), osp),
        ("$([MSBuild]::IsOSPlatform('macos'))", props(&[]), osp),
        ("$([MSBuild]::IsOSPlatform('darwin'))", props(&[]), osp),
        ("$([MSBuild]::IsOSPlatform('linux'))", props(&[]), osp),
        ("$([MSBuild]::IsOSPlatform('windows'))", props(&[]), osp),
        ("$([MSBuild]::IsOSPlatform('freebsd'))", props(&[]), osp),
        (
            "$([MSBuild]::IsOSPlatform('garbage name'))",
            props(&[]),
            osp,
        ),
        (
            "$([MSBuild]::IsOSPlatform(''))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // `[MSBuild]::AreFeaturesEnabled` — the change-wave threshold
        // property (`MSBuildDisableFeaturesFromVersion`) is *reserved*:
        // the oracle cannot inject it, and project writes are MSB4004.
        // The harness therefore only exercises the declining side (the
        // walker sees the name undefined until Stage C.2's toolset
        // seeding); the sentinel-value pins live as unit tests in
        // `properties/expr.rs`, citing per-value oracle probes.
        (
            "$([MSBuild]::AreFeaturesEnabled('17.10'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([MSBuild]::AreFeaturesEnabled('banana'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // Unicode-padded waves: MSBuild's value parse is ASCII-whitespace-only,
        // so these are project *errors*. They land in `Partial` for two
        // independent reasons here (the threshold is unseeded *and* the padding
        // declines); the committed-side pin lives in the `expr.rs` unit test,
        // which can seed the reserved sentinel the oracle refuses to inject.
        (
            "$([MSBuild]::AreFeaturesEnabled('17.10\u{a0}'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([MSBuild]::AreFeaturesEnabled('\u{2003}17.10'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // Unicode whitespace in the *expression source* around an argument is
        // fine in MSBuild (its expander is Unicode-tolerant there) — only the
        // value-level parse above is ASCII-bound. Both sides must agree.
        (
            "$(Foo.Contains(\u{a0}'a'))",
            props(&[("Foo", "abc")]),
            ExpandVerdict::Exact,
        ),
        // --- %XX escapes reaching the expression evaluator ---------------
        // MSBuild unescapes `%` + two hex digits before a property function
        // sees the text — literal arguments, spliced property values, and
        // receivers alike. Stage E3 models that (unescape receiver/args in,
        // escape result out), so these commit exactly instead of declining.
        (
            "$([System.IO.Path]::IsPathRooted('%2fabc'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        ("$([MSBuild]::IsOSPlatform('%6fSX'))", props(&[]), osp),
        (
            "$([MSBuild]::EnsureTrailingSlash('a%20b'))",
            props(&[]),
            ets,
        ),
        (
            "$([System.IO.Path]::IsPathRooted($(Esc)))",
            props(&[("Esc", "%2fabc")]),
            ipr,
        ),
        (
            "$(Esc.Length)",
            props(&[("Esc", "a%20b")]),
            ExpandVerdict::Exact,
        ),
        // An escape pair composed by expansion (`%` + spliced `20`) is
        // unescaped by MSBuild too — composed escaped, unescaped once.
        (
            "$([MSBuild]::EnsureTrailingSlash('a%$(N)b'))",
            props(&[("N", "20")]),
            ets,
        ),
        // The path-argument layer (`eval_exact_path_arg`) takes its argument to
        // its point of use, unescaping exactly once — which is what MSBuild does
        // before the function runs — so a *spliced* escape now commits the right
        // path (`Combine` of `a%2fb` and `b` is `a/b/b`) instead of declining.
        // The literal-text form below still declines: the expression evaluator's
        // own entry guard is E3's to remove.
        (
            "$([System.IO.Path]::Combine(`$(Esc)`,`b`))",
            props(&[("Esc", "a%2fb")]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.IO.Path]::Combine('a%2fb','c'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        // A `Combine` *result* is `\`→`/` converted unconditionally on unix
        // (oracle 2026-07-13, both cwds), so a backslash-bearing part commits
        // the slash form rather than declining. Path-fixup keystone
        // (`docs/msbuild-unix-path-fixup-plan.md` P3).
        (
            "$([System.IO.Path]::Combine('a\\b','c'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.IO.Path]::Combine('$(Dir)','obj\\'))",
            props(&[("Dir", "/repo/proj")]),
            ExpandVerdict::Exact,
        ),
        // A `%` not followed by two hex digits is literal in MSBuild and
        // still commits.
        (
            "$(Pct.Length)",
            props(&[("Pct", "100%")]),
            ExpandVerdict::Exact,
        ),
        (
            "$([MSBuild]::EnsureTrailingSlash('a%zb'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        // --- Backtick / double-quote string literals ----------------------
        // MSBuild accepts `'`, `` ` ``, and `"` interchangeably as string
        // delimiters, and the SDK's own targets use backticks
        // (`IsOSPlatform(`Windows`)` in
        // `Microsoft.NET.RuntimeIdentifierInference.targets`).
        ("$([MSBuild]::IsOSPlatform(`Windows`))", props(&[]), osp),
        ("$([MSBuild]::IsOSPlatform(\"osx\"))", props(&[]), osp),
        (
            "$(Foo.Contains(`x`))",
            props(&[("Foo", "axb")]),
            ExpandVerdict::Exact,
        ),
        // A `$(…)` splice inside a backtick literal, and quote characters
        // of the *other* kinds as ordinary text inside a literal.
        (
            "$([MSBuild]::EnsureTrailingSlash(`$(Dir)b`))",
            props(&[("Dir", "a/")]),
            ets,
        ),
        (
            "$(Foo.Contains(`'`))",
            props(&[("Foo", "a'b")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(Foo.Contains('`'))",
            props(&[("Foo", "a`b")]),
            ExpandVerdict::Exact,
        ),
        // A quote of the *outer* delimiter inside a nested call's argument
        // (`'…"a'b"…'`) ends MSBuild's scan of the outer argument early, so it
        // does not recognise the expression at all and passes the text through
        // verbatim. Found by the case-variant soak; committing `False` here was a
        // wrong answer.
        (
            "$([MSBuild]::IsOSPlatform('$([System.IO.Path]::Combine(\"a'b\"))'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // The same flat scan splits *arguments*: inside `'…'` the quote of
        // `Split(','` closes the outer literal, so the comma after it separates
        // two arguments, and `Parse` handed two is a project error.
        (
            "$([System.Version]::Parse('$(V.Split(',')[0])').Major)",
            props(&[("V", "1.2,3")]),
            ExpandVerdict::Partial,
        ),
        // A doubled outer quote: MSBuild trims *every* leading and trailing
        // quote of the argument's delimiter, so `''a''` is the needle `a`.
        (
            "$(V.Contains(''a''))",
            props(&[("V", "xay")]),
            ExpandVerdict::Partial,
        ),
        // --- IsOSPlatform: non-ASCII spelling ------------------------------
        // MSBuild matches under invariant uppercasing (`oſx` → `OSX`,
        // True on macOS); we compare ASCII-only, so non-ASCII declines.
        (
            "$([MSBuild]::IsOSPlatform('o\u{17f}x'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        // --- `IsNullOrWhiteSpace`, `IsOSUnixLike` and unquoted literals ------
        // .NET's `Char.IsWhiteSpace` in ASCII; a string holding a character
        // outside it decides nothing unless an ASCII one does.
        (
            "$([System.String]::IsNullOrWhiteSpace(''))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.String]::IsNullOrWhiteSpace($(P)))",
            props(&[("P", "%09%0B%0C%0D%0A ")]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.String]::IsNullOrWhiteSpace('$(P)'))",
            props(&[("P", " x ")]),
            ExpandVerdict::Exact,
        ),
        (
            "$([System.String]::IsNullOrWhiteSpace('\u{a0}'))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$([System.String]::IsNullOrWhiteSpace('\u{a0}x'))",
            props(&[]),
            ExpandVerdict::Exact,
        ),
        ("$([MSBuild]::IsOSUnixLike())", props(&[]), osp),
        (
            "$(P.TrimStart(vV))",
            props(&[("P", "Vv4.7.2")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(P.TrimStart( vV ))",
            props(&[("P", "v4.7.2")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(P.Contains(ab))",
            props(&[("P", "xaby")]),
            ExpandVerdict::Exact,
        ),
        (
            "$(P.Split(-)[0])",
            props(&[("P", "a-b")]),
            ExpandVerdict::Exact,
        ),
        // `null` is no string: MSBuild binds a null argument.
        (
            "$([System.String]::IsNullOrEmpty(null))",
            props(&[]),
            ExpandVerdict::Partial,
        ),
        (
            "$(P.Contains(NULL))",
            props(&[("P", "anullb")]),
            ExpandVerdict::Partial,
        ),
        // Escaped, a literal we do not read.
        (
            "$(P.TrimStart(v%56))",
            props(&[("P", "Vv4")]),
            ExpandVerdict::Partial,
        ),
        // --- Throws (MSB4184): an indexer out of range, a malformed version ---
        (
            "$(P.Split(';')[3])",
            props(&[("P", "a;b")]),
            ExpandVerdict::Throws,
        ),
        ("$(P[9])x", props(&[("P", "abc")]), ExpandVerdict::Throws),
        (
            "$([MSBuild]::VersionLessThan('$(P)', '18.9'))",
            props(&[("P", "")]),
            ExpandVerdict::Throws,
        ),
    ];

    let mut exact = 0;
    let mut partial = 0;
    for (value, props, expected) in cases {
        let got = check_expand_certain_implies_exact(&mut oracle, value, props);
        assert_eq!(
            got, *expected,
            "our expansion landed in {got:?}, expected {expected:?} for {value:?}"
        );
        match got {
            ExpandVerdict::Exact => exact += 1,
            ExpandVerdict::Partial | ExpandVerdict::Throws => partial += 1,
        }
    }
    // Sanity: the corner list exercises both branches (guards against the
    // evaluator regressing to all-`Partial`, which would make the differential
    // vacuous).
    assert!(
        exact >= 8 && partial >= 8,
        "corners: {exact} exact, {partial} partial"
    );
}

/// A `$(` that nothing closes ends the expansion of the argument it stands in:
/// MSBuild copies it and all that follows as they stand, a later `$(…)`
/// included. Every function that takes a string takes such an argument as the
/// string that makes.
#[test]
fn an_unclosed_opener_ends_an_argument_s_expansion() {
    const ARGUMENTS: &[&str] = &[
        "$(",
        "$($(P)",
        "a$(b$(P)c",
        "$(P)$(",
        "$(P)$($(P)",
        "$(P",
        "$(P$(P)",
    ];
    const CALLS: &[&str] = &[
        "$(P.Contains('<>'))",
        "$(P.StartsWith('<>'))",
        "$(P.EndsWith('<>'))",
        "$(P.TrimStart('<>'))",
        "$(P.Split('<>')[0])",
        "$([System.String]::IsNullOrEmpty('<>'))",
        "$([System.String]::IsNullOrWhiteSpace('<>'))",
        "$([System.IO.Path]::IsPathRooted('<>'))",
        "$([MSBuild]::EnsureTrailingSlash('<>'))",
        "$([MSBuild]::ValueOrDefault('<>', ''))",
        "$([MSBuild]::ValueOrDefault('', `<>`))",
    ];
    let mut oracle = Oracle::spawn();
    let props = props(&[("P", "20")]);
    for call in CALLS {
        for argument in ARGUMENTS {
            let value = call.replace("<>", argument);
            let verdict = check_expand_certain_implies_exact(&mut oracle, &value, &props);
            assert_eq!(verdict, ExpandVerdict::Exact, "{value}");
        }
    }
}

/// On Unix MSBuild adjusts each piece of an argument that holds a `$(`, the
/// text written in it included: its `\` become `/` where its first segment is a
/// directory, which for a relative one depends on where MSBuild was started
/// (`docs/msbuild-unix-path-fixup-plan.md`). So an argument with a `\` written
/// beside a `$(` declines. One that holds no `$(` is not adjusted, and an
/// escaped `%5c` is no `\` yet.
#[cfg(unix)]
#[test]
fn a_backslash_written_beside_an_expansion_declines() {
    const ARGUMENTS: &[(&str, ExpandVerdict)] = &[
        (r".\$(P)", ExpandVerdict::Partial),
        (r"\tmp\$(P)", ExpandVerdict::Partial),
        (r"nodir\$(P)", ExpandVerdict::Partial),
        (r"$(P)\x", ExpandVerdict::Partial),
        (r"$(P).\$(P)", ExpandVerdict::Partial),
        (r".\$($(P)", ExpandVerdict::Partial),
        (r".\x", ExpandVerdict::Exact),
        (r".%5c$(P)", ExpandVerdict::Exact),
    ];
    // None returns the argument, whose own adjustment would decline it.
    const CALLS: &[&str] = &[
        "$(D.Contains('<>'))",
        "$(D.StartsWith('<>'))",
        "$(D.EndsWith('<>'))",
        "$(D.TrimStart('<>'))",
        "$([System.String]::IsNullOrEmpty('<>'))",
        "$([MSBuild]::ValueOrDefault('./20', '').StartsWith('<>'))",
        "$([MSBuild]::ValueOrDefault('v', '<>'))",
    ];
    let mut oracle = Oracle::spawn();
    let props = props(&[("P", "20"), ("D", "./20/.")]);
    for call in CALLS {
        for (argument, expected) in ARGUMENTS {
            let value = call.replace("<>", argument);
            let verdict = check_expand_certain_implies_exact(&mut oracle, &value, &props);
            assert_eq!(verdict, *expected, "{value}");
        }
    }
}

/// Every member of a string, over every pair of texts .NET may count or compare
/// otherwise than Rust does, and every function that takes a string, over those
/// texts and odd spellings of what each reads. The texts hold characters of two
/// UTF-16 units that share one, a mark that composes, characters a culture's
/// comparison ignores, letters that fold or expand, and a control. A member's
/// receiver is a property and a function's result alike.
#[test]
fn text_is_read_as_dotnet_reads_it() {
    const TEXTS: &[&str] = &[
        "x",
        "xy",
        "X",
        // U+1F600, U+1F601 and U+1F200: the first two share their first unit,
        // the first and last their second.
        "\u{1f600}x",
        "\u{1f601}",
        "\u{1f200}",
        "\u{1f601}\u{1f200}",
        "\u{e9}x",
        "e\u{301}x",
        "\u{ad}x",
        "\u{200d}x",
        "\u{feff}x",
        "\u{a0}x",
        "\u{df}",
        "ss",
        "\u{130}",
        "\u{ff}x",
        "%01x",
        "-x",
    ];
    const MEMBERS: &[&str] = &[
        ".Contains('<>')",
        ".StartsWith('<>')",
        ".EndsWith('<>')",
        ".TrimStart('<>')",
        ".TrimStart('<>').Length",
        ".Split('<>')[0]",
        ".Split('<>').Length",
        ".Length",
        "[0]",
        ".ToString()",
    ];
    let mut oracle = Oracle::spawn();
    let (mut exact, mut partial) = (0, 0);
    for receiver in TEXTS {
        let props = props(&[("P", receiver)]);
        for argument in TEXTS {
            let calls = MEMBERS
                .iter()
                .filter(|member| member.contains("<>") || argument == receiver)
                .flat_map(|member| {
                    [
                        format!("$(P{member})"),
                        format!("$([MSBuild]::ValueOrDefault('$(P)', ''){member})"),
                    ]
                });
            for call in calls {
                let value = call.replace("<>", argument);
                match check_expand_certain_implies_exact(&mut oracle, &value, &props) {
                    ExpandVerdict::Exact => exact += 1,
                    ExpandVerdict::Partial | ExpandVerdict::Throws => partial += 1,
                }
            }
        }
    }
    eprintln!("string members: {exact} exact, {partial} partial");
    assert!(exact >= 1500 && partial >= 1000, "{exact} {partial}");

    // The functions that take a string, over those texts and the spellings
    // each might read otherwise than .NET does.
    const SPELLINGS: &[&str] = &[
        "",
        "1.2",
        " 1.2",
        "1.2\u{a0}",
        "1.2%09",
        "1.2%00",
        "+1.2",
        "-1.2",
        "1.02",
        "\u{ff11}.2",
        "1.\u{661}",
        "1.2\u{1f600}",
        "1.2147483648",
        "net8.0",
        "NET8.0",
        "net8.0\u{130}",
        "net\u{ff18}.0",
        "net8.0 ",
        "osx",
        "o\u{17f}x",
        "osx\u{200d}",
        "l\u{131}nux",
        "/\u{1f600}",
        "\u{2044}a",
        "%2fa",
        "%01/a",
    ];
    const FUNCTIONS: &[&str] = &[
        "$([System.String]::IsNullOrEmpty('<>'))",
        "$([System.String]::IsNullOrWhiteSpace('<>'))",
        "$([MSBuild]::ValueOrDefault('', '<>'))",
        "$([MSBuild]::EnsureTrailingSlash('<>'))",
        "$([System.IO.Path]::IsPathRooted('<>'))",
        "$([MSBuild]::IsOSPlatform('<>'))",
        "$([MSBuild]::GetTargetFrameworkIdentifier('<>'))",
        "$([MSBuild]::GetTargetFrameworkVersion('<>'))",
        "$([System.Version]::Parse('<>').Major)",
        "$([MSBuild]::VersionEquals('<>', '1.2'))",
        "$([MSBuild]::VersionGreaterThan('1.2', '<>'))",
    ];
    let (mut exact, mut partial) = (0, 0);
    for argument in TEXTS.iter().chain(SPELLINGS) {
        for call in FUNCTIONS {
            let value = call.replace("<>", argument);
            match check_expand_certain_implies_exact(&mut oracle, &value, &[]) {
                ExpandVerdict::Exact => exact += 1,
                ExpandVerdict::Partial | ExpandVerdict::Throws => partial += 1,
            }
        }
    }
    eprintln!("functions of a string: {exact} exact, {partial} partial");
    assert!(exact >= 150 && partial >= 100, "{exact} {partial}");
}

/// Fixed-seed generative sweep over literal/property-ref/supported-function
/// shapes. Every generated value must satisfy certain-implies-exact; a coverage
/// floor guards against the corpus degrading to all-`Partial` (which would pass
/// the sweep while testing nothing on the committed side).
#[test]
fn fixed_seed_sweep() {
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(0x1337_c0de_f00d);

    const CASES: usize = 3000;
    let mut exact = 0usize;
    let mut partial = 0usize;

    for _ in 0..CASES {
        let value = gen_expand_value(&mut rng);
        let props = gen_expand_props(&mut rng);
        match check_expand_certain_implies_exact(&mut oracle, &value, &props) {
            ExpandVerdict::Exact => exact += 1,
            ExpandVerdict::Partial | ExpandVerdict::Throws => partial += 1,
        }
    }

    eprintln!("expand sweep: {exact} exact, {partial} partial / {CASES}");
    // Anti-vacuity floor: a healthy corpus commits to a concrete expansion a
    // large fraction of the time (most segments are literals / defined refs).
    assert!(exact >= 500, "too few committed (exact) cases: {exact}");
    assert!(partial >= 100, "too few partial cases: {partial}");
}

/// Grammar/extent acceptance sweep: adversarial *structural* expressions
/// (static calls, member chains, indexers, nested-quote arguments) that stress
/// the parser's scanner and dispatch. The contract is the same
/// certain-implies-exact — the point here is that the parser finds the right
/// extent and reduces only what the dispatch tables pin, never over-committing
/// on a shape MSBuild would evaluate differently or reject. Most cases are
/// `Partial` today (Stage 2 doesn't yet evaluate `Split`/indexers/`Version`/…);
/// Stage 3 turns the pinned ones `Exact` under this same sweep.
#[test]
fn grammar_acceptance_sweep() {
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(0xace_1105_9a11_c0de);

    const CASES: usize = 3000;
    let mut exact = 0usize;
    let mut partial = 0usize;

    for _ in 0..CASES {
        let value = gen_grammar_value_spelled(&mut rng);
        let props = gen_expand_props(&mut rng);
        match check_expand_certain_implies_exact(&mut oracle, &value, &props) {
            ExpandVerdict::Exact => exact += 1,
            ExpandVerdict::Partial | ExpandVerdict::Throws => partial += 1,
        }
    }

    eprintln!("grammar sweep: {exact} exact, {partial} partial / {CASES}");
    // Structural shapes are dominated by not-yet-evaluated members, so this
    // sweep is mostly `Partial` — but the pinned chains (TFM inference,
    // `Split(...)[i]`, `Version::Parse(...).Major`, `EnsureTrailingSlash`, and
    // nested string-yielding args) must commit a healthy fraction, guarding
    // against the parser/evaluator silently refusing everything.
    assert!(exact >= 150, "too few committed (exact) cases: {exact}");
    assert!(partial >= 1000, "too few partial cases: {partial}");
}

/// Our expansion of `value`: the string, when it committed.
fn ours(value: &str, props: &[(String, String)]) -> Option<String> {
    let mut map = PropertyMap::new();
    for (k, v) in props {
        map.insert(k.clone(), v.clone());
    }
    let (expanded, issues) = substitute(value, &map);
    issues.is_empty().then_some(expanded)
}

/// What one run of [`case_variant_sweep`] saw.
#[derive(Default, Debug)]
struct CaseCensus {
    /// Cases we committed whose respelling differs from the original — the
    /// points at which the metamorphic check has teeth.
    committed_respelt: usize,
    /// Of those, cases whose respelling changed a static call's type or function
    /// name, or a member name — not only a property name.
    committed_respelt_function: usize,
    /// References spelt with a non-ASCII lookalike of a defined name.
    lookalikes: usize,
}

/// One case of the case-variant axis. The same three properties as the
/// condition sweep's `respelled_condition_is_invariant`:
///
/// 1. certain-implies-exact on the original and on the respelling;
/// 2. the respelling preserves MSBuild's answer (the respeller's claim, checked
///    rather than assumed);
/// 3. the respelling preserves *our* answer — committed or not, and the string.
///    Only this one sees a case-sensitive name match that declines, which is
///    what a case-sensitive property lookup *is* here: an undefined reference
///    raises an issue, so certain-implies-exact never compares it.
fn respelled_value_is_invariant(
    oracle: &mut Oracle,
    rng: &mut SplitMix64,
    value: &str,
    props: &[(String, String)],
    census: &mut CaseCensus,
) {
    let respelt = respell_case(rng, value, CaseContext::PropertyBody);
    let respelt_props = respell_keys(rng, props);

    check_expand_certain_implies_exact(oracle, value, props);
    check_expand_certain_implies_exact(oracle, &respelt, &respelt_props);

    // MSBuild passes text it does not recognise as an expression through
    // verbatim, so its answer can carry the *respelt* source back out: the two
    // answers then agree only modulo ASCII case. Anything more is the respeller
    // flipping a letter MSBuild reads case-sensitively.
    let same_modulo_case = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (a, b) => a == b,
    };
    let theirs = oracle.expand_held(&format!("|{value}|"), props);
    let theirs_respelt = oracle.expand_held(&format!("|{respelt}|"), &respelt_props);
    assert!(
        same_modulo_case(&theirs, &theirs_respelt),
        "the respeller changed MSBuild's answer, so it flipped a letter MSBuild reads \
         case-sensitively:\n  original {value:?} with {props:?} -> {theirs:?}\n  respelt  \
         {respelt:?} with {respelt_props:?} -> {theirs_respelt:?}"
    );

    // Ours must move no more than MSBuild's did: commit on both or neither, and
    // where MSBuild's two answers are byte-identical, so are ours.
    let ours_original = ours(value, props);
    let ours_respelt = ours(&respelt, &respelt_props);
    let invariant = if theirs == theirs_respelt {
        ours_original == ours_respelt
    } else {
        same_modulo_case(&ours_original, &ours_respelt)
    };
    assert!(
        invariant,
        "a case respelling moved our expansion further than MSBuild's \
         ({theirs:?} -> {theirs_respelt:?}):\n  original {value:?} with {props:?} -> \
         {ours_original:?}\n  respelt  {respelt:?} with {respelt_props:?} -> {ours_respelt:?}"
    );

    if ours_original.is_some() && respelt != value {
        census.committed_respelt += 1;
        if calls_a_function_or_member(value) {
            census.committed_respelt_function += 1;
        }
    }
}

/// Whether `value` holds a static call (`[T]::F`) or a member access on a
/// property (`$(Name.Member`), so that a respelling can reach a name other than
/// a property's.
fn calls_a_function_or_member(value: &str) -> bool {
    value.contains("]::")
        || CONTROLLED_PROPERTY_NAMES
            .iter()
            .any(|name| value.contains(&format!("$({name}.")))
}

fn case_variant_sweep(oracle: &mut Oracle, rng: &mut SplitMix64, cases: usize) -> CaseCensus {
    let mut census = CaseCensus::default();
    for _ in 0..cases {
        let props = gen_expand_props(rng);
        let mut value = match rng.below(2) {
            0 => gen_expand_value(rng),
            _ => gen_grammar_value(rng),
        };
        // Now and then a reference spelt with a non-ASCII lookalike of a
        // defined name (`ſ` for `s`, `ı` for `i`, the Kelvin sign for `k`):
        // MSBuild's names are ASCII, so none may resolve to the property — and
        // a lookup that folded with Unicode tables would make one do so.
        if !props.is_empty() && rng.below(6) == 0 {
            let (name, _) = rng.pick(&props).clone();
            if let Some(lookalike) = non_ascii_lookalike(&name) {
                value.push_str(&format!("$({lookalike})"));
                census.lookalikes += 1;
            }
        }
        respelled_value_is_invariant(oracle, rng, &value, &props, &mut census);
    }
    census
}

/// The case-variant axis over property bodies, at a fixed seed: property names,
/// static type and function names (`[MSBuild]::`, `[System.IO.Path]::`) and
/// member names respelt, all of which MSBuild resolves case-insensitively.
#[test]
fn case_variant_sweep_fixed_seed() {
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(0x00ca_5eb0_d1e5);
    let census = case_variant_sweep(&mut oracle, &mut rng, 3000);
    eprintln!("property-body case-variant sweep: {census:?}");
    assert!(
        census.committed_respelt >= 400,
        "only {} committed cases were respelt — the metamorphic check is testing nothing",
        census.committed_respelt
    );
    assert!(
        census.committed_respelt_function >= 100,
        "only {} committed cases respelt a function or member name",
        census.committed_respelt_function
    );
    assert!(census.lookalikes >= 100, "{census:?}");
}

/// Fresh-seed twin of [`case_variant_sweep_fixed_seed`].
#[test]
#[ignore = "fresh-seed soak; run it when touching the property-expression evaluator"]
fn case_variant_sweep_soak() {
    let (seed, cases) = soak_parameters("property-body case-variant", 40_000);
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(seed);
    let census = case_variant_sweep(&mut oracle, &mut rng, cases);
    eprintln!("property-body case-variant soak: {census:?}");
}

/// The four TFM intrinsics (`[MSBuild]::GetTarget{Framework,Platform}{Identifier,Version}`)
/// over every TFM a compositional alphabet spells: a base (known monikers in
/// assorted casings, a bare `net` with a .NET Framework compact version, an
/// unknown word, whitespace, nothing), a version (dotted, compact, single
/// component, nothing, and the edges of the spelling) and a platform suffix (none, real ones, a versioned one,
/// a bare `-`). Each is graded certain-implies-exact against MSBuild, as a
/// quoted literal and as a defined property's value, and with
/// each `minParts` for the two version functions.
///
/// The empty TFM is an explicit row because the Web SDK's `Sdk.props` reads
/// `GetTargetPlatformIdentifier($(TargetFramework))` before any project body has
/// defined `TargetFramework`; a decline there leaves every ASP.NET project's
/// SDK chain undecided.
#[test]
fn tfm_intrinsic_sweep() {
    const BASES: &[&str] = &[
        "",
        "net",
        "NET",
        "netcoreapp",
        "netstandard",
        "NetStandard",
        "garbage",
        " ",
    ];
    // Versions as projects spell them, then the edges of the spelling: leading
    // zeros in each component, all zeros, no digit beside a dot, three to five
    // components, trailing zeros, a compact run past three digits, and a
    // component past what .NET's version holds.
    const VERSIONS: &[&str] = &[
        "",
        "10.0",
        "8.0",
        "2.0",
        "472",
        "3.1",
        "5",
        "8.00",
        "08.0",
        "8.01",
        "04.7",
        "04.07.02",
        "4.7.0",
        "4.7.00",
        "0",
        "0.0",
        "0.0.0",
        "00",
        "05",
        "080",
        "8.",
        ".8",
        "8..0",
        "8.0.0",
        "8.0.0.0",
        "8.0.0.0.0",
        "8.1.0.0",
        "4720",
        "48000",
        "10",
        "100",
        "50000",
        "81234",
        "2147483647.0",
        "2147483648.0",
        "99999999999.0",
    ];
    const PLATFORMS: &[&str] = &[
        "",
        "-windows",
        "-Windows",
        "-browser",
        "-windows10.0.19041.0",
        "-windows7",
        "-android",
        "-",
        "--windows",
        "-windows-x",
        "-windows.",
        "-1",
        "-win_dows",
    ];
    const FUNCTIONS: &[&str] = &[
        "GetTargetPlatformIdentifier",
        "GetTargetPlatformVersion",
        "GetTargetFrameworkIdentifier",
        "GetTargetFrameworkVersion",
    ];
    let mut oracle = Oracle::spawn();
    let mut exact = 0usize;
    let mut partial = 0usize;
    let mut violations = Vec::new();
    for base in BASES {
        for version in VERSIONS {
            for platform in PLATFORMS {
                let tfm = format!("{base}{version}{platform}");
                for function in FUNCTIONS {
                    let mut calls = vec![
                        (format!("$([MSBuild]::{function}('{tfm}'))"), props(&[])),
                        (
                            format!("$([MSBuild]::{function}($(TargetFramework)))"),
                            props(&[("TargetFramework", tfm.as_str())]),
                        ),
                    ];
                    if function.ends_with("Version") {
                        for parts in 0..=4 {
                            calls.push((
                                format!("$([MSBuild]::{function}('{tfm}', {parts}))"),
                                props(&[]),
                            ));
                        }
                    }
                    for (value, props) in calls {
                        let Some(committed) = ours(&value, &props) else {
                            partial += 1;
                            continue;
                        };
                        exact += 1;
                        let theirs = oracle.expand_held(&format!("|{value}|"), &props);
                        let theirs = theirs.as_deref().map(|t| {
                            t.strip_prefix('|')
                                .and_then(|t| t.strip_suffix('|'))
                                .expect("sentinels survive MSBuild expansion verbatim")
                        });
                        if theirs != Some(committed.as_str()) {
                            violations.push(format!(
                                "{value} under {props:?}: we commit {committed:?}, MSBuild gives {theirs:?}"
                            ));
                        }
                    }
                }
            }
        }
    }
    eprintln!("TFM intrinsic sweep: {exact} exact, {partial} partial");
    assert!(
        violations.is_empty(),
        "certain-implies-exact violated in {} cases:\n{}",
        violations.len(),
        violations.join("\n")
    );
    for (value, props) in [
        ("$([MSBuild]::GetTargetPlatformIdentifier(''))", props(&[])),
        (
            "$([MSBuild]::GetTargetPlatformIdentifier($(TargetFramework)))",
            props(&[("TargetFramework", "")]),
        ),
    ] {
        assert_eq!(
            check_expand_certain_implies_exact(&mut oracle, value, &props),
            ExpandVerdict::Exact,
            "{value} under {props:?} must commit: the Web SDK's `Sdk.props` gates on it"
        );
    }
    assert!(exact >= 200, "too few committed cases: {exact}");
}

/// Arguments at the edges of what the path, version and string functions read:
/// empty, blank and padded, separators of both kinds at each end and doubled,
/// `.` and `..`, a drive, an extension, escapes, a list, outside ASCII, a number,
/// and versions in each order.
const EDGE_ARGUMENTS: &[&str] = &[
    "", "a", "/a", "\\a", "/", "\\", "a/", "a\\", "a/b", "a\\b", "//a", "\\\\a", "/a//b", "..",
    "../a", "..\\a", ".", "./a", "a/..", "a/../..", "/..", " a", "a ", " ", "C:\\a", "C:/a", "~",
    "a.b.c", ".a", "a.", "%2fa", "%5ca", "a%3bb", "a;b", "é", "-1", "1.2", "1.10", "2", "true",
];

/// Every modelled function of one or two strings over every argument, and every
/// member of a string over every receiver, from [`EDGE_ARGUMENTS`]: what we
/// commit is MSBuild's. The functions that look for files are
/// `fsproj_file_above_diff`'s, and `Exists`'s `condition_diff`'s.
#[test]
fn functions_over_edge_arguments_are_msbuilds() {
    const ONE: &[&str] = &[
        "[MSBuild]::EnsureTrailingSlash",
        "[MSBuild]::NormalizePath",
        "[MSBuild]::NormalizeDirectory",
        "[System.IO.Path]::GetFileName",
        "[System.IO.Path]::GetDirectoryName",
        "[System.IO.Path]::IsPathRooted",
        "[System.IO.Path]::GetFileNameWithoutExtension",
        "[System.String]::IsNullOrEmpty",
        "[System.String]::IsNullOrWhiteSpace",
        "[System.Version]::Parse",
        "[MSBuild]::IsOSPlatform",
        "[MSBuild]::AreFeaturesEnabled",
    ];
    const TWO: &[&str] = &[
        "[MSBuild]::NormalizePath",
        "[MSBuild]::NormalizeDirectory",
        "[System.IO.Path]::Combine",
        "[MSBuild]::ValueOrDefault",
        "[MSBuild]::VersionEquals",
        "[MSBuild]::VersionNotEquals",
        "[MSBuild]::VersionGreaterThan",
        "[MSBuild]::VersionGreaterThanOrEquals",
        "[MSBuild]::VersionLessThan",
        "[MSBuild]::VersionLessThanOrEquals",
    ];
    const MEMBERS: &[&str] = &[
        ".Trim()",
        ".TrimEnd('/')",
        ".TrimEnd('\\')",
        ".TrimStart('a')",
        ".TrimStart('/')",
        ".Length",
        ".Substring(1)",
        ".Substring(0,1)",
        ".Split('/')[0]",
        ".Split('/')[1]",
        ".Split('\\')[0]",
        ".StartsWith('a')",
        ".StartsWith('/')",
        ".StartsWith('')",
        ".EndsWith('/')",
        ".EndsWith('b')",
        ".Contains('/')",
        ".Contains('\\')",
        ".Contains('')",
        ".Replace('/','x')",
        ".Replace('a','')",
        ".ToUpper()",
        ".ToLowerInvariant()",
        ".IndexOf('/')",
        ".LastIndexOf('/')",
        "[0]",
        "[1]",
        ".ToString()",
    ];
    let one = ONE.iter().flat_map(|function| {
        EDGE_ARGUMENTS
            .iter()
            .map(move |a| format!("$({function}('{a}'))"))
    });
    let two = TWO.iter().flat_map(|function| {
        EDGE_ARGUMENTS.iter().flat_map(move |a| {
            EDGE_ARGUMENTS
                .iter()
                .map(move |b| format!("$({function}('{a}', '{b}'))"))
        })
    });
    let members = MEMBERS.iter().flat_map(|member| {
        EDGE_ARGUMENTS
            .iter()
            .map(move |a| format!("$([MSBuild]::ValueOrDefault('{a}', ''){member})"))
    });
    let mut oracle = Oracle::spawn();
    let mut exact = 0usize;
    let mut violations = Vec::new();
    for call in one.chain(two).chain(members) {
        let Some(committed) = ours(&call, &[]) else {
            continue;
        };
        exact += 1;
        let theirs = oracle.expand(&format!("|{call}|"), &[]);
        if theirs.as_deref() != Some(format!("|{committed}|").as_str()) {
            violations.push(format!(
                "{call}: we commit {committed:?}, MSBuild gives {theirs:?}"
            ));
        }
    }
    eprintln!("functions over edge arguments: {exact} exact");
    assert!(
        violations.is_empty(),
        "{} of {exact} wrong:\n{}",
        violations.len(),
        violations[..violations.len().min(40)].join("\n")
    );
    assert!(exact >= 3000, "{exact}");
}

/// Every string of up to `length` of `pieces`, joined.
fn strings_of(pieces: &[&str], length: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut last = all.clone();
    for _ in 0..length {
        last = last
            .iter()
            .flat_map(|head| pieces.iter().map(move |piece| format!("{head}{piece}")))
            .collect();
        all.extend(last.iter().cloned());
    }
    all.sort();
    all.dedup();
    all
}

/// An oracle in an empty directory, and one in a directory holding, as
/// directories, the relative names [`strings_of`] makes of `a` and `.`.
fn oracles_from_two_directories() -> ([TempDir; 2], [Oracle; 2]) {
    let dirs = [TempDir::new().unwrap(), TempDir::new().unwrap()];
    for name in [
        "a", ".a", "aa", "a.", "b", "..a", ".aa", "a.a", "aa.", "a..", ".a.", "aaa",
    ] {
        std::fs::create_dir(dirs[1].path().join(name)).unwrap();
    }
    let oracles = [0, 1].map(|at| Oracle::spawn_in_dir(dirs[at].path()));
    (dirs, oracles)
}

/// Hold what we commit for each of `calls` to MSBuild's, and return how many we
/// commit.
fn assert_calls_are_msbuilds(what: &str, calls: impl Iterator<Item = String>) -> usize {
    assert_calls_with_are_msbuilds(what, calls.map(|call| (call, Vec::new())))
}

/// [`assert_calls_are_msbuilds`], each call with the properties it is made
/// under, and the file system asked. MSBuild answers from two directories, an
/// empty one and one holding each relative name the calls use as a directory:
/// what we commit must be its answer from both.
fn assert_calls_with_are_msbuilds(
    what: &str,
    calls: impl Iterator<Item = (String, Vec<(String, String)>)>,
) -> usize {
    let (_dirs, mut oracles) = oracles_from_two_directories();
    let (mut asked, mut exact) = (0usize, 0usize);
    let mut violations = Vec::new();
    for (call, props) in calls {
        asked += 1;
        let mut map = PropertyMap::new();
        for (name, value) in &props {
            map.insert(name.clone(), value.clone());
        }
        let (committed, issues) = substitute_with_fs(&call, &map);
        if !issues.is_empty() {
            continue;
        }
        exact += 1;
        for (oracle, from) in oracles.iter_mut().zip(["an empty", "the other"]) {
            let theirs = oracle.expand(&format!("|{call}|"), &props);
            if theirs.as_deref() != Some(format!("|{committed}|").as_str()) {
                violations.push(format!(
                    "{call} {props:?}: we commit {committed:?}, MSBuild gives {theirs:?} \
                     from {from} directory"
                ));
            }
        }
    }
    eprintln!("{what}: {exact} exact of {asked}");
    assert!(
        violations.is_empty(),
        "{what}: {} of {exact} wrong:\n{}",
        violations.len(),
        violations[..violations.len().min(40)].join("\n")
    );
    exact
}

/// `ToUpperInvariant` over every receiver of up to three of a letter in each
/// case, a digit, punctuation and an escape. Every ASCII one commits, and one
/// holding a letter whose upper case .NET takes from its own table (`é`), or
/// that has none (`ß`, `ı`), is MSBuild's or declines.
#[test]
fn to_upper_invariant_over_every_short_receiver_is_msbuilds() {
    let calls = |pieces: &[&str]| -> Vec<(String, Vec<(String, String)>)> {
        strings_of(pieces, 3)
            .into_iter()
            .flat_map(|receiver| {
                [
                    "$(P.ToUpperInvariant())",
                    "$(P.toupperinvariant())",
                    "$(P.ToUpperInvariant().Contains('A'))",
                ]
                .map(|call| (call.to_string(), props(&[("P", &receiver)])))
            })
            .collect()
    };
    let ascii = calls(&["a", "Z", "i", "1", "-", "%3b"]);
    let asked = ascii.len();
    let exact = assert_calls_with_are_msbuilds("ToUpperInvariant, ASCII", ascii.into_iter());
    assert_eq!(exact, asked, "every ASCII receiver commits");
    assert_calls_with_are_msbuilds(
        "ToUpperInvariant, beyond ASCII",
        calls(&["a", "é", "ß", "ı", "ǆ", "𐐨"]).into_iter(),
    );
    // With an argument it is no method .NET has.
    assert_eq!(
        assert_calls_with_are_msbuilds(
            "ToUpperInvariant, with an argument",
            ["'a'", "a", "''"]
                .map(|argument| {
                    (
                        format!("$(P.ToUpperInvariant({argument}))"),
                        props(&[("P", "ab")]),
                    )
                })
                .into_iter()
        ),
        0
    );
}

/// `Replace` over every pair of arguments from a closed table of spellings,
/// on receivers that hold them, overlap them and do not hold them. Every pair
/// of quoted ASCII strings whose first is not empty commits.
#[test]
fn replace_over_every_pair_of_arguments_is_msbuilds() {
    const PLAIN: &[&str] = &["'a'", "'aa'", "'.'", "\"-\"", "`_`", "' '", "'A'", "'a,b'"];
    const OTHER: &[&str] = &[
        "''",
        "a",
        "aa",
        "1",
        "12",
        "null",
        "'null'",
        "NULL",
        "'%2e'",
        "%2e",
        "'$(Q)'",
        "$(Q)",
        "'é'",
        "'\\'",
        "'/'",
        "'$(Unset)'",
        "'(' ",
        "' a'",
        "true",
    ];
    const RECEIVERS: &[&str] = &[
        "", "a", "aaa", "a.b-a_b", "A a,b", "1-12", "null", "é.aé", "a%2eb", "a%3bb", "x/y(z) a",
    ];
    let calls = |olds: &[&str], news: &[&str]| -> Vec<(String, Vec<(String, String)>)> {
        let mut calls = Vec::new();
        for receiver in RECEIVERS {
            for old in olds {
                for new in news {
                    calls.push((
                        format!("$(P.Replace({old}, {new}))"),
                        props(&[("P", receiver), ("Q", "a.")]),
                    ));
                }
            }
        }
        calls
    };
    let with_empty: Vec<&str> = PLAIN.iter().copied().chain(["''"]).collect();
    let plain = calls(PLAIN, &with_empty);
    let asked = plain.len();
    let exact = assert_calls_with_are_msbuilds("Replace, quoted ASCII", plain.into_iter());
    assert_eq!(exact, asked, "every plain pair commits");
    let every: Vec<&str> = PLAIN.iter().chain(OTHER).copied().collect();
    assert_calls_with_are_msbuilds("Replace, every pair", calls(&every, &every).into_iter());
    // The SDK's own use, chained, and the arities `Replace` has no overload
    // for that we read.
    assert_eq!(
        assert_calls_with_are_msbuilds(
            "Replace, chained and of other arities",
            [
                "$(P.ToUpperInvariant().Replace('-', '_').Replace('.', '_'))",
                "$(P.Replace('a'))",
                "$(P.Replace())",
                "$(P.Replace('a', 'b', 'c'))",
            ]
            .map(|call| (call.to_string(), props(&[("P", "My-Config.1")])))
            .into_iter()
        ),
        1
    );
}

/// The path functions over every argument of up to four of a name, a dot and a
/// separator of each kind; those of more arguments over every pair of up to
/// three and two, the first rooted and not; and `NormalizePath` over every
/// three of up to two.
#[test]
fn path_functions_over_every_short_argument_are_msbuilds() {
    const PIECES: &[&str] = &["a", ".", "/", "\\"];
    const ONE: &[&str] = &[
        "[MSBuild]::EnsureTrailingSlash",
        "[MSBuild]::NormalizePath",
        "[MSBuild]::NormalizeDirectory",
        "[System.IO.Path]::GetFileName",
        "[System.IO.Path]::GetDirectoryName",
        "[System.IO.Path]::GetFileNameWithoutExtension",
        "[System.IO.Path]::IsPathRooted",
        "[System.IO.Path]::Combine",
    ];
    const TWO: &[&str] = &[
        "[MSBuild]::NormalizePath",
        "[MSBuild]::NormalizeDirectory",
        "[System.IO.Path]::Combine",
    ];
    let one = ONE.iter().flat_map(|function| {
        strings_of(PIECES, 4)
            .into_iter()
            .map(move |a| format!("$({function}('{a}'))"))
    });
    let two = TWO.iter().flat_map(|function| {
        strings_of(PIECES, 3).into_iter().flat_map(move |a| {
            strings_of(PIECES, 2).into_iter().flat_map(move |b| {
                [
                    format!("$({function}('{a}', '{b}'))"),
                    format!("$({function}('/r/{a}', '{b}'))"),
                ]
            })
        })
    });
    let three = strings_of(PIECES, 2).into_iter().flat_map(|a| {
        strings_of(PIECES, 2).into_iter().flat_map(move |b| {
            let a = a.clone();
            strings_of(PIECES, 2)
                .into_iter()
                .map(move |c| format!("$([MSBuild]::NormalizePath('/{a}', '{b}', '{c}'))"))
        })
    });
    let exact = assert_calls_are_msbuilds("path functions", one.chain(two).chain(three));
    assert!(exact >= 10_000, "{exact}");
}

/// The same functions over an argument that splices a property: a directory
/// that exists, one that does not, and a relative one, each with and without a
/// separator of each kind at its end, before every tail of up to three pieces.
/// MSBuild's Unix path adjustment meets such an argument before the function
/// does, and turns on whether the directory exists.
#[test]
fn path_functions_over_spliced_arguments_are_msbuilds() {
    const PIECES: &[&str] = &["a", ".", "/", "\\"];
    const VALUES: &[&str] = &[
        "/usr",
        "/usr/",
        "/usr\\",
        "/usr/bin/",
        "/r",
        "/r/",
        "/r\\",
        "a",
        "a/",
        "..",
        "\\",
        "\\usr",
    ];
    const FUNCTIONS: &[&str] = &[
        "[MSBuild]::EnsureTrailingSlash",
        "[MSBuild]::NormalizePath",
        "[MSBuild]::NormalizeDirectory",
        "[System.IO.Path]::GetFileName",
        "[System.IO.Path]::GetDirectoryName",
        "[System.IO.Path]::GetFileNameWithoutExtension",
        "[System.IO.Path]::IsPathRooted",
        "[System.IO.Path]::Combine",
    ];
    let calls = VALUES.iter().flat_map(|value| {
        strings_of(PIECES, 3).into_iter().flat_map(move |tail| {
            FUNCTIONS.iter().flat_map(move |function| {
                let spliced = format!("$(P){tail}");
                let mut calls = vec![format!("$({function}('{spliced}'))")];
                if function.contains("Normalize") || function.contains("Combine") {
                    calls.push(format!("$({function}('{spliced}', 'b'))"));
                    calls.push(format!("$({function}('{spliced}', '..'))"));
                    calls.push(format!("$({function}('/usr/c', '{spliced}'))"));
                    calls.push(format!("$({function}('/usr\\c', '{spliced}'))"));
                }
                let props = vec![("P".to_string(), value.to_string())];
                calls.into_iter().map(move |call| (call, props.clone()))
            })
        })
    });
    let exact = assert_calls_with_are_msbuilds("spliced path functions", calls);
    assert!(exact >= 3000, "{exact}");
}

/// The functions that resolve a path, over a property whose own body spliced
/// another: what MSBuild's path adjustment made of that body, when it was
/// written, may turn on the working directory, and is in the value they read.
#[test]
fn path_functions_over_stored_paths_are_msbuilds() {
    const PIECES: &[&str] = &["a", ".", "/", "\\"];
    const BASES: &[&str] = &["/usr/", "/r/", "/r", "a/"];
    let mut body = String::new();
    let mut names = Vec::new();
    for (at, base) in BASES.iter().enumerate() {
        body.push_str(&format!("<B{at}>{base}</B{at}>"));
        for (number, tail) in strings_of(PIECES, 4).iter().enumerate() {
            let stored = format!("P{at}_{number}");
            body.push_str(&format!("<{stored}>$(B{at}){tail}</{stored}>"));
            for (form, call) in [
                format!("$([MSBuild]::NormalizePath('$({stored})'))"),
                format!("$([MSBuild]::NormalizePath('$({stored})', '..'))"),
                format!("$([MSBuild]::NormalizePath('$({stored})', 'b'))"),
                format!("$([MSBuild]::NormalizePath('/usr/c', '$({stored})'))"),
                format!("$([MSBuild]::NormalizeDirectory('$({stored})/b'))"),
            ]
            .iter()
            .enumerate()
            {
                let name = format!("R{at}_{number}_{form}");
                body.push_str(&format!("<{name}>{call}</{name}>"));
                names.push(name);
            }
        }
    }
    let xml = format!("<Project><PropertyGroup>{body}</PropertyGroup></Project>");
    let tmp = TempDir::new().unwrap();
    let path = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path())
        .unwrap()
        .join("Demo.fsproj");
    std::fs::write(&path, &xml).unwrap();
    let parsed = common::parse_fsproj_with_imports(
        &borzoi_msbuild::ProjectFile::buffer(&path, &xml).expect("a full path"),
        &std::collections::HashMap::new(),
        &common::oracle_environment(),
        None,
        None,
    )
    .expect("well-formed");
    let (_dirs, mut oracles) = oracles_from_two_directories();
    let theirs = oracles.each_mut().map(|oracle| {
        oracle
            .project(&xml, &names, Some(&path), &[])
            .expect("MSBuild evaluates the project")
    });
    let (mut exact, mut violations) = (0usize, Vec::new());
    for name in &names {
        let read = parsed.property(name);
        let Some(ours) = read.value() else { continue };
        exact += 1;
        for theirs in &theirs {
            if theirs[name] != ours {
                violations.push(format!(
                    "{name}: ours {ours:?}, MSBuild's {:?}",
                    theirs[name]
                ));
            }
        }
    }
    eprintln!("stored paths: {exact} exact of {}", names.len());
    assert!(
        violations.is_empty(),
        "{} wrong:\n{}",
        violations.len(),
        violations[..violations.len().min(40)].join("\n")
    );
    assert!(exact >= 1000, "{exact}");
}

/// The target framework functions over every platform suffix of up to three
/// pieces: words, versions, a dot, a hyphen and an architecture.
#[test]
fn framework_functions_over_every_short_platform_are_msbuilds() {
    const PIECES: &[&str] = &["win", "windows", "ios", "x64", "10", "0", ".", "-", "a"];
    const BASES: &[&str] = &["net8.0", "net472", "netstandard2.0", "netcoreapp3.1"];
    const FUNCTIONS: &[&str] = &[
        "GetTargetFrameworkIdentifier",
        "GetTargetFrameworkVersion",
        "GetTargetPlatformIdentifier",
        "GetTargetPlatformVersion",
    ];
    let calls = BASES.iter().flat_map(|base| {
        strings_of(PIECES, 3).into_iter().flat_map(move |platform| {
            FUNCTIONS
                .iter()
                .map(move |function| format!("$([MSBuild]::{function}('{base}-{platform}'))"))
        })
    });
    let exact = assert_calls_are_msbuilds("framework functions", calls);
    assert!(exact >= 500, "{exact}");
}

/// `[System.IO.Path]::GetFileNameWithoutExtension` over every string of up to
/// four characters from an alphabet of name characters, dots, both separators,
/// a space and an escape, as a quoted literal and as a defined property's
/// value. Graded certain-implies-exact against MSBuild.
///
/// The Publish SDK (imported by the Web and Worker SDKs) derives
/// `PublishProfileName` this way and gates the `.pubxml` import on it, so a
/// decline leaves every ASP.NET project's import set undecided.
#[test]
fn get_file_name_without_extension_sweep() {
    const ALPHABET: &[&str] = &["a", "B", "0", ".", "-", "_", "/", "\\", " ", "%2e"];
    let mut strings = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..4 {
        frontier = frontier
            .iter()
            .flat_map(|prefix| ALPHABET.iter().map(move |c| format!("{prefix}{c}")))
            .collect();
        strings.extend(frontier.iter().cloned());
    }
    let mut oracle = Oracle::spawn();
    let mut exact = 0usize;
    let mut violations = Vec::new();
    for s in &strings {
        // A quote inside the literal would end it early; the property form
        // carries every string.
        let mut calls = vec![(
            "$([System.IO.Path]::GetFileNameWithoutExtension($(P)))".to_string(),
            props(&[("P", s.as_str())]),
        )];
        if !s.contains('\'') {
            calls.push((
                format!("$([System.IO.Path]::GetFileNameWithoutExtension('{s}'))"),
                props(&[]),
            ));
        }
        for (value, props) in calls {
            let Some(committed) = ours(&value, &props) else {
                continue;
            };
            exact += 1;
            let theirs = oracle.expand_held(&format!("|{value}|"), &props);
            let theirs = theirs.as_deref().map(|t| {
                t.strip_prefix('|')
                    .and_then(|t| t.strip_suffix('|'))
                    .expect("sentinels survive MSBuild expansion verbatim")
            });
            if theirs != Some(committed.as_str()) {
                violations.push(format!(
                    "{value} under {props:?}: we commit {committed:?}, MSBuild gives {theirs:?}"
                ));
            }
        }
    }
    eprintln!(
        "GetFileNameWithoutExtension sweep: {exact} committed of {} strings",
        strings.len()
    );
    assert!(
        violations.is_empty(),
        "certain-implies-exact violated in {} cases:\n{}",
        violations.len(),
        violations.join("\n")
    );
    // The Publish SDK's own shape must commit.
    assert_eq!(
        ours(
            "$([System.IO.Path]::GetFileNameWithoutExtension($(PublishProfile)))",
            &props(&[("PublishProfile", "Default")]),
        )
        .as_deref(),
        Some("Default")
    );
    assert!(exact >= 1000, "too few committed cases: {exact}");
}

/// What one run of [`whitespace_variant_sweep`] saw.
#[derive(Default, Debug)]
struct WhitespaceCensus {
    /// Committed expansions whose respelling put a tab or line feed somewhere.
    committed_respelt: usize,
    /// Of those, cases with one inside a quoted argument, where MSBuild reads
    /// it as itself.
    committed_inside_quote: usize,
}

fn whitespace_variant_sweep(
    oracle: &mut Oracle,
    rng: &mut SplitMix64,
    cases: usize,
) -> WhitespaceCensus {
    let mut census = WhitespaceCensus::default();
    for _ in 0..cases {
        let props = gen_expand_props(rng);
        let value = match rng.below(2) {
            0 => gen_expand_value(rng),
            _ => gen_grammar_value(rng),
        };
        let respelt = respell_whitespace(rng, &value);
        let verdict = check_expand_certain_implies_exact(oracle, &respelt, &props);
        if verdict == ExpandVerdict::Exact && respelt != value {
            census.committed_respelt += 1;
            census.committed_inside_quote += usize::from(breaks_inside_quote(&respelt));
        }
    }
    census
}

/// The whitespace axis over expressions, at a fixed seed: each generated
/// value with its spaces respelt as tabs and line feeds, which MSBuild reads
/// literally in a condition or a target list (it does not normalise attribute
/// values), held to certain-implies-exact.
#[test]
fn whitespace_variant_sweep_fixed_seed() {
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(0x0007_ab1f_e0f0);
    let census = whitespace_variant_sweep(&mut oracle, &mut rng, 3000);
    eprintln!("property-body whitespace-variant sweep: {census:?}");
    // Observed at this seed: 296 respelt, 13 inside a quote.
    assert!(
        census.committed_respelt >= 200,
        "only {} committed cases were respelt — the check is testing nothing",
        census.committed_respelt
    );
    assert!(
        census.committed_inside_quote >= 8,
        "only {} committed cases broke a line inside a quote",
        census.committed_inside_quote
    );
}

/// Fresh-seed twin of [`whitespace_variant_sweep_fixed_seed`].
#[test]
#[ignore = "fresh-seed soak; run it when touching the property-expression evaluator"]
fn whitespace_variant_sweep_soak() {
    let (seed, cases) = soak_parameters("property-body whitespace-variant", 40_000);
    let mut oracle = Oracle::spawn();
    let mut rng = SplitMix64(seed);
    let census = whitespace_variant_sweep(&mut oracle, &mut rng, cases);
    eprintln!("property-body whitespace-variant soak: {census:?}");
}

/// The sweeps' oracle method hands MSBuild a property as the value a
/// [`PropertyMap`] holds: a `$(…)` in it is text, as `substitute` treats it,
/// where [`Oracle::expand`] writes it as a document would and MSBuild expands
/// it.
#[test]
fn a_held_value_reaches_msbuild_as_text() {
    let props = vec![("V".to_owned(), "a$(NoSuch)b".to_owned())];
    let expression = "|$(V)|";
    let ours = ours(expression, &props);
    assert_eq!(ours.as_deref(), Some("|a$(NoSuch)b|"));
    let mut oracle = Oracle::spawn();
    assert_eq!(
        oracle.expand_held(expression, &props).as_deref(),
        ours.as_deref()
    );
    assert_eq!(
        oracle.expand(expression, &props).as_deref(),
        Some("|ab|"),
        "a property written as a document writes it is evaluated"
    );
}

/// A held value made only of whitespace reaches MSBuild as the value MSBuild
/// holds when it computed that whitespace itself, not as a body it collapses
/// to `""`: every read of it agrees with a read of the computed one.
#[test]
fn a_held_whitespace_value_reaches_msbuild_as_itself() {
    let mut oracle = Oracle::spawn();
    let reads = [
        "|$(W)|",
        "|$(W.Length)|",
        "|$(W.Trim().Length)|",
        "|$(W.Replace(' ', 'x'))|",
        "|$([System.IO.Path]::GetFileNameWithoutExtension($(W)))|",
        "|$([MSBuild]::ValueOrDefault($(W), 'd'))|",
    ];
    for held in [" ", "  ", "\t", " \n ", "\r\n"] {
        let computed = format!("$([System.String]::Concat('{held}', ''))");
        for read in reads {
            let theirs_held = oracle.expand_held(read, &[("W".to_owned(), held.to_owned())]);
            let theirs_computed = oracle.expand(read, &[("W".to_owned(), computed.clone())]);
            assert_eq!(theirs_held, theirs_computed, "{read} with W = {held:?}");
        }
        let plain = oracle.expand_held("|$(W)|", &[("W".to_owned(), held.to_owned())]);
        assert_eq!(plain, Some(format!("|{held}|")), "W = {held:?}");
    }
}

/// A held value is not adjusted as a path before an expression reads it:
/// MSBuild on Unix turns a property body's `\` into `/` where the text looks
/// like a path, but a value it holds, as a global holds one, it reads as it
/// is, which is what [`PropertyMap`] holds. Written as a body, the same text
/// reads apart.
#[test]
fn a_held_path_is_read_unadjusted() {
    let mut oracle = Oracle::spawn();
    // `substitute` commits on the plain read and declines a member call on a
    // held value holding a `\`; wherever it commits, MSBuild agrees.
    let mut committed = 0;
    for held in [r".\$(X)", r".\a", r"..\a\b"] {
        let props = vec![("V".to_owned(), held.to_owned())];
        for read in ["|$(V)|", "|$(V.Contains('/'))|", "|$(V.IndexOf('\\'))|"] {
            let ours = ours(read, &props);
            if read == "|$(V)|" {
                assert!(ours.is_some(), "{read} with V = {held:?} commits");
            }
            if ours.is_some() {
                committed += 1;
                assert_eq!(
                    oracle.expand_held(read, &props),
                    ours,
                    "{read} with V = {held:?}"
                );
            }
        }
    }
    assert!(committed >= 3);
    // The review's case, and the same without the `$`: held, MSBuild reads the
    // `\` as written; as a body, on Unix, it reads `/`.
    for held in [r".\$(X)", r".\a"] {
        let props = vec![("V".to_owned(), held.to_owned())];
        assert_eq!(
            oracle
                .expand_held("|$(V.Contains('/'))|", &props)
                .as_deref(),
            Some("|False|"),
            "V = {held:?}"
        );
        if cfg!(unix) {
            assert_eq!(
                oracle.expand("|$(V.Contains('/'))|", &props).as_deref(),
                Some("|True|"),
                "V = {held:?}: a body is adjusted as a path"
            );
        }
    }
}

/// Every held value spelt from path-shaped pieces, read in ways that see its
/// separators, escapes and `$`, is held to the expansion contract through
/// [`check_expand_certain_implies_exact`], the check every expand sweep runs.
/// The grid also counts the committed reads on which writing each value as a
/// body ([`Oracle::expand`]) moves MSBuild's answer: those are the points at
/// which a held value staged as a document would grade the walk against a
/// value it never holds.
#[test]
fn held_values_are_graded_as_the_table_holds_them() {
    const PIECES: [&str; 8] = [".", "..", "\\", "/", "a", "$(X)", "%24", " "];
    const READS: [&str; 5] = [
        "$(V)",
        "$(V.Contains('/'))",
        "$(V.IndexOf('\\'))",
        "$(V.Length)",
        "$(V.Replace('\\', '_'))",
    ];
    let mut values = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..3 {
        frontier = frontier
            .iter()
            .flat_map(|prefix| PIECES.iter().map(move |piece| format!("{prefix}{piece}")))
            .collect();
        values.extend(frontier.iter().cloned());
    }
    let mut oracle = Oracle::spawn();
    let (mut exact, mut partial, mut body_moves) = (0, 0, 0);
    for value in &values {
        let props = vec![
            ("V".to_owned(), value.clone()),
            ("X".to_owned(), "x".to_owned()),
        ];
        for read in READS {
            match check_expand_certain_implies_exact(&mut oracle, read, &props) {
                ExpandVerdict::Exact => {
                    exact += 1;
                    let sentinelled = format!("|{read}|");
                    if oracle.expand(&sentinelled, &props)
                        != oracle.expand_held(&sentinelled, &props)
                    {
                        body_moves += 1;
                    }
                }
                ExpandVerdict::Partial => partial += 1,
                ExpandVerdict::Throws => {}
            }
        }
    }
    eprintln!(
        "held values: {} values x {} reads, {exact} exact, {partial} partial, \
         {body_moves} exact reads a body moves",
        values.len(),
        READS.len()
    );
    assert!(
        2 * exact > values.len() * READS.len(),
        "the grid commits on most reads"
    );
    assert!(body_moves > 0, "the grid reaches values a body reads apart");
}
