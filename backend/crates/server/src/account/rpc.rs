//! Serves AccountService and checks the session cookie of every other call. It
//! decides nothing.

use connectrpc::interceptor::{
    Next, NextStream, PayloadStream, StreamRequest, StreamResponse, UnaryRequest, UnaryResponse,
};
use connectrpc::{
    ConnectError, Interceptor, RequestContext, Response, ServiceRequest, ServiceResult, Spec,
};
use futures_util::{StreamExt, stream};
use http::header;
use mailgate_api::v1 as pb;
use mailgate_core::account::{Account, Invitation, Service};
use mailgate_core::kernel::{Actor, Error, Result as Checked};

use super::{SESSION, sent, session_cookie};
use crate::recheck;
use crate::rpcx::{actor, id, time, to_connect};

/// The calls that work without a session. Everything else needs one, also a
/// service somebody adds later.
const PUBLIC: [Spec; 6] = [
    pb::ACCOUNT_SERVICE_SIGN_IN_SPEC,
    pb::ACCOUNT_SERVICE_GET_SIGN_IN_OPTIONS_SPEC,
    pb::ACCOUNT_SERVICE_CHECK_INVITATION_SPEC,
    pb::ACCOUNT_SERVICE_SIGN_UP_SPEC,
    pb::PAGE_SERVICE_LIST_PAGES_SPEC,
    pb::PAGE_SERVICE_GET_PAGE_SPEC,
];

/// Who calls, and with which session.
#[derive(Clone)]
struct SignedIn {
    account: Account,
    token: String,
}

/// Whether a session goes on.
type Check = std::pin::Pin<Box<dyn Future<Output = Checked<()>> + Send>>;

/// Lets a call through only for a signed-in account, and cuts it when the
/// session ends while it runs. A handler finds who calls with `rpcx::actor`.
pub struct RequireSession(pub Service);

impl RequireSession {
    /// Finds who calls. Returns what asks again whether their session goes on;
    /// none for a call that needs no session.
    async fn enter(
        &self,
        ctx: &mut RequestContext,
    ) -> Result<Option<impl Fn() -> Check + Clone + use<>>, ConnectError> {
        if PUBLIC.iter().any(|p| ctx.path() == Some(p.procedure)) {
            return Ok(None);
        }
        let token = sent(ctx.headers(), SESSION).to_owned();
        let account = self.0.authenticate(&token).await.map_err(to_connect)?;
        ctx.extensions_mut().insert(Actor {
            id: account.id,
            admin: account.admin,
            ..Actor::default()
        });
        let signed_in = SignedIn {
            account,
            token: token.clone(),
        };
        ctx.extensions_mut().insert(signed_in);
        let service = self.0.clone();
        Ok(Some(move || -> Check {
            let (service, token) = (service.clone(), token.clone());
            Box::pin(async move { service.authenticate(&token).await.map(drop) })
        }))
    }
}

/// Ends the answers with the refusal once the right to them has ended.
fn cut(body: PayloadStream, ended: impl Future<Output = Error> + Send + 'static) -> PayloadStream {
    let running = Some((body, Box::pin(ended)));
    Box::pin(stream::unfold(running, async |running| {
        let (mut body, mut ended) = running?;
        tokio::select! {
            biased;
            e = &mut ended => Some((Err(to_connect(e)), None)),
            next = body.next() => Some((next?, Some((body, ended)))),
        }
    }))
}

#[connectrpc::async_trait]
impl Interceptor for RequireSession {
    async fn intercept_unary(
        &self,
        mut req: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let Some(check) = self.enter(&mut req.ctx).await? else {
            return next.run(req).await;
        };
        let done = recheck::run(check, next.run(req)).await;
        done.map_err(to_connect)?
    }

    async fn intercept_streaming(
        &self,
        mut req: StreamRequest,
        inbound: PayloadStream,
        next: NextStream<'_>,
    ) -> Result<StreamResponse, ConnectError> {
        let Some(check) = self.enter(&mut req.ctx).await? else {
            return next.run(req, inbound).await;
        };
        let begun = recheck::run(check.clone(), next.run(req, inbound)).await;
        let res = begun.map_err(to_connect)??;
        Ok(res.map_body(|body| cut(body, recheck::ended(check))))
    }
}

/// Serves AccountService.
pub struct Handler {
    pub service: Service,
    /// Keeps the cookie off plain HTTP; off only in development.
    pub cookie_secure: bool,
    /// Takes the client's address from X-Forwarded-For; only behind a proxy
    /// that sets it.
    pub trust_proxy: bool,
    /// Whether Google sign-in is set up.
    pub google: bool,
}

/// The interceptor lets no call through without it.
fn me(ctx: &RequestContext) -> Result<&SignedIn, ConnectError> {
    let found = ctx.extensions().get();
    found.ok_or_else(|| ConnectError::internal("internal error"))
}

