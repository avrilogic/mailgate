//! Serves LiveService.

use std::time::Duration;

use connectrpc::{
    Encodable, RequestContext, Response, ServiceRequest, ServiceResult, ServiceStream,
};
use futures_util::stream;
use mailgate_api::v1 as pb;
use tokio::time::{Instant, MissedTickBehavior, interval_at};

use super::{Change, Hub, Topic};
use crate::rpcx::actor;

/// Keeps proxies from closing a quiet stream.
const HEARTBEAT: Duration = Duration::from_secs(25);

#[derive(Clone)]
pub struct Handler(pub Hub);

fn to_proto(c: Change) -> pb::WatchResponse {
    let topic = match c.topic {
        Topic::Draft => pb::Topic::TOPIC_DRAFT,
        Topic::Mailbox => pb::Topic::TOPIC_MAILBOX,
        Topic::Connection => pb::Topic::TOPIC_CONNECTION,
        Topic::Audit => pb::Topic::TOPIC_AUDIT,
        Topic::Report => pb::Topic::TOPIC_REPORT,
    };
    pb::WatchResponse {
        topic: topic.into(),
        id: c.id,
        ..Default::default()
    }
}

impl pb::LiveService for Handler {
    async fn watch(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::WatchRequest>,
    ) -> ServiceResult<ServiceStream<impl Encodable<pb::WatchResponse> + Send + use<>>> {
        let watch = self.0.watch(actor(&ctx)?.id);
        let mut tick = interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // Whoever leaves drops the stream, and with it the watch.
        let changes = stream::unfold((watch, tick), async |(mut watch, mut tick)| {
            let message = tokio::select! {
                change = watch.next() => to_proto(change?),
                _ = tick.tick() => pb::WatchResponse::default(),
            };
            Some((Ok(message), (watch, tick)))
        });
        // nginx holds small messages back from HTTP/1.1 clients behind TLS; this
        // turns its buffering off for the stream.
        Ok(Response::stream(changes).with_header("X-Accel-Buffering", "no"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, header};
    use http_body_util::BodyExt;
    use mailgate_core::kernel::{Actor, Uuid};
    use pb::LiveServiceExt;
    use tower::ServiceExt;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_stream() {
        let hub = Hub::default();
        let service = Arc::new(Handler(hub.clone()));
        let app = service
            .register(connectrpc::Router::new())
            .into_axum_router();
        let actor = Actor {
            id: Uuid::from_u128(1),
            ..Actor::default()
        };
        let req = Request::post("/mailgate.v1.LiveService/Watch")
            .header(header::CONTENT_TYPE, "application/connect+json")
            .extension(actor.clone())
            .body(Body::from("\0\0\0\0\x02{}"))
            .unwrap();
        // The headers wait for no change.
        let begun = Instant::now();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["x-accel-buffering"], "no");
        assert_eq!(begun.elapsed(), Duration::ZERO);

        let mut body = res.into_body();
        let mut next = async || {
            let message = body.frame().await.unwrap().unwrap().into_data().unwrap();
            String::from_utf8(message[5..].to_vec()).unwrap()
        };
        hub.changed(actor.id, Topic::Draft, "7");
        assert_eq!(next().await, r#"{"topic":"TOPIC_DRAFT","id":"7"}"#);
        for beat in 1..=2 {
            assert_eq!(next().await, "{}");
            assert_eq!(begun.elapsed(), HEARTBEAT * beat);
        }
        drop(body);
        assert!(hub.watchers().is_empty());
    }
}
