use buffa::EnumValue;
use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::kernel::{Kind, Result, refusal};
use mailgate_core::mail::{Level, Mailbox, Security, SentCopy, Server, Service, Settings};

use super::back;
use crate::rpcx::{actor, id, time, to_connect};

#[derive(Clone)]
pub struct Handler {
    pub service: Service,
}

fn to_security(s: Security) -> EnumValue<pb::Security> {
    match s {
        Security::Unset => pb::Security::SECURITY_UNSPECIFIED,
        Security::Tls => pb::Security::SECURITY_TLS,
        Security::StartTls => pb::Security::SECURITY_STARTTLS,
    }
    .into()
}

fn to_level(l: Level) -> EnumValue<pb::SendLevel> {
    match l {
        Level::Read => pb::SendLevel::SEND_LEVEL_READ,
        Level::Drafts => pb::SendLevel::SEND_LEVEL_DRAFTS,
        Level::Approve => pb::SendLevel::SEND_LEVEL_APPROVE,
        Level::Allowlist => pb::SendLevel::SEND_LEVEL_ALLOWLIST,
        Level::Direct => pb::SendLevel::SEND_LEVEL_DIRECT,
    }
    .into()
}

fn to_sent_copy(c: SentCopy) -> EnumValue<pb::SentCopy> {
    match c {
        SentCopy::Append => pb::SentCopy::SENT_COPY_APPEND,
        SentCopy::Server => pb::SentCopy::SENT_COPY_SERVER,
    }
    .into()
}

/// None is an empty one, which the core refuses.
fn server(s: Option<pb::Server>) -> Server {
    let s = s.unwrap_or_default();
    Server {
        host: s.host,
        port: s.port,
        security: back(Security::ALL, to_security, s.security).unwrap_or_default(),
    }
}

fn to_server(s: &Server) -> pb::Server {
    pb::Server {
        host: s.host.clone(),
        port: s.port,
        security: to_security(s.security),
        ..Default::default()
    }
}

/// What is not said gets its default.
fn settings(s: Option<pb::MailboxSettings>) -> Result<Settings> {
    let missing = || refusal(Kind::Invalid, "settings are missing");
    let s = s.ok_or_else(missing)?;
    Ok(Settings {
        name: s.name,
        address: s.address,
        username: s.username,
        imap: server(s.imap.into_option()),
        smtp: server(s.smtp.into_option()),
        level: back(Level::ALL, to_level, s.send_level).unwrap_or_default(),
        allowlist: s.allowlist,
        sent_copy: back(SentCopy::ALL, to_sent_copy, s.sent_copy).unwrap_or_default(),
        daily_limit: s.daily_limit,
        drafts_folder: s.drafts_folder,
        sent_folder: s.sent_folder,
    })
}

fn to_settings(s: &Settings) -> pb::MailboxSettings {
    pb::MailboxSettings {
        name: s.name.clone(),
        address: s.address.clone(),
        username: s.username.clone(),
        imap: to_server(&s.imap).into(),
        smtp: to_server(&s.smtp).into(),
        send_level: to_level(s.level),
        allowlist: s.allowlist.clone(),
        sent_copy: to_sent_copy(s.sent_copy),
        daily_limit: s.daily_limit,
        drafts_folder: s.drafts_folder.clone(),
        sent_folder: s.sent_folder.clone(),
        ..Default::default()
    }
}

fn to_proto(m: &Mailbox) -> pb::Mailbox {
    let d = m.data();
    pb::Mailbox {
        id: d.id.to_string(),
        version: d.version,
        settings: to_settings(&d.settings).into(),
        checked_at: d.checked_at.map(time).into(),
        check_error: d.check_error.clone(),
        created_at: time(d.created_at).into(),
        updated_at: time(d.updated_at).into(),
        ..Default::default()
    }
}

impl pb::MailboxService for Handler {
    async fn suggest_settings(
        &self,
        _: RequestContext,
        r: ServiceRequest<'_, pb::SuggestSettingsRequest>,
    ) -> ServiceResult<pb::SuggestSettingsResponse> {
        let s = self.service.suggest(r.address).await.map_err(to_connect)?;
        let found = |server| s.found.then(|| to_server(server));
        Response::ok(pb::SuggestSettingsResponse {
            found: s.found,
            imap: found(&s.imap).into(),
            smtp: found(&s.smtp).into(),
            source: s.source,
            provider: s.provider,
            username: s.username,
            ..Default::default()
        })
    }