/// The caller's network address, for the sign-in throttle.
fn client(ctx: &RequestContext, trust_proxy: bool) -> String {
    // The last entry is the proxy's; earlier ones come from the client.
    let hops = ctx.headers().get_all("x-forwarded-for").iter().next_back();
    let hops = hops
        .filter(|_| trust_proxy)
        .and_then(|hops| hops.to_str().ok());
    match hops.and_then(|hops| hops.rsplit(',').next()) {
        Some(hop) => hop.trim().to_owned(),
        None => (ctx.peer_addr()).map_or_else(String::new, |peer| peer.ip().to_string()),
    }
}

fn to_account(a: Account) -> pb::Account {
    pb::Account {
        id: a.id.to_string(),
        email: a.email,
        name: a.name,
        is_admin: a.admin,
        created_at: time(a.created_at).into(),
        disabled_at: a.disabled_at.map(time).into(),
        ..Default::default()
    }
}

fn to_invitation(i: Invitation) -> pb::Invitation {
    pb::Invitation {
        id: i.id.to_string(),
        email: i.email,
        created_at: time(i.created_at).into(),
        expires_at: time(i.expires_at).into(),
        used_at: i.used_at.map(time).into(),
        ..Default::default()
    }
}

impl Handler {
    /// An answer that also sets the session cookie, or removes it.
    fn with_session<T>(&self, token: &str, body: T) -> ServiceResult<T> {
        let cookie = session_cookie(token, self.cookie_secure);
        Ok(Response::new(body).with_header(header::SET_COOKIE, cookie))
    }
}

impl pb::AccountService for Handler {
    async fn sign_in(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::SignInRequest>,
    ) -> ServiceResult<pb::SignInResponse> {
        let client = client(&ctx, self.trust_proxy);
        let done = self.service.sign_in(r.email, r.password, &client).await;
        let (a, token) = done.map_err(to_connect)?;
        let body = pb::SignInResponse {
            account: to_account(a).into(),
            ..Default::default()
        };
        self.with_session(&token, body)
    }

    async fn sign_out(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::SignOutRequest>,
    ) -> ServiceResult<pb::SignOutResponse> {
        let done = self.service.sign_out(&me(&ctx)?.token).await;
        done.map_err(to_connect)?;
        self.with_session("", pb::SignOutResponse::default())
    }

    async fn get_me(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::GetMeRequest>,
    ) -> ServiceResult<pb::GetMeResponse> {
        Response::ok(pb::GetMeResponse {
            account: to_account(me(&ctx)?.account.clone()).into(),
            ..Default::default()
        })
    }

    async fn change_password(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::ChangePasswordRequest>,
    ) -> ServiceResult<pb::ChangePasswordResponse> {
        let SignedIn { account, token } = me(&ctx)?;
        let (current, next) = (r.current_password, r.new_password);
        let done = (self.service).change_password(account, token, current, next, r.end_connections);
        done.await.map_err(to_connect)?;
        Response::ok(pb::ChangePasswordResponse::default())
    }

    async fn list_accounts(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::ListAccountsRequest>,
    ) -> ServiceResult<pb::ListAccountsResponse> {
        let list = self.service.list(&actor(&ctx)?).await.map_err(to_connect)?;
        Response::ok(pb::ListAccountsResponse {
            accounts: list.into_iter().map(to_account).collect(),
            ..Default::default()
        })
    }

    async fn create_account(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::CreateAccountRequest>,
    ) -> ServiceResult<pb::CreateAccountResponse> {
        let actor = actor(&ctx)?;
        let done = (self.service).create_by(&actor, r.email, r.name, r.is_admin);
        let (a, password) = done.await.map_err(to_connect)?;
        Response::ok(pb::CreateAccountResponse {
            account: to_account(a).into(),
            password,
            ..Default::default()
        })
    }

    async fn disable_account(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::DisableAccountRequest>,
    ) -> ServiceResult<pb::DisableAccountResponse> {
        let id = id(r.id).map_err(to_connect)?;
        let a = self.service.disable(&actor(&ctx)?, id).await;
        Response::ok(pb::DisableAccountResponse {
            account: to_account(a.map_err(to_connect)?).into(),
            ..Default::default()
        })
    }

    async fn enable_account(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::EnableAccountRequest>,
    ) -> ServiceResult<pb::EnableAccountResponse> {
        let id = id(r.id).map_err(to_connect)?;
        let a = self.service.enable(&actor(&ctx)?, id).await;
        Response::ok(pb::EnableAccountResponse {
            account: to_account(a.map_err(to_connect)?).into(),
            ..Default::default()
        })
    }

