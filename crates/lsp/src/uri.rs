//! File-path and string conversions for [`lsp_types::Uri`].
//!
//! `lsp_types::Uri` wraps a strict RFC 3986 parser and offers no file-path
//! conversion, so [`UriExt`] supplies one. Every conversion goes through the
//! `url` crate (WHATWG URL semantics): a path maps to the URI `url` would give
//! it, and a URI maps back to the path `url` would decode from it.
//!
//! WHATWG and RFC 3986 disagree about which characters may appear unescaped.
//! `url` leaves `[`, `]`, `^`, `|`, `` ` ``, `{`, `}` (and, in a query or
//! fragment, a second `#`; anywhere, a malformed `%` escape) in a path, query
//! or fragment, where RFC 3986 requires them percent-encoded. `Respelt`
//! encodes exactly those, so a file named `A[1].fs` still has a URI.
//! Percent-encoding a character does not change what a URI denotes once
//! decoded, so [`UriExt::to_file_path`] returns the same path for the encoded
//! spelling as `url` does for its own.
//!
//! [`UriExt::parse`] refuses a string whose respelling `url` reads as another
//! URL than the string. One such is a `file:` URL with a host whose first
//! path segment became a Windows drive letter only once an empty or dot
//! segment before it was removed (`file://h//C:`): `url` drops a host before
//! a drive letter when it re-reads a spelling of those components, its own
//! included (#766).

use std::fmt;
use std::path::{Path, PathBuf};

use lsp_types::Uri;

/// Why [`UriExt::parse`] refused a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UriParseError {
    /// `url` refused it as an absolute URL.
    Url(url::ParseError),
    /// `url` accepted it, but its RFC 3986 respelling is not a URI. The
    /// respelling is built to be one, so this marks a bug in `Respelt`.
    Respelling(String),
    /// `url` accepted it, but does not read the same components back from
    /// its respelling (#766).
    Reread(String),
}

impl fmt::Display for UriParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UriParseError::Url(e) => e.fmt(f),
            UriParseError::Respelling(spelled) => {
                write!(f, "RFC 3986 respelling is not a URI: {spelled}")
            }
            UriParseError::Reread(spelled) => {
                write!(
                    f,
                    "`url` reads the RFC 3986 respelling {spelled} as another URL"
                )
            }
        }
    }
}

impl std::error::Error for UriParseError {}

/// `url`-backed construction and file-path conversion for [`Uri`].
///
/// The file-path signatures are `url::Url`'s own, `Result<_, ()>` included:
/// there is one way each can fail, and callers match on it as they did there.
#[allow(clippy::result_unit_err)]
pub trait UriExt: Sized {
    /// Parse `s` as an absolute URL with `url`'s (lenient, normalising)
    /// rules, refusing it where `url` reads its respelling as another URL.
    fn parse(s: &str) -> Result<Self, UriParseError>;
    /// The `file:` URI of an absolute path; `Err` for a relative one.
    fn from_file_path(path: impl AsRef<Path>) -> Result<Self, ()>;
    /// As [`UriExt::from_file_path`], with a trailing `/`.
    fn from_directory_path(path: impl AsRef<Path>) -> Result<Self, ()>;
    /// The path a `file:` URI denotes, one path component per segment left
    /// after dot-segment removal; `Err` for a URI with a segment that decodes
    /// to a path separator or NUL, which names no file. Off Windows, `Err`
    /// too where `url` spells the path otherwise than `/` and the decoded
    /// segments joined by `/`: it appends a `/` to a path ending in a letter
    /// and `:` or `|` (`file:///a/b:` gives `/a/b:/`), as it ends a Windows
    /// drive letter.
    ///
    /// Beyond that, the rule is `url`'s, whatever the scheme: `Err` for a URI
    /// without a `/` path or (outside Windows) with a host other than
    /// `localhost`. So a URI of another scheme with a host-less `/` path
    /// (`git:/a/b.fs`) is not refused, and maps to that path (#1285).
    fn to_file_path(&self) -> Result<PathBuf, ()>;
}

