use std::collections::HashSet;
fn main() {
    let symbols: HashSet<String> = ["COMPILED", "EDITING"].iter().map(|s| s.to_string()).collect();
    for path in std::env::args().skip(1) {
        let src = std::fs::read_to_string(&path).unwrap();
        let p = borzoi_cst::parser::parse_with_symbols(&src, &symbols);
        println!("{} errors {:?}", p.errors.len(), p.errors.first());
    }
}
