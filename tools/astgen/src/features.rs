//! Read the table of F# language features and generate the version
//! information that `borzoi-cst` uses to check each file.
//!
//! For example, the `WhileBang` row in `crates/cst/language-features.tsv`
//! says that F# 8.0 introduced `while!`. The parser reports an error if a
//! file uses `while!` in F# 7.0. The F# 7.0 syntax tree API also omits
//! `WhileBangExpr`. Both decisions come from the same row.
//!
//! Call [`feature_table`] to read the rows. [`generate_features`] produces
//! the Rust module the parser uses. [`live_kind_introduced`] tells the
//! facade generator when to include each kind of syntax node.
//!
//! The `language_features` tests in `borzoi-cst` check the table against
//! the F# compiler source. See “The feature table” in
//! `docs/ast-versioning-plan.md` for the column definitions.

// Include the table at compile time so Cargo rebuilds astgen after each edit.
const TABLE: &str = include_str!("../../../crates/cst/language-features.tsv");

/// Path to the feature table from the repository root.
pub const TABLE_PATH: &str = "crates/cst/language-features.tsv";

/// Path to the generated Rust module from the repository root.
pub const OUTPUT_PATH: &str = "crates/cst/src/syntax/generated/features.rs";

/// Required column names in order. Data rows can omit the final `notes` cell.
pub const HEADER: [&str; 10] = [
    "feature",
    "introduced",
    "retired",
    "fcs_stage",
    "fcs_effect",
    "borzoi",
    "engaged",
    "fcs_sites",
    "display_name",
    "notes",
];

/// Supported versions in ascending order. Each entry gives the text used in
/// the table, the Rust `LanguageVersion` variant and the compiler's numeric value.
pub(crate) const VERSIONS: &[(&str, &str, f64)] = &[
    ("4.6", "V4_6", 4.6),
    ("4.7", "V4_7", 4.7),
    ("5.0", "V5_0", 5.0),
    ("6.0", "V6_0", 6.0),
    ("7.0", "V7_0", 7.0),
    ("8.0", "V8_0", 8.0),
    ("9.0", "V9_0", 9.0),
    ("10.0", "V10_0", 10.0),
    ("11.0", "V11_0", 11.0),
    ("preview", "Preview", 9999.0),
];

/// Converts a version to the number the F# compiler uses for comparisons.
/// For example, `"8.0"` gives `8.0` and `"preview"` gives `9999.0`.
/// You can also supply a number missing from the feature table.
///
/// # Panics
///
/// Panics if `text` is neither `"preview"` nor a number.
pub fn version_decimal(text: &str) -> f64 {
    if text == "preview" {
        return 9999.0;
    }
    text.parse()
        .unwrap_or_else(|_| panic!("{text:?} is not a language version"))
}

/// Stage at which the F# compiler checks a feature (`fcs_stage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// While turning source text into tokens.
    Lex,
    /// While applying the indentation rules.
    LexFilter,
    /// While building the syntax tree.
    Parse,
    /// After parsing and before type checking.
    PostParse,
    /// Only during type checking or a later stage.
    Check,
}

impl Stage {
    const ALL: [(&'static str, Stage, &'static str); 5] = [
        ("lex", Stage::Lex, "Lex"),
        ("lexfilter", Stage::LexFilter, "LexFilter"),
        ("parse", Stage::Parse, "Parse"),
        ("post-parse", Stage::PostParse, "PostParse"),
        ("check", Stage::Check, "Check"),
    ];

    fn parse(text: &str) -> Result<Stage, String> {
        Self::ALL
            .iter()
            .find(|(t, _, _)| *t == text)
            .map(|(_, s, _)| *s)
            .ok_or_else(|| format!("unknown fcs_stage {text:?}"))
    }

    fn variant(self) -> &'static str {
        Self::ALL.iter().find(|(_, s, _)| *s == self).unwrap().2
    }
}