impl UriExt for Uri {
    fn parse(s: &str) -> Result<Self, UriParseError> {
        let url = url::Url::parse(s).map_err(UriParseError::Url)?;
        let respelt = Respelt::of(&url);
        let spelled = respelt.spelling();
        // `url` need not read back the components it read (see the module
        // docs), so whatever the cause, the URI stands only if `url` reads
        // the same components back from it.
        match url::Url::parse(&spelled) {
            Ok(back) if Respelt::of(&back) == respelt => {}
            _ => return Err(UriParseError::Reread(spelled)),
        }
        spelled
            .parse()
            .map_err(|_| UriParseError::Respelling(spelled))
    }

    fn from_file_path(path: impl AsRef<Path>) -> Result<Self, ()> {
        from_url(&url::Url::from_file_path(path)?).map_err(drop)
    }

    fn from_directory_path(path: impl AsRef<Path>) -> Result<Self, ()> {
        from_url(&url::Url::from_directory_path(path)?).map_err(drop)
    }

    fn to_file_path(&self) -> Result<PathBuf, ()> {
        let url = url::Url::parse(self.as_str()).map_err(|_| ())?;
        // `url` percent-decodes each path segment and joins the decoded
        // bytes with `/`, so a separator a segment encodes (`%2F`) comes out
        // indistinguishable from one between segments, and after dot-segment
        // removal has already run on the encoded spelling:
        // `file:///x%2F..%2Fy` would become `/x/../y`. No file name holds a
        // separator or NUL, so such a URI names no file and is refused here,
        // deciding on each segment before `url` joins them.
        if let Some(mut segments) = url.path_segments()
            && segments
                .any(|segment| percent_decoded(segment).any(|b| NOT_IN_A_FILE_NAME.contains(&b)))
        {
            return Err(());
        }
        let path = url.to_file_path()?;
        // Off Windows, the path is `/` and the decoded segments joined by `/`:
        // one path component per segment. `url` spells some paths otherwise
        // (a final `/` after a name ending like a drive letter), and such a
        // spelling denotes another path, so it is refused, whatever the cause.
        #[cfg(not(windows))]
        if let Some(segments) = url.path_segments() {
            let joined =
                segments.flat_map(|segment| std::iter::once(b'/').chain(percent_decoded(segment)));
            if !path
                .as_os_str()
                .as_encoded_bytes()
                .iter()
                .copied()
                .eq(joined)
            {
                return Err(());
            }
        }
        Ok(path)
    }
}

/// The bytes no file name on this platform holds: a path separator, or NUL.
#[cfg(not(windows))]
const NOT_IN_A_FILE_NAME: &[u8] = b"/\0";
#[cfg(windows)]
const NOT_IN_A_FILE_NAME: &[u8] = b"/\\\0";

/// The bytes a URI path segment denotes, in order: each `%XX` escape
/// decoded, any other byte (a `%` that starts no escape included) kept as it
/// is, as `url` decodes a segment.
fn percent_decoded(segment: &str) -> impl Iterator<Item = u8> + '_ {
    let b = segment.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        let first = *b.get(i)?;
        let escaped = (first == b'%')
            .then(|| b.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| Some((hex_digit(h[0])? << 4) | hex_digit(h[1])?));
        match escaped {
            Some(v) => {
                i += 3;
                Some(v)
            }
            None => {
                i += 1;
                Some(first)
            }
        }
    })
}

fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// The [`Uri`] spelling of a parsed `url::Url`, or the respelling that
/// failed to parse (see [`UriParseError::Respelling`]).
fn from_url(url: &url::Url) -> Result<Uri, String> {
    let spelled = Respelt::of(url).spelling();
    spelled.parse().map_err(|_| spelled)
}

/// A URL's components as `url` reads them, each re-encoded to what RFC 3986
/// allows in its position.
///
/// The scheme, port and IP-literal hosts are already RFC-valid. A domain host
/// keeps `reg-name` characters, userinfo keeps those plus `:` inside the
/// password, the path keeps `pchar` and `/`, and the query and fragment keep
/// those and `?`. Any other byte becomes `%XX`, as does a `%` that does not
/// start a two-hex-digit escape. Re-encoding a respelt component leaves it as
/// it is, so two URLs respell alike exactly when their components differ at
/// most in which characters are percent-encoded.
#[derive(Debug, PartialEq, Eq)]
struct Respelt {
    scheme: String,
    authority: Option<Authority>,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
}

