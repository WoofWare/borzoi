//! Find and decompress the F# resources embedded in an assembly.
//!
//! An assembly built with `fsc --standalone` can include signatures from
//! several dependencies. Use the assembly name after the resource prefix
//! to select the signature that describes the host itself.

use crate::view::{FSharpResource, ResourceKind};

/// Maximum inflated size of one raw-deflate payload. F# signature pickles and
/// embedded PDB/source blobs are compiler metadata, not user data; real payloads
/// are small enough that a 64 MiB single-resource ceiling leaves substantial
/// headroom while preventing deflate bombs from allocating until process abort.
pub(crate) const MAX_DEFLATE_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Split a recognised resource name into its kind and assembly name.
/// For example, `FSharpSignatureData.My.Lib` gives `SignatureData`
/// and `"My.Lib"`. Return `None` for an unrecognised prefix.
pub(crate) fn classify_fsharp_resource(name: &str) -> Option<(ResourceKind, &str)> {
    const TABLE: &[(&str, ResourceKind)] = &[
        // Compressed-secondary (longest)
        (
            "FSharpSignatureCompressedDataB.",
            ResourceKind::SignatureCompressedDataB,
        ),
        (
            "FSharpOptimizationCompressedDataB.",
            ResourceKind::OptimizationCompressedDataB,
        ),
        // Compressed-primary
        (
            "FSharpSignatureCompressedData.",
            ResourceKind::SignatureCompressedData,
        ),
        (
            "FSharpOptimizationCompressedData.",
            ResourceKind::OptimizationCompressedData,
        ),
        // Uncompressed-secondary
        ("FSharpSignatureDataB.", ResourceKind::SignatureDataB),
        ("FSharpOptimizationDataB.", ResourceKind::OptimizationDataB),
        // Uncompressed-primary
        ("FSharpSignatureData.", ResourceKind::SignatureData),
        ("FSharpOptimizationData.", ResourceKind::OptimizationData),
        // FSharp.Core-only (no `Data` token in the prefix)
        (
            "FSharpSignatureInfo.",
            ResourceKind::SignatureDataFSharpCore,
        ),
        (
            "FSharpOptimizationInfo.",
            ResourceKind::OptimizationDataFSharpCore,
        ),
    ];
    for (prefix, kind) in TABLE {
        if let Some(rest) = name.strip_prefix(prefix) {
            return Some((*kind, rest));
        }
    }
    None
}

/// Whether a resource kind is deflate-compressed on the wire.
pub(crate) fn is_compressed_kind(kind: ResourceKind) -> bool {
    matches!(
        kind,
        ResourceKind::SignatureCompressedData
            | ResourceKind::SignatureCompressedDataB
            | ResourceKind::OptimizationCompressedData
            | ResourceKind::OptimizationCompressedDataB
    )
}

/// Decompress a raw deflate stream without a gzip or zlib header.
/// Return an error if the output exceeds [`MAX_DEFLATE_OUTPUT_BYTES`].
pub(crate) fn decompress_deflate(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    decompress_deflate_limited(bytes, MAX_DEFLATE_OUTPUT_BYTES)
}

/// Decompress a raw deflate stream and check the result against the
/// length declared by the enclosing format. Reject a length greater
/// than [`MAX_DEFLATE_OUTPUT_BYTES`] before reading the stream.
pub(crate) fn decompress_deflate_exact(
    bytes: &[u8],
    expected_output_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    if expected_output_bytes > MAX_DEFLATE_OUTPUT_BYTES {
        return Err(deflate_limit_error(expected_output_bytes));
    }

    let out = decompress_deflate_limited(bytes, expected_output_bytes)?;
    if out.len() != expected_output_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            format!(
                "deflate output was {} bytes, expected {expected_output_bytes}",
                out.len()
            ),
        ));
    }
    Ok(out)
}

/// Decompress a raw deflate stream, accepting at most `max_output_bytes`
/// bytes of output.
pub(crate) fn decompress_deflate_limited(
    bytes: &[u8],
    max_output_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    use flate2::read::DeflateDecoder;
    use std::io::Read;

    let mut out = Vec::new();
    DeflateDecoder::new(bytes)
        .take(read_take_limit(max_output_bytes))
        .read_to_end(&mut out)?;
    if out.len() > max_output_bytes {
        return Err(deflate_limit_error(max_output_bytes));
    }
    Ok(out)
}