/// How the F# compiler handles a feature when the file targets an older
/// language version (`fcs_effect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Reports a diagnostic and builds the same tree as in a supported version.
    Diagnose,
    /// Changes how it tokenises the file or builds the syntax tree.
    Reshape,
    /// An existing diagnostic appears or changes severity.
    Severity,
}

impl Effect {
    fn parse(text: &str) -> Result<Effect, String> {
        match text {
            "Diagnose" => Ok(Effect::Diagnose),
            "Reshape" => Ok(Effect::Reshape),
            "Severity" => Ok(Effect::Severity),
            _ => Err(format!("unknown fcs_effect {text:?}")),
        }
    }
}

/// One way Borzoi handles a feature. A `borzoi` cell can combine several
/// items with `+`, such as two `Kind` entries for different node types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modelling {
    /// A `SyntaxKind` the feature introduced.
    Kind(String),
    /// The name of the check for a construct with no `SyntaxKind` of its own.
    Positional(String),
    /// Borzoi parses the same source differently depending on the version.
    Shape,
    /// A directive or other trivia.
    Trivia,
    /// Why Borzoi leaves this feature out of the parser.
    Unmodelled(String),
}

/// Whether Borzoi applies this row's version restrictions (`engaged`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engaged {
    /// Borzoi enforces this row's version restrictions.
    Live,
    /// The table records the feature and the reason for deferring its checks.
    Deferred(String),
    /// The `borzoi` column gives a reason in [`Modelling::Unmodelled`].
    NotModelled,
}

/// One language feature from [`TABLE_PATH`].
#[derive(Debug, Clone)]
pub struct FeatureRow {
    /// Name of the compiler's `LanguageFeature` case, such as `WhileBang`.
    pub name: String,
    /// First F# version to support the feature, such as `"8.0"` or `"preview"`.
    pub introduced: String,
    /// `None` if the compiler still declares this case. Otherwise,
    /// `fsharp@<commit>` identifies the revision of `dotnet/fsharp` we used
    /// to fill in the rest of this row.
    pub retired: Option<String>,
    /// Stages at which the compiler checks the feature.
    pub stages: Vec<Stage>,
    /// Effects on parsing in older versions. Empty for a `check` row.
    pub effects: Vec<Effect>,
    /// How Borzoi represents the feature.
    pub borzoi: Vec<Modelling>,
    /// Whether Borzoi applies the version restrictions.
    pub engaged: Engaged,
    /// How often the compiler's parsing code refers to this feature in each
    /// file. Paths are relative to `src/Compiler` and sorted alphabetically.
    pub sites: Vec<(String, usize)>,
    /// The name the compiler uses in diagnostic FS3350.
    pub display_name: String,
    /// Additional information from the table, or an empty string if omitted.
    pub notes: String,
}

impl FeatureRow {
    /// Lists the `SyntaxKind` names this feature introduced.
    pub fn kinds(&self) -> impl Iterator<Item = &str> {
        self.borzoi.iter().filter_map(|m| match m {
            Modelling::Kind(k) => Some(k.as_str()),
            _ => None,
        })
    }

    /// Returns `true` if Borzoi applies this row's version restrictions.
    /// For example, `WhileBang` is retired in the compiler, but Borzoi still
    /// checks for `while!` in files that target F# versions before 8.0.
    pub fn is_live(&self) -> bool {
        self.engaged == Engaged::Live
    }

    /// Returns `true` if the compiler removed this `LanguageFeature` case.
    pub fn is_retired(&self) -> bool {
        self.retired.is_some()
    }

    /// Returns `true` if Borzoi checks the version at each use of the feature.
    /// These checks apply to live rows with a `Kind` or `Positional` entry.
    pub fn is_positionally_gated(&self) -> bool {
        self.is_live()
            && self
                .borzoi
                .iter()
                .any(|m| matches!(m, Modelling::Kind(_) | Modelling::Positional(_)))
    }

