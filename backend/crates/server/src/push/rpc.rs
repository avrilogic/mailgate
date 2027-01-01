//! Serves PushService.

use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::push::{Browser, Service};

use crate::rpcx::{actor, to_connect};

#[derive(Clone)]
pub struct Handler {
    pub service: Service,
}

impl pb::PushService for Handler {
    async fn get_push_key(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, pb::GetPushKeyRequest>,
    ) -> ServiceResult<pb::GetPushKeyResponse> {
        Response::ok(pb::GetPushKeyResponse {
            key: self.service.key().to_owned(),
            ..Default::default()
        })
    }

    async fn subscribe(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::SubscribeRequest>,
    ) -> ServiceResult<pb::SubscribeResponse> {
        let user_agent = ctx.header("user-agent").map(|v| v.as_bytes());
        let browser = Browser {
            endpoint: r.endpoint.to_owned(),
            p256dh: r.p256dh.to_owned(),
            auth: r.auth.to_owned(),
            user_agent: String::from_utf8_lossy(user_agent.unwrap_or_default()).into_owned(),
        };
        let done = self.service.subscribe(&actor(&ctx)?, browser).await;
        done.map_err(to_connect)?;
        Response::ok(pb::SubscribeResponse::default())
    }

    async fn unsubscribe(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::UnsubscribeRequest>,
    ) -> ServiceResult<pb::UnsubscribeResponse> {
        let done = self.service.unsubscribe(&actor(&ctx)?, r.endpoint).await;
        done.map_err(to_connect)?;
        Response::ok(pb::UnsubscribeResponse::default())
    }

    async fn send_test_push(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::SendTestPushRequest>,
    ) -> ServiceResult<pb::SendTestPushResponse> {
        let sent = self.service.test(&actor(&ctx)?).await.map_err(to_connect)?;
        Response::ok(pb::SendTestPushResponse {
            devices: sent as i32,
            ..Default::default()
        })
    }
}
