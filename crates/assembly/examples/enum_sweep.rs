//! Find out which types and members Borzoi can read from a directory of DLLs.
//!
//! For example, to check the .NET 10 reference assemblies in the development
//! shell, run the following command from the workspace root.
//!
//! ```sh
//! cargo run -p borzoi-assembly --example enum_sweep -- \
//!     "$DOTNET_ROOT"/packs/Microsoft.NETCore.App.Ref/*/ref/net10.0
//! ```
//!
//! You can pass several directories. The example looks for `.dll` files
//! directly in each directory and skips subdirectories.
//!
//! `PARSE-ERR` means the reader couldn't open the assembly. `ENUM-ERR` means
//! it opened the assembly but couldn't list its types. An `OK` line counts
//! the types it could read, including nested types. Check the counts in
//! parentheses for skipped members and types. The report at the end groups
//! these omissions by reason across all the directories.

use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity};
use std::collections::BTreeMap;

/// Collect the reasons the reader skipped members, including those of nested types.
fn collect_skipped_member_reasons(entities: &[Entity], out: &mut Vec<String>) {
    for e in entities {
        for s in &e.skipped_members {
            out.push(s.reason.clone());
        }
        collect_skipped_member_reasons(&e.nested_types, out);
    }
}

/// Count kept types, recursing into nested types.
fn count_types(entities: &[Entity]) -> usize {
    entities
        .iter()
        .map(|e| 1 + count_types(&e.nested_types))
        .sum()
}

/// Count the members the reader skipped on the types it could read.
fn count_skipped_members(entities: &[Entity]) -> usize {
    entities
        .iter()
        .map(|e| e.skipped_members.len() + count_skipped_members(&e.nested_types))
        .sum()
}

fn main() {
    let dirs: Vec<String> = std::env::args().skip(1).collect();
    let mut ok = 0usize;
    let mut parse_err = 0usize;
    let mut enum_err = 0usize;
    let mut total_types = 0usize;
    let mut total_member_drops = 0usize;
    let mut total_type_drops = 0usize;
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();

    for dir in &dirs {
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read_dir {dir}: {e}"))
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "dll").unwrap_or(false))
            .collect();
        paths.sort();
        for p in paths {
            let bytes = std::fs::read(&p).unwrap();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            match Ecma335Assembly::parse(&bytes) {
                Err(e) => {
                    parse_err += 1;
                    println!("PARSE-ERR  {name}: {e}");
                }
                Ok(view) => match view.enumerate_type_defs_with_skips() {
                    // A cycle in the nesting of types can stop enumeration
                    // for the whole assembly. Individual skips arrive with Ok.
                    Err(e) => {
                        enum_err += 1;
                        println!("ENUM-ERR   {name}: {e}");
                    }
                    Ok((entities, skips)) => {
                        ok += 1;
                        let n = count_types(&entities);
                        let md = count_skipped_members(&entities);
                        let td = skips.dropped_types.len();
                        total_types += n;
                        total_member_drops += md;
                        total_type_drops += td;
                        let mut rs = Vec::new();
                        collect_skipped_member_reasons(&entities, &mut rs);
                        for r in rs {
                            *reasons.entry(r).or_default() += 1;
                        }
                        for t in &skips.dropped_types {
                            *reasons.entry(format!("[type] {}", t.reason)).or_default() += 1;
                        }
                        println!("OK         {name}: {n} types (dropped {md} members, {td} types)");
                    }
                },
            }
        }
    }
    println!("\n=== drop reasons ===");
    let mut by_count: Vec<_> = reasons.iter().collect();
    by_count.sort_by(|a, b| b.1.cmp(a.1));
    for (reason, count) in by_count {
        println!("{count:6}  {reason}");
    }
    println!("\n=== summary ===");
    println!(
        "ok={ok} parse_err={parse_err} enum_err={enum_err} \
         total_types={total_types} member_drops={total_member_drops} \
         type_drops={total_type_drops}"
    );
}
