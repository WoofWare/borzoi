//! Read the signature that the F# compiler embeds in an assembly.
//!
//! The compiler serialises the signature into a resource called a *pickle*.
//! It records details that CLR metadata alone cannot tell you. For example,
//! a type abbreviation such as `type UserId = int` appears in the signature
//! even though the compiler emits no separate CLR type for `UserId`.
//!
//! Use [`unpickle_signature`] to decode the resources for one compilation
//! unit. Start at [`PickledCcu::root_entity`] to explore its declarations.

#[allow(dead_code)]
mod access;
#[allow(dead_code)]
mod attribs;
#[allow(dead_code)]
mod constraints;
#[allow(dead_code)]
mod consts;
#[allow(dead_code)]
mod entity;
#[allow(dead_code)]
mod expr;
mod header;
#[allow(dead_code)]
mod il;
#[allow(dead_code)]
mod leaves;
#[allow(dead_code)]
mod measure;
pub mod model;
#[allow(dead_code)]
mod osgn;
mod reader;
#[allow(dead_code)]
mod repr;
#[allow(dead_code)]
mod typar;
#[allow(dead_code)]
mod types;
#[allow(dead_code)]
mod val;
#[allow(dead_code)]
mod vrefs;

pub use model::{CcuRef, PickledCcu, PickledHeader, PickledNleRef};

use crate::error::ImportError;
use osgn::PhaseOneState;
use reader::PickleReader;

// A debug build can use over 16 KiB per nested entity. The default
// 2 MiB thread stack could overflow before the recursion limit of 1024.
// In measurements, 1024 levels used less than 32 MiB. The test in
// tests/all/fsharp_pickle_fail_loud.rs exercises that depth on each
// toolchain. The OS only commits the pages we touch.
const PICKLE_WALK_STACK_BYTES: usize = 64 * 1024 * 1024;

/// Decode the F# signature of one compilation unit.
///
/// Pass the uncompressed bytes of the primary signature resource as
/// `primary`. For example, for an assembly called `MyLib`, use the
/// payload of `FSharpSignatureData.MyLib` or the decompressed payload
/// of `FSharpSignatureCompressedData.MyLib`.
///
/// Pass the uncompressed bytes of the corresponding `…DataB` resource
/// as `stream_b`, or `None` when it is absent. F# 9 and later use this
/// second resource for nullness annotations and some type parameter
/// constraints.
///
/// The result owns its data. A signature can reference certain values and
/// types without declaring them. See [`model::PickledVals`] and
/// [`model::PickledTycons`] for the cases where a lookup can still fail.
///
/// Returns an [`ImportError`] if the reader encounters malformed or
/// unsupported data, exceeds a decoding limit or cannot start its thread.
pub fn unpickle_signature(
    primary: &[u8],
    stream_b: Option<&[u8]>,
) -> Result<PickledCcu, ImportError> {
    // Use a separate stack even if the caller's thread has very little
    // space left. Report failure to start the thread as an import error
    // and propagate any panic on the caller's thread.
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .name("fsharp-pickle-walk".to_string())
            .stack_size(PICKLE_WALK_STACK_BYTES)
            .spawn_scoped(scope, || unpickle_signature_inner(primary, stream_b))
            .map_err(|e| ImportError::PickleWalkThreadSpawnFailed {
                detail: e.to_string(),
            })?;
        match handle.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

fn unpickle_signature_inner(
    primary: &[u8],
    stream_b: Option<&[u8]>,
) -> Result<PickledCcu, ImportError> {
    // TypedTreePickle.fs calls the header phase 2 because the compiler
    // writes it after serialising the declarations (phase 1). We read it
    // first to get the tables that the declarations refer to.
    let mut header_reader = PickleReader::new_dual(primary, stream_b);
    let header = header::read_header(&mut header_reader)?;
    header_reader.expect_eof("phase 2: trailing bytes after header")?;

    // The header contains a length-prefixed copy of the primary body.
    // The optional B stream already starts at its first annotation.
    let phase1_bytes = header.phase1_bytes.clone();
    let result = {
        let mut phase1_reader = PickleReader::new_dual(&phase1_bytes, stream_b);
        phase1_reader.attach_tables(&header.strings, &header.pubpaths);
        let state = PhaseOneState::new(phase1_reader, &header)?;
        entity::walk_ccu_info(state)?
    };
    Ok(model::PickledCcu {
        header,
        root_entity: result.root_entity,
        compile_time_working_dir: result.compile_time_working_dir,
        uses_quotations: result.uses_quotations,
        tables: result.tables,
    })
}
