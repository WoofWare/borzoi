//! [`UriExt::parse`] held to what `url` reads, over the URLs whose
//! re-reading a removed segment or a host can move (#766).
//!
//! Its row in the hostile library's table is `not-applicable`: its inputs are
//! URL strings, a grammar no hostile kind describes. The file names a `file:`
//! URI carries are the inputs of `uri.rs`'s own generators.

use lsp_types::Uri;
use proptest::prelude::*;

use super::tests::decoded;
use super::{UriExt as _, UriParseError};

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

/// The components RFC 3986 reads a URI as, decoded as [`reading`] decodes
/// `url`'s. It removes no dot segment, so it is the reading of a URI whose
/// path holds none, as a respelling of a URL with an authority does.
fn rfc_reading(uri: &Uri) -> Reading {
    let authority = uri.authority();
    let userinfo = authority
        .and_then(|authority| authority.userinfo())
        .map(|userinfo| userinfo.as_str());
    let (username, password) = match userinfo {
        None => (Vec::new(), None),
        Some(userinfo) => match userinfo.split_once(':') {
            Some((username, password)) => (decoded(username), Some(decoded(password))),
            None => (decoded(userinfo), None),
        },
    };
    let path = uri.path().as_str();
    Reading {
        scheme: uri
            .scheme()
            .map_or(String::new(), |scheme| scheme.as_str().to_string()),
        username,
        password,
        host: authority.map(|authority| decoded(authority.host().as_str())),
        port: authority
            .and_then(|authority| authority.port())
            .and_then(|port| port.parse().ok()),
        path: decoded(path),
        segments: path
            .strip_prefix('/')
            .map(|segments| segments.split('/').map(decoded).collect()),
        query: uri.query().map(|query| decoded(query.as_str())),
        fragment: uri.fragment().map(|fragment| decoded(fragment.as_str())),
    }
}

/// Whether `back` has no host, and reads as `reference` in every other
/// component, the path segment by segment.
fn loses_only_the_host(back: &url::Url, reference: &url::Url) -> bool {
    let without_host = |url| Reading {
        host: None,
        ..reading(url)
    };
    back.host_str().is_none_or(str::is_empty) && without_host(back) == without_host(reference)
}

/// `Uri::parse` respells `s` as a URI that `url` reads as it reads `s`,
/// or refuses it, and refuses it only with a respelling that denotes, as
/// RFC 3986 reads it ([`rfc_reading`]), what `url` read, and that `url`
/// reads, as it does its own spelling, without the host it read
/// ([`loses_only_the_host`]).
pub(super) fn check_parse(s: &str) -> Result<(), TestCaseError> {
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
            // The one refusal claimed: the respelling denotes, as RFC 3986
            // reads it, what `url` read, a host included, and `url` re-reads
            // it, and its own spelling, without that host and otherwise alike.
            let respelt = spelled.parse::<Uri>();
            prop_assert!(
                respelt
                    .as_ref()
                    .is_ok_and(|respelt| rfc_reading(respelt) == reading(&reference)),
                "{} was refused with {}, which RFC 3986 reads as {:?}",
                s,
                spelled,
                respelt.as_ref().map(rfc_reading)
            );
            prop_assert!(
                reference.host_str().is_some_and(|host| !host.is_empty()),
                "{} was refused, though url read no host in it",
                s
            );
            for (whose, spelling) in [
                ("the respelling", spelled.as_str()),
                ("url's own spelling", reference.as_str()),
            ] {
                let back = url::Url::parse(spelling);
                prop_assert!(
                    back.as_ref()
                        .is_ok_and(|back| loses_only_the_host(back, &reference)),
                    "{} was refused, though url reads {} {} as {:?}",
                    s,
                    whose,
                    spelling,
                    back.map(|back| reading(&back))
                );
            }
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
    /// As [`super::tests`]' `parse_denotes_what_url_reads`, over the URLs whose re-reading
    /// a removed segment or a host can move
    /// ([`url_at_rereading_boundaries`]).
    #[test]
    fn parse_denotes_what_url_reads_at_rereading_boundaries(s in url_at_rereading_boundaries()) {
        check_parse(&s)?;
    }
}
