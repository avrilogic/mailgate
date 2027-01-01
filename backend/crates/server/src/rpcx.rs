//! What every Connect service shares: the one place that turns errors into
//! Connect codes, and the signed-in actor of a call.

use buffa_types::google::protobuf::Timestamp;
use connectrpc::{ConnectError, ErrorCode, RequestContext};
use mailgate_core::kernel::{Actor, Error, Kind, Result as Checked, Time, Uuid, refusal};

/// A refusal keeps its text; a fault is logged and answered without details.
pub fn to_connect(e: Error) -> ConnectError {
    let (kind, msg) = match e {
        Error::Refusal { kind, msg } => (kind, msg),
        Error::Fault(e) => {
            tracing::error!(error = %e, "request failed");
            return ConnectError::internal("internal error");
        }
    };
    let code = match kind {
        Kind::Invalid => ErrorCode::InvalidArgument,
        Kind::NotFound => ErrorCode::NotFound,
        Kind::Unauthenticated => ErrorCode::Unauthenticated,
        Kind::Forbidden => ErrorCode::PermissionDenied,
        Kind::Exists => ErrorCode::AlreadyExists,
        Kind::Precondition => ErrorCode::FailedPrecondition,
        Kind::Conflict => ErrorCode::Aborted,
        Kind::Exhausted => ErrorCode::ResourceExhausted,
    };
    ConnectError::new(code, msg)
}

/// The signed-in actor. The sign-in interceptor (`account/rpc.rs`) puts it into
/// the extensions and lets no call through without one, so a missing actor is
/// a mistake in the wiring.
pub fn actor(ctx: &RequestContext) -> Result<Actor, ConnectError> {
    ctx.extensions().get::<Actor>().cloned().ok_or_else(|| {
        tracing::error!(path = ctx.path(), "call without an actor");
        ConnectError::internal("internal error")
    })
}

/// Parses an id of a request. What is no id cannot exist.
pub fn id(s: &str) -> Checked<Uuid> {
    Uuid::parse_str(s).map_err(|_| {
        refusal(
            Kind::NotFound,
            format!("there is nothing with the id {s:?}"),
        )
    })
}

/// An id that may be left out.
pub fn optional_id(s: &str) -> Checked<Option<Uuid>> {
    match s {
        "" => Ok(None),
        s => id(s).map(Some),
    }
}

/// An id as the contract writes it; empty for none.
pub fn text(id: Option<Uuid>) -> String {
    id.map(|id| id.to_string()).unwrap_or_default()
}

/// Converts a time.
pub fn time(t: Time) -> Timestamp {
    Timestamp {
        seconds: t.unix_timestamp(),
        nanos: t.nanosecond().cast_signed(),
        ..Default::default()
    }
}
