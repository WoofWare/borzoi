import sys
p=sys.argv[1]+'/crates/lsp/src/handlers/references.rs'; s=open(p).read()
o="""    #[test]
    fn telemetry_identifies_a_fully_cached_project_lookup() {"""
assert s.count(o)==1
s=s.replace(o,'''    #[test]
    fn zz_print_costs() {
        for n in [8, 64] {
            for labelled in [true, false] {
                let params: String = (0..n).map(|i| format!(" (a{i}: bool)")).collect();
                let argument = if labelled { " (x = x)" } else { " true" };
                let text = format!("module A\\nlet f{params} = true\\nlet x = true\\nlet r = f{}\\n", argument.repeat(n));
                let cost = label_cost(&[("A.fs".to_string(), text)], Position { line: 2, character: 4 });
                eprintln!("COST curried n={n} labelled={labelled} {cost:?}");
            }
        }
        for n in [4_usize, 32] {
            for labelled in [true, false] {
                let argument = if labelled { "(x = true)" } else { "true" };
                let files: Vec<(String, String)> = (0..n).map(|k| {
                    let text = if k == 0 { "module F0\\nlet g (x: bool) = x\\n".to_string() } else {
                        format!("module F{k}\\nopen F{}\\nlet x = true\\nlet r = g {argument}\\nlet g (x: bool) = x\\n", k - 1) };
                    (format!("F{k}.fs"), text)
                }).collect();
                let cost = label_cost(&files, Position { line: 1, character: 4 });
                eprintln!("COST files n={n} labelled={labelled} {cost:?}");
            }
        }
    }

'''+o)
open(p,'w').write(s)
