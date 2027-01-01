//! Where one module answers what another one asks. Modules do not know each
//! other, so these few adapters belong to the wiring.

use mailgate_core::kernel::{Actor, Result, Uuid, async_trait};
use mailgate_core::{account, mail, oauth, push, settings};

use crate::live::{Hub, Topic};

/// Tells the mail module what the admins set.
pub struct Limits(pub settings::Service);

#[async_trait]
impl mail::Operator for Limits {
    async fn limits(&self) -> Result<mail::Limits> {
        let v = self.0.get().await?.effective();
        let link = if v.share_links { v.max_link_gb } else { 0 };
        Ok(mail::Limits {
            file: i64::from(v.max_attachment_mb) << 20,
            link: i64::from(link) << 30,
            space: i64::from(v.space_gb) << 30,
            keep_days: v.keep_days,
            keep_after_days: v.keep_after_days,
        })
    }
}

/// Passes the mail module's changes to the open web apps.
pub struct Changes(pub Hub);

impl mail::Changes for Changes {
    fn draft_changed(&self, account: Uuid, id: Uuid) {
        self.0.changed(account, Topic::Draft, &id.to_string());
    }

    fn mailbox_changed(&self, account: Uuid, id: Uuid) {
        self.0.changed(account, Topic::Mailbox, &id.to_string());
    }
}

/// How much of the recipients a notification shows.
const MAX_TO: usize = 80;

/// Tells the owner's devices about a draft that waits.
pub struct Waiting(pub push::Service);

#[async_trait]
impl mail::Notifier for Waiting {
    async fn waiting(&self, account: Uuid, d: &mail::DraftData, mailbox: &str) {
        self.0.notify(account, &message(d, mailbox)).await;
    }
}

fn message(d: &mail::DraftData, mailbox: &str) -> push::Message {
    let mut to = d.content.to.join(", ");
    if to.len() > MAX_TO {
        to.truncate(to.floor_char_boundary(MAX_TO));
        to.push('…');
    }
    let subject = match d.content.subject.as_str() {
        "" => "(no subject)",
        subject => subject,
    };
    push::Message {
        title: format!("Approve sending? {subject}"),
        body: format!("From {mailbox} to {to}"),
        url: "/drafts".into(),
        tag: d.id.to_string(),
        draft: Some((d.id, d.version)),
    }
}

/// Says whether an account is active.
pub struct Active(pub account::Service);

#[async_trait]
impl push::Accounts for Active {
    async fn active(&self, id: Uuid) -> Result<bool> {
        self.0.active(id).await
    }
}

#[async_trait]
impl oauth::Accounts for Active {
    async fn active(&self, id: Uuid) -> Result<bool> {
        self.0.active(id).await
    }
}

/// Lets oauth check mailboxes through the mail module.
pub struct Owned(pub mail::Service);

#[async_trait]
impl oauth::Mailboxes for Owned {
    async fn owned(&self, actor: &Actor, ids: &[Uuid]) -> Result<()> {
        for id in ids {
            self.0.get(actor, *id).await?;
        }
        Ok(())
    }
}

/// Ends the connections of an account's agents.
pub struct Connections(pub oauth::Service);

#[async_trait]
impl account::Connections for Connections {
    async fn revoke_connections(&self, actor: &Actor) -> Result<()> {
        self.0.revoke_connections(actor).await
    }
}
