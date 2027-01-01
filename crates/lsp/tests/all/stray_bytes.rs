//! An F# source that isn't UTF-8, but whose odd bytes are all in comments, has the names where
//! the compiler has them, whatever code page the build passes (#2468). Any other such file is
//! unreadable.
//!
//! The judges are each SDK's own compiler, to which a file defines each name twice, and the
//! error says where; and F#'s lexer, the newest and each of those compilers', by where its
//! tokens are. One of them has to be older than SDK 10.0.200's, as those take some comments for
//! code.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use borzoi::disk_text::with_stray_bytes;
use borzoi::handlers::definition::DefinitionOutcome;
use borzoi::handlers::{definition, diagnostic};
use borzoi::position::offset_to_position;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::hostile::{coverage, source};
use borzoi_spawn::BoundedCommand;
use lsp_types::{
    GotoDefinitionParams, GotoDefinitionResponse, Location, Position, Range,
    TextDocumentIdentifier, TextDocumentPositionParams, Uri,
};
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;
use proptest::test_runner::TestRunner;
use tempfile::TempDir;

use crate::common::host_fs::{self, HostPath as _};

/// Where odd bytes may be: each `~` stands for them, and each `^` for the row's number. The
/// name `n^` comes after them, on the same line if it can.
const CONTAINERS: [&str; 12] = [
    "let (* ~ *) n^ = 1",
    "let (*~*) n^ = 1",
    "let (* (* ~ *) \"~\" '~' \"\"\"~\"\"\" @\"~\\\" *) n^ = 1",
    // Beside a string, and what looks like a comment in one.
    "let (\"\\\"(*\", (* ~ *) n^) = \"\", 1 // \"~",
    "let (@\"\\\", (* \"~\" *) n^) = \"\", 1",
    "let (* ~\n~ *) n^ = 1",
    "let a^ = 0 // ~\nlet n^ = 1",
    "/// ~\nlet n^ = 1",
    "//~\nlet n^ = 1",
    // A `!` that no name swallows.
    "let (* ~ *) n^ = 1 + !(ref 1) // ~",
    "let (* ~ *) n^ = 1 + (let (!=) a b = a + b in 1!=2) // ~",
    "let (* ~ *) n^ = 1, async { let! a = async { return 1 } in return! async { return a } } // ~",
];

/// Each byte that isn't ASCII, alone, and each two and three of those that UTF-8's rules tell
/// apart: a byte that starts a character of each length, or continues one, or can't be in one.
fn odd_bytes() -> Vec<Vec<u8>> {
    const CLASSES: [u8; 17] = [
        0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC2, 0xDF, 0xE0, 0xE1, 0xED, 0xEE, 0xF0, 0xF1,
        0xF4, 0xF5,
    ];
    let one = (0x80..=0xFF).map(|byte| vec![byte]);
    let two = CLASSES
        .iter()
        .flat_map(|a| CLASSES.iter().map(|b| vec![*a, *b]));
    let three = CLASSES.iter().map(|a| vec![*a, *a, b' ', *a]);
    one.chain(two).chain(three).collect()
}

/// `container` with the number `n` and the bytes `odd` in it.
fn fill(container: &str, n: usize, odd: &[u8]) -> Vec<u8> {
    with_odd(&container.replace('^', &n.to_string()), odd)
}

/// `text` with the bytes `odd` for each `~`.
fn with_odd(text: &str, odd: &[u8]) -> Vec<u8> {
    let parts: Vec<&[u8]> = text.split('~').map(str::as_bytes).collect();
    parts.join(odd)
}

/// The `dotnet` directory, and the directory of each SDK's compiler in it.
fn compilers() -> (PathBuf, Vec<PathBuf>) {
    let dotnet = PathBuf::from(std::env::var_os("DOTNET_ROOT").expect("run in `nix develop`"));
    let sdks = host_fs::read_dir(dotnet.join("sdk")).unwrap();
    let sdks = sdks.map(|sdk| sdk.unwrap().path().join("FSharp"));
    let mut sdks: Vec<PathBuf> = sdks
        .filter(|fsharp| fsharp.join("fsc.dll").host_exists())
        .collect();
    sdks.sort();
    (dotnet, sdks)
}

