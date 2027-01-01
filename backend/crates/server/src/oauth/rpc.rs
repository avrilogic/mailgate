//! Serves ConnectionService: the consent page and the list of connections.

use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::kernel::{Result, Uuid};
use mailgate_core::oauth::{ConnectionData, Service};

use crate::rpcx::{actor, id, time, to_connect};

#[derive(Clone)]
pub struct Handler(pub Service);

fn to_proto(d: &ConnectionData, client_name: &str) -> pb::Connection {
    pb::Connection {
        id: d.id.to_string(),
        version: d.version,
        name: d.name.clone(),
        client_name: client_name.into(),
        mailbox_ids: d.mailboxes.iter().map(Uuid::to_string).collect(),
        created_at: time(d.created_at).into(),
        last_used_at: d.last_used_at.map(time).into(),
        revoked_at: d.revoked_at.map(time).into(),
        ..Default::default()
    }
}

fn ids(list: &[String]) -> Result<Vec<Uuid>> {
    list.iter().map(|s| id(s)).collect()
}

impl pb::ConnectionService for Handler {
    async fn get_authorization_request(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::GetAuthorizationRequestRequest>,
    ) -> ServiceResult<pb::GetAuthorizationRequestResponse> {
        let id = id(r.id).map_err(to_connect)?;
        let p = self.0.pending(&actor(&ctx)?, id).await;
        let p = p.map_err(to_connect)?;
        let existing = p.existing.map(|c| to_proto(c.data(), &p.client.name));
        Response::ok(pb::GetAuthorizationRequestResponse {
            redirect_host: p.request.redirect_host(),
            existing: existing.into(),
            client_name: p.client.name,
            ..Default::default()
        })
    }

    async fn decide_authorization(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::DecideAuthorizationRequest>,
    ) -> ServiceResult<pb::DecideAuthorizationResponse> {
        let r = r.to_owned_message();
        let (actor, id) = (actor(&ctx)?, id(&r.id).map_err(to_connect)?);
        let mailboxes = ids(&r.mailbox_ids).map_err(to_connect)?;
        let decided = self.0.decide(&actor, id, r.allow, r.name, mailboxes);
        Response::ok(pb::DecideAuthorizationResponse {
            redirect_url: decided.await.map_err(to_connect)?,
            ..Default::default()
        })
    }

    async fn list_connections(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::ListConnectionsRequest>,
    ) -> ServiceResult<pb::ListConnectionsResponse> {
        let rows = self.0.connections(&actor(&ctx)?).await;
        let rows = rows.map_err(to_connect)?;
        let connections = rows.iter().map(|r| to_proto(&r.data, &r.client_name));
        Response::ok(pb::ListConnectionsResponse {
            connections: connections.collect(),
            ..Default::default()
        })
    }

    async fn update_connection(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::UpdateConnectionRequest>,
    ) -> ServiceResult<pb::UpdateConnectionResponse> {
        let r = r.to_owned_message();
        let (actor, id) = (actor(&ctx)?, id(&r.id).map_err(to_connect)?);
        let mailboxes = ids(&r.mailbox_ids).map_err(to_connect)?;
        let changed = self
            .0
            .change_connection(&actor, id, r.version, &r.name, mailboxes);
        let c = changed.await.map_err(to_connect)?;
        Response::ok(pb::UpdateConnectionResponse {
            connection: to_proto(c.data(), "").into(),
            ..Default::default()
        })
    }

    async fn revoke_connection(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::RevokeConnectionRequest>,
    ) -> ServiceResult<pb::RevokeConnectionResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let revoked = self.0.revoke_connection(&actor, id, r.version).await;
        let c = revoked.map_err(to_connect)?;
        Response::ok(pb::RevokeConnectionResponse {
            connection: to_proto(c.data(), "").into(),
            ..Default::default()
        })
    }
}
