//! Convert between the operators people write in F# and the names the compiler
//! uses for lookup.
//!
//! For example, `let (+) a b = a` defines `op_Addition`. Both `1 + 2` and
//! `op_Addition 1 2` refer to that definition. Use [`compile_op_name`] to look
//! up `+` and [`operator_display_name`] to show `op_Addition` as `(+)`.
//!
//! For a prefix use such as `-x`, use [`prefix_op_name`]. The minus sign has a
//! different name in `x - y`.

use std::borrow::Cow;

/// `PrettyNaming.opNameTable`: the operators with a dedicated compiled name.
const OP_NAME_TABLE: &[(&str, &str)] = &[
    ("[]", "op_Nil"),
    ("::", "op_ColonColon"),
    ("+", "op_Addition"),
    ("~%", "op_Splice"),
    ("~%%", "op_SpliceUntyped"),
    ("~++", "op_Increment"),
    ("~--", "op_Decrement"),
    ("-", "op_Subtraction"),
    ("*", "op_Multiply"),
    ("**", "op_Exponentiation"),
    ("/", "op_Division"),
    ("@", "op_Append"),
    ("^", "op_Concatenate"),
    ("%", "op_Modulus"),
    ("&&&", "op_BitwiseAnd"),
    ("|||", "op_BitwiseOr"),
    ("^^^", "op_ExclusiveOr"),
    ("<<<", "op_LeftShift"),
    ("~~~", "op_LogicalNot"),
    (">>>", "op_RightShift"),
    ("~+", "op_UnaryPlus"),
    ("~-", "op_UnaryNegation"),
    ("~&", "op_AddressOf"),
    ("~&&", "op_IntegerAddressOf"),
    ("&&", "op_BooleanAnd"),
    ("||", "op_BooleanOr"),
    ("<=", "op_LessThanOrEqual"),
    ("=", "op_Equality"),
    ("<>", "op_Inequality"),
    (">=", "op_GreaterThanOrEqual"),
    ("<", "op_LessThan"),
    (">", "op_GreaterThan"),
    ("|>", "op_PipeRight"),
    ("||>", "op_PipeRight2"),
    ("|||>", "op_PipeRight3"),
    ("<|", "op_PipeLeft"),
    ("<||", "op_PipeLeft2"),
    ("<|||", "op_PipeLeft3"),
    ("!", "op_Dereference"),
    (">>", "op_ComposeRight"),
    ("<<", "op_ComposeLeft"),
    ("<< >>", "op_TypedQuotationUnicode"),
    ("<<| |>>", "op_ChevronsBar"),
    ("<@ @>", "op_Quotation"),
    ("<@@ @@>", "op_QuotationUntyped"),
    ("+=", "op_AdditionAssignment"),
    ("-=", "op_SubtractionAssignment"),
    ("*=", "op_MultiplyAssignment"),
    ("/=", "op_DivisionAssignment"),
    ("..", "op_Range"),
    (".. ..", "op_RangeStep"),
    ("?", "op_Dynamic"),
    ("?<-", "op_DynamicAssignment"),
    (".()", "op_ArrayLookup"),
    (".()<-", "op_ArrayAssign"),
];

/// `PrettyNaming.opCharTranslateTable`: how `compileCustomOpName` spells each
/// operator character.
const OP_CHAR_TABLE: &[(char, &str)] = &[
    ('>', "Greater"),
    ('<', "Less"),
    ('+', "Plus"),
    ('-', "Minus"),
    ('*', "Multiply"),
    ('=', "Equals"),
    ('~', "Twiddle"),
    ('%', "Percent"),
    ('.', "Dot"),
    ('$', "Dollar"),
    ('&', "Amp"),
    ('|', "Bar"),
    ('@', "At"),
    ('#', "Hash"),
    ('^', "Hat"),
    ('!', "Bang"),
    ('?', "Qmark"),
    ('/', "Divide"),
    (':', "Colon"),
    ('(', "LParen"),
    (',', "Comma"),
    (')', "RParen"),
    (' ', "Space"),
    ('[', "LBrack"),
    (']', "RBrack"),
];

fn op_char_name(c: char) -> Option<&'static str> {
    OP_CHAR_TABLE
        .iter()
        .find_map(|&(k, v)| (k == c).then_some(v))
}