/// The compiler in `fsharp`, on `files` in `root`, with `options`: the range of each name that
/// a file defines twice, and what it first says of each file that it can't parse. It checks no
/// file unless it can parse each.
fn compile(
    fsharp: &Path,
    root: &Path,
    options: &[String],
    files: &[String],
) -> (BTreeMap<(String, String), Range>, BTreeMap<String, String>) {
    let (dotnet, _) = compilers();
    let packs = host_fs::read_dir(dotnet.join("packs/Microsoft.NETCore.App.Ref")).unwrap();
    let packs = packs.map(|pack| pack.unwrap().path());
    let pack = packs
        .filter(|pack| pack.join("ref/net10.0").host_exists())
        .max()
        .expect("a reference pack for net10.0");
    let mut fsc = Command::new("dotnet");
    fsc.arg(fsharp.join("fsc.dll"));
    fsc.args(["--nologo", "--noframework", "--targetprofile:netcore"]);
    fsc.args(["--vserrors", "--maxerrors:1000000", "--target:library"]);
    // So that an older one checks a file after one with an error.
    fsc.arg("--parallelcompilation+");
    fsc.arg(format!("-o:{}", root.join("out.dll").display()));
    fsc.arg(format!("-r:{}", fsharp.join("FSharp.Core.dll").display()));
    for dll in host_fs::read_dir(pack.join("ref/net10.0")).unwrap() {
        let dll = dll.unwrap().path();
        if dll.extension().is_some_and(|extension| extension == "dll") {
            fsc.arg(format!("-r:{}", dll.display()));
        }
    }
    fsc.args(options);
    fsc.args(files.iter().map(|name| root.join(name)));
    let out = BoundedCommand::new(fsc)
        .timeout(Duration::from_secs(600))
        .run()
        .expect("the SDK's compiler");
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    let (mut names, mut unread) = (BTreeMap::new(), BTreeMap::new());
    for line in said.lines().filter(|line| line.contains(" error FS")) {
        let (before, what) = line.split_once("): ").unwrap_or_else(|| panic!("{line}"));
        let (path, range) = before.rsplit_once('(').unwrap();
        let file = path.rsplit(['/', '\\']).next().unwrap().to_string();
        if !what.contains("FS0037") {
            unread.entry(file).or_insert_with(|| line.to_string());
            continue;
        }
        let name = what.split('\'').nth(1).unwrap().to_string();
        let range: Vec<u32> = range.split(',').map(|n| n.parse().unwrap()).collect();
        let at = |line: u32, column: u32| Position::new(line - 1, column - 1);
        let range = Range::new(at(range[0], range[1]), at(range[2], range[3]));
        names.insert((file, name), range);
    }
    (names, unread)
}

/// One container's file: its rows' text, without the lines that define each name a first time.
struct File {
    name: String,
    rows: usize,
    bytes: Vec<u8>,
}

fn files() -> Vec<File> {
    // What's several bytes of one character, or can't be told from it, is no stray byte.
    let odd = odd_bytes().into_iter();
    let alone = |odd: &Vec<u8>| String::from_utf8_lossy(odd).chars().count() == odd.len();
    let odd: Vec<Vec<u8>> = odd.filter(alone).collect();
    assert!(odd.len() > 128 + 100, "{}", odd.len());
    let files = CONTAINERS.iter().enumerate().map(|(i, container)| {
        let rows = odd.iter().enumerate();
        let rows: Vec<Vec<u8>> = rows.map(|(n, odd)| fill(container, n, odd)).collect();
        File {
            name: format!("Lib{i}.fs"),
            rows: rows.len(),
            bytes: rows.join(&b"\n"[..]),
        }
    });
    files.collect()
}

/// A file of the module `module`, with `rows` lines before those in `bytes`.
fn file_of(module: &str, before: &str, bytes: &[u8]) -> Vec<u8> {
    [
        format!("module {module}\n{before}").as_bytes(),
        bytes,
        b"\n",
    ]
    .concat()
}