    async fn test_mailbox(
        &self,
        _: RequestContext,
        r: ServiceRequest<'_, pb::TestMailboxRequest>,
    ) -> ServiceResult<pb::TestMailboxResponse> {
        let r = r.to_owned_message();
        let settings = settings(r.settings.into_option()).map_err(to_connect)?;
        let found = self.service.test(settings, r.password).await;
        let found = found.map_err(to_connect)?;
        Response::ok(pb::TestMailboxResponse {
            drafts_folder: found.drafts,
            sent_folder: found.sent,
            ..Default::default()
        })
    }

    async fn create_mailbox(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::CreateMailboxRequest>,
    ) -> ServiceResult<pb::CreateMailboxResponse> {
        let (actor, r) = (actor(&ctx)?, r.to_owned_message());
        let settings = settings(r.settings.into_option()).map_err(to_connect)?;
        let m = self.service.create(&actor, settings, r.password).await;
        Response::ok(pb::CreateMailboxResponse {
            mailbox: to_proto(&m.map_err(to_connect)?).into(),
            ..Default::default()
        })
    }

    async fn get_mailbox(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::GetMailboxRequest>,
    ) -> ServiceResult<pb::GetMailboxResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let m = self.service.get(&actor, id).await;
        Response::ok(pb::GetMailboxResponse {
            mailbox: to_proto(&m.map_err(to_connect)?).into(),
            ..Default::default()
        })
    }

    async fn list_mailboxes(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::ListMailboxesRequest>,
    ) -> ServiceResult<pb::ListMailboxesResponse> {
        let list = self.service.list(&actor(&ctx)?).await.map_err(to_connect)?;
        Response::ok(pb::ListMailboxesResponse {
            mailboxes: list.iter().map(to_proto).collect(),
            ..Default::default()
        })
    }

    async fn update_mailbox(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::UpdateMailboxRequest>,
    ) -> ServiceResult<pb::UpdateMailboxResponse> {
        let (actor, r) = (actor(&ctx)?, r.to_owned_message());
        let id = id(&r.id).map_err(to_connect)?;
        let settings = settings(r.settings.into_option()).map_err(to_connect)?;
        let m = self
            .service
            .update(&actor, id, r.version, settings, r.password);
        Response::ok(pb::UpdateMailboxResponse {
            mailbox: to_proto(&m.await.map_err(to_connect)?).into(),
            ..Default::default()
        })
    }

    async fn delete_mailbox(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::DeleteMailboxRequest>,
    ) -> ServiceResult<pb::DeleteMailboxResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let done = self.service.delete(&actor, id, r.version).await;
        done.map_err(to_connect)?;
        Response::ok(pb::DeleteMailboxResponse::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let server = |host: &str, port, security| Server {
            host: host.into(),
            port,
            security,
        };
        for (i, level) in Level::ALL.iter().enumerate() {
            let s = Settings {
                name: "Work".into(),
                address: "ada@example.org".into(),
                username: "ada".into(),
                imap: server("imap.example.org", 993, Security::ALL[i % 3]),
                smtp: server("smtp.example.org", 587, Security::StartTls),
                level: *level,
                allowlist: vec!["@example.org".into()],
                sent_copy: SentCopy::ALL[i % 2],
                daily_limit: 25,
                drafts_folder: "Drafts".into(),
                sent_folder: "Sent".into(),
            };
            assert_eq!(settings(Some(to_settings(&s))).unwrap(), s);
        }
        // What is not said, or unknown, is what the core starts with.
        let strange = pb::MailboxSettings {
            send_level: EnumValue::from(99),
            ..Default::default()
        };
        for said in [pb::MailboxSettings::default(), strange] {
            assert_eq!(settings(Some(said)).unwrap(), Settings::default());
        }
        let e = settings(None).unwrap_err();
        assert!(e.is(Kind::Invalid));
    }
}