    /// Returns the numeric value of [`Self::introduced`] using [`version_decimal`].
    ///
    /// # Panics
    ///
    /// Panics if the version is neither `"preview"` nor a number.
    pub fn introduced_decimal(&self) -> f64 {
        version_decimal(&self.introduced)
    }
}

/// Formats file paths and counts for the `fcs_sites` column in the order
/// supplied. For example, one use in `pars.fsy` gives `pars.fsy=1`. An empty
/// list gives `-`.
pub fn sites_cell(sites: &[(String, usize)]) -> String {
    if sites.is_empty() {
        return "-".to_string();
    }
    sites
        .iter()
        .map(|(path, n)| format!("{path}={n}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Splits only outside parentheses so a reason like `Unmodelled(a + b)`
/// stays intact.
fn split_top_level(text: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => {
                out.push(&text[start..i]);
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

/// Extracts `arg` from an item of the form `Head(arg)`.
fn item_argument<'a>(item: &'a str, head: &str) -> Option<&'a str> {
    item.strip_prefix(head)?
        .strip_prefix('(')?
        .strip_suffix(')')
}

fn parse_modelling(cell: &str) -> Result<Vec<Modelling>, String> {
    let mut out = Vec::new();
    for item in split_top_level(cell, '+') {
        let m = if let Some(kind) = item_argument(item, "Kind") {
            let well_formed = kind.starts_with(|c: char| c.is_ascii_uppercase())
                && kind
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            if !well_formed {
                return Err(format!("Kind({kind}) does not name a SyntaxKind"));
            }
            Modelling::Kind(kind.to_string())
        } else if let Some(detector) = item_argument(item, "Positional") {
            Modelling::Positional(detector.to_string())
        } else if let Some(reason) = item_argument(item, "Unmodelled") {
            Modelling::Unmodelled(reason.to_string())
        } else if item == "Shape" {
            Modelling::Shape
        } else if item == "Trivia" {
            Modelling::Trivia
        } else {
            return Err(format!(
                "unknown item {item:?} in the borzoi column. Expected Kind(K), \
                 Positional(detector), Shape, Trivia or Unmodelled(reason)"
            ));
        };
        if let Modelling::Positional(arg) | Modelling::Unmodelled(arg) = &m
            && arg.trim().is_empty()
        {
            return Err(format!("{item:?} needs a detector or reason"));
        }
        out.push(m);
    }
    let unmodelled = out.iter().any(|m| matches!(m, Modelling::Unmodelled(_)));
    if unmodelled && out.len() > 1 {
        return Err("Unmodelled(…) must stand alone in the borzoi column".to_string());
    }
    Ok(out)
}

fn parse_sites(cell: &str) -> Result<Vec<(String, usize)>, String> {
    if cell == "-" {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in cell.split(',') {
        let (path, count) = item
            .split_once('=')
            .ok_or_else(|| format!("expected path=count in fcs_sites, found {item:?}"))?;
        let count: usize = count
            .parse()
            .map_err(|_| format!("expected an unsigned integer in fcs_sites, found {count:?}"))?;
        if count == 0 || path.is_empty() {
            return Err(format!(
                "fcs_sites entry {item:?} needs a file path and a count of at least 1"
            ));
        }
        out.push((path.to_string(), count));
    }
    if !out.windows(2).all(|w| w[0].0 < w[1].0) {
        return Err(format!(
            "sort paths in fcs_sites and remove any duplicates in {cell:?}"
        ));
    }
    Ok(out)
}

/// Prefix for a `dotnet/fsharp` commit in the `retired` column.
pub const RETIRED_PREFIX: &str = "fsharp@";

/// Parses `-` as `None` and preserves the full `fsharp@<commit>` otherwise.
fn parse_retired(cell: &str) -> Result<Option<String>, String> {
    if cell == "-" {
        return Ok(None);
    }
    let commit = cell.strip_prefix(RETIRED_PREFIX).ok_or_else(|| {
        format!("expected `-` or `{RETIRED_PREFIX}<commit>` in retired, found {cell:?}")
    })?;
    // Several compiler builds can share a version number. A full hash picks
    // out the source revision we need.
    if commit.len() != 40
        || !commit
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        return Err(format!(
            "invalid value {cell:?} in the retired column. Use all 40 lowercase hexadecimal digits \
             of the dotnet/fsharp commit hash"
        ));
    }
    Ok(Some(cell.to_string()))
}

fn parse_row(cells: &[&str]) -> Result<FeatureRow, String> {
    if cells.len() != HEADER.len() && cells.len() != HEADER.len() - 1 {
        return Err(format!(
            "{} columns, expected {} (or {} without notes)",
            cells.len(),
            HEADER.len(),
            HEADER.len() - 1
        ));
    }
    let name = cells[0];
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!(
            "expected a compiler feature name such as WhileBang, found {name:?}"
        ));
    }
    let introduced = cells[1];
    if !VERSIONS.iter().any(|(t, _, _)| *t == introduced) {
        return Err(format!(
            "unknown F# version {introduced:?} in the introduced column"
        ));
    }
    let retired = parse_retired(cells[2])?;
    let stages = split_top_level(cells[3], '+')
        .into_iter()
        .map(Stage::parse)
        .collect::<Result<Vec<_>, _>>()?;
    let check_only = stages == [Stage::Check];
    if !check_only && stages.contains(&Stage::Check) {
        return Err(
            "use `check` alone in fcs_stage when only the type checker or a later stage \
             checks the feature"
                .to_string(),
        );
    }
    let effects = if cells[4] == "-" {
        Vec::new()
    } else {
        split_top_level(cells[4], '+')
            .into_iter()
            .map(Effect::parse)
            .collect::<Result<Vec<_>, _>>()?
    };
    if check_only != effects.is_empty() {
        return Err(
            "set fcs_effect to `-` for `check` rows and list the effects for all other rows"
                .to_string(),
        );
    }
    let borzoi = parse_modelling(cells[5])?;
    let unmodelled = matches!(borzoi[..], [Modelling::Unmodelled(_)]);
    let engaged = match cells[6] {
        "live" => Engaged::Live,
        "-" => Engaged::NotModelled,
        other => match item_argument(other, "deferred") {
            Some(reason) if !reason.trim().is_empty() => Engaged::Deferred(reason.to_string()),
            _ => {
                return Err(format!(
                    "expected live, deferred(reason) or - in engaged, found {other:?}"
                ));
            }
        },
    };
    if unmodelled != (engaged == Engaged::NotModelled) {
        return Err(
            "set engaged to `-` for Unmodelled(…) rows and to live or deferred(reason) \
             for all other rows"
                .to_string(),
        );
    }
    let sites = parse_sites(cells[7])?;
    let display_name = cells[8];
    if display_name.is_empty() {
        return Err("display_name is empty".to_string());
    }
    if display_name.contains("``") {
        return Err(
            "remove consecutive backticks from display_name. They would end \
             the code span in the generated documentation"
                .to_string(),
        );
    }
    Ok(FeatureRow {
        name: name.to_string(),
        introduced: introduced.to_string(),
        retired,
        stages,
        effects,
        borzoi,
        engaged,
        sites,
        display_name: display_name.to_string(),
        notes: cells.get(9).copied().unwrap_or("").to_string(),
    })
}

/// Reads a tab-separated feature table in file order. Blank lines and
/// lines starting with `#` are ignored.
///
/// # Panics
///
/// Panics if the header differs from [`HEADER`], a row is malformed, a
/// feature appears twice or two features introduce the same syntax kind.
pub fn parse_table(text: &str) -> Vec<FeatureRow> {
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.starts_with('#') && !l.trim().is_empty());
    let (_, header) = lines.next().expect("missing feature table header");
    assert_eq!(
        header.split('\t').collect::<Vec<_>>(),
        HEADER,
        "{TABLE_PATH}: the column names and their order must match `HEADER`",
    );
    let mut rows: Vec<FeatureRow> = Vec::new();
    for (i, line) in lines {
        let cells: Vec<&str> = line.split('\t').collect();
        let row =
            parse_row(&cells).unwrap_or_else(|e| panic!("{TABLE_PATH}:{}: {e}\n  {line}", i + 1));
        assert!(
            rows.iter().all(|r| r.name != row.name),
            "{TABLE_PATH}:{}: feature {} has two rows",
            i + 1,
            row.name,
        );
        for kind in row.kinds() {
            if let Some(other) = rows.iter().find(|r| r.kinds().any(|k| k == kind)) {
                panic!(
                    "{TABLE_PATH}:{}: both {} and {} list the syntax kind {kind}",
                    i + 1,
                    other.name,
                    row.name,
                );
            }
        }
        rows.push(row);
    }
    rows
}

