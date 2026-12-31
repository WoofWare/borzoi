import sys,re
r=sys.argv[1]+"/crates/sema/src/infer/"
def sub(f,a,b,n=1):
    s=open(r+f).read(); assert s.count(a)==n,(f,a,s.count(a)); open(r+f,"w").write(s.replace(a,b))
open(r+"inside.rs","a").write('''
pub(crate) fn dr(name: &str) -> bool {
    static S: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    S.get_or_init(|| std::env::var("DR").unwrap_or_default().split(',').map(str::to_owned).collect())
        .iter().any(|s| s == name)
}
''')
sub("inside.rs","        matches!(e, Expr::LetOrUse(e) if !e.is_bang()","        !dr(\"noletpat\") && matches!(e, Expr::LetOrUse(e) if !e.is_bang()")
sub("inside.rs","            if Self::may_drop_chain(e, inside) {","            if !dr(\"nochain\") && Self::may_drop_chain(e, inside) {\n                self.abandoned = true;")
sub("inside.rs","            if matches!(e, Expr::Match(m) if","            if !dr(\"nomatch\") && matches!(e, Expr::Match(m) if")
sub("inside.rs","""        if !std::mem::take(&mut self.continues_chain) {
            self.chain_start = start;
        }""","""        let outer_abandoned = self.abandoned;
        let continues = std::mem::take(&mut self.continues_chain);
        if !continues {
            self.chain_start = start;
            self.abandoned = false;
        }""")
sub("inside.rs","""        self.chain_start = outer_chain;
        result""","""        if !continues {
            if self.abandoned && dr("fix1") {
                self.out.drop_types_since(self.chain_start);
            }
            self.abandoned = outer_abandoned;
        }
        self.chain_start = outer_chain;
        result""")
sub("inside.rs","if !fun.args().all(|arg| is_checked_past(&arg)) {","if !dr(\"nolampat\") && !fun.args().all(|arg| is_checked_past(&arg)) {")
sub("bindings.rs","            let is_kept =\n","            let is_kept = dr(\"nofunc\") ||\n")
sub("mod.rs","    continues_chain: bool,\n}","    continues_chain: bool,\n    abandoned: bool,\n}")
sub("mod.rs","            continues_chain: false,\n","            continues_chain: false,\n            abandoned: false,\n")
sub("mod.rs","            if cautious.differs || ran_out || runs == InferenceRuns::Both {","            if (cautious.differs || ran_out || runs == InferenceRuns::Both) && !dr(\"alone\") {")
sub("syntax.rs","        p => is_checked_past(p),\n","        Pat::As(a) if dr(\"fix2\") => {\n            a.lhs().is_some_and(|p| is_checked_past_in_match(&p)) && a.rhs().is_some_and(|p| is_bare(&p))\n        }\n        p => is_checked_past(p),\n")
