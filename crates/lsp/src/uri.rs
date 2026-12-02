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
//! or fragment, where RFC 3986 requires them percent-encoded. `rfc3986`
//! encodes exactly those, so the conversion is total: a file named `A[1].fs`
//! still has a URI. Percent-encoding a character does not change what a URI
//! denotes once decoded, so [`UriExt::to_file_path`] returns the same path for
//! the encoded spelling as `url` does for its own.

use std::fmt;
use std::path::{Path, PathBuf};

use lsp_types::Uri;

/// Why [`UriExt::parse`] refused a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UriParseError {
    /// `url` refused it as an absolute URL.
    Url(url::ParseError),
    /// `url` accepted it, but its RFC 3986 respelling is not a URI. The
    /// respelling is built to be one, so this marks a bug in `rfc3986`.
    Respelling(String),
}

impl fmt::Display for UriParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UriParseError::Url(e) => e.fmt(f),
            UriParseError::Respelling(spelled) => {
                write!(f, "RFC 3986 respelling is not a URI: {spelled}")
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
    /// Parse `s` as an absolute URL with `url`'s (lenient, normalising) rules.
    fn parse(s: &str) -> Result<Self, UriParseError>;
    /// The `file:` URI of an absolute path; `Err` for a relative one.
    fn from_file_path(path: impl AsRef<Path>) -> Result<Self, ()>;
    /// As [`UriExt::from_file_path`], with a trailing `/`.
    fn from_directory_path(path: impl AsRef<Path>) -> Result<Self, ()>;
    /// The path a `file:` URI denotes, one path component per segment left
    /// after dot-segment removal; `Err` for a URI with a segment that decodes
    /// to a path separator or NUL, which names no file.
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
        from_url(&url).map_err(UriParseError::Respelling)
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
            && segments.any(|segment| {
                percent_decoded(segment)
                    .iter()
                    .any(|b| NOT_IN_A_FILE_NAME.contains(b))
            })
        {
            return Err(());
        }
        url.to_file_path()
    }
}

/// The bytes no file name on this platform holds: a path separator, or NUL.
#[cfg(not(windows))]
const NOT_IN_A_FILE_NAME: &[u8] = b"/\0";
#[cfg(windows)]
const NOT_IN_A_FILE_NAME: &[u8] = b"/\\\0";

