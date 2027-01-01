//! The contract in Rust: messages and Connect services generated from
//! `proto/` by build.rs. Nothing here is written by hand.

// Lints are for the protos (`buf lint`), not for generated code.
#[allow(clippy::all, dead_code, unused_imports, non_camel_case_types)]
mod generated {
    connectrpc::include_generated!();
}

pub use generated::mailgate::v1;