fn read_take_limit(max_output_bytes: usize) -> u64 {
    max_output_bytes
        .checked_add(1)
        .map(|n| n as u64)
        .unwrap_or(u64::MAX)
}

fn deflate_limit_error(limit: usize) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("deflate output exceeded the limit of {limit} bytes"),
    )
}

/// Find the host assembly's primary F# signature, if present.
/// This includes the special resource name used by `FSharp.Core`.
/// Use [`b_stream_signature_resource_for_host`] for the extra annotations.
pub(crate) fn primary_signature_resource_for_host<'a>(
    resources: &'a [FSharpResource],
    host_name: &str,
) -> Option<&'a FSharpResource> {
    resources
        .iter()
        .find(|r| is_primary_signature_kind(r.kind) && resource_suffix_equals(&r.name, host_name))
}

/// Find the host's optional secondary signature. F# 9 and later use this
/// resource for nullness annotations and extra type parameter constraints.
pub(crate) fn b_stream_signature_resource_for_host<'a>(
    resources: &'a [FSharpResource],
    host_name: &str,
) -> Option<&'a [u8]> {
    resources
        .iter()
        .find(|r| is_secondary_signature_kind(r.kind) && resource_suffix_equals(&r.name, host_name))
        .map(|r| r.payload.as_slice())
}

/// Does this assembly contain a primary signature besides the host's
/// ([`primary_signature_resource_for_host`])? F# reads all of them. If so, the
/// host's alone cannot account for all the types in the assembly. Different
/// signatures can even declare the same name.
///
/// Another one is usually that of a dependency (`fsc --standalone`). But a
/// project can also embed a file under the resource name of its own signature.
pub(crate) fn other_signature_data_present(resources: &[FSharpResource], host_name: &str) -> bool {
    let primary = resources
        .iter()
        .filter(|r| is_primary_signature_kind(r.kind));
    let host = primary_signature_resource_for_host(resources, host_name);
    primary.count() > usize::from(host.is_some())
}

fn is_primary_signature_kind(kind: ResourceKind) -> bool {
    matches!(
        kind,
        ResourceKind::SignatureData
            | ResourceKind::SignatureCompressedData
            | ResourceKind::SignatureDataFSharpCore
    )
}

fn is_secondary_signature_kind(kind: ResourceKind) -> bool {
    matches!(
        kind,
        ResourceKind::SignatureDataB | ResourceKind::SignatureCompressedDataB
    )
}