/// The ASCII characters in `OP_CHAR_TABLE`, with bit `b` set for byte `b`. A
/// multibyte UTF-8 character has no ASCII bytes, so testing the bytes gives the
/// same answer as testing characters.
const OP_CHAR_BYTES: u128 = {
    let mut set = 0u128;
    let mut i = 0;
    while i < OP_CHAR_TABLE.len() {
        let c = OP_CHAR_TABLE[i].0;
        assert!(c.is_ascii(), "operator characters are ASCII");
        set |= 1 << c as u32;
        i += 1;
    }
    set
};

const fn is_op_char_byte(b: u8) -> bool {
    b < 128 && OP_CHAR_BYTES >> b & 1 == 1
}

// Every `OP_NAME_TABLE` entry is a non-empty run of operator characters (the
// space among them), so a spelling with any other byte is no entry, and
// `classify` rejects it without a lookup.
const _: () = {
    let mut i = 0;
    while i < OP_NAME_TABLE.len() {
        let entry = OP_NAME_TABLE[i].0.as_bytes();
        assert!(!entry.is_empty(), "an operator table entry is non-empty");
        let mut j = 0;
        while j < entry.len() {
            assert!(
                is_op_char_byte(entry[j]),
                "an operator table entry has only operator characters"
            );
            j += 1;
        }
        i += 1;
    }
};

/// How F# compiles a spelling into a name.
enum OpSpelling {
    /// An ordinary identifier, keyword or active pattern.
    NotOperator,
    /// An `OP_NAME_TABLE` entry, with its dedicated compiled name.
    Table(&'static str),
    /// A custom operator. Compile each character separately.
    Custom,
}

fn classify(spelling: &str) -> OpSpelling {
    // Nearly every spelling is an identifier, which fails this on its first
    // byte; every operator, from the table or custom, passes it.
    if spelling.is_empty() || !spelling.bytes().all(is_op_char_byte) {
        return OpSpelling::NotOperator;
    }
    if let Some(&(_, compiled)) = OP_NAME_TABLE.iter().find(|&&(k, _)| k == spelling) {
        OpSpelling::Table(compiled)
    } else if let Some(compiled) = spaced_two_token_name(spelling) {
        OpSpelling::Table(compiled)
    } else if spelling.contains(' ') {
        OpSpelling::NotOperator
    } else {
        OpSpelling::Custom
    }
}

/// The compiled name of `spelling` when it is a two-token operator name
/// spelt with one or more spaces between its tokens: the range-step `.. ..`
/// and the quotations `<@ @>` and `<@@ @@>` (the table holds each with one
/// space). F# reads each name from two tokens whatever separates them, and a
/// parser that keeps the name as one token spanning both spells it with the
/// spaces the source has.
fn spaced_two_token_name(spelling: &str) -> Option<&'static str> {
    [
        ("..", "..", "op_RangeStep"),
        ("<@", "@>", "op_Quotation"),
        ("<@@", "@@>", "op_QuotationUntyped"),
    ]
    .into_iter()
    .find_map(|(left, right, compiled)| {
        spelling
            .strip_prefix(left)
            .and_then(|s| s.strip_suffix(right))
            .is_some_and(|gap| !gap.is_empty() && gap.bytes().all(|b| b == b' '))
            .then_some(compiled)
    })
}

/// Returns whether F# treats this spelling as an operator name. Both `+` and a
/// custom operator such as `>>=` qualify. Identifiers, keywords and active
/// patterns such as `|A|_|` do not.
pub fn is_operator_spelling(spelling: &str) -> bool {
    !matches!(classify(spelling), OpSpelling::NotOperator)
}

/// Returns the name the F# compiler uses for an operator. Pass just the
/// spelling, without parentheses. For example, `+` becomes `op_Addition`, `+.`
/// becomes `op_PlusDot` and `>>=` becomes `op_GreaterGreaterEquals`. Other
/// identifiers pass through unchanged.
///
/// For an operator used before its operand, as in `-x`, use [`prefix_op_name`].
pub fn compile_op_name(spelling: &str) -> Cow<'_, str> {
    match classify(spelling) {
        OpSpelling::NotOperator => Cow::Borrowed(spelling),
        OpSpelling::Table(compiled) => Cow::Borrowed(compiled),
        OpSpelling::Custom => {
            let mut out = String::from("op_");
            for c in spelling.chars() {
                out.push_str(
                    op_char_name(c).expect("a custom operator has only operator characters"),
                );
            }
            Cow::Owned(out)
        }
    }
}