/// In each container, after each odd byte and run of them: the name is in our text where it is
/// to each SDK's compiler, with no code page and with each that reads the file as F#. So are the names
/// in a file with UTF-8's mark, with the others too, which make no F# of a file without it.
#[test]
fn names_are_where_the_compiler_has_them_under_every_code_page() {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let mut files = files();
    let marked = File {
        name: "Marked.fs".to_string(),
        rows: files[0].rows,
        bytes: files[0].bytes.clone(),
    };
    files.push(marked);
    let mut ours = BTreeMap::new();
    for file in &files {
        let module = file.name.strip_suffix(".fs").unwrap();
        let before: String = (0..file.rows).map(|n| format!("let n{n} = 0\n")).collect();
        let mut bytes = file_of(module, &before, &file.bytes);
        if module == "Marked" {
            bytes.splice(..0, *b"\xEF\xBB\xBF");
        }
        std::fs::write(root.join(&file.name), &bytes).unwrap();
        let text = with_stray_bytes(&bytes).unwrap_or_else(|| panic!("{} is read", file.name));
        for n in 0..file.rows {
            // The second time that it's defined.
            let second = [format!(" n{n} = 1"), format!(" n{n}) = ")];
            let found = second.iter().find_map(|name| text.rfind(name)).unwrap() + 1;
            let end = found + format!("n{n}").len();
            let range = Range::new(
                offset_to_position(&text, found),
                offset_to_position(&text, end),
            );
            ours.insert((file.name.clone(), format!("n{n}")), range);
        }
    }
    let names: Vec<String> = files.iter().map(|file| file.name.clone()).collect();
    let page = |page: u32| format!("--codepage:{page}");
    let language = |version: &str| format!("--langversion:{version}");
    let narrow = [
        vec![],
        vec![page(65001)],
        vec![page(28591)],
        vec![page(20127)],
        vec![language("8.0")],
        vec![page(28591), language("preview")],
    ];
    let (_, compilers) = compilers();
    for (fsharp, options) in compilers
        .iter()
        .flat_map(|fsharp| narrow.iter().map(move |options| (fsharp, options)))
    {
        let (theirs, unread) = compile(fsharp, &root, options, &names);
        assert!(unread.is_empty(), "{fsharp:?}, {options:?}: {unread:?}");
        assert_eq!(theirs.len(), ours.len(), "{fsharp:?}, {options:?}");
        for (name, theirs) in &theirs {
            assert_eq!(&ours[name], theirs, "{fsharp:?}, {options:?}, {name:?}");
        }
    }
    let marked = ["Marked.fs".to_string()];
    let unmarked = &names[..names.len() - 1];
    let fsharp = compilers.last().unwrap();
    for wide in [1200, 1201, 12000, 12001] {
        let (theirs, unread) = compile(fsharp, &root, &[page(wide)], &marked);
        assert!(unread.is_empty(), "{wide}");
        assert_eq!(theirs.len(), files[0].rows);
        for (name, theirs) in &theirs {
            assert_eq!(&ours[name], theirs, "{wide}, {name:?}");
        }
        let (theirs, unread) = compile(fsharp, &root, &[page(wide)], unmarked);
        assert!(theirs.is_empty(), "{wide}");
        let unread: Vec<&String> = unread.keys().collect();
        let every: BTreeSet<&String> = unmarked.iter().collect();
        assert_eq!(unread, every.into_iter().collect::<Vec<_>>(), "{wide}");
    }
}

