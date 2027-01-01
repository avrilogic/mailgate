//! Connections: what a person grants a client.

use crate::kernel::{Actor, Kind, Result, Time, Uuid, refusal};

use super::Client;
use super::client::MAX_NAME;

const MAX_MAILBOXES: usize = 50;

/// A connection as it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionData {
    pub id: Uuid,
    pub account_id: Uuid,
    pub client_id: String,
    pub version: i64,
    pub name: String,
    pub mailboxes: Vec<Uuid>,
    pub created_at: Time,
    pub last_used_at: Option<Time>,
    pub revoked_at: Option<Time>,
}

/// One person's grant to one client: which of their mailboxes the client's
/// agent may use. Revoked is final.
#[derive(Clone, Debug)]
pub struct Connection(ConnectionData);

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    match name.chars().count() {
        1..=MAX_NAME => Ok(name.into()),
        _ => Err(refusal(
            Kind::Invalid,
            format!("the name must have 1 to {MAX_NAME} characters"),
        )),
    }
}

fn clean_mailboxes(ids: Vec<Uuid>) -> Result<Vec<Uuid>> {
    if ids.len() > MAX_MAILBOXES {
        return Err(refusal(
            Kind::Invalid,
            format!("at most {MAX_MAILBOXES} mailboxes per connection"),
        ));
    }
    let mut list = Vec::with_capacity(ids.len());
    for id in ids {
        if !list.contains(&id) {
            list.push(id);
        }
    }
    Ok(list)
}

impl Connection {
    /// Grants a client access to mailboxes. Granting none is allowed: the agent
    /// then sees no mailbox until the person adds one. An empty name takes the
    /// client's.
    pub fn new(
        id: Uuid,
        account_id: Uuid,
        client: &Client,
        name: &str,
        mailboxes: Vec<Uuid>,
        now: Time,
    ) -> Result<Connection> {
        let name = match name.trim() {
            "" => &client.name,
            name => name,
        };
        Ok(Connection(ConnectionData {
            id,
            account_id,
            client_id: client.id.clone(),
            version: 1,
            name: clean_name(name)?,
            mailboxes: clean_mailboxes(mailboxes)?,
            created_at: now,
            last_used_at: Some(now),
            revoked_at: None,
        }))
    }

    /// Rebuilds a stored connection; only stores call it.
    pub fn restore(d: ConnectionData) -> Connection {
        Connection(d)
    }

    pub fn data(&self) -> &ConnectionData {
        &self.0
    }

    /// Whether it was not revoked.
    pub fn active(&self) -> bool {
        self.0.revoked_at.is_none()
    }

    /// Renames it and sets its mailboxes.
    pub fn change(&mut self, name: &str, mailboxes: Vec<Uuid>) -> Result<()> {
        if !self.active() {
            return Err(refusal(
                Kind::Precondition,
                "the connection is revoked; the agent must connect again",
            ));
        }
        let (name, mailboxes) = (clean_name(name)?, clean_mailboxes(mailboxes)?);
        (self.0.name, self.0.mailboxes) = (name, mailboxes);
        Ok(())
    }

    /// Sets what the person chose when the client asked again. An empty name
    /// keeps the old one.
    pub fn grant(&mut self, name: &str, mailboxes: Vec<Uuid>, now: Time) -> Result<()> {
        match name {
            "" => self.change(&self.0.name.clone(), mailboxes)?,
            name => self.change(name, mailboxes)?,
        }
        self.0.last_used_at = Some(now);
        Ok(())
    }

    /// Ends the connection; its tokens stop working.
    pub fn revoke(&mut self, now: Time) -> Result<()> {
        if !self.active() {
            return Err(refusal(
                Kind::Precondition,
                "the connection is already revoked",
            ));
        }
        self.0.revoked_at = Some(now);
        Ok(())
    }

    /// Who an agent with a token of this connection is.
    pub fn actor(&self) -> Actor {
        Actor {
            id: self.0.account_id,
            admin: false,
            connection: Some(self.0.id),
            mailboxes: self.0.mailboxes.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth::Registration;

    #[test]
    fn grants_and_ends() {
        let now = Time::UNIX_EPOCH;
        let r = Registration {
            name: "App".into(),
            redirect_uris: vec!["https://app.example.test/cb".into()],
            ..Default::default()
        };
        let client = Client::new("cid".into(), r, None, now).unwrap();
        let (a, b, id) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let new = |name: &str, mailboxes| Connection::new(id, a, &client, name, mailboxes, now);
        let mut c = new(" ", vec![a, a, b]).unwrap();
        assert_eq!(
            (c.data().name.as_str(), c.data().mailboxes.len()),
            ("App", 2)
        );
        let actor = c.actor();
        assert!(actor.agent() && actor.may_use(a) && !actor.may_use(id));
        assert!(new(&"x".repeat(101), vec![]).unwrap_err().is(Kind::Invalid));
        assert!(new("", vec![a; 51]).unwrap_err().is(Kind::Invalid));

        c.grant("", vec![b], now).unwrap();
        assert_eq!(
            (c.data().name.as_str(), &c.data().mailboxes),
            ("App", &vec![b])
        );
        c.grant("Other", vec![], now).unwrap();
        assert_eq!(c.data().name, "Other");

        c.revoke(now).unwrap();
        assert!(!c.active());
        assert!(c.change("x", vec![]).unwrap_err().is(Kind::Precondition));
        assert!(c.revoke(now).unwrap_err().is(Kind::Precondition));
    }
}
