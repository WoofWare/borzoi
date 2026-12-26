import sys
p=sys.argv[1]+'/crates/lsp/src/handlers/references.rs'; s=open(p).read()
def rep(o,n,c=1):
    global s
    assert s.count(o)==c,(o,s.count(o))
    s=s.replace(o,n)
# 1. old per-App filter: keep asked at every application, walking to the head.
a=s.index("fn ambiguous_argument_label_ranges(")
b=s.index("/// What the label filter costs one request")
s=s[:a]+'''fn ambiguous_argument_label_ranges(
    root: &SyntaxNode,
    steps: &mut usize,
    mut keep: impl FnMut(Option<&Expr>) -> bool,
) -> HashSet<TextRange> {
    let mut ranges = HashSet::new();
    for expression in root.descendants_of::<Expr>() {
        let argument = match expression {
            Expr::App(application) => {
                if application.is_infix() {
                    continue;
                }
                if is_query_join_on_wrapper(&application) {
                    continue;
                }
                // 56ec5c5's `proved_function_head`: walk from this level to the head.
                *steps += 1;
                let mut head = application.func();
                let mut infix = false;
                while let Some(Expr::App(inner)) = &head {
                    *steps += 1;
                    if inner.is_infix() {
                        infix = true;
                        break;
                    }
                    head = inner.func();
                }
                if keep(if infix { None } else { head.as_ref() }) {
                    continue;
                }
                if matches!(application.func(), Some(Expr::App(inner)) if inner.is_infix()) {
                    continue;
                }
                application.arg()
            }
            Expr::New(construction) => construction.arg(),
            Expr::ObjExpr(object_expression) => object_expression.arg(),
            _ => continue,
        };
        if let Some(argument) = argument {
            collect_ambiguous_argument_labels(&argument, &mut ranges);
        }
    }
    ranges
}

'''+s[b:]
# 2. no memo of a file's ranges (56ec5c5 computed the cursor's file twice).
rep("""        if !self.ranges.contains_key(&idx) {""","""        {""")
# 3. every item through item_def, no memo.
rep("""            Some(res @ Resolution::Item(id)) => match file.resolved_def(res) {
                Some(def) => is_function_or_value(def.kind),
                None => self.cross_file_item(id, res),
            },""","""            Some(res @ Resolution::Item(_)) => {
                self.cost.item_lookups += 1;
                match self.fold.resolved.item_def(res) {
                    Some((file, def)) => {
                        self.cost.files_examined += file + 1;
                        is_function_or_value(def.kind)
                    }
                    None => false,
                }
            }""")
open(p,'w').write(s)