/// Returns the rows of the checked-in feature table in file order.
///
/// # Panics
///
/// Panics if [`parse_table`] rejects the table.
pub fn feature_table() -> Vec<FeatureRow> {
    parse_table(TABLE)
}

/// Returns the first F# version in which Borzoi allows `kind`. For example,
/// `WHILE_BANG_EXPR` gives `Some(8.0)`. If no live row lists the kind,
/// returns `None` and the facade generator allows it in every version.
pub fn live_kind_introduced(rows: &[FeatureRow], kind: &str) -> Option<f64> {
    rows.iter()
        .filter(|r| r.is_live())
        .find(|r| r.kinds().any(|k| k == kind))
        .map(FeatureRow::introduced_decimal)
}

/// Returns the Rust source for [`OUTPUT_PATH`]. Pass the rows from
/// [`feature_table`] to generate the parser's `LanguageFeature` enum
/// and lookup functions.
///
/// # Panics
///
/// Panics if [`crate::reformat`] cannot format the generated code.
pub fn generate_features(rows: &[FeatureRow]) -> String {
    let mut out = String::from(
        "// Generated by `tools/astgen`. Do not edit by hand.\n\
         // Regenerate with `cargo run -p borzoi-astgen --example generate`.\n\
         // Edit the feature table in `crates/cst/language-features.tsv`.\n\n\
         //! Find out which F# version introduced a feature and how the F#\n\
         //! Compiler Service (FCS) handles it in earlier versions.\n\
         //!\n\
         //! For example, [`kind_feature`] maps `WHILE_BANG_EXPR` to `WhileBang`.\n\
         //! [`LanguageFeature::introduced`] then tells you that `while!` requires\n\
         //! F# 8.0 or later.\n\n\
         use crate::language_version::LanguageVersion;\n\
         use crate::syntax::SyntaxKind;\n\n",
    );

    out.push_str(
        "/// A stage at which FCS checks whether a feature is available.\n\
         #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\n\
         pub enum FcsStage {\n\
         /// The lexer (`lex.fsl`, and `WarnScopes.fs` for `#nowarn`).\n\
         Lex,\n\
         /// The offside rule (`LexFilter.fs`).\n\
         LexFilter,\n\
         /// The parser (`pars.fsy`, `ParseHelpers.fs`).\n\
         Parse,\n\
         /// Between parsing and type checking (`SyntaxTreeOps.fs` called\n\
         /// from `ParseAndCheckInputs.fs`).\n\
         PostParse,\n\
         /// Only the type checker or a later phase.\n\
         Check,\n\
         }\n\n\
         /// How FCS parses a file that uses a feature newer than its target\n\
         /// language version.\n\
         #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\n\
         pub enum FcsEffect {\n\
         /// FCS reports a diagnostic and builds the same tree it would build\n\
         /// in a version that supports the feature.\n\
         Diagnose,\n\
         /// FCS recovers from an error or changes the token stream. The\n\
         /// resulting syntax tree can differ between versions.\n\
         Reshape,\n\
         /// FCS emits an existing diagnostic or changes its severity.\n\
         Severity,\n\
         }\n\n",
    );

    out.push_str(
        "/// An F# language feature. Each variant lists the first version to\n\
         /// support the feature and the name FCS uses in diagnostic FS3350.\n\
         #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\n\
         pub enum LanguageFeature {\n",
    );
    for row in rows {
        let retired = row.retired.as_ref().map_or(String::new(), |r| {
            format!("///\n/// FCS retired this flag. The feature details come from `{r}`.\n")
        });
        out.push_str(&format!(
            // A double-backtick code span: the names hold single backticks, `<`,
            // `[` and URLs, none of which markdown may interpret.
            "/// Requires F# {}. FCS uses the name `` {} ``.\n{retired}{},\n",
            row.introduced, row.display_name, row.name
        ));
    }
    out.push_str("}\n\n");

    let list = |names: Vec<&str>| {
        names
            .iter()
            .map(|n| format!("LanguageFeature::{n}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let positional: Vec<&str> = rows
        .iter()
        .filter(|r| r.is_positionally_gated())
        .map(|r| r.name.as_str())
        .collect();

    out.push_str("impl LanguageFeature {\n");
    out.push_str(&format!(
        "/// Every feature, in table order.\n\
         pub const ALL: [LanguageFeature; {}] = [{}];\n\n",
        rows.len(),
        list(rows.iter().map(|r| r.name.as_str()).collect()),
    ));
    out.push_str(&format!(
        "/// Features for which the parser checks the target version at each\n\
         /// use. If the target version supports all of them, the parser can\n\
         /// skip these checks.\n\
         pub const POSITIONAL_GATES: [LanguageFeature; {}] = [{}];\n\n",
        positional.len(),
        list(positional.clone()),
    ));
    let retired: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            let at = r.retired.as_ref()?;
            Some(format!("(LanguageFeature::{}, {at:?})", r.name))
        })
        .collect();
    out.push_str(&format!(
        "/// Feature flags FCS has retired. Each entry identifies the compiler\n\
         /// revision we used to record the feature. Borzoi keeps the version\n\
         /// checks for files that target older versions of F#.\n\
         pub const RETIRED: [(LanguageFeature, &str); {}] = [{}];\n\n",
        retired.len(),
        retired.join(", "),
    ));
    out.push_str(
        "/// For a retired flag, returns the `fsharp@<commit>` we used to record\n\
         /// the feature while FCS still declared it. Returns `None` if the\n\
         /// compiler version we use still declares the flag.\n\
         pub fn retired_in(self) -> Option<&'static str> {\n\
         Self::RETIRED.iter().find(|(f, _)| *f == self).map(|(_, at)| *at)\n\
         }\n\n",
    );

    out.push_str(
        "/// Returns the first F# version to support this feature.\n\
         pub fn introduced(self) -> LanguageVersion {\nmatch self {\n",
    );
    for (text, variant, _) in VERSIONS {
        let names: Vec<&str> = rows
            .iter()
            .filter(|r| r.introduced == *text)
            .map(|r| r.name.as_str())
            .collect();
        if names.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "{} => LanguageVersion::{variant},\n",
            names
                .iter()
                .map(|n| format!("LanguageFeature::{n}"))
                .collect::<Vec<_>>()
                .join(" | ")
        ));
    }
    out.push_str("}\n}\n\n");

    out.push_str(
        "/// Returns the name FCS uses for this feature in diagnostic FS3350.\n\
         pub fn display_name(self) -> &'static str {\nmatch self {\n",
    );
    for row in rows {
        out.push_str(&format!(
            "LanguageFeature::{} => {:?},\n",
            row.name, row.display_name
        ));
    }
    out.push_str("}\n}\n\n");

    out.push_str(
        "/// Lists the stages at which FCS checks this feature.\n\
         pub fn fcs_stages(self) -> &'static [FcsStage] {\nmatch self {\n",
    );
    for row in rows {
        let stages: Vec<String> = row
            .stages
            .iter()
            .map(|s| format!("FcsStage::{}", s.variant()))
            .collect();
        out.push_str(&format!(
            "LanguageFeature::{} => &[{}],\n",
            row.name,
            stages.join(", ")
        ));
    }
    out.push_str("}\n}\n\n");

    out.push_str(
        "/// Lists the effects on parsing when the file targets an older F#\n\
         /// version. Returns an empty slice if FCS first checks the feature\n\
         /// during type checking or later.\n\
         pub fn fcs_effects(self) -> &'static [FcsEffect] {\nmatch self {\n",
    );
    for row in rows {
        let effects: Vec<String> = row
            .effects
            .iter()
            .map(|e| format!("FcsEffect::{e:?}"))
            .collect();
        out.push_str(&format!(
            "LanguageFeature::{} => &[{}],\n",
            row.name,
            effects.join(", ")
        ));
    }
    out.push_str("}\n}\n}\n\n");

    out.push_str(
        "/// Returns the feature that sets the minimum F# version for `kind`.\n\
         /// For earlier versions the parser reports an error at the node and\n\
         /// the version-specific syntax tree API omits that kind.\n\
         ///\n\
         /// Returns `None` if Borzoi allows this kind in all versions. A use\n\
         /// of the node can still require a version check in context.\n\
         pub fn kind_feature(kind: SyntaxKind) -> Option<LanguageFeature> {\nmatch kind {\n",
    );
    for row in rows.iter().filter(|r| r.is_live()) {
        for kind in row.kinds() {
            out.push_str(&format!(
                "SyntaxKind::{kind} => Some(LanguageFeature::{}),\n",
                row.name
            ));
        }
    }
    out.push_str("_ => None,\n}\n}\n\n");

    let deferred: Vec<String> = rows
        .iter()
        .filter(|r| matches!(r.engaged, Engaged::Deferred(_)))
        .flat_map(|r| {
            r.kinds()
                .map(|k| format!("(SyntaxKind::{k}, LanguageFeature::{})", r.name))
                .collect::<Vec<_>>()
        })
        .collect();
    out.push_str(&format!(
        "/// Node kinds for which Borzoi has deferred version checks, paired\n\
         /// with the feature that introduced each kind. [`kind_feature`] returns\n\
         /// `None` for these kinds.\n\
         pub const DEFERRED_KIND_FEATURES: [(SyntaxKind, LanguageFeature); {}] = [{}];\n",
        deferred.len(),
        deferred.join(", "),
    ));
    crate::reformat(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &str) -> String {
        format!("# comment\n{}\n{rows}", HEADER.join("\t"))
    }

    #[test]
    fn the_checked_in_table_parses() {
        let rows = feature_table();
        assert!(rows.iter().any(|r| r.name == "WhileBang"));
    }

    #[test]
    fn a_row_may_omit_notes() {
        let rows = parse_table(&table(
            "WhileBang\t8.0\t-\tparse\tDiagnose\tKind(WHILE_BANG_EXPR)\tlive\tpars.fsy=1\t'while!' expression",
        ));
        assert_eq!(rows[0].notes, "");
        assert_eq!(rows[0].sites, [("pars.fsy".to_string(), 1)]);
    }

    #[test]
    fn a_plus_sign_inside_a_reason_does_not_split_the_cell() {
        let rows = parse_table(&table(
            "X\t8.0\t-\tparse\tDiagnose\tUnmodelled(a + b (c))\t-\t-\tx\t",
        ));
        assert_eq!(
            rows[0].borzoi,
            [Modelling::Unmodelled("a + b (c)".to_string())]
        );
    }

    #[test]
    #[should_panic(expected = "set engaged to `-` for Unmodelled(…) rows")]
    fn modelled_features_must_be_live_or_deferred() {
        parse_table(&table(
            "X\t8.0\t-\tparse\tDiagnose\tKind(WHILE_BANG_EXPR)\t-\t-\tx\t",
        ));
    }

    #[test]
    #[should_panic(expected = "must stand alone")]
    fn unmodelled_cannot_be_combined_with_other_entries() {
        parse_table(&table(
            "X\t8.0\t-\tparse\tDiagnose\tShape+Unmodelled(r)\t-\t-\tx\t",
        ));
    }

    #[test]
    #[should_panic(expected = "set fcs_effect to `-` for `check` rows")]
    fn check_only_features_cannot_list_parser_effects() {
        parse_table(&table(
            "X\t8.0\t-\tcheck\tDiagnose\tUnmodelled(r)\t-\t-\tx\t",
        ));
    }

    #[test]
    #[should_panic(expected = "both X and Y list the syntax kind K")]
    fn two_features_cannot_introduce_the_same_kind() {
        parse_table(&table(
            "X\t8.0\t-\tparse\tDiagnose\tKind(K)\tlive\t-\tx\t\n\
             Y\t9.0\t-\tparse\tDiagnose\tKind(K)\tlive\t-\ty\t",
        ));
    }

    #[test]
    fn only_live_kinds_have_a_minimum_version() {
        let rows = parse_table(&table(
            "X\t8.0\t-\tparse\tDiagnose\tKind(A)\tlive\t-\tx\t\n\
             Y\t5.0\t-\tcheck\t-\tKind(B)\tdeferred(later)\t-\ty\t",
        ));
        assert_eq!(live_kind_introduced(&rows, "A"), Some(8.0));
        assert_eq!(live_kind_introduced(&rows, "B"), None);
    }

    const COMMIT: &str = "c3c01c991d17643700d343cee5c5a1e20c06ce03";

    #[test]
    fn retiring_a_feature_keeps_its_version_check() {
        let rows = parse_table(&table(&format!(
            "X\t8.0\tfsharp@{COMMIT}\tparse\tDiagnose\tKind(A)\tlive\tpars.fsy=1\tx\t"
        )));
        assert_eq!(rows[0].retired, Some(format!("fsharp@{COMMIT}")));
        assert!(rows[0].is_retired() && rows[0].is_live());
        assert_eq!(live_kind_introduced(&rows, "A"), Some(8.0));
        let generated = generate_features(&rows);
        // Compared without whitespace, so rustfmt's line breaks do not matter.
        let squeeze = |s: &str| s.split_whitespace().collect::<String>();
        let squeezed = squeeze(&generated);
        for needle in [
            "RETIRED: [(LanguageFeature, &str); 1] = [(LanguageFeature::X, \"fsharp@".to_string(),
            format!("FCS retired this flag. The feature details come from `fsharp@{COMMIT}`."),
            "SyntaxKind::A => Some(LanguageFeature::X)".to_string(),
        ] {
            assert!(
                squeezed.contains(&squeeze(&needle)),
                "no {needle:?} in\n{generated}"
            );
        }
    }

    #[test]
    fn retired_features_require_a_full_lowercase_commit_hash() {
        for bad in [
            "43.12.204@c3c01c99".to_string(),
            "fsharp@c3c01c99".to_string(),
            format!("fsharp@{}", COMMIT.to_uppercase()),
            COMMIT.to_string(),
            String::new(),
        ] {
            let e = parse_retired(&bad).unwrap_err();
            assert!(e.contains("retired"), "{bad:?}: {e}");
        }
        assert_eq!(parse_retired("-"), Ok(None));
    }
}
