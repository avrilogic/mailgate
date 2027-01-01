use std::collections::HashMap;

use buffa::EnumValue;
use connectrpc::{ConnectError, RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::kernel::{Actor, Kind, Result, Uuid, refusal};
use mailgate_core::mail::{AttachmentInfo, Draft, DraftFilter, DraftState, FileState, Service};

use super::back;
use crate::rpcx::{actor, id, optional_id, text, time, to_connect};

#[derive(Clone)]
pub struct Handler {
    pub service: Service,
}

fn to_state(s: DraftState) -> EnumValue<pb::DraftState> {
    match s {
        DraftState::Draft => pb::DraftState::DRAFT_STATE_DRAFT,
        DraftState::Waiting => pb::DraftState::DRAFT_STATE_WAITING,
        DraftState::Approved => pb::DraftState::DRAFT_STATE_APPROVED,
        DraftState::Sending => pb::DraftState::DRAFT_STATE_SENDING,
        DraftState::Sent => pb::DraftState::DRAFT_STATE_SENT,
        DraftState::Rejected => pb::DraftState::DRAFT_STATE_REJECTED,
        DraftState::Failed => pb::DraftState::DRAFT_STATE_FAILED,
    }
    .into()
}

fn link(f: &FileState) -> pb::FileLink {
    let d = &f.link.file;
    pb::FileLink {
        url: f.link.url.clone(),
        available: f.available,
        last_day: d.last_day().date().to_string(),
        downloads: d.downloads,
        first_downloaded_at: d.downloaded_at.map(time).into(),
        ended_at: d.ended_at.map(time).into(),
        ..Default::default()
    }
}

fn attachment(a: &AttachmentInfo, state: Option<&FileState>) -> pb::DraftAttachment {
    pb::DraftAttachment {
        id: a.id.to_string(),
        name: a.name.clone(),
        r#type: a.content_type.clone(),
        size: a.size,
        link: state.map(link).into(),
        ..Default::default()
    }
}

fn to_proto(d: &Draft, stalled: bool, links: &HashMap<Uuid, FileState>) -> pb::Draft {
    let d = d.data();
    let files = d.attachments.iter();
    pb::Draft {
        id: d.id.to_string(),
        version: d.version,
        mailbox_id: d.mailbox_id.to_string(),
        state: to_state(d.state),
        to: d.content.to.clone(),
        cc: d.content.cc.clone(),
        bcc: d.content.bcc.clone(),
        subject: d.content.subject.clone(),
        text: d.content.text.clone(),
        html: d.content.html.clone(),
        in_reply_to: d.in_reply_to.clone(),
        connection_id: text(d.connection),
        decision_note: d.decision_note.clone(),
        last_error: d.last_error.clone(),
        copy_error: d.copy_error.clone(),
        attempts: d.attempts,
        stalled,
        decided_at: d.decided_at.map(time).into(),
        sent_at: d.sent_at.map(time).into(),
        created_at: time(d.created_at).into(),
        updated_at: time(d.updated_at).into(),
        attachments: files.map(|a| attachment(a, links.get(&a.id))).collect(),
        ..Default::default()
    }
}

impl Handler {
    /// Translates drafts with the state of their links.
    async fn translated(&self, actor: &Actor, list: &[Draft]) -> Result<Vec<pb::Draft>> {
        let all: Vec<&Draft> = list.iter().collect();
        let links = self.service.links(actor, &all).await?;
        let draft = |d| to_proto(d, self.service.stalled(d), &links);
        Ok(list.iter().map(draft).collect())
    }

    /// The answer with one draft.
    async fn answer(
        &self,
        actor: &Actor,
        d: Result<Draft>,
    ) -> std::result::Result<pb::Draft, ConnectError> {
        let d = [d.map_err(to_connect)?];
        let mut list = self.translated(actor, &d).await.map_err(to_connect)?;
        Ok(list.remove(0))
    }
}

impl pb::DraftService for Handler {
    async fn list_drafts(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::ListDraftsRequest>,
    ) -> ServiceResult<pb::ListDraftsResponse> {
        let (actor, r) = (actor(&ctx)?, r.to_owned_message());
        let states = r.states.iter();
        let states = states.filter_map(|s| back(DraftState::ALL, to_state, *s));
        let bad_token = |_| {
            let words = "the page token is not valid; start with the first page";
            to_connect(refusal(Kind::Invalid, words))
        };
        let before = match r.page_token.as_str() {
            "" => None,
            token => Some(Uuid::parse_str(token).map_err(bad_token)?),
        };
        let f = DraftFilter {
            mailbox: optional_id(&r.mailbox_id).map_err(to_connect)?,
            states: states.collect(),
            before,
            limit: r.page_size.into(),
        };
        if f.states.is_empty() && !r.states.is_empty() {
            // No draft has a state that does not exist.
            return Response::ok(pb::ListDraftsResponse::default());
        }
        let list = self.service.list_drafts(&actor, f).await;
        let (list, next) = list.map_err(to_connect)?;
        let drafts = self.translated(&actor, &list).await.map_err(to_connect)?;
        Response::ok(pb::ListDraftsResponse {
            drafts,
            next_page_token: text(next),
            ..Default::default()
        })
    }

    async fn get_draft(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::GetDraftRequest>,
    ) -> ServiceResult<pb::GetDraftResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let d = self.service.get_draft(&actor, id).await;
        Response::ok(pb::GetDraftResponse {
            draft: self.answer(&actor, d).await?.into(),
            ..Default::default()
        })
    }

    async fn approve_draft(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::ApproveDraftRequest>,
    ) -> ServiceResult<pb::ApproveDraftResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let d = self.service.approve(&actor, id, r.version).await;
        Response::ok(pb::ApproveDraftResponse {
            draft: self.answer(&actor, d).await?.into(),
            ..Default::default()
        })
    }

    async fn reject_draft(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::RejectDraftRequest>,
    ) -> ServiceResult<pb::RejectDraftResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let note = r.note.to_owned();
        let d = self.service.reject(&actor, id, r.version, note).await;
        Response::ok(pb::RejectDraftResponse {
            draft: self.answer(&actor, d).await?.into(),
            ..Default::default()
        })
    }

    async fn retry_draft(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::RetryDraftRequest>,
    ) -> ServiceResult<pb::RetryDraftResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let d = self.service.retry(&actor, id, r.version).await;
        Response::ok(pb::RetryDraftResponse {
            draft: self.answer(&actor, d).await?.into(),
            ..Default::default()
        })
    }

    async fn delete_draft(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::DeleteDraftRequest>,
    ) -> ServiceResult<pb::DeleteDraftResponse> {
        let (actor, id) = (actor(&ctx)?, id(r.id).map_err(to_connect)?);
        let done = self.service.delete_draft(&actor, id, r.version).await;
        done.map_err(to_connect)?;
        Response::ok(pb::DeleteDraftResponse::default())
    }

    async fn get_draft_attachment(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::GetDraftAttachmentRequest>,
    ) -> ServiceResult<pb::GetDraftAttachmentResponse> {
        let (actor, draft) = (actor(&ctx)?, id(r.draft_id).map_err(to_connect)?);
        let file = id(r.attachment_id).map_err(to_connect)?;
        let f = self.service.draft_file(&actor, draft, file).await;
        let f = f.map_err(to_connect)?;
        Response::ok(pb::GetDraftAttachmentResponse {
            attachment: attachment(&f.info, None).into(),
            data: f.data,
            ..Default::default()
        })
    }

    async fn stop_sharing(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::StopSharingRequest>,
    ) -> ServiceResult<pb::StopSharingResponse> {
        let (actor, draft) = (actor(&ctx)?, id(r.draft_id).map_err(to_connect)?);
        let file = id(r.attachment_id).map_err(to_connect)?;
        let d = self.service.stop_sharing(&actor, draft, file).await;
        Response::ok(pb::StopSharingResponse {
            draft: self.answer(&actor, d).await?.into(),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use mailgate_core::kernel::{Duration, Time};
    use mailgate_core::mail::{Content, DraftCopy, DraftData, Link, SharedData};
    use time::macros::datetime;

    use super::*;

    const NOW: Time = datetime!(2027-01-01 12:00 UTC);

    #[test]
    fn a_draft_with_a_link() {
        let file = |id, link| AttachmentInfo {
            id: Uuid::from_u128(id),
            name: "a.zip".into(),
            content_type: "application/zip".into(),
            size: 5,
            sha256: String::new(),
            link,
        };
        let later = |hours| NOW + Duration::hours(hours);
        let d = DraftData {
            id: Uuid::from_u128(1),
            mailbox_id: Uuid::from_u128(2),
            account_id: Uuid::from_u128(3),
            version: 4,
            state: DraftState::Sent,
            content: Content::default(),
            in_reply_to: String::new(),
            references: Vec::new(),
            message_id: String::new(),
            connection: None,
            decided_at: None,
            decision_note: String::new(),
            attachments: vec![file(5, true), file(6, false)],
            copy: DraftCopy::default(),
            copy_error: String::new(),
            attempts: 1,
            last_error: String::new(),
            sending_since: None,
            sent_at: Some(later(1)),
            created_at: NOW,
            updated_at: later(2),
        };
        let state = FileState {
            link: Link {
                url: "https://mail.example.org/f/TOKEN".into(),
                file: SharedData {
                    info: file(5, true),
                    draft_id: d.id,
                    account_id: d.account_id,
                    version: 1,
                    token: "TOKEN".into(),
                    file: Uuid::from_u128(7),
                    keep_days: 30,
                    keep_after_days: 7,
                    expires_at: datetime!(2027-02-01 12:00 UTC),
                    served: 0,
                    downloads: 2,
                    downloaded_at: Some(later(3)),
                    ended_at: None,
                },
            },
            available: true,
        };
        let links = HashMap::from([(Uuid::from_u128(5), state)]);
        let p = to_proto(&Draft::restore(d), false, &links);
        assert_eq!(p.state, to_state(DraftState::Sent));
        assert_eq!((p.version, p.connection_id.as_str()), (4, ""));
        assert!(p.decided_at.as_option().is_none());
        assert_eq!(p.sent_at.as_option(), Some(&time(later(1))));
        let [with, without] = &p.attachments[..] else {
            panic!("{:?}", p.attachments)
        };
        assert!(without.link.as_option().is_none());
        let link = with.link.as_option().unwrap();
        assert_eq!(link.url, "https://mail.example.org/f/TOKEN");
        assert_eq!((link.available, link.downloads), (true, 2));
        assert_eq!(link.last_day, "2027-01-31");
        assert_eq!(link.first_downloaded_at.as_option(), Some(&time(later(3))));
        assert!(link.ended_at.as_option().is_none());
        for s in DraftState::ALL {
            assert_eq!(back(DraftState::ALL, to_state, to_state(*s)), Some(*s));
        }
        assert_eq!(back(DraftState::ALL, to_state, EnumValue::from(0)), None);
    }
}