/// Returns the name to look up for a prefix operator. Pass the operator token
/// alone. For example, pass `-` for `-x` to get `op_UnaryNegation`, the name of
/// `(~-)`. In `!r` and `~~~n`, the operators keep the names of `(!)` and
/// `(~~~)`.
///
/// Handle `&` and `&&` separately. In prefix position they take an address.
pub fn prefix_op_name(spelling: &str) -> Cow<'_, str> {
    // The F# lexer skips these leading characters when classifying a
    // prefix operator. In pars.fsy, mkSynPrefixPrim keeps the spelling
    // for ! and ~ operators. mkSynPrefix adds ~ for the others.
    let class = spelling.chars().find(|c| !matches!(c, '.' | '$' | '?'));
    if matches!(class, Some('!' | '~')) || !is_operator_spelling(spelling) {
        compile_op_name(spelling)
    } else {
        Cow::Owned(compile_op_name(&format!("~{spelling}")).into_owned())
    }
}

/// Recovers the original operator spelling from a compiled name. For a custom
/// operator, match the first character name in table order at each step, as in
/// F#'s `decompileCustomOpName`. Returns `None` for names such as `op_Implicit`
/// that have no operator spelling.
fn decompile_op_name(logical: &str) -> Option<Cow<'static, str>> {
    if let Some(&(op, _)) = OP_NAME_TABLE.iter().find(|&&(_, c)| c == logical) {
        return Some(Cow::Borrowed(op));
    }
    let mut rest = logical.strip_prefix("op_")?;
    let mut out = String::new();
    while !rest.is_empty() {
        let &(c, name) = OP_CHAR_TABLE
            .iter()
            .find(|&&(_, name)| rest.starts_with(name))?;
        out.push(c);
        rest = &rest[name.len()..];
    }
    (!out.is_empty()).then_some(Cow::Owned(out))
}

