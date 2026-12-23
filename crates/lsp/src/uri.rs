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
    /// `Err` for a URI of any other scheme, in any case: a `git:` buffer (a
    /// diff view's older revision) or a notebook cell holds other text than
    /// the file of its path (#1285). Beyond that, the rule is `url`'s: `Err`
    /// for a URI without a `/` path or (outside Windows) with a host other
    /// than `localhost`.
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
        // `url` lower-cases the scheme, and its `to_file_path` reads the path
        // of a URL of any scheme.
        if url.scheme() != "file" {
            return Err(());
        }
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

/// The name `uri`'s path ends in, decoded: the last `/`-separated piece of
/// its path as the client spelt it, each `%XX` escape decoded as `url`
/// decodes one. So `App%2Efsproj` is named `App.fsproj`. Every URI has one,
/// of any scheme or authority (`untitled:Untitled-1.fsx` is named
/// `Untitled-1.fsx`), and a path ending in `/` ends in the empty name.
///
/// Dot segments are not removed: a path ending `/..` is named `..`, which,
/// like the empty name `url` would leave there, has no extension and is no
/// name a classifier knows. This names no file on disk
/// ([`UriExt::to_file_path`] does): it is for classifying a URI by its name.
pub(crate) fn file_name(uri: &Uri) -> Vec<u8> {
    let last = uri.path().as_str().rsplit('/').next().unwrap_or("");
    percent_decoded(last).collect()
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
mod reread_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Lenient percent-decoding: the bytes a URI string denotes.
    pub(super) fn decoded(s: &str) -> Vec<u8> {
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
        for (s, spelt) in [
            ("file://!/\\a:", "file://!/a:"),
            ("file://h//C:", "file://h/C:"),
            ("file://h/.//C:", "file://h/C:"),
            ("file://h/a/..//C:", "file://h/C:"),
            ("file://h/%2e//C:/x", "file://h/C:/x"),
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
            assert_eq!(
                Uri::parse(s),
                Err(UriParseError::Reread(spelt.to_string())),
                "{s}"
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

    /// A URI of another scheme names no file, though `url` decodes a path
    /// from each of these (#1285): a `git:` buffer (an older revision in a
    /// diff view) or a notebook cell holds other text than the file of the
    /// same path.
    #[test]
    fn non_file_scheme_with_a_hostless_path_is_refused() {
        let wire = |s: &str| -> Uri {
            serde_json::from_value(serde_json::Value::String(s.to_string())).unwrap()
        };
        for s in [
            "foo:/a/b",
            "vscode-notebook-cell:/a/b.fsx#c",
            "git:/a/b.fs?x",
            "git:/w/A.fs?%7B%22path%22:%22/w/A.fs%22,%22ref%22:%22HEAD%22%7D",
            "x-y:/.//p",
            "x-y://localhost/a",
        ] {
            assert!(
                url::Url::parse(s).unwrap().to_file_path().is_ok(),
                "precondition: url decodes a path from {s}"
            );
            assert_eq!(wire(s).to_file_path(), Err(()), "{s}");
        }
        for s in ["untitled:Untitled-1", "ftp:///a"] {
            assert_eq!(wire(s).to_file_path(), Err(()), "{s}");
        }
        assert_eq!(
            wire("FILE:///a/b.fs").to_file_path(),
            Ok(PathBuf::from("/a/b.fs"))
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

    /// `name` spelt in a URI segment: each byte as it is where RFC 3986
    /// allows that (a `pchar`: unreserved, a sub-delimiter, `:` or `@`),
    /// else escaped (a `%` included, which is a literal one), and where
    /// `escape` says so escaped anyway, in upper- or lower-case hex.
    pub(crate) fn spelt(name: &[u8], escape: &[bool], upper: bool) -> String {
        let pchar = |b: u8| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'-' | b'.'
                        | b'_'
                        | b'~'
                        | b'!'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'('
                        | b')'
                        | b'*'
                        | b'+'
                        | b','
                        | b';'
                        | b'='
                        | b':'
                        | b'@'
                )
        };
        name.iter()
            .zip(escape.iter().copied().chain(std::iter::repeat(false)))
            .map(|(&b, escape)| {
                if !escape && pchar(b) {
                    char::from(b).to_string()
                } else if upper {
                    format!("%{b:02X}")
                } else {
                    format!("%{b:02x}")
                }
            })
            .collect()
    }

    /// A `file:` URI a client sends denotes one path component per segment,
    /// each that segment decoded, or nothing when a segment decodes to a
    /// byte no file name holds.
    ///
    /// The segments are `url`'s parse of the URI, which does WHATWG's
    /// dot-segment removal; what this holds is the layer above it. The URI
    /// is deserialised as the server reads it off the wire, and
    /// `to_file_path` is `Ok` exactly when no segment decodes to a byte in
    /// [`NOT_IN_A_NAME`] and `url` spells the path as `/` and the decoded
    /// segments joined by `/` (a trailing empty segment, a trailing `/`); its
    /// path is then spelt so, byte for byte, and holds no `.` or `..` name,
    /// whatever dot segments the URI spells, however far they climb, and
    /// however a separator is smuggled into a segment. `Ok` carries whether
    /// it denotes a path.
    #[cfg(unix)]
    fn check_client_file_uri(s: &str) -> Result<bool, TestCaseError> {
        let uri: Uri = serde_json::from_value(serde_json::Value::String(s.to_string()))
            .expect("a file URI built from RFC 3986 segments is a URI");
        let reference = url::Url::parse(s).expect("a URI is a URL");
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
        prop_assert_eq!(
            path.is_ok(),
            names_a_file && url_joins,
            "{} gave {:?}",
            s,
            path
        );
        if let Ok(path) = &path {
            let spelt = path.as_os_str().as_encoded_bytes();
            prop_assert_eq!(spelt, joined.as_slice(), "{} denotes {:?}", s, path);
            prop_assert!(!has_dot_name(path), "{} denotes {:?}", s, path);
        }
        Ok(path.is_ok())
    }

    /// The command that regenerates the `client_file_uri_names` census's
    /// manifest.
    #[cfg(unix)]
    const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
         uri::tests::every_hostile_name_in_a_file_uri_denotes_its_segments";

    /// Every hostile file name (`borzoi_oracle_harness::hostile::name`), and
    /// its twin, with each extension of [`server`](crate::server)'s
    /// classifiers, spelt in a `file:` URI with every byte escaped and with
    /// only the bytes RFC 3986 needs escaped, as the last segment, as a
    /// directory followed by another name, and as a directory followed by
    /// `..` and another name, holds to [`check_client_file_uri`]. The last
    /// position reaches the decoding only for a name `url` keeps as a
    /// segment there: WHATWG removes `name/..` as it parses, so for most
    /// names it holds `url`'s dot-segment removal to the property.
    #[cfg(unix)]
    #[test]
    fn every_hostile_name_in_a_file_uri_denotes_its_segments() {
        use borzoi_oracle_harness::hostile::{coverage, name};
        use std::collections::BTreeSet;
        let census = coverage::open(file!(), "client_file_uri_names", &[]);
        let mut failures = Vec::new();
        for ext in [".fs", ".fsproj", ".dll", ".md"] {
            let plain = name::Name {
                parts: name::PLAIN,
                twin: None,
            };
            let mut names = vec![(plain.render("Lib", ext), BTreeSet::new())];
            for entry in name::alphabet().entries() {
                if !entry.value.varies("Lib", ext) {
                    continue;
                }
                let rendered = std::iter::once(entry.value.render("Lib", ext))
                    .chain(entry.value.twin("Lib", ext));
                names.extend(rendered.map(|r| (r, BTreeSet::from([entry.dimension]))));
            }
            for (name, dimensions) in names {
                let bytes = name.bytes();
                let mut outcome = None;
                for segment in [
                    spelt(bytes, &vec![true; bytes.len()], true),
                    spelt(bytes, &[], false),
                ] {
                    for uri in [
                        format!("file:///p/{segment}"),
                        format!("file:///p/{segment}/B.fs"),
                        format!("file:///p/{segment}/../B.fs"),
                    ] {
                        match check_client_file_uri(&uri) {
                            Ok(denotes) => {
                                outcome.get_or_insert(if denotes { "a path" } else { "refused" });
                            }
                            Err(failure) => failures.push(failure.to_string()),
                        }
                    }
                }
                census.reached(&dimensions, outcome.unwrap_or("failed"));
            }
        }
        assert!(
            failures.is_empty(),
            "{} spellings fail:\n{}",
            failures.len(),
            failures.join("\n")
        );
        census.finish(REGENERATE);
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

    /// An RFC 3986 scheme that is not `file` in any case: the schemes of
    /// buffers a client opens that are no file (a diff view's `git:`, a
    /// notebook cell, an untitled buffer), WHATWG's special schemes, near
    /// misses of `file`, and any other.
    fn non_file_scheme() -> impl Strategy<Value = String> {
        prop_oneof![
            prop::sample::select(vec![
                "git",
                "vscode-notebook-cell",
                "untitled",
                "vscode-remote",
                "foo",
                "x-y",
                "http",
                "https",
                "ftp",
                "ws",
                "wss",
                "files",
                "fil",
                "file+x",
                "file.",
                "File1",
            ])
            .prop_map(str::to_string),
            "[a-zA-Z][a-zA-Z0-9+.-]{0,8}",
        ]
        .prop_filter("not the file scheme", |scheme| {
            !scheme.eq_ignore_ascii_case("file")
        })
    }

    /// What follows a URI's scheme and `:`: a path of [`uri_segment`]s that
    /// is host-less (spelt with `/.` before it if it starts with an empty
    /// segment, so that is not read as an authority), after an authority, or
    /// opaque (not starting with `/`); then perhaps a query and a fragment.
    fn after_scheme() -> impl Strategy<Value = String> {
        let path = prop_oneof![
            prop::collection::vec(uri_segment(), 1..6).prop_map(|segments| {
                let path = format!("/{}", segments.join("/"));
                if path.starts_with("//") {
                    format!("/.{path}")
                } else {
                    path
                }
            }),
            (
                prop::sample::select(vec!["", "localhost", "LOCALHOST", "h", "127.0.0.1"]),
                prop::collection::vec(uri_segment(), 0..6),
            )
                .prop_map(|(host, segments)| {
                    segments.iter().fold(format!("//{host}"), |mut s, segment| {
                        s.push('/');
                        s.push_str(segment);
                        s
                    })
                }),
            (
                "[A-Za-z0-9-]{1,8}",
                prop::collection::vec(uri_segment(), 0..3)
            )
                .prop_map(|(first, segments)| {
                    segments.iter().fold(first, |mut s, segment| {
                        s.push('/');
                        s.push_str(segment);
                        s
                    })
                }),
        ];
        let component = prop_oneof![
            "[a-zA-Z0-9=&/?:@.-]{0,8}",
            Just("%7B%22path%22:%22/a/b.fs%22,%22ref%22:%22HEAD%22%7D".to_string()),
        ];
        (
            path,
            prop::option::of(component.clone()),
            prop::option::of(component),
        )
            .prop_map(|(path, query, fragment)| {
                let mut s = path;
                if let Some(query) = query {
                    s.push('?');
                    s.push_str(&query);
                }
                if let Some(fragment) = fragment {
                    s.push('#');
                    s.push_str(&fragment);
                }
                s
            })
    }

    proptest! {
        /// [`check_client_file_uri`] over generated URIs: segments of
        /// [`uri_segment`], one of which, in one case in
        /// `hostile::RATE`, is a hostile file name
        /// (`borzoi_oracle_harness::hostile::name`, or its twin) spelt with
        /// the escapes [`spelt`] chooses.
        #[cfg(unix)]
        #[test]
        fn client_file_uri_denotes_one_component_per_segment(
            mut segments in prop::collection::vec(uri_segment(), 1..8),
            trailing_slash in any::<bool>(),
            hostile in (any::<u64>(), any::<usize>(), any::<bool>(), any::<bool>(), any::<u64>()),
        ) {
            use borzoi_oracle_harness::hostile::{self, name};
            let (entropy, at, twin, upper, escapes) = hostile;
            if hostile::mixes(entropy) {
                let entry = name::alphabet().pick(entropy);
                let rendered = entry.value.render("Lib", ".fs");
                let rendered = if twin {
                    entry.value.twin("Lib", ".fs").unwrap_or(rendered)
                } else {
                    rendered
                };
                let bytes = rendered.bytes();
                let escape: Vec<bool> =
                    (0..bytes.len()).map(|i| escapes >> (i % 64) & 1 == 1).collect();
                let at = at % segments.len();
                segments[at] = spelt(bytes, &escape, upper);
            }
            let mut s = segments.iter().fold(String::from("file://"), |mut s, segment| {
                s.push('/');
                s.push_str(segment);
                s
            });
            if trailing_slash {
                s.push('/');
            }
            check_client_file_uri(&s)?;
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

        /// A URI whose scheme is not `file`, in any case, names no file,
        /// whatever follows the scheme: a host-less path (as `/` and the
        /// segments, or `/.` before a path starting with an empty segment),
        /// an authority (empty, `localhost`, or another host), or an opaque
        /// path; a query and a fragment or not.
        #[test]
        fn non_file_scheme_names_no_file(
            scheme in non_file_scheme(),
            rest in after_scheme(),
        ) {
            let s = format!("{scheme}:{rest}");
            let uri: Uri = serde_json::from_value(serde_json::Value::String(s.clone()))
                .expect("a generated URI is a URI");
            prop_assert_eq!(uri.to_file_path(), Err(()), "{}", s);
        }

        /// The scheme is case-insensitive: a URI whose scheme is `file` in
        /// any case denotes what the lower-case spelling does.
        #[test]
        fn file_scheme_is_case_insensitive(
            scheme in "[fF][iI][lL][eE]",
            rest in after_scheme(),
        ) {
            let wire = |s: String| -> Uri {
                serde_json::from_value(serde_json::Value::String(s))
                    .expect("a generated URI is a URI")
            };
            prop_assert_eq!(
                wire(format!("{scheme}:{rest}")).to_file_path(),
                wire(format!("file:{rest}")).to_file_path(),
                "{}", rest
            );
        }

        /// A string `url` parses becomes a URI denoting the same components,
        /// or is refused only where `url` reads that URI and its own
        /// spelling without the host it read
        /// ([`super::reread_tests::check_parse`]).
        #[test]
        fn parse_denotes_what_url_reads(s in "(https?|file|ftp|x-y):(//([a-z0-9.@:]|\\PC){0,10}/)?\\PC{0,32}") {
            super::reread_tests::check_parse(&s)?;
        }
    }
}