/// Files that stay unreadable: `~` stands for a byte that isn't UTF-8.
const DECLINED: [&str; 58] = [
    // In code.
    "let caf~ = 1",
    "let ``caf~`` = 1",
    "~",
    "let a = 1~",
    "let a = 1 +~ 2",
    "let a = '~'",
    // A string can be a name.
    "let a = \"~\"",
    "let a = @\"~\"",
    "let a = \"\"\"~\"\"\"",
    "let a = \"~\"B",
    "type B() =\n  [<CustomOperation(\"caf~\")>]\n  member _.C(x: int) = x",
    // Beside an interpolated string, or in one.
    "let a = $\"~\"",
    "let a = $\"{1}\" // ~",
    "let a = $\"{(* ~ *) 1}\"",
    "let a = $@\"{(* ~ *) 1}\"",
    "let a = @$\"{1}\" // ~",
    "let a = $$\"\"\"{{1}}\"\"\" // ~",
    "let y = $\"\"\"{ [box {| a = typeof<int>|}; box \"{ \"; box 1 // \" ~ }\n ]}\"\"\"",
    // A `#` in code. The line of some directives hides a quote from one compiler, or from all,
    // and it can start in mid-line.
    "#line 3 \"a.fs\"\nlet a = 1 // ~",
    "#line 3 \"C:\\src\\\"\nlet after~ = 2 // \"",
    "# 3 \"\\\"\nlet after~ = 2 // \"",
    "let a = 1 # 3 \"\\\"\nlet a = \"(*\" + b~ // *)\"",
    "let a = 1 #line 3 \"\\\"\nlet a = \"(*\" + b~ // *)\"",
    "let a = 1 (* b *) # 3 @\"\\\"\nlet a = 1 // ~",
    "#nowarn \"40\"\nlet a = 1 // ~",
    "#nowarn \"\\\"\nlet caf~ = 1 // \"",
    "#nowarn \"40\" (* a\nlet caf~ = 1 // *)",
    "#!~",
    "let a = 1\n#!~",
    "#:~",
    "#: \"\nlet a = 1 // ~",
    "let f (a: #seq<int>) = a // ~",
    // The compiler takes the `!` for the name's, and then a comment or a string starts.
    "let a = x!//(*\nlet b = 1 // *) ~",
    "let a = x!@\"\\\" // ~",
    "let a = x!(* \"*)\" ~ *)",
    "let a = if!//\" ~",
    // To an older one, so it is for these.
    "let a = \"\"\"x\"\"\"B!//(*\nlet b = 1 // *) ~",
    "let a = '\\x41'B!//(*\nlet b = 1 // *) ~",
    "let a = f \"\"\"x\"\"\"B'\"'(* ~ *)",
    "let a = f '\\x41'B'\"'(* ~ *)",
    // It has no `...`, so the last dot starts an operator, which can take in a comment's start.
    "let a = b....()<-// ~",
    "let a = b...[]<-//(*\nlet caf~ = 1 // *)",
    "let a = b...()<-//(*\nlet caf~ = 1 // *)",
    // Comments that are code to an older compiler, or code that's skipped.
    "(*F# let caf~ = 1 F#*)",
    "(*IF-FSHARP let caf~ = 1 ENDIF-FSHARP*)",
    "(*IF-FSHARP\nlet caf~ = 1\nENDIF-FSHARP*)",
    "(*IF-CAML*) let a = 1 (*ENDIF-CAML*) // ~",
    "(*IF-OCAML*) let a = 1 (*ENDIF-OCAML*) // ~",
    "(* ~ (*F# a F#*) *)",
    "(* ~ (*IF-FSHARP a ENDIF-FSHARP*) *)",
    "// ~\n(*F# let a = 1 F#*)",
    // Which text is code depends on the build's symbols.
    "#if A\nlet a = 1\n#endif\nlet b = 1 // ~",
    "#if A\nlet a = \"\n#endif\n#if B\nlet b = \"\n#endif\nlet c = 1 // ~",
    // No comment or string to its end.
    "let a = 1 (* ~",
    "let a = 1 // ~\nlet b = \"",
    "let a = 1 // ~\nlet b = \"\"\"",
    // A NUL.
    "let a = 1 // \0~",
    "// ~\nlet a = \"\0\"",
];

/// Odd bytes that aren't stray, wherever they are: they're one character to us, and more by
/// another code page, or fewer to us than there are bytes.
const NOT_STRAY: [&[u8]; 8] = [
    b"\xE2\x82",
    b"\xF0\x9F\x92",
    b"\xF0\x9F",
    b"\xE9\xC3\xA9",
    b"\xC3\xA9 \xE9",
    b"\xE2\x80\x93\x96",
    b"\xEF\xBF\xBD \xE9",
    b"\xE9 \xEF\xBB\xBF",
];

/// Everything else that isn't UTF-8 has no text, as before.
#[test]
fn other_files_that_are_not_utf8_stay_unreadable() {
    for row in DECLINED {
        let bytes = file_of("M", "", &fill(row, 0, b"\xE9"));
        assert_eq!(with_stray_bytes(&bytes), None, "{row}");
        let marked = [b"\xEF\xBB\xBF", &bytes[..]].concat();
        assert_eq!(with_stray_bytes(&marked), None, "{row}, marked");
    }
    for odd in NOT_STRAY {
        for container in CONTAINERS {
            let bytes = file_of("M", "", &fill(container, 0, odd));
            assert!(std::str::from_utf8(&bytes).is_err(), "{odd:x?}");
            assert_eq!(with_stray_bytes(&bytes), None, "{container}, {odd:x?}");
        }
    }
    let text = "module M\nlet a = 1 // \u{e9}\n";
    let little: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let big: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let wide: Vec<u8> = text
        .chars()
        .flat_map(|c| (c as u32).to_le_bytes())
        .collect();
    for (mark, text) in [
        (b"\xFF\xFE".as_slice(), &little),
        (b"\xFE\xFF", &big),
        (b"\xFF\xFE\0\0", &wide),
        (b"", &little),
        (b"", &big),
        (b"", &wide),
    ] {
        let bytes = [mark, text].concat();
        assert_eq!(with_stray_bytes(&bytes), None, "{mark:x?}");
    }
}