/// Returns the parenthesised operator that F# displays for a compiled name,
/// such as `(+)` for `op_Addition`. Operators such as `( ** )` need spaces to
/// avoid starting or ending a comment. Multiplication alone displays as `(*)`.
///
/// Returns `None` when the name should be displayed as an ordinary identifier.
pub fn operator_display_name(logical: &str) -> Option<String> {
    let op = decompile_op_name(logical)?;
    Some(if op != "*" && (op.starts_with('*') || op.ends_with('*')) {
        format!("( {op} )")
    } else {
        format!("({op})")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_operators_take_their_dedicated_name() {
        assert_eq!(compile_op_name("+"), "op_Addition");
        assert_eq!(compile_op_name("|>"), "op_PipeRight");
        assert_eq!(compile_op_name("~-"), "op_UnaryNegation");
        assert_eq!(compile_op_name("::"), "op_ColonColon");
    }

    #[test]
    fn the_range_step_operator_is_named_whatever_its_spacing() {
        assert_eq!(compile_op_name(".. .."), "op_RangeStep");
        assert_eq!(compile_op_name("..   .."), "op_RangeStep");
        assert_eq!(compile_op_name(".."), "op_Range");
        assert_eq!(compile_op_name("...."), "op_DotDotDotDot");
        assert!(!is_operator_spelling(". ."));
    }

    #[test]
    fn the_quotation_operators_are_named_whatever_their_spacing() {
        assert_eq!(compile_op_name("<@ @>"), "op_Quotation");
        assert_eq!(compile_op_name("<@   @>"), "op_Quotation");
        assert_eq!(compile_op_name("<@@ @@>"), "op_QuotationUntyped");
        assert_eq!(compile_op_name("<@@    @@>"), "op_QuotationUntyped");
        assert!(!is_operator_spelling("<@ @@>"));
        assert!(!is_operator_spelling("<@@ @>"));
    }

    #[test]
    fn custom_operators_spell_each_character() {
        assert_eq!(compile_op_name("+."), "op_PlusDot");
        assert_eq!(compile_op_name(">>="), "op_GreaterGreaterEquals");
        assert_eq!(compile_op_name("<*>"), "op_LessMultiplyGreater");
        assert_eq!(compile_op_name(":="), "op_ColonEquals");
    }

    #[test]
    fn compiled_names_display_as_fcs_shows_them() {
        assert_eq!(operator_display_name("op_Addition").as_deref(), Some("(+)"));
        assert_eq!(operator_display_name("op_Multiply").as_deref(), Some("(*)"));
        assert_eq!(
            operator_display_name("op_Exponentiation").as_deref(),
            Some("( ** )")
        );
        assert_eq!(operator_display_name("op_PlusDot").as_deref(), Some("(+.)"));
        assert_eq!(operator_display_name("op_Implicit"), None);
        assert_eq!(operator_display_name("Length"), None);
    }

    proptest::proptest! {
        /// Compiling then displaying an operator spelling gives back the
        /// spelling: the two tables are one bijection on what F# can define.
        #[test]
        fn display_inverts_compile(op in "[!$%&*+./<=>?@^|~:-]{1,4}") {
            let compiled = compile_op_name(&op);
            let shown = operator_display_name(&compiled).expect("an operator decompiles");
            let inner = shown.trim_start_matches('(').trim_end_matches(')').trim();
            proptest::prop_assert_eq!(inner, op.as_str());
        }
    }

    #[test]
    fn a_prefix_use_is_named_by_its_token_class() {
        assert_eq!(prefix_op_name("-"), "op_UnaryNegation");
        assert_eq!(prefix_op_name("+"), "op_UnaryPlus");
        assert_eq!(prefix_op_name("-."), "op_TwiddleMinusDot");
        assert_eq!(prefix_op_name("%"), "op_Splice");
        assert_eq!(prefix_op_name("%%"), "op_SpliceUntyped");
        assert_eq!(prefix_op_name("?-"), "op_TwiddleQmarkMinus");
        assert_eq!(prefix_op_name("!"), "op_Dereference");
        assert_eq!(prefix_op_name("~~~"), "op_LogicalNot");
        assert_eq!(prefix_op_name("~~"), "op_TwiddleTwiddle");
        assert_eq!(prefix_op_name("!!"), "op_BangBang");
        assert_eq!(prefix_op_name("x"), "x");
    }

    /// `PrettyNaming.IsValidPrefixOperatorDefinitionName`: what `let ( op )`
    /// may name for a prefix use to reach it.
    fn is_valid_prefix_definition_name(s: &str) -> bool {
        match s.chars().next() {
            Some('~') => {
                s.chars().all(|c| c == '~')
                    || matches!(
                        s,
                        "~?+" | "~?-" | "~+" | "~-" | "~+." | "~-." | "~%" | "~%%" | "~&" | "~&&"
                    )
            }
            Some('!') => s != "!=",
            _ => false,
        }
    }

    /// The spellings FCS accepts as a prefix operator use
    /// (`PrettyNaming.IsValidPrefixOperatorUse`) that lex as an operator
    /// token, less `&`/`&&`, which are address-of.
    fn prefix_use() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        prop_oneof![
            proptest::sample::select(vec!["?+", "?-", "+", "-", "+.", "-.", "%", "%%"])
                .prop_map(String::from),
            "~{1,4}",
            // `!=` lexes as a comparison, never a prefix.
            "![!$%&*+./<>?@^|~:-][!$%&*+./<=>?@^|~:-]{0,2}",
            Just("!".to_string()),
        ]
    }

    proptest::proptest! {
        /// A prefix use always names something a prefix definition can
        /// define: `-x` reaches `let ( ~- ) x`, `!r` reaches `let ( ! ) r`.
        #[test]
        fn a_prefix_use_names_a_prefix_definition(op in prefix_use()) {
            let name = prefix_op_name(&op);
            let shown = operator_display_name(&name).expect("an operator decompiles");
            let spelled = shown.trim_start_matches('(').trim_end_matches(')').trim();
            proptest::prop_assert!(is_valid_prefix_definition_name(spelled), "{op} -> {spelled}");
        }

        /// Only a `!` or `~` spelling shares its name with the binary
        /// operator of that spelling.
        #[test]
        fn only_bang_and_tilde_keep_their_spelling(op in prefix_use()) {
            let keeps = op.starts_with('!') || op.starts_with('~');
            proptest::prop_assert_eq!(prefix_op_name(&op) == compile_op_name(&op), keeps);
        }
    }

    #[test]
    fn non_operators_are_left_alone() {
        for s in ["x", "op_Addition", "|A|_|", "|A|", "base", "_", "", "a+"] {
            assert_eq!(compile_op_name(s), s, "{s:?}");
        }
    }

    /// The reference for a two-token operator name spelt with any run of
    /// spaces: its two words and nothing else, with its compiled name.
    fn reference_spaced_two_token_name(spelling: &str) -> Option<&'static str> {
        if spelling.starts_with(' ') || spelling.ends_with(' ') {
            return None;
        }
        let words: Vec<&str> = spelling.split(' ').filter(|w| !w.is_empty()).collect();
        match words.as_slice() {
            ["..", ".."] => Some("op_RangeStep"),
            ["<@", "@>"] => Some("op_Quotation"),
            ["<@@", "@@>"] => Some("op_QuotationUntyped"),
            _ => None,
        }
    }

    /// The reference for [`is_operator_spelling`]: `IsOperatorDisplayName`
    /// read off the two tables by linear scan, character by character.
    fn reference_is_operator_spelling(spelling: &str) -> bool {
        OP_NAME_TABLE.iter().any(|&(k, _)| k == spelling)
            || reference_spaced_two_token_name(spelling).is_some()
            || (!spelling.is_empty()
                && spelling
                    .chars()
                    .all(|c| c != ' ' && OP_CHAR_TABLE.iter().any(|&(k, _)| k == c)))
    }

    /// The reference for [`compile_op_name`], by linear scan of the tables.
    fn reference_compile_op_name(spelling: &str) -> Cow<'_, str> {
        if let Some(&(_, compiled)) = OP_NAME_TABLE.iter().find(|&&(k, _)| k == spelling) {
            return Cow::Borrowed(compiled);
        }
        if let Some(compiled) = reference_spaced_two_token_name(spelling) {
            return Cow::Borrowed(compiled);
        }
        if !reference_is_operator_spelling(spelling) {
            return Cow::Borrowed(spelling);
        }
        let mut out = String::from("op_");
        for c in spelling.chars() {
            let &(_, name) = OP_CHAR_TABLE
                .iter()
                .find(|&&(k, _)| k == c)
                .expect("an operator spelling has only operator characters");
            out.push_str(name);
        }
        Cow::Owned(out)
    }

    /// Spellings built from pieces weighted towards what the fast paths
    /// branch on: whole table entries (so spliced into other text when
    /// several are drawn), operator characters, the space that only table
    /// entries (and the two-token names, `..  ..`, `<@  @>`, `<@@  @@>`, with
    /// more spaces) may hold,
    /// identifier characters, backticks, and non-ASCII characters (whose
    /// UTF-8 bytes must not read as operator characters).
    fn spelling() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        let table_entry =
            proptest::sample::select(OP_NAME_TABLE.iter().map(|&(k, _)| k).collect::<Vec<_>>())
                .prop_map(String::from);
        // The entries with a space are few, and only such an entry, exactly,
        // or a two-token name with a longer run of spaces
        // ([`spaced_two_token_names_agree`]), makes a spelling with a space an
        // operator.
        let spaced_entry = proptest::sample::select(
            OP_NAME_TABLE
                .iter()
                .map(|&(k, _)| k)
                .filter(|k| k.contains(' '))
                .collect::<Vec<_>>(),
        )
        .prop_map(String::from);
        let op_char =
            proptest::sample::select(OP_CHAR_TABLE.iter().map(|&(c, _)| c).collect::<Vec<_>>())
                .prop_map(String::from);
        let piece = prop_oneof![
            4 => table_entry,
            2 => spaced_entry,
            4 => op_char,
            1 => Just(" ".to_string()),
            2 => "[A-Za-z0-9_']",
            1 => Just("``".to_string()),
            1 => Just("`".to_string()),
            1 => proptest::sample::select(vec!["é", "→", "\u{80}", "\u{3c}\u{301}", "\0"])
                .prop_map(String::from),
        ];
        proptest::collection::vec(piece, 0..5).prop_map(|pieces| pieces.concat())
    }

    /// What [`spelling`] must reach for the equivalence property to say
    /// anything about each branch of the fast path.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum SpellingClass {
        Empty,
        /// A table entry exactly, one without a space.
        TableEntry,
        /// A table entry exactly, one with a space (a non-operator otherwise).
        SpacedTableEntry,
        /// A run of operator characters that is not a table entry.
        CustomOperator,
        /// Operator characters and a space, not a table entry.
        SpacedNonEntry,
        /// A table entry inside a longer non-operator spelling.
        EntryInText,
        /// Anything else that is not an operator.
        Other,
    }

    fn classify_for_coverage(s: &str) -> SpellingClass {
        let entry = OP_NAME_TABLE.iter().any(|&(k, _)| k == s);
        let op_chars = OP_CHAR_TABLE
            .iter()
            .map(|&(c, _)| c)
            .filter(|&c| c != ' ')
            .collect::<Vec<_>>();
        let all_op = !s.is_empty() && s.chars().all(|c| op_chars.contains(&c));
        let all_op_or_space = !s.is_empty() && s.chars().all(|c| c == ' ' || op_chars.contains(&c));
        if s.is_empty() {
            SpellingClass::Empty
        } else if entry && s.contains(' ') {
            SpellingClass::SpacedTableEntry
        } else if entry {
            SpellingClass::TableEntry
        } else if all_op {
            SpellingClass::CustomOperator
        } else if all_op_or_space {
            SpellingClass::SpacedNonEntry
        } else if OP_NAME_TABLE.iter().any(|&(k, _)| s.contains(k)) {
            SpellingClass::EntryInText
        } else {
            SpellingClass::Other
        }
    }

    const SPELLING_CASES: u32 = 4096;

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(SPELLING_CASES))]

        /// The fast paths answer exactly as the linear scans of the tables do.
        #[test]
        fn fast_paths_agree_with_the_table_scan(s in spelling()) {
            proptest::prop_assert_eq!(
                is_operator_spelling(&s),
                reference_is_operator_spelling(&s),
                "is_operator_spelling({:?})", s
            );
            proptest::prop_assert_eq!(
                compile_op_name(&s),
                reference_compile_op_name(&s),
                "compile_op_name({:?})", s
            );
        }
    }

    /// Every table entry and every operator character, alone, agree too: the
    /// generator draws them, but this makes the claim for each one.
    #[test]
    fn every_table_entry_and_operator_character_agrees() {
        let singles = OP_NAME_TABLE
            .iter()
            .map(|&(k, _)| k.to_string())
            .chain(OP_CHAR_TABLE.iter().map(|&(c, _)| c.to_string()));
        for s in singles {
            assert_eq!(
                is_operator_spelling(&s),
                reference_is_operator_spelling(&s),
                "{s:?}"
            );
            assert_eq!(compile_op_name(&s), reference_compile_op_name(&s), "{s:?}");
        }
    }

    /// The two-token operator names spelt with more than one space, which
    /// the generator reaches only rarely, and their near misses.
    #[test]
    fn spaced_two_token_names_agree() {
        for s in [
            "..  ..",
            "..     ..",
            " .. ..",
            ".. .. ",
            "..  .",
            ".  ..",
            ".. .. ..",
            "..\t..",
            "<@  @>",
            "<@@     @@>",
            "<@  @@>",
            " <@ @>",
            "<@ @> ",
            "<@\t@>",
            "<@ @> @>",
        ] {
            assert_eq!(
                is_operator_spelling(s),
                reference_is_operator_spelling(s),
                "{s:?}"
            );
            assert_eq!(compile_op_name(s), reference_compile_op_name(s), "{s:?}");
        }
    }

    /// [`spelling`] reaches every class the fast path distinguishes, each
    /// often enough that the property's case budget samples it many times.
    #[test]
    fn the_spelling_generator_reaches_every_class() {
        use proptest::strategy::{Strategy, ValueTree};
        let mut runner = proptest::test_runner::TestRunner::deterministic();
        let strategy = spelling();
        let mut counts = std::collections::HashMap::<SpellingClass, u32>::new();
        for _ in 0..SPELLING_CASES {
            let s = strategy
                .new_tree(&mut runner)
                .expect("generate a spelling")
                .current();
            *counts.entry(classify_for_coverage(&s)).or_default() += 1;
        }
        for class in [
            SpellingClass::Empty,
            SpellingClass::TableEntry,
            SpellingClass::SpacedTableEntry,
            SpellingClass::CustomOperator,
            SpellingClass::SpacedNonEntry,
            SpellingClass::EntryInText,
            SpellingClass::Other,
        ] {
            let n = counts.get(&class).copied().unwrap_or(0);
            assert!(
                n >= 20,
                "{class:?} drawn {n} times in {SPELLING_CASES}: {counts:?}"
            );
        }
    }
}