/// The bytes a URI path segment denotes: each `%XX` escape decoded, any
/// other byte (a `%` that starts no escape included) kept as it is, as `url`
/// decodes a segment.
fn percent_decoded(segment: &str) -> Vec<u8> {
    let b = segment.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let escaped = (b[i] == b'%')
            .then(|| b.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| Some((hex_digit(h[0])? << 4) | hex_digit(h[1])?));
        match escaped {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    out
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
    let spelled = rfc3986(url);
    spelled.parse().map_err(|_| spelled)
}

/// `url`'s serialisation re-encoded to RFC 3986, component by component.
///
/// The scheme, port and IP-literal hosts are already RFC-valid. A domain host
/// keeps `reg-name` characters, userinfo keeps those plus `:` inside the
/// password, and everything from the path on keeps `pchar`, `/` and `?`, plus
/// the first `#` (the fragment delimiter: `url` writes it unescaped and only
/// where a fragment starts). Any other byte becomes `%XX`, as does a `%` that
/// does not start a two-hex-digit escape.
fn rfc3986(url: &url::Url) -> String {
    let mut out = String::with_capacity(url.as_str().len());
    out.push_str(url.scheme());
    out.push(':');
    if url.has_authority() {
        out.push_str("//");
        if !url.username().is_empty() || url.password().is_some() {
            escape_into(&mut out, url.username(), |_| false);
            if let Some(password) = url.password() {
                out.push(':');
                escape_into(&mut out, password, |b| b == b':');
            }
            out.push('@');
        }
        match url.host() {
            Some(url::Host::Domain(domain)) => escape_into(&mut out, domain, |_| false),
            Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => {
                out.push_str(&url[url::Position::BeforeHost..url::Position::AfterHost]);
            }
            None => {}
        }
        if let Some(port) = url.port() {
            out.push(':');
            out.push_str(&port.to_string());
        }
    }
    let mut fragment_pending = url.fragment().is_some();
    escape_into(&mut out, &url[url::Position::BeforePath..], |b| match b {
        b':' | b'@' | b'/' | b'?' => true,
        b'#' if fragment_pending => {
            fragment_pending = false;
            true
        }
        _ => false,
    });
    out
}

/// Append `s` to `out`, keeping RFC 3986 `unreserved`, `sub-delims`, valid
/// `%XX` escapes, and any byte `extra` admits; every other byte is
/// percent-encoded.
fn escape_into(out: &mut String, s: &str, mut extra: impl FnMut(u8) -> bool) {
    let bytes = s.as_bytes();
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

    /// Whether a path holds a `.` or `..` component.
    fn has_dot_component(path: &Path) -> bool {
        path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    }

    /// The predicate the property below asserts with is live: it flags a
    /// written `..` and a leading `.`.
    #[test]
    fn dot_component_predicate_flags_dot_segments() {
        assert!(has_dot_component(&PathBuf::from(
            "/view/link/../b/App.fsproj"
        )));
        assert!(has_dot_component(&PathBuf::from("./b/App.fsproj")));
        assert!(!has_dot_component(&PathBuf::from("/view/b/App.fsproj")));
    }

    /// The bytes no file name on this platform holds.
    #[cfg(not(windows))]
    const NOT_IN_A_NAME: &[u8] = b"/\0";
    #[cfg(windows)]
    const NOT_IN_A_NAME: &[u8] = b"/\\\0";

    /// The `file:` URI prefix the generated segments follow: the root, which
    /// on Windows is a drive.
    #[cfg(not(windows))]
    const FILE_ROOT: &str = "file://";
    #[cfg(windows)]
    const FILE_ROOT: &str = "file:///C:";

    /// One piece of a generated segment: a dot, spelt plainly or escaped; an
    /// ordinary character, plainly or escaped; or an escaped byte no file
    /// name holds (a separator, in either case, or NUL).
    fn segment_piece() -> impl Strategy<Value = &'static str> {
        #[cfg(not(windows))]
        let separators: &[&str] = &["%2F", "%2f", "%00"];
        #[cfg(windows)]
        let separators: &[&str] = &["%2F", "%2f", "%00", "%5C", "%5c"];
        prop_oneof![
            3 => prop::sample::select(vec![".", "%2e", "%2E", "a", "b", "%41"]),
            1 => prop::sample::select(separators.to_vec()),
        ]
    }

    /// One path segment of a `file:` URI: a dot segment in each spelling
    /// WHATWG counts as one (`%2e` is a dot), the empty segment, or a
    /// concatenation of pieces, which spells further dot segments, names
    /// beginning or ending with dots, and names smuggling a separator.
    fn uri_segment() -> impl Strategy<Value = String> {
        prop_oneof![
            prop::sample::select(vec![
                "..", ".", "%2e%2e", "%2E%2E", ".%2E", "%2E.", ".%2e", "%2e.", "%2e", "%2E", ""
            ])
            .prop_map(str::to_string),
            prop::collection::vec(segment_piece(), 1..4).prop_map(|pieces| pieces.concat()),
        ]
    }

    /// RFC 3986 §5.2.4 dot-segment removal over a path's segments, as WHATWG
    /// spells it for a `file:` URL: a `.` or `..` in any case of `%2e` is a
    /// dot segment, `..` never climbs above the root, and a final dot
    /// segment leaves an empty one behind.
    fn remove_dot_segments(raw: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (i, segment) in raw.iter().enumerate() {
            let last = i + 1 == raw.len();
            match segment.to_ascii_lowercase().as_str() {
                ".." | ".%2e" | "%2e." | "%2e%2e" => {
                    out.pop();
                    if last {
                        out.push(String::new());
                    }
                }
                "." | "%2e" => {
                    if last {
                        out.push(String::new());
                    }
                }
                _ => out.push(segment.clone()),
            }
        }
        out
    }

    proptest! {
        /// A `file:` URI a client sends denotes one path component per
        /// non-empty segment left after dot-segment removal, each that
        /// segment decoded, or nothing when a segment decodes to a byte no
        /// file name holds. So `to_file_path`, which every client path reaches
        /// the workspace through, never returns a `.` or `..` component,
        /// whatever dot segments the URI spells, however far they climb, and
        /// however a separator is smuggled into a segment. The URI is
        /// deserialised as the server reads it off the wire.
        #[test]
        fn client_file_uri_denotes_one_component_per_segment(
            segments in prop::collection::vec(uri_segment(), 1..8),
            trailing_slash in any::<bool>(),
        ) {
            let mut raw = segments;
            if trailing_slash {
                raw.push(String::new());
            }
            let s = raw.iter().fold(FILE_ROOT.to_string(), |mut s, segment| {
                s.push('/');
                s.push_str(segment);
                s
            });
            let uri: Uri = serde_json::from_value(serde_json::Value::String(s.clone()))
                .expect("a file URI built from RFC 3986 segments is a URI");
            let expected: Vec<Vec<u8>> = remove_dot_segments(&raw)
                .iter()
                .filter(|segment| !segment.is_empty())
                .map(|segment| decoded(segment))
                .collect();
            let names_a_file = expected
                .iter()
                .all(|name| !name.iter().any(|b| NOT_IN_A_NAME.contains(b)));
            let path = uri.to_file_path();
            prop_assert_eq!(path.is_ok(), names_a_file, "{} gave {:?}", s, path);
            if let Ok(path) = path {
                prop_assert!(!has_dot_component(&path), "{} denotes {:?}", s, path);
                let components: Vec<Vec<u8>> = path
                    .components()
                    .filter(|c| matches!(
                        c,
                        std::path::Component::Normal(_)
                            | std::path::Component::CurDir
                            | std::path::Component::ParentDir
                    ))
                    .map(|c| c.as_os_str().as_encoded_bytes().to_vec())
                    .collect();
                prop_assert_eq!(components, expected, "{} denotes {:?}", s, path);
            }
        }

        /// Any absolute path has a URI, and it decodes to the path `url`
        /// decodes from its own spelling once re-parsed (as it is when the
        /// URI crosses the wire), so dot segments come back resolved.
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
            prop_assert_eq!(uri.to_file_path(), reparsed.to_file_path());
            prop_assert_eq!(decoded(uri.as_str()), decoded(reference.as_str()));
        }

        /// Every string `url` parses becomes a URI denoting the same bytes.
        ///
        /// The host is compared decoded, like the path: `url` keeps a
        /// non-special scheme's host opaque, neither decoding nor encoding
        /// characters RFC 3986 forbids in a `reg-name`, so ``x-y://`0`` has
        /// host `` `0 `` and its respelling `x-y://%600` has host `%600`.
        #[test]
        fn parse_is_total_over_url(s in "(https?|file|ftp|x-y):(//([a-z0-9.@:]|\\PC){0,10}/)?\\PC{0,32}") {
            let Ok(reference) = url::Url::parse(&s) else {
                return Ok(());
            };
            let uri = Uri::parse(&s).expect("url accepted the string");
            prop_assert_eq!(decoded(uri.as_str()), decoded(reference.as_str()));
            let back = url::Url::parse(uri.as_str()).expect("respelling still parses");
            prop_assert_eq!(back.scheme(), reference.scheme());
            prop_assert_eq!(back.host_str().map(decoded), reference.host_str().map(decoded));
            prop_assert_eq!(back.port(), reference.port());
            prop_assert_eq!(decoded(back.path()), decoded(reference.path()));
        }
    }
}