/// Pieces of F# that open, close, escape or look like a comment or a string, lines that a
/// compiler may take whole, and the odd byte, `~`.
const PIECES: [&str; 95] = [
    "~",
    "~",
    "~",
    "~",
    "~",
    "~",
    "~",
    "~",
    "(* ~ *)",
    "(*~*)",
    "//~\n",
    "(* \"~\" *)",
    "// ~\n",
    "'~'",
    "\"",
    "\"",
    "\"\"\"",
    "@\"",
    "\"B",
    "(*",
    "*)",
    "(*)",
    "//",
    "///",
    "\n",
    "\n",
    "\r\n",
    "'",
    "'a",
    "'\"'",
    "'\\\"'",
    "'\\''",
    "\\",
    "\\\"",
    "\\\\",
    "\\\n  ",
    "\\123",
    "\\x4",
    "\\u0041",
    "``",
    "x",
    "let ",
    " = ",
    "1",
    "%d",
    "{",
    "}",
    "(",
    ")",
    "<@",
    " ",
    "\t",
    "\n#nowarn \"4\"",
    "\n#nowarn \"",
    "\n#warnon ",
    "\n#line 3 \"a\"\n",
    "\n#line 3 \"a\\\"\n",
    "\n# 3 \"a\\\"\n",
    "\n#light\n",
    "\n#r \"a\"",
    "\n#else\n",
    "\n#endif\n",
    " # 3 \"a\\\"\n",
    " #line 3 \"a\\\"\n",
    "#3\"a\\\"\n",
    " # 3 @\"a\"\n",
    " #nowarn \"",
    " #nowarn \"4\"",
    "x!",
    "!",
    "!//",
    "!@\"",
    "!(*",
    "let! ",
    "1..",
    "1.",
    "1e",
    "1'",
    "..",
    "...",
    "()<-//",
    "...()<-//",
    "...[]<-//(*",
    "@\"\\\"",
    "\"a\"B",
    "\"\"\"a\"\"\"B",
    "'\\x41'B",
    "(*F#",
    "F#*)",
    "(*IF-FSHARP",
    "ENDIF-FSHARP*)",
    "(*IF-CAML*)",
    "(*ENDIF-CAML*)",
    "(*IF-OCAML*)",
    "(*ENDIF-OCAML*)",
];

/// What an odd byte can be to the compiler: U+FFFD with no code page, what Latin-1 has for 0xE9
/// and 0x85, which ends a line in some languages, and what ASCII has for each.
const CHARACTERS: [&str; 4] = ["\u{fffd}", "\u{e9}", "\u{85}", "?"];

/// A file of [`PIECES`] and other punctuation.
fn generated() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        9 => prop::sample::select(PIECES.to_vec()).prop_map(String::from),
        // Any operator, or what looks like one.
        1 => "[-!%&()*+./:<=>?@^|\\[\\]{}]{1,4}",
    ];
    let pieces = prop::collection::vec(piece, 2..14);
    pieces.prop_map(|pieces| format!("module M\n{}\nlet z = 1\n", pieces.concat()))
}

/// The tokens that F#'s own lexer finds in a file, each with where it starts and ends: a line,
/// and UTF-16 units from its start. Not those that the layout rules insert or write over, which
/// can span a comment, and hold no text.
type Tokens = Vec<((u64, u64), (u64, u64))>;

/// The tokens in an answer of F#'s lexer. An error is no answer.
fn tokens_of(answer: &str) -> Tokens {
    let parsed: serde_json::Value = serde_json::from_str(answer).unwrap();
    let tokens = parsed["Tokens"].as_array();
    let tokens = tokens.unwrap_or_else(|| panic!("F#'s lexer failed: {answer}"));
    let layout = |kind: &str| kind.starts_with("Offside") || kind.ends_with("_IS_HERE");
    let tokens = tokens
        .iter()
        .filter(|token| !layout(token["Kind"].as_str().unwrap()));
    let at = |place: &serde_json::Value| {
        (
            place["Line"].as_u64().unwrap() - 1,
            place["Col"].as_u64().unwrap(),
        )
    };
    tokens
        .map(|token| (at(&token["Range"]["Start"]), at(&token["Range"]["End"])))
        .collect()
}