/// A [`Respelt`] URL's authority.
#[derive(Debug, PartialEq, Eq)]
struct Authority {
    /// The username and password, when either is present.
    userinfo: Option<(String, Option<String>)>,
    host: String,
    port: Option<u16>,
}

impl Respelt {
    fn of(url: &url::Url) -> Respelt {
        let authority = url.has_authority().then(|| Authority {
            userinfo: (!url.username().is_empty() || url.password().is_some()).then(|| {
                (
                    escaped(url.username(), |_| false),
                    url.password()
                        .map(|password| escaped(password, |b| b == b':')),
                )
            }),
            host: match url.host() {
                Some(url::Host::Domain(domain)) => escaped(domain, |_| false),
                Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => {
                    url[url::Position::BeforeHost..url::Position::AfterHost].to_string()
                }
                None => String::new(),
            },
            port: url.port(),
        });
        let in_path = |b| matches!(b, b':' | b'@' | b'/');
        let in_query = |b| in_path(b) || b == b'?';
        Respelt {
            scheme: url.scheme().to_string(),
            authority,
            path: escaped(url.path(), in_path),
            query: url.query().map(|query| escaped(query, in_query)),
            fragment: url.fragment().map(|fragment| escaped(fragment, in_query)),
        }
    }

    /// The URI the components spell.
    ///
    /// A path that starts with an empty segment, in a URL without an
    /// authority, gets `/.` before it, as WHATWG's serialiser writes it, so
    /// that the segment is not read as an authority: `x-y:/.//p` has path
    /// `//p`, where `x-y://p` has host `p`.
    fn spelling(&self) -> String {
        let mut out = format!("{}:", self.scheme);
        match &self.authority {
            Some(authority) => {
                out.push_str("//");
                if let Some((username, password)) = &authority.userinfo {
                    out.push_str(username);
                    if let Some(password) = password {
                        out.push(':');
                        out.push_str(password);
                    }
                    out.push('@');
                }
                out.push_str(&authority.host);
                if let Some(port) = authority.port {
                    out.push(':');
                    out.push_str(&port.to_string());
                }
            }
            None if self.path.starts_with("//") => out.push_str("/."),
            None => {}
        }
        out.push_str(&self.path);
        if let Some(query) = &self.query {
            out.push('?');
            out.push_str(query);
        }
        if let Some(fragment) = &self.fragment {
            out.push('#');
            out.push_str(fragment);
        }
        out
    }
}

