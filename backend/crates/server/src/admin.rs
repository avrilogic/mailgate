//! Serves AdminService. It mostly reports the configuration, so it lives with
//! the wiring, which is the one place that knows it.

use std::sync::Arc;

use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::kernel::{Clock, Kind, Result, refusal};
use mailgate_core::mail::SharedFiles;
use mailgate_core::settings::{self, Values};
use mailgate_core::{account, pages};

use crate::config::Config;
use crate::rpcx::{actor, to_connect};

pub struct Admin {
    pub cfg: Config,
    pub version: &'static str,
    pub accounts: account::Service,
    pub pages: pages::Service,
    pub push: bool,
    pub settings: settings::Service,
    pub shared: Arc<dyn SharedFiles>,
    pub now: Clock,
}

fn to_settings(v: Values) -> pb::Settings {
    let set = |n: i32| (n != 0).then_some(n);
    pb::Settings {
        max_attachment_mb: set(v.max_attachment_mb),
        share_links: v.share_links,
        max_link_gb: set(v.max_link_gb),
        keep_days: set(v.keep_days),
        keep_after_days: set(v.keep_after_days),
        space_gb: set(v.space_gb),
        ..Default::default()
    }
}

/// Refuses zeros: in the core they mean "not set".
fn from_settings(s: pb::Settings) -> Result<Values> {
    let get = |n: Option<i32>| match n {
        Some(0) => Err(refusal(
            Kind::Invalid,
            "0 is no value here; leave the field empty for the default",
        )),
        n => Ok(n.unwrap_or_default()),
    };
    Ok(Values {
        max_attachment_mb: get(s.max_attachment_mb)?,
        share_links: s.share_links,
        max_link_gb: get(s.max_link_gb)?,
        keep_days: get(s.keep_days)?,
        keep_after_days: get(s.keep_after_days)?,
        space_gb: get(s.space_gb)?,
    })
}

impl pb::AdminService for Admin {
    async fn update_settings(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::UpdateSettingsRequest>,
    ) -> ServiceResult<pb::UpdateSettingsResponse> {
        let r = r.to_owned_message();
        let chosen = from_settings(r.settings.into_option().unwrap_or_default());
        let chosen = chosen.map_err(to_connect)?;
        let s = self.settings.change(&actor(&ctx)?, r.version, chosen).await;
        let s = s.map_err(to_connect)?;
        Response::ok(pb::UpdateSettingsResponse {
            settings: to_settings(s.data().chosen).into(),
            version: s.data().version,
            ..Default::default()
        })
    }

    async fn get_platform(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::GetPlatformRequest>,
    ) -> ServiceResult<pb::GetPlatformResponse> {
        let actor = actor(&ctx)?;
        settings::may_manage(&actor).map_err(to_connect)?;
        let set = self.settings.get().await.map_err(to_connect)?;
        let used = self.shared.used_space((self.now)()).await;
        let accounts = self.accounts.list(&actor).await.map_err(to_connect)?;
        let pages = self.pages.list().await.unwrap_or_default();
        let cfg = &self.cfg;
        let info = cfg.upstream.info.split(',').map(str::trim);
        Response::ok(pb::GetPlatformResponse {
            public_url: cfg.public_url.clone(),
            version: self.version.into(),
            open_sign_up: cfg.open_sign_up,
            google_sign_in: !cfg.google_client_id.is_empty(),
            push: self.push,
            postgate_url: cfg.postgate_url.clone(),
            upstream_reports: cfg.upstream.reports,
            upstream_reporters: cfg.upstream.reporters.clone(),
            upstream_info: info.filter(|i| !i.is_empty()).map(Into::into).collect(),
            mail_ports: cfg.mail_ports.iter().copied().map(i32::from).collect(),
            mail_private_networks: cfg.mail_allow_private,
            pages: pages.into_iter().map(|p| p.title).collect(),
            accounts: accounts.len().try_into().unwrap_or(i32::MAX),
            settings: to_settings(set.data().chosen).into(),
            settings_version: set.data().version,
            default_settings: to_settings(set.defaults()).into(),
            can_share_links: set.can_share(),
            used_space: used.map_err(to_connect)?,
            ..Default::default()
        })
    }
}