/// What F#'s lexer finds in each text at its language version.
fn tokens(root: &Path, texts: &[(String, &str)]) -> Vec<Tokens> {
    let mut requests = String::new();
    for (i, (text, version)) in texts.iter().enumerate() {
        let path = root.join(format!("{i}.fs"));
        std::fs::write(&path, text).unwrap();
        requests += &format!("{}\t{version}\n", path.display());
    }
    let lexer = crate::common::fcs_dump_command("tokens-lexfilter-internal-batch");
    let out = BoundedCommand::new(lexer)
        .stdin_bytes(requests.into_bytes())
        .timeout(Duration::from_secs(900))
        .run_ok("F#'s lexer");
    let answers = String::from_utf8(out.stdout).unwrap();
    let answers: Vec<_> = answers.lines().map(tokens_of).collect();
    assert_eq!(answers.len(), texts.len());
    answers
}

/// Where F# has the character at the byte `offset` of `text`: only a line feed ends a line.
fn place(text: &str, offset: usize) -> (u64, u64) {
    let before = &text[..offset];
    let line = before.matches('\n').count() as u64;
    let start = before.rfind('\n').map_or(0, |end| end + 1);
    (line, before[start..].encode_utf16().count() as u64)
}

/// Is one of the `odd` characters of `text` inside one of F#'s `tokens`?
fn odd_in_code(text: &str, odd: &str, tokens: &Tokens) -> bool {
    text.match_indices(odd).any(|(offset, _)| {
        let at = place(text, offset);
        tokens
            .iter()
            .any(|(start, end)| (*start..*end).contains(&at))
    })
}

/// The language versions that generated files are lexed at, in turn.
const VERSIONS: [&str; 4] = ["7.0", "8.0", "9.0", "latestmajor"];

/// How many generated files with odd bytes that we read are checked.
const FILES: usize = 1500;

/// [`FILES`] generated files with odd bytes that we read, and those that came up with them that
/// we don't.
fn read_and_unread() -> (Vec<String>, Vec<String>) {
    const ATTEMPTS: usize = 100 * FILES;
    let mut runner = TestRunner::deterministic();
    let files = generated();
    let (mut read, mut unread) = (Vec::new(), Vec::new());
    for _ in 0..ATTEMPTS {
        if read.len() == FILES {
            break;
        }
        let text = files.new_tree(&mut runner).unwrap().current();
        if !text.contains('~') {
            continue;
        }
        let files = match with_stray_bytes(&with_odd(&text, b"\xE9")) {
            Some(ours) => {
                assert_eq!(ours, text.replace('~', "\u{fffd}"));
                &mut read
            }
            None => &mut unread,
        };
        files.push(text);
    }
    assert_eq!(read.len(), FILES, "in {ATTEMPTS} attempts");
    (read, unread)
}