/// Check the complete assembly name, including any dots. For example,
/// `FSharpSignatureData.FsLexYacc.Runtime` belongs to `FsLexYacc.Runtime`.
fn resource_suffix_equals(resource_name: &str, host_name: &str) -> bool {
    classify_fsharp_resource(resource_name).is_some_and(|(_, suffix)| suffix == host_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F# reads every primary signature in an assembly, whatever its name and whether it is
    /// compressed.
    #[test]
    fn any_primary_signature_besides_the_hosts_is_another() {
        for (names, other) in [
            (&["FSharpSignatureData.Lib"][..], false),
            (
                &[
                    "FSharpSignatureCompressedData.Lib",
                    "FSharpSignatureCompressedDataB.Lib",
                    "FSharpOptimizationData.Lib",
                ],
                false,
            ),
            (
                &["FSharpSignatureData.Lib", "FSharpSignatureData.Dependency"],
                true,
            ),
            (&["FSharpSignatureData.Dependency"], true),
            (
                &[
                    "FSharpSignatureData.Lib",
                    "FSharpSignatureCompressedData.Lib",
                ],
                true,
            ),
            (
                &["FSharpSignatureData.Lib", "FSharpSignatureData.Lib"],
                true,
            ),
        ] {
            let resources = names.iter().map(|name| {
                let (kind, _) = classify_fsharp_resource(name).expect("an F# resource");
                FSharpResource {
                    name: name.to_string(),
                    kind,
                    payload: Vec::new(),
                }
            });
            let resources: Vec<FSharpResource> = resources.collect();
            let found = other_signature_data_present(&resources, "Lib");
            assert_eq!(found, other, "{names:?}");
        }
    }

    fn deflate(bytes: &[u8]) -> Vec<u8> {
        use flate2::{Compression, write::DeflateEncoder};
        use std::io::Write;

        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn capped_deflate_allows_output_at_the_limit() {
        let compressed = deflate(&[0u8; 32]);
        let out = decompress_deflate_limited(&compressed, 32).unwrap();
        assert_eq!(out, [0u8; 32]);
    }

    #[test]
    fn capped_deflate_rejects_output_past_the_limit() {
        let compressed = deflate(&[0u8; 32]);
        let err = decompress_deflate_limited(&compressed, 31).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn exact_deflate_rejects_declared_size_past_the_global_limit() {
        let compressed = deflate(&[]);
        let err = decompress_deflate_exact(&compressed, MAX_DEFLATE_OUTPUT_BYTES + 1).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn exact_deflate_rejects_stream_longer_than_declared_size() {
        let compressed = deflate(&[0u8; 32]);
        let err = decompress_deflate_exact(&compressed, 31).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    type Outcome = Result<Vec<u8>, (std::io::ErrorKind, String)>;

    fn outcome(result: std::io::Result<Vec<u8>>) -> Outcome {
        result.map_err(|e| (e.kind(), e.to_string()))
    }

    fn limit_error(limit: usize) -> Outcome {
        Err((
            std::io::ErrorKind::InvalidData,
            format!("deflate output exceeded the limit of {limit} bytes"),
        ))
    }

    /// A payload whose neighbouring bytes differ, so a truncated, padded or
    /// shifted copy of it is not equal to it.
    fn payload(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 + 1).collect()
    }

    /// The payload lengths every grid below runs: the empty and single-byte
    /// payloads, and each side of 32.
    const LENGTHS: [usize; 5] = [0, 1, 31, 32, 33];

    /// Each cap a grid pairs with a payload of `len` bytes: one short of it,
    /// equal to it, one past it, zero, and `usize::MAX` (where the read bound
    /// `cap + 1` overflows).
    fn caps_around(len: usize) -> Vec<usize> {
        let mut caps = vec![0, len, len + 1, usize::MAX];
        caps.extend(len.checked_sub(1));
        caps
    }

    /// `decompress_deflate_limited` returns the payload when it is no longer
    /// than the cap, and the limit error naming the cap otherwise.
    #[test]
    fn capped_deflate_returns_the_payload_exactly_when_it_fits_the_cap() {
        for len in LENGTHS {
            let bytes = payload(len);
            let compressed = deflate(&bytes);
            for cap in caps_around(len) {
                let expected = if len <= cap {
                    Ok(bytes.clone())
                } else {
                    limit_error(cap)
                };
                assert_eq!(
                    outcome(decompress_deflate_limited(&compressed, cap)),
                    expected,
                    "payload of {len} bytes, cap {cap}"
                );
            }
        }
    }

    /// `flate2`'s input buffer: the decoder is handed the input this many
    /// bytes at a time.
    const INPUT_BUFFER: usize = 32 * 1024;

    /// Deflate blocks, written bit by bit, least significant bit first.
    #[derive(Default)]
    struct Bits(Vec<bool>);

    impl Bits {
        fn push(&mut self, value: u32, width: u32) {
            self.0.extend((0..width).map(|i| value >> i & 1 == 1));
        }

        fn align(&mut self) {
            while !self.0.len().is_multiple_of(8) {
                self.0.push(false);
            }
        }

        /// A non-final fixed-Huffman block holding only its end-of-block
        /// code: 10 bits, no output.
        fn empty_fixed_block(&mut self) {
            self.push(0, 1); // BFINAL
            self.push(1, 2); // BTYPE = 01
            self.push(0, 7); // end of block (code 256 is seven zero bits)
        }

        /// A non-final stored block: a 3-bit header, padding to a byte
        /// boundary, LEN and NLEN, then `data`.
        fn stored_block(&mut self, data: &[u8]) {
            self.push(0, 1); // BFINAL
            self.push(0, 2); // BTYPE = 00
            self.align();
            let len = u16::try_from(data.len()).unwrap();
            self.push(u32::from(len), 16);
            self.push(u32::from(!len), 16);
            for &b in data {
                self.push(u32::from(b), 8);
            }
        }

        fn bytes(mut self) -> Vec<u8> {
            self.align();
            self.0
                .chunks(8)
                .map(|bits| {
                    bits.iter()
                        .rev()
                        .fold(0u8, |byte, &bit| byte << 1 | u8::from(bit))
                })
                .collect()
        }
    }

    /// A raw-deflate stream whose first [`INPUT_BUFFER`] bytes decode to
    /// exactly `payload(output)`, followed by a final block of the reserved
    /// type 3, which no decoder accepts, as the first byte of the second
    /// buffer. Empty blocks before the payload's stored block pad the first
    /// buffer to its exact length: empty stored blocks take 5 bytes each, and
    /// empty fixed-Huffman blocks (10 bits) shift the byte count by the other
    /// residues. Searched, not computed, and checked by the caller.
    fn payload_then_reserved_block(output: usize) -> Vec<u8> {
        for fixed_before in 0..8 {
            for fixed_after in 0..8 {
                let build = |stored_padding: usize| {
                    let mut bits = Bits::default();
                    for _ in 0..stored_padding {
                        bits.stored_block(&[]);
                    }
                    for _ in 0..fixed_before {
                        bits.empty_fixed_block();
                    }
                    bits.stored_block(&[]);
                    for _ in 0..fixed_after {
                        bits.empty_fixed_block();
                    }
                    bits.stored_block(&payload(output));
                    bits.bytes()
                };
                let unpadded = build(0).len();
                let Some(short) = INPUT_BUFFER.checked_sub(unpadded) else {
                    continue;
                };
                if short % 5 == 0 {
                    let mut stream = build(short / 5);
                    assert_eq!(stream.len(), INPUT_BUFFER);
                    // BFINAL = 1, BTYPE = 11.
                    stream.push(0b0000_0111);
                    return stream;
                }
            }
        }
        panic!("no padding fills the first input buffer for an output of {output} bytes");
    }

    /// `flate2` itself, read to the end: the reference for a stream's own
    /// decoder error.
    fn reference_inflate(stream: &[u8]) -> Outcome {
        use std::io::Read;
        let mut out = Vec::new();
        outcome(
            flate2::read::DeflateDecoder::new(stream)
                .read_to_end(&mut out)
                .map(|_| out),
        )
    }

    /// The decoder is read for at most `cap + 1` bytes of output: past the
    /// cap, but no further. Each stream's first input buffer decodes to
    /// `output` bytes and its second starts with a reserved block, so the
    /// decoder decodes the reserved block, and fails, only when it is asked
    /// for byte `output + 1`: before that it has output still to give from the
    /// first buffer. A cap of `output - 1` (read bound `output`) therefore
    /// ends in the limit error, and a cap of `output` (read bound
    /// `output + 1`) in the decoder's own error, the same one `flate2` gives
    /// reading the stream to its end. The grid runs both sides at the empty
    /// cap and across the range of a buffer.
    #[test]
    fn capped_deflate_stops_reading_one_byte_past_the_cap() {
        // The largest output leaves room for the two stored-block headers.
        for output in [1, 2, 3, 31, 32, 33, 1000, INPUT_BUFFER - 10] {
            let stream = payload_then_reserved_block(output);
            // The fixture's premises, from `flate2` alone: the first buffer
            // decodes to the payload, and the whole stream is rejected.
            let first_buffer = {
                use std::io::Read;
                let mut out = vec![0; output];
                flate2::read::DeflateDecoder::new(&stream[..INPUT_BUFFER])
                    .read_exact(&mut out)
                    .unwrap();
                out
            };
            assert_eq!(first_buffer, payload(output), "output {output}");
            let decoder_error = reference_inflate(&stream);
            assert!(
                decoder_error.is_err() && decoder_error != limit_error(usize::MAX),
                "output {output}: flate2 must reject the reserved block, got {decoder_error:?}"
            );

            assert_eq!(
                outcome(decompress_deflate_limited(&stream, output - 1)),
                limit_error(output - 1),
                "output {output}, cap {}: the read must stop inside the first buffer",
                output - 1
            );
            for cap in [output, usize::MAX] {
                assert_eq!(
                    outcome(decompress_deflate_limited(&stream, cap)),
                    decoder_error,
                    "output {output}, cap {cap}: the read must go on into the reserved block"
                );
            }
        }
    }

    #[test]
    fn read_take_limit_is_one_past_the_cap_and_saturates() {
        assert_eq!(read_take_limit(0), 1);
        assert_eq!(read_take_limit(31), 32);
        assert_eq!(
            read_take_limit(MAX_DEFLATE_OUTPUT_BYTES),
            MAX_DEFLATE_OUTPUT_BYTES as u64 + 1
        );
        // Past `u32::MAX`, where a narrowing conversion would wrap.
        let past_u32 = usize::try_from(u32::MAX).unwrap();
        assert_eq!(read_take_limit(past_u32), u64::from(u32::MAX) + 1);
        assert_eq!(read_take_limit(usize::MAX - 1), usize::MAX as u64);
        assert_eq!(read_take_limit(usize::MAX), u64::MAX);
    }

    /// `decompress_deflate_exact` returns the payload when its length is the
    /// declared one, the limit error naming the declaration when the payload is
    /// longer, and `UnexpectedEof` when it is shorter.
    #[test]
    fn exact_deflate_returns_the_payload_exactly_when_it_has_the_declared_length() {
        for len in LENGTHS {
            let bytes = payload(len);
            let compressed = deflate(&bytes);
            let mut declarations = vec![len, len + 1];
            declarations.extend(len.checked_sub(1));
            for declared in declarations {
                let expected = match len.cmp(&declared) {
                    std::cmp::Ordering::Equal => Ok(bytes.clone()),
                    std::cmp::Ordering::Greater => limit_error(declared),
                    std::cmp::Ordering::Less => Err((
                        std::io::ErrorKind::UnexpectedEof,
                        format!("deflate output was {len} bytes, expected {declared}"),
                    )),
                };
                assert_eq!(
                    outcome(decompress_deflate_exact(&compressed, declared)),
                    expected,
                    "payload of {len} bytes, declared {declared}"
                );
            }
        }
    }

    /// The global ceiling on a declaration, [`MAX_DEFLATE_OUTPUT_BYTES`]
    /// whatever its value (which no test here pins), from both sides: one
    /// past it is refused with the limit error naming the declaration,
    /// whatever the stream holds, and the ceiling itself reaches the decoder,
    /// whose empty output then falls short of the declaration. (Whether the
    /// decoder runs before the refusal is not observable here: only the
    /// result is.)
    #[test]
    fn exact_deflate_declaration_ceiling_is_inclusive() {
        let empty = deflate(&[]);
        assert_eq!(
            outcome(decompress_deflate_exact(
                &empty,
                MAX_DEFLATE_OUTPUT_BYTES + 1
            )),
            limit_error(MAX_DEFLATE_OUTPUT_BYTES + 1)
        );
        // Not a deflate stream at all: the declaration's error, not the
        // decoder's, is the one reported.
        assert_eq!(
            outcome(decompress_deflate_exact(
                &[0b0000_0111],
                MAX_DEFLATE_OUTPUT_BYTES + 1
            )),
            limit_error(MAX_DEFLATE_OUTPUT_BYTES + 1)
        );
        assert_eq!(
            outcome(decompress_deflate_exact(&empty, MAX_DEFLATE_OUTPUT_BYTES)),
            Err((
                std::io::ErrorKind::UnexpectedEof,
                format!("deflate output was 0 bytes, expected {MAX_DEFLATE_OUTPUT_BYTES}"),
            ))
        );
    }

    /// The ceiling from the payload's side: a payload of exactly
    /// [`MAX_DEFLATE_OUTPUT_BYTES`], declared at that length, decodes whole.
    #[test]
    fn exact_deflate_returns_a_payload_as_long_as_the_ceiling() {
        let compressed = deflate(&vec![0u8; MAX_DEFLATE_OUTPUT_BYTES]);
        let out = decompress_deflate_exact(&compressed, MAX_DEFLATE_OUTPUT_BYTES).unwrap();
        assert_eq!(out.len(), MAX_DEFLATE_OUTPUT_BYTES);
        assert!(out.iter().all(|&b| b == 0));
    }
}