/// `s`, keeping RFC 3986 `unreserved`, `sub-delims`, valid `%XX` escapes, and
/// any byte `extra` admits; every other byte is percent-encoded.
fn escaped(s: &str, extra: impl Fn(u8) -> bool) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    for (i, &b) in bytes.iter().enumerate() {
        let keep = match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => true,
            b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' => true,
            b'%' => bytes
                .get(i + 1..i + 3)
                .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)),
            _ => extra(b),
        };
        if keep {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Lenient percent-decoding: the bytes a URI string denotes.
    fn decoded(s: &str) -> Vec<u8> {
        percent_decode(s.as_bytes())
    }

    fn percent_decode(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%'
                && let Some(h) = b.get(i + 1..i + 3)
                && h.iter().all(u8::is_ascii_hexdigit)
                && let Ok(s) = std::str::from_utf8(h)
                && let Ok(v) = u8::from_str_radix(s, 16)
            {
                out.push(v);
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        out
    }

    #[test]
    fn rfc_illegal_path_characters_are_encoded() {
        let uri = Uri::from_file_path("/src/A[1]^|`{x}.fs").unwrap();
        assert_eq!(uri.as_str(), "file:///src/A%5B1%5D%5E%7C%60%7Bx%7D.fs");
        assert_eq!(
            uri.to_file_path().unwrap(),
            PathBuf::from("/src/A[1]^|`{x}.fs")
        );
    }

    #[test]
    fn ordinary_file_uri_is_url_spelling() {
        let uri = Uri::from_file_path("/home/me/My Lib/Lib.fs").unwrap();
        assert_eq!(uri.as_str(), "file:///home/me/My%20Lib/Lib.fs");
    }

    #[test]
    fn parse_keeps_query_and_fragment_structure() {
        let uri = Uri::parse("https://h/p?q=[1]#frag#more").unwrap();
        assert_eq!(uri.as_str(), "https://h/p?q=%5B1%5D#frag%23more");
        assert_eq!(uri.query().unwrap().as_str(), "q=%5B1%5D");
        assert_eq!(uri.fragment().unwrap().as_str(), "frag%23more");
    }

    #[test]
    fn malformed_percent_escape_is_encoded() {
        let uri = Uri::parse("https://h/a%zz%4").unwrap();
        assert_eq!(uri.as_str(), "https://h/a%25zz%254");
    }

    /// `url` reads a host in a `file:` URL whose first path segment became a
    /// Windows drive letter only once an empty or dot segment before it was
    /// removed, and drops that host when it re-reads the URL's spelling, its
    /// own included, as it drops any host before a drive letter. So `parse`
    /// refuses the URL (#766).
    #[test]
    fn file_url_whose_host_a_reread_drops_is_refused() {
        for s in [
            "file://!/\\a:",
            "file://h//C:",
            "file://h/.//C:",
            "file://h/a/..//C:",
            "file://h/%2e//C:/x",
        ] {
            let reference = url::Url::parse(s).unwrap();
            assert!(
                reference.host_str().is_some_and(|h| !h.is_empty()),
                "precondition: url reads a host in {s}"
            );
            assert_eq!(
                url::Url::parse(reference.as_str()).unwrap().host_str(),
                None,
                "precondition: url's own spelling of {s} loses it"
            );
            let parsed = Uri::parse(s);
            assert!(
                matches!(parsed, Err(UriParseError::Reread(_))),
                "{s}: {parsed:?}"
            );
        }
    }

    /// A drive letter spelt with `|` is no drive letter once the `|` is
    /// encoded, so that respelling keeps the host, where `url`'s own
    /// spelling loses it.
    #[test]
    fn host_before_a_pipe_drive_letter_is_kept() {
        let reference = url::Url::parse("file://h//C|").unwrap();
        assert_eq!(
            url::Url::parse(reference.as_str()).unwrap().host_str(),
            None,
            "precondition: url's own spelling loses the host"
        );
        let uri = Uri::parse("file://h//C|").unwrap();
        assert_eq!(uri.as_str(), "file://h/C%7C");
        assert_eq!(url::Url::parse(uri.as_str()).unwrap().host_str(), Some("h"));
    }

    /// A URL without an authority whose path starts with an empty segment is
    /// spelt with `/.` before the path, as `url` spells it, so that the
    /// segment is not read as an authority.
    #[test]
    fn hostless_path_starting_with_an_empty_segment_is_not_an_authority() {
        for (s, spelt) in [
            ("x-y:/.//p", "x-y:/.//p"),
            ("x-y:/a/..//p?q#f", "x-y:/.//p?q#f"),
            ("x-y:/.//", "x-y:/.//"),
        ] {
            let uri = Uri::parse(s).unwrap();
            assert_eq!(uri.as_str(), spelt);
            let back = url::Url::parse(uri.as_str()).unwrap();
            assert_eq!(back.host_str(), None, "{s}");
            assert_eq!(back.path(), url::Url::parse(s).unwrap().path(), "{s}");
        }
    }

    /// `url` keeps a path's dot segments when spelling it but resolves
    /// them on every parse, so the path a URI denotes is the lexically
    /// resolved one, as it was whenever a URI round-tripped through a client.
    #[test]
    fn dot_segments_resolve_on_the_way_back() {
        let uri = Uri::from_file_path("/proj/src/../Shared/A.fs").unwrap();
        assert_eq!(uri.as_str(), "file:///proj/src/../Shared/A.fs");
        assert_eq!(
            uri.to_file_path().unwrap(),
            PathBuf::from("/proj/Shared/A.fs")
        );
    }

    #[test]
    fn relative_path_and_non_file_uri_are_refused() {
        assert!(Uri::from_file_path("rel/A.fs").is_err());
        assert!(
            Uri::parse("https://h/A.fs")
                .unwrap()
                .to_file_path()
                .is_err()
        );
    }

    /// A segment that decodes to a separator or NUL names no file, so the URI
    /// denotes none; an ordinary escape still decodes.
    #[test]
    fn segment_decoding_to_a_separator_or_nul_is_refused() {
        let wire = |s: &str| -> Uri {
            serde_json::from_value(serde_json::Value::String(s.to_string())).unwrap()
        };
        assert!(
            wire("file:///a/x%2F..%2Fb/App.fsproj")
                .to_file_path()
                .is_err()
        );
        assert!(
            wire("file:///a/x%2f%2e%2e%2fb/App.fsproj")
                .to_file_path()
                .is_err()
        );
        assert!(wire("file:///a/b%00c").to_file_path().is_err());
        assert_eq!(
            wire("file:///a/%41.fs").to_file_path(),
            Ok(PathBuf::from("/a/A.fs"))
        );
    }

    /// `url` spells a path ending in a letter and `:` with a final `/`, as it
    /// ends a Windows drive letter, which is another path off Windows, so
    /// that URI is refused there however the `:` is spelt. A drive letter
    /// that is not last, or a `:` after a digit, is spelt as written.
    #[cfg(not(windows))]
    #[test]
    fn path_url_spells_as_a_drive_letter_is_refused() {
        let wire = |s: &str| -> Uri {
            serde_json::from_value(serde_json::Value::String(s.to_string())).unwrap()
        };
        assert_eq!(
            url::Url::parse("file:///a/b:").unwrap().to_file_path(),
            Ok(PathBuf::from("/a/b:/")),
            "precondition: url appends the `/`"
        );
        assert!(wire("file:///a/b:").to_file_path().is_err());
        assert!(wire("file:///a/b%3A").to_file_path().is_err());
        assert_eq!(
            wire("file:///C:/../App.fs").to_file_path(),
            Ok(PathBuf::from("/C:/App.fs"))
        );
        assert_eq!(
            wire("file:///a/1:").to_file_path(),
            Ok(PathBuf::from("/a/1:"))
        );
    }

    /// Whether a path holds a `.` or `..` name, read off its bytes rather
    /// than through `Path::components`, which drops an interior or trailing
    /// `.`.
    fn has_dot_name(path: &Path) -> bool {
        path.as_os_str()
            .as_encoded_bytes()
            .split(|&b| b == b'/')
            .any(|name| name == b"." || name == b"..")
    }

    /// The predicate the property below asserts with is live: it flags a
    /// `..` and a `.` anywhere, interior and trailing ones included, which
    /// `Path::components` would not show it.
    #[test]
    fn dot_name_predicate_flags_dot_segments() {
        for dotted in [
            "/view/link/../b/App.fsproj",
            "/view/./App.fsproj",
            "/view/b/.",
            "/view/b/./",
            "/./view",
            "/..",
        ] {
            assert!(has_dot_name(&PathBuf::from(dotted)), "{dotted}");
        }
        for plain in ["/view/b/App.fsproj", "/view/.a/b../...", "/", "/a//b/"] {
            assert!(!has_dot_name(&PathBuf::from(plain)), "{plain}");
        }
    }

    /// The bytes no file name holds.
    const NOT_IN_A_NAME: &[u8] = b"/\0";

    /// The bytes at a boundary of the claim, which a generated segment escapes
    /// more often than the rest: a dot, the `%` that starts an escape, the
    /// separator, NUL, `\\` (an ordinary name byte off Windows), `:` (a
    /// drive letter's), and a byte that is not UTF-8.
    const BOUNDARY_BYTES: &[u8] = b".%/\0\\:\xff";

    /// One piece of a generated segment: a literal dot, letter, escape digit
    /// or `:` (so a first segment can spell a drive letter, which WHATWG
    /// keeps from `..`); `%XX` of any byte, a [`BOUNDARY_BYTES`] one more
    /// often, its hex digits in either case; or that escape escaped again
    /// (`%252F`), which names a file holding the escape's text.
    ///
    /// The file's row in the hostile library's table is `pending 3`: drawing
    /// `hostile::name` here belongs to the library's level-3 retrofit
    /// (#1286).
    fn segment_piece() -> impl Strategy<Value = String> {
        let byte = prop_oneof![prop::sample::select(BOUNDARY_BYTES), any::<u8>()];
        let escape = (byte, any::<bool>()).prop_map(|(byte, upper)| {
            if upper {
                format!("%{byte:02X}")
            } else {
                format!("%{byte:02x}")
            }
        });
        prop_oneof![
            prop::sample::select(vec![".", "a", "C", "2", "F", "e", ":"]).prop_map(str::to_string),
            escape.clone(),
            escape.prop_map(|escape| escape.replacen('%', "%25", 1)),
        ]
    }

    /// One path segment of a `file:` URI: a dot segment in each spelling
    /// WHATWG counts as one (`%2e` is a dot), the empty segment, or a
    /// concatenation of pieces, which spells further dot segments, names
    /// beginning or ending with dots, drive letters, and names smuggling a
    /// separator.
    fn uri_segment() -> impl Strategy<Value = String> {
        prop_oneof![
            prop::sample::select(vec![
                "..", ".", "%2e%2e", "%2E%2E", ".%2E", "%2E.", ".%2e", "%2e.", "%2e", "%2E", ""
            ])
            .prop_map(str::to_string),
            prop::collection::vec(segment_piece(), 1..6).prop_map(|pieces| pieces.concat()),
        ]
    }

    /// The components `url` reads a URL as, each percent-decoded, and the
    /// path segment by segment too, so that a `%2F` in a segment stays apart
    /// from a separator.
    ///
    /// The host is compared decoded, like the path: `url` keeps a
    /// non-special scheme's host opaque, neither decoding nor encoding
    /// characters RFC 3986 forbids in a `reg-name`, so ``x-y://`0`` has host
    /// `` `0 `` and its respelling `x-y://%600` has host `%600`.
    #[derive(Debug, PartialEq, Eq)]
    struct Reading {
        scheme: String,
        username: Vec<u8>,
        password: Option<Vec<u8>>,
        host: Option<Vec<u8>>,
        port: Option<u16>,
        path: Vec<u8>,
        segments: Option<Vec<Vec<u8>>>,
        query: Option<Vec<u8>>,
        fragment: Option<Vec<u8>>,
    }

    fn reading(url: &url::Url) -> Reading {
        Reading {
            scheme: url.scheme().to_string(),
            username: decoded(url.username()),
            password: url.password().map(decoded),
            host: url.host_str().map(decoded),
            port: url.port(),
            path: decoded(url.path()),
            segments: url.path_segments().map(|s| s.map(decoded).collect()),
            query: url.query().map(decoded),
            fragment: url.fragment().map(decoded),
        }
    }

    /// `Uri::parse` respells `s` as a URI that `url` reads as it reads `s`,
    /// or refuses it, and refuses it only where `url` reads both that
    /// respelling and its own spelling of what it read otherwise.
    fn check_parse(s: &str) -> Result<(), TestCaseError> {
        let Ok(reference) = url::Url::parse(s) else {
            return Ok(());
        };
        match Uri::parse(s) {
            Ok(uri) => {
                prop_assert_eq!(decoded(uri.as_str()), decoded(reference.as_str()));
                let back = url::Url::parse(uri.as_str()).expect("respelling still parses");
                prop_assert_eq!(
                    reading(&back),
                    reading(&reference),
                    "{} is spelt {}",
                    s,
                    uri.as_str()
                );
            }
            Err(UriParseError::Reread(spelled)) => {
                let respelt = url::Url::parse(&spelled).ok();
                prop_assert!(
                    respelt.is_none_or(|respelt| reading(&respelt) != reading(&reference)),
                    "{} was refused, though its spelling {} reads as it",
                    s,
                    spelled
                );
                let own = url::Url::parse(reference.as_str()).ok();
                prop_assert!(
                    own.is_none_or(|own| reading(&own) != reading(&reference)),
                    "{} was refused (spelt {}), though url's own spelling {} reads as it",
                    s,
                    spelled,
                    reference.as_str()
                );
            }
            Err(e) => prop_assert!(false, "{} was refused: {}", s, e),
        }
        Ok(())
    }

    /// A URL at the boundary of what `url` re-reads as it first read it: a
    /// `file:`, other special or non-special scheme; an authority or none,
    /// its host empty, `localhost`, sub-delims, a drive letter, an escape, an
    /// IP literal, or beside userinfo or a port; a path of segments after
    /// `/` or `\` (a separator only in a special scheme) that are often
    /// empty, dot segments or drive letters, so that removing one leaves a
    /// drive letter or an empty segment first; then a query or fragment.
    fn url_at_rereading_boundaries() -> impl Strategy<Value = String> {
        let scheme = prop::sample::select(vec![
            "file", "file", "file", "x-y", "x-y", "x-y", "http", "ftp",
        ]);
        let host = prop_oneof![
            3 => prop::sample::select(vec!["h", "!", "$&'()*+,;=", "a.b", "%41", "1.2.3.4", "[::1]"]),
            1 => prop::sample::select(vec!["", "localhost", "C:", "c|", "`0", "u@h", "u:p@h", "h:1"]),
        ];
        let authority = prop_oneof![
            6 => host.prop_map(|h| format!("//{h}")),
            2 => Just(String::new()),
            2 => Just("/.".to_string()),
        ];
        let segment = prop_oneof![
            4 => Just(String::new()),
            2 => prop::sample::select(vec![".", "..", "%2e", ".%2E"]).prop_map(str::to_string),
            4 => prop::sample::select(vec!["C:", "C:", "c|", "c|", "C%3A"]).prop_map(str::to_string),
            1 => prop::sample::select(vec!["a", "a:", "1:"]).prop_map(str::to_string),
            1 => "\\PC{0,3}",
        ];
        let separator = prop::sample::select(vec!["/", "/", "/", "\\"]);
        let path = prop::collection::vec((separator, segment), 0..6);
        let tail = prop::sample::select(vec!["", "?", "?q", "#f", "?q#f#g"]);
        (scheme, authority, path, tail).prop_map(|(scheme, authority, path, tail)| {
            let mut s = format!("{scheme}:{authority}");
            for (separator, segment) in path {
                s.push_str(separator);
                s.push_str(&segment);
            }
            s.push_str(tail);
            s
        })
    }

    /// [`url_at_rereading_boundaries`] draws each shape whose re-reading
    /// moves often enough that a run of 256 meets it: a `file:` URL whose
    /// host `url` drops, refused; a URL without an authority whose path
    /// starts with an empty segment, spelt with `/.`; and a URL that `url`
    /// re-reads otherwise from its own spelling but not from ours (a host
    /// before a drive letter spelt with `|`), accepted.
    #[test]
    fn rereading_boundaries_draw_every_moving_shape() {
        use proptest::strategy::ValueTree;
        let mut runner = proptest::test_runner::TestRunner::deterministic();
        let strategy = url_at_rereading_boundaries();
        let (mut refused, mut dot_prefixed, mut kept_where_url_moves) = (0, 0, 0);
        for _ in 0..2560 {
            let s = strategy.new_tree(&mut runner).unwrap().current();
            let Ok(reference) = url::Url::parse(&s) else {
                continue;
            };
            match Uri::parse(&s) {
                Err(UriParseError::Reread(_)) => refused += 1,
                Ok(uri) => {
                    if uri.as_str().split_once(':').unwrap().1.starts_with("/.//") {
                        dot_prefixed += 1;
                    }
                    let own = url::Url::parse(reference.as_str()).unwrap();
                    if reading(&own) != reading(&reference) {
                        kept_where_url_moves += 1;
                    }
                }
                Err(_) => {}
            }
        }
        assert!(refused >= 10, "{refused} refused");
        assert!(dot_prefixed >= 10, "{dot_prefixed} spelt with `/.`");
        assert!(
            kept_where_url_moves >= 10,
            "{kept_where_url_moves} kept where url's own spelling moves"
        );
    }

    proptest! {
        /// A `file:` URI a client sends denotes one path component per
        /// segment, each that segment decoded, or nothing when a segment
        /// decodes to a byte no file name holds.
        ///
        /// The segments are `url`'s parse of the URI, which does WHATWG's
        /// dot-segment removal; what this holds is the layer above it. The
        /// URI is deserialised as the server reads it off the wire, and
        /// `to_file_path` is `Ok` exactly when no segment decodes to a byte
        /// in [`NOT_IN_A_NAME`] and `url` spells the path as `/` and the
        /// decoded segments joined by `/` (a trailing empty segment, a
        /// trailing `/`); its path is then spelt so, byte for byte, and holds
        /// no `.` or `..` name, whatever dot segments the URI spells, however
        /// far they climb, and however a separator is smuggled into a segment.
        #[cfg(unix)]
        #[test]
        fn client_file_uri_denotes_one_component_per_segment(
            segments in prop::collection::vec(uri_segment(), 1..8),
            trailing_slash in any::<bool>(),
        ) {
            let mut s = segments.iter().fold(String::from("file://"), |mut s, segment| {
                s.push('/');
                s.push_str(segment);
                s
            });
            if trailing_slash {
                s.push('/');
            }
            let uri: Uri = serde_json::from_value(serde_json::Value::String(s.clone()))
                .expect("a file URI built from RFC 3986 segments is a URI");
            let reference = url::Url::parse(&s).expect("a URI is a URL");
            let names: Vec<Vec<u8>> = reference
                .path_segments()
                .expect("a file URL has a path")
                .map(decoded)
                .collect();
            let names_a_file = names
                .iter()
                .all(|name| !name.iter().any(|b| NOT_IN_A_NAME.contains(b)));
            let joined: Vec<u8> = names.iter().fold(Vec::new(), |mut out, name| {
                out.push(b'/');
                out.extend_from_slice(name);
                out
            });
            // `url`'s own spelling, which declines where it is not `joined`.
            let by_url = reference.to_file_path().ok();
            let url_joins = by_url
                .as_ref()
                .is_some_and(|p| p.as_os_str().as_encoded_bytes() == joined.as_slice());
            let path = uri.to_file_path();
            prop_assert_eq!(path.is_ok(), names_a_file && url_joins, "{} gave {:?}", s, path);
            if let Ok(path) = path {
                let spelt = path.as_os_str().as_encoded_bytes();
                prop_assert_eq!(spelt, joined.as_slice(), "{} denotes {:?}", s, path);
                prop_assert!(!has_dot_name(&path), "{} denotes {:?}", s, path);
            }
        }

        /// Any absolute path has a URI, and it decodes to the path `url`
        /// decodes from its own spelling once re-parsed (as it is when the
        /// URI crosses the wire), so dot segments come back resolved, or is
        /// refused where `url` spells that path otherwise than its segments
        /// joined.
        #[test]
        fn file_path_round_trips_like_url(segments in prop::collection::vec("\\PC{0,8}", 1..5)) {
            let path: PathBuf = std::iter::once("/".to_string())
                .chain(segments.into_iter().map(|s| s.replace(['/', '\0'], "_")))
                .collect();
            let Ok(reference) = url::Url::from_file_path(&path) else {
                return Ok(());
            };
            let uri = Uri::from_file_path(&path).expect("url accepted the path");
            let reparsed = url::Url::parse(reference.as_str()).expect("url reparses its own output");
            let ours = uri.to_file_path();
            let by_url = reparsed.to_file_path();
            if ours.is_ok() {
                prop_assert_eq!(&ours, &by_url);
            } else {
                // The decline: `url` spells the path otherwise than its
                // decoded segments joined by `/`.
                let joined: Vec<u8> = reparsed
                    .path_segments()
                    .expect("a file URL has a path")
                    .flat_map(|segment| std::iter::once(b'/').chain(decoded(segment)))
                    .collect();
                prop_assert!(
                    by_url
                        .as_ref()
                        .map_or(true, |p| p.as_os_str().as_encoded_bytes() != joined.as_slice()),
                    "{:?} was refused, though url spells it {:?}", path, by_url
                );
            }
            prop_assert_eq!(decoded(uri.as_str()), decoded(reference.as_str()));
        }

        /// A string `url` parses becomes a URI denoting the same components,
        /// or is refused only where `url` re-reads its own spelling otherwise
        /// ([`check_parse`]).
        #[test]
        fn parse_denotes_what_url_reads(s in "(https?|file|ftp|x-y):(//([a-z0-9.@:]|\\PC){0,10}/)?\\PC{0,32}") {
            check_parse(&s)?;
        }

        /// As [`parse_denotes_what_url_reads`], over the URLs whose re-reading
        /// a removed segment or a host can move
        /// ([`url_at_rereading_boundaries`]).
        #[test]
        fn parse_denotes_what_url_reads_at_rereading_boundaries(s in url_at_rereading_boundaries()) {
            check_parse(&s)?;
        }
    }
}