/// What the compiler in `fsharp` makes of the text of `file`, at the language version
/// `version`. It lexes one file at a time, as it says what it finds in several at once.
fn compilers_tokens(fsharp: &Path, file: &Path, version: &str) -> Tokens {
    let mut fsc = Command::new("dotnet");
    fsc.arg(fsharp.join("fsc.dll"))
        .args(["--nologo", "--tokenize-unfiltered"])
        .arg(format!("--langversion:{version}"))
        .arg(file);
    let out = BoundedCommand::new(fsc)
        .timeout(Duration::from_secs(600))
        .run()
        .expect("the SDK's compiler");
    // `LET (2,0--2,3)`, with the lines counted from 1.
    let token = |line: &str| {
        let (name, range) = line.trim_end().split_once(' ')?;
        let (start, end) = range
            .strip_prefix('(')?
            .strip_suffix(')')?
            .split_once("--")?;
        let at = |place: &str| {
            let (line, column) = place.split_once(',')?;
            Some((line.parse::<u64>().ok()? - 1, column.parse().ok()?))
        };
        Some((name.to_string(), (at(start)?, at(end)?)))
    };
    let said = String::from_utf8_lossy(&out.stdout);
    let tokens: Vec<_> = said.lines().filter_map(token).collect();
    assert!(
        tokens.last().is_some_and(|(name, _)| name == "EOF"),
        "{fsharp:?} didn't get to the end of {file:?}: {said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    tokens.into_iter().map(|(_, range)| range).collect()
}

/// As below, to each SDK's own compiler, one of which is old enough to take some comments for
/// code.
#[test]
fn no_stray_byte_is_in_a_token_of_an_older_compiler() {
    /// How many generated files are made one, as each is a run of the compiler.
    const JOINED: usize = 50;
    let (_, compilers) = compilers();
    let tmp = TempDir::new().unwrap();
    let in_code = |fsharp: &Path, text: &str, character: &str, version: &str, name: &str| {
        let path = tmp.path().join(name);
        std::fs::write(&path, text.replace('~', character)).unwrap();
        let tokens = compilers_tokens(fsharp, &path, version);
        let last = place(text, text.rfind("z = 1").unwrap());
        let found = tokens.iter().any(|(start, _)| *start == last);
        odd_in_code(text, "~", &tokens) || !found
    };
    let marked = "module M\n(*F# let a~ = 1 F#*)\nlet z = 1\n";
    let older = compilers.iter();
    let older = older.filter(|fsharp| in_code(fsharp, marked, "\u{e9}", "latestmajor", "F.fs"));
    assert!(
        older.count() > 0,
        "none of {compilers:?} is older than 10.0.200"
    );

    let (read, _) = read_and_unread();
    let joined: Vec<String> = read.chunks(JOINED).map(|files| files.concat()).collect();
    let cases: Vec<(&PathBuf, &String, &str, &str)> = compilers
        .iter()
        .flat_map(|fsharp| joined.iter().map(move |text| (fsharp, text)))
        .flat_map(|(fsharp, text)| CHARACTERS.map(|character| (fsharp, text, character)))
        .enumerate()
        .map(|(i, (fsharp, text, character))| {
            // The newest compiler refuses the first.
            let versions = &VERSIONS[1..];
            let version = versions[i / CHARACTERS.len() % versions.len()];
            (fsharp, text, character, version)
        })
        .collect();
    let next = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some((fsharp, text, character, version)) =
                    cases.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let name = format!("{:?}.fs", std::thread::current().id());
                    assert!(
                        with_stray_bytes(&with_odd(text, b"\xE9")).is_some(),
                        "files that we read make one that we read"
                    );
                    if in_code(fsharp, text, character, version, &name) {
                        // Which of them it is.
                        let files = text.split_inclusive("let z = 1\n");
                        let wrong_ones = files
                            .filter(|file| in_code(fsharp, file, character, version, &name))
                            .map(|file| format!("{file:?} with {character:?} at {version}"));
                        let wrong_ones: Vec<String> = wrong_ones.collect();
                        wrong.lock().unwrap().push((fsharp, wrong_ones));
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// In a file that we read, no odd byte is inside one of F#'s tokens, whichever character it is
/// to the compiler, at each language version. In many that we don't read, one is.
#[test]
fn no_stray_byte_is_in_one_of_the_compilers_tokens() {
    let (read, mut unread) = read_and_unread();
    // F#'s lexer itself fails on a `#nowarn` with half a string.
    unread.retain(|file| !file.contains('#'));
    unread.truncate(FILES / 3);
    let tmp = TempDir::new().unwrap();
    // The files with an odd byte in code, and those in which F# doesn't find the last name.
    let judge = |files: &[String], name: &str| -> (Vec<String>, Vec<String>) {
        let root = tmp.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let cases = files.iter().enumerate().flat_map(|(i, file)| {
            CHARACTERS.map(|character| (file, character, VERSIONS[i % VERSIONS.len()]))
        });
        let cases: Vec<_> = cases.collect();
        let texts = cases
            .iter()
            .map(|(file, character, version)| (file.replace('~', character), *version));
        let texts: Vec<(String, &str)> = texts.collect();
        let (mut in_code, mut lost) = (Vec::new(), Vec::new());
        for ((file, character, version), (tokens, (text, _))) in
            cases.iter().zip(tokens(&root, &texts).iter().zip(&texts))
        {
            let case = format!("{file:?} with {character:?} at {version}");
            let last = place(text, text.rfind("z = 1").unwrap());
            if !tokens.iter().any(|(start, _)| *start == last) {
                lost.push(case.clone());
            }
            // By the `~`s, as the character can be elsewhere in the file too. It takes one UTF-16
            // unit, as they do.
            if odd_in_code(file, "~", tokens) {
                in_code.push(case);
            }
        }
        (in_code, lost)
    };
    let shortest = |files: &[String]| files.iter().min_by_key(|file| file.len()).cloned();
    let (in_code, lost) = judge(&read, "read");
    assert!(
        in_code.is_empty(),
        "{}: {:?}",
        in_code.len(),
        shortest(&in_code)
    );
    assert!(lost.is_empty(), "{}: {:?}", lost.len(), shortest(&lost));
    let (in_code, _) = judge(&unread, "unread");
    assert!(in_code.len() > FILES / 10, "{}", in_code.len());
}

/// The shared mutations of a source (`hostile::source`, the `stray_bytes_source` census), on a
/// few files with odd bytes and on generated ones: each is declined, or has no such byte in one
/// of F#'s tokens, whichever character it is.
#[test]
fn no_mutation_of_a_file_hides_where_its_stray_bytes_are() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("M.fs");
    let mut lexer = crate::common::fcs_dump_batch_child("tokens-lexfilter-internal-batch");
    let fixed = [
        "module M\nlet a = 1 // ~\n",
        "/// ~\nmodule M\n\n(* ~\n~ *)\nlet a = \"(*\" + \"b\"\n",
        "namespace N\nmodule M =\n  let (* ~ *) a = @\"\\\" // ~",
    ];
    let check = |text: &str| {
        let Some(ours) = with_stray_bytes(&with_odd(text, b"\xE9")) else {
            return Ok("declined");
        };
        for character in CHARACTERS {
            std::fs::write(&path, ours.replace('\u{fffd}', character)).unwrap();
            let request = format!("{}\tlatestmajor", path.display());
            if odd_in_code(&ours, "\u{fffd}", &tokens_of(&lexer.request(&request))) {
                return Err(format!("{character:?} is in a token"));
            }
        }
        Ok("outside its tokens")
    };
    let census = coverage::open(file!(), "stray_bytes_source", &[]);
    let regenerate = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all stray_bytes::";
    source::sweep(census, regenerate, &fixed, generated(), check);
}

/// A project of `library` and a client that uses its name `after`, which alone is open.
fn project(library: &[u8]) -> (TempDir, State, Uri, Uri) {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let sources = [("Lib.fs", ""), ("Client.fs", CLIENT)];
    let (mut state, uris) = crate::common::runtime_project_state_in(&root, &sources);
    std::fs::write(root.join("Lib.fs"), library).unwrap();
    state.docs.remove(&uris[0]);
    let [library, client] = <[Uri; 2]>::try_from(uris).unwrap();
    (tmp, state, library, client)
}

const CLIENT: &str = "module Client\nopen Lib\nlet used = after\n";

/// Where the server says that the client's `after` is defined.
fn defined(state: &mut State, client: &Uri) -> Option<Location> {
    let params = GotoDefinitionParams {
        text_document_position_params: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: client.clone(),
            },
            position: offset_to_position(CLIENT, CLIENT.find("after").unwrap()),
        },
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
    };
    match definition::handle(state, params) {
        DefinitionOutcome::Ready(Some(GotoDefinitionResponse::Scalar(location))) => Some(location),
        DefinitionOutcome::Ready(None) => None,
        _ => panic!("a definition in a project's own source needs no fetch"),
    }
}

