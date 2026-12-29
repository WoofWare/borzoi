//! Read ordinary test fixtures and files written by NuGet or `dotnet restore`.
//! Use these helpers only when you know the path can't be a named pipe.

// Keep this exception local. Allowing these file reads throughout a test
// module would also allow it to spawn child processes directly.
#![allow(clippy::disallowed_methods)]

use std::path::Path;

/// Read the contents of a test file as bytes.
pub fn read(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    std::fs::read(path)
}

/// Read the contents of a UTF-8 test file.
pub fn read_to_string(path: impl AsRef<Path>) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}
