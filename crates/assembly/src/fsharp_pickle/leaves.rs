//! Tiny leaf decoders that didn't deserve their own module.
//!
//! - `u_kind`   — typar binder kind (Type vs Measure), single byte.
//!   `TypedTreePickle.fs:2060-2064`.
//! - `u_xmldoc` — `u_array u_string`, returning the string-table
//!   indices verbatim (the `range0` is discarded — cross-CCU views do
//!   not carry source positions). `:1918`.

use crate::error::ImportError;
use crate::fsharp_pickle::model::{PickledXmlDoc, TyparKind};
use crate::fsharp_pickle::reader::PickleReader;

/// `u_kind` (`TypedTreePickle.fs:2060-2064`): single byte tag.
pub(crate) fn read_kind(reader: &mut PickleReader<'_>) -> Result<TyparKind, ImportError> {
    let tag = reader.read_byte("u_kind tag")?;
    match tag {
        0 => Ok(TyparKind::Type),
        1 => Ok(TyparKind::Measure),
        other => Err(ImportError::UnsupportedPickleTag {
            context: "u_kind tag",
            tag: u32::from(other),
        }),
    }
}

/// `u_xmldoc` (`:1918`): `u_array u_string`. Stores the string-table
/// indices rather than resolved strings — callers that need the actual
/// lines look them up against the pickled header's strings table.
pub(crate) fn read_xmldoc(reader: &mut PickleReader<'_>) -> Result<PickledXmlDoc, ImportError> {
    let lines = reader.read_array("u_xmldoc lines", |r| {
        r.read_string_index("u_xmldoc line index")
    })?;
    Ok(PickledXmlDoc { lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_type_and_measure() {
        let mut r = PickleReader::new(&[0u8]);
        assert_eq!(read_kind(&mut r).unwrap(), TyparKind::Type);

        let mut r = PickleReader::new(&[1u8]);
        assert_eq!(read_kind(&mut r).unwrap(), TyparKind::Measure);
    }

    #[test]
    fn kind_rejects_unknown_tag() {
        let mut r = PickleReader::new(&[2u8]);
        match read_kind(&mut r) {
            Err(ImportError::UnsupportedPickleTag {
                context: "u_kind tag",
                tag: 2,
            }) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn xmldoc_empty() {
        let strings: Vec<String> = vec![];
        let pubpaths: Vec<Vec<u32>> = vec![];
        let mut r = PickleReader::new(&[0u8]);
        r.attach_tables(&strings, &pubpaths);
        let doc = read_xmldoc(&mut r).unwrap();
        assert!(doc.lines.is_empty());
    }

    #[test]
    fn xmldoc_carries_indices() {
        let strings = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let pubpaths: Vec<Vec<u32>> = vec![];
        // length 2, then indices 0 and 2.
        let bytes = [2u8, 0, 2];
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        let doc = read_xmldoc(&mut r).unwrap();
        assert_eq!(doc.lines, vec![0, 2]);
    }

    /// `u_kind` over every byte: `0` and `1` are the two kinds, every other
    /// byte is an unknown tag reported as itself, and the tag is one raw
    /// byte, so the byte after it is left unread whatever the tag's high bit.
    #[test]
    fn kind_reads_one_raw_byte_for_every_tag() {
        for tag in 0..=0xFFu8 {
            let bytes = [tag, 0x00];
            let mut r = PickleReader::new(&bytes);
            let expected = match tag {
                0 => Ok(TyparKind::Type),
                1 => Ok(TyparKind::Measure),
                other => Err(ImportError::UnsupportedPickleTag {
                    context: "u_kind tag",
                    tag: u32::from(other),
                }),
            };
            assert_eq!(read_kind(&mut r), expected, "tag {tag:#04x}");
            assert_eq!(r.remaining(), 1, "tag {tag:#04x}");
        }
        let mut r = PickleReader::new(&[]);
        assert_eq!(
            read_kind(&mut r),
            Err(ImportError::UnexpectedEndOfStream {
                context: "u_kind tag"
            })
        );
    }

    /// The pickle's compressed unsigned integer, as `p_int32` writes it:
    /// one byte up to `0x7F`, two (`0x80 | hi`, `lo`) up to `0x3FFF`, else
    /// `0xFF` and four little-endian bytes.
    fn p_int32(n: u32, out: &mut Vec<u8>) {
        if n <= 0x7F {
            out.push(n as u8);
        } else if n <= 0x3FFF {
            out.push(0x80 | (n >> 8) as u8);
            out.push(n as u8);
        } else {
            out.push(0xFF);
            out.extend(n.to_le_bytes());
        }
    }

    /// `u_xmldoc` against a model: the line indices as written, when each is
    /// below the strings table's length, and otherwise the dangling
    /// reference of the first that is not, for tables of 1, 128 and 129
    /// entries and line lists of up to three indices drawn from each side of
    /// the table's end and of the compressed integer's 1-, 2- and 5-byte
    /// forms. The read stops after the last index, or after the first
    /// dangling one, leaving the byte after the doc unread.
    #[test]
    fn xmldoc_reads_indices_below_the_table_and_rejects_the_first_past_it() {
        let pubpaths: Vec<Vec<u32>> = vec![];
        for table_len in [1u32, 128, 129] {
            let strings: Vec<String> = (0..table_len).map(|i| i.to_string()).collect();
            let mut values = vec![0, table_len - 1, table_len, table_len + 1];
            values.extend([0x7F, 0x80, 0x3FFF, 0x4000, u32::MAX]);
            values.sort_unstable();
            values.dedup();
            let mut docs: Vec<Vec<u32>> = vec![vec![]];
            for &a in &values {
                docs.push(vec![a]);
                for &b in &values {
                    docs.push(vec![a, b]);
                    for &c in &values {
                        docs.push(vec![a, b, c]);
                    }
                }
            }
            for lines in docs {
                let mut bytes = Vec::new();
                p_int32(u32::try_from(lines.len()).unwrap(), &mut bytes);
                // Where the read stops: after the last index, or after the
                // first dangling one.
                let mut stop = None;
                for &line in &lines {
                    p_int32(line, &mut bytes);
                    if line >= table_len && stop.is_none() {
                        stop = Some(bytes.len());
                    }
                }
                let stop = stop.unwrap_or(bytes.len());
                bytes.push(0x2A);
                let mut r = PickleReader::new(&bytes);
                r.attach_tables(&strings, &pubpaths);
                let expected = match lines.iter().find(|&&i| i >= table_len) {
                    None => Ok(PickledXmlDoc {
                        lines: lines.clone(),
                    }),
                    Some(&index) => Err(ImportError::DanglingPickleRef {
                        kind: "string",
                        index,
                    }),
                };
                assert_eq!(
                    read_xmldoc(&mut r),
                    expected,
                    "table of {table_len}, lines {lines:?}"
                );
                assert_eq!(r.pos(), stop, "table of {table_len}, lines {lines:?}");
            }
        }
    }

    #[test]
    fn xmldoc_errors_on_out_of_range_index() {
        let strings = vec!["a".to_string()];
        let pubpaths: Vec<Vec<u32>> = vec![];
        let bytes = [1u8, 5]; // index 5, table has 1 entry
        let mut r = PickleReader::new(&bytes);
        r.attach_tables(&strings, &pubpaths);
        match read_xmldoc(&mut r) {
            Err(ImportError::DanglingPickleRef {
                kind: "string",
                index: 5,
            }) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }
}
