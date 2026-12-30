//! Convert syntax tokens to the byte ranges used by name resolution and
//! inference.

use borzoi_cst::syntax::{
    NodeOrToken, SyntaxKind, SyntaxNode, SyntaxToken, TextRange, fcs_ident_range,
};

/// Use [`Self::fcs_range`] to look up a token in semantic results.
pub trait FcsRange {
    /// Return the source range F# Compiler Service uses for this name. Usually
    /// it's the token's range. The `*` in `(*)` includes both parentheses.
    fn fcs_range(&self) -> TextRange;
}

impl FcsRange for SyntaxToken {
    fn fcs_range(&self) -> TextRange {
        fcs_ident_range(self)
    }
}

/// The identifier token whose [`fcs_range`](FcsRange::fcs_range) is exactly
/// `range` under `root`: the way back from a recorded range to its token. A
/// glued `(*)`'s range spans its parentheses, so its `*` is among the
/// covering node's tokens, not at the range's start.
pub(crate) fn ident_at(root: &SyntaxNode, range: TextRange) -> Option<SyntaxToken> {
    if !root.text_range().contains_range(range) {
        return None;
    }
    let is_it = |t: &SyntaxToken| t.kind() == SyntaxKind::IDENT_TOK && t.fcs_range() == range;
    match root.covering_element(range) {
        NodeOrToken::Token(t) => is_it(&t).then_some(t),
        NodeOrToken::Node(n) => n
            .children_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .find(is_it),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Clippy reads only the nearest `clippy.toml`, so the crate's replaces
    /// the workspace's: it must carry every one of the workspace's settings,
    /// or this crate silently loses a ban every other crate keeps.
    #[test]
    fn clippy_config_repeats_the_workspace_bans() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace = std::fs::read_to_string(manifest.join("../../clippy.toml")).unwrap();
        let crate_config = std::fs::read_to_string(manifest.join("clippy.toml")).unwrap();
        let crate_lines: Vec<&str> = crate_config.lines().collect();
        let settings: Vec<&str> = workspace
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
            .collect();
        assert!(
            settings
                .iter()
                .any(|line| line.contains("std::process::Command::spawn")),
            "the workspace's clippy.toml no longer holds the spawn ban: {workspace}"
        );
        for line in settings {
            assert!(
                crate_lines.contains(&line),
                "crates/sema/clippy.toml is missing the workspace's {line:?}"
            );
        }
    }
}