/// How many problems the server reports in the file at `uri`.
fn problems(state: &mut State, uri: &Uri) -> usize {
    let params = lsp_types::DocumentDiagnosticParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        identifier: None,
        previous_result_id: None,
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
    };
    let report = serde_json::to_value(diagnostic::handle(state, params).0).unwrap();
    report["items"].as_array().unwrap().len()
}

/// A dash from an old editor costs a project nothing. A byte in a name still leaves it without
/// answers, and the answers come and go with it.
#[test]
fn a_project_with_a_stray_byte_has_answers() {
    let good = b"module Lib\n// one \x96 two\nlet (* \x96 *) after = 1\n".as_slice();
    let bad = b"module Lib\nlet caf\xE9 = 2\nlet (* \x96 *) after = 1\n".as_slice();
    let broken = b"module Lib\nlet (* \x96 *) after = 1\nlet = 2\n".as_slice();
    let (_tmp, mut state, library, client) = project(good);
    let path = library.to_file_path().unwrap();
    for (bytes, answers) in [(good, true), (bad, false), (good, true), (broken, true)] {
        std::fs::write(&path, bytes).unwrap();
        state.begin_generation();
        let found = defined(&mut state, &client);
        let expected = answers.then(|| Location {
            uri: library.clone(),
            range: Range::new(Position::new(2, 12), Position::new(2, 17)),
        });
        // The broken file has the name a line higher.
        let expected = expected.map(|mut location| {
            if bytes == broken {
                location.range.start.line -= 1;
                location.range.end.line -= 1;
            }
            location
        });
        assert_eq!(found, expected);
        let problems = problems(&mut state, &library);
        assert_eq!(problems > 0, bytes == broken, "{problems}");
        state.end_generation();
    }
}
