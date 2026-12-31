use std::collections::HashSet;
fn main() {
    let src = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let p = borzoi_cst::parser::parse_with_symbols(&src, &HashSet::new());
    println!("{:#?}", p.root);
}