    async fn get_sign_in_options(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, pb::GetSignInOptionsRequest>,
    ) -> ServiceResult<pb::GetSignInOptionsResponse> {
        Response::ok(pb::GetSignInOptionsResponse {
            google: self.google,
            open_sign_up: self.service.open_sign_up,
            ..Default::default()
        })
    }

    async fn check_invitation(
        &self,
        _: RequestContext,
        r: ServiceRequest<'_, pb::CheckInvitationRequest>,
    ) -> ServiceResult<pb::CheckInvitationResponse> {
        let email = self.service.check_invitation(r.token).await;
        Response::ok(pb::CheckInvitationResponse {
            email: email.map_err(to_connect)?,
            ..Default::default()
        })
    }

    async fn sign_up(
        &self,
        _: RequestContext,
        r: ServiceRequest<'_, pb::SignUpRequest>,
    ) -> ServiceResult<pb::SignUpResponse> {
        let done = (self.service).sign_up(r.invitation, r.email, r.name, r.password);
        let (a, token) = done.await.map_err(to_connect)?;
        let body = pb::SignUpResponse {
            account: to_account(a).into(),
            ..Default::default()
        };
        self.with_session(&token, body)
    }

    async fn create_invitation(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::CreateInvitationRequest>,
    ) -> ServiceResult<pb::CreateInvitationResponse> {
        let done = (self.service)
            .create_invitation(&actor(&ctx)?, r.email)
            .await;
        let (i, token) = done.map_err(to_connect)?;
        Response::ok(pb::CreateInvitationResponse {
            invitation: to_invitation(i).into(),
            link: format!("/signup?invitation={token}"),
            ..Default::default()
        })
    }

    async fn list_invitations(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::ListInvitationsRequest>,
    ) -> ServiceResult<pb::ListInvitationsResponse> {
        let list = self.service.invitations(&actor(&ctx)?).await;
        let list = list.map_err(to_connect)?.into_iter();
        Response::ok(pb::ListInvitationsResponse {
            invitations: list.map(to_invitation).collect(),
            ..Default::default()
        })
    }

    async fn revoke_invitation(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::RevokeInvitationRequest>,
    ) -> ServiceResult<pb::RevokeInvitationResponse> {
        let id = id(r.id).map_err(to_connect)?;
        let done = self.service.revoke_invitation(&actor(&ctx)?, id).await;
        done.map_err(to_connect)?;
        Response::ok(pb::RevokeInvitationResponse::default())
    }

    async fn get_google_link(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::GetGoogleLinkRequest>,
    ) -> ServiceResult<pb::GetGoogleLinkResponse> {
        let a = &me(&ctx)?.account;
        let email = self.service.google_of(a).await.map_err(to_connect)?;
        Response::ok(pb::GetGoogleLinkResponse {
            email,
            has_password: !a.password_hash.is_empty(),
            ..Default::default()
        })
    }

    async fn unlink_google(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::UnlinkGoogleRequest>,
    ) -> ServiceResult<pb::UnlinkGoogleResponse> {
        let done = self.service.unlink_google(&me(&ctx)?.account).await;
        done.map_err(to_connect)?;
        Response::ok(pb::UnlinkGoogleResponse::default())
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use connectrpc::{CodecFormat, ErrorCode, Payload, PeerAddr};
    use http::HeaderMap;
    use mailgate_core::kernel::{Kind, refusal};

    use super::*;

    #[test]
    fn whose_failures_count() {
        let mut headers = HeaderMap::new();
        for hops in ["192.0.2.1", "192.0.2.2, 192.0.2.3"] {
            headers.append("x-forwarded-for", hops.parse().unwrap());
        }
        let mut peer = http::Extensions::new();
        peer.insert(PeerAddr("[2001:db8::1]:443".parse().unwrap()));
        let bare = RequestContext::new(HeaderMap::new()).with_extensions(peer.clone());
        let proxied = RequestContext::new(headers).with_extensions(peer);
        assert_eq!(client(&proxied, true), "192.0.2.3");
        assert_eq!(client(&proxied, false), "2001:db8::1");
        assert_eq!(client(&bare, true), "2001:db8::1");
    }

    #[tokio::test]
    async fn a_stream_ends_with_its_right() {
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let message = Payload::new(Bytes::new(), CodecFormat::Json);
        let body = stream::iter([Ok(message)]).chain(stream::pending());
        let mut body = cut(Box::pin(body), async {
            let _ = ended.await;
            refusal(Kind::Unauthenticated, "please sign in")
        });
        assert!(body.next().await.unwrap().is_ok());
        end.send(()).unwrap();
        let e = body.next().await.unwrap().unwrap_err();
        assert_eq!(e.code, ErrorCode::Unauthenticated);
        assert!(body.next().await.is_none());

        let mut body = cut(Box::pin(stream::empty()), std::future::pending());
        assert!(body.next().await.is_none(), "it ends by itself too");
    }
}
