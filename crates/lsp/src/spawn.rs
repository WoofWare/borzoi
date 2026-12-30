//! Start child processes with shared limits. Use [`BoundedCommand`] for commands that
//! need a deadline. The server and its test harnesses use [`borzoi_spawn`] so that
//! launches in different crates can't accidentally share open descriptors.

pub use borzoi_spawn::{
    BoundedCommand, ChildFailure, default_timeout, frame, in_thread, output_serialised,
    spawn_serialised, status_serialised,
};
