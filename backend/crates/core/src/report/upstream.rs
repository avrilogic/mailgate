//! Reports to the author of mailgate, if the operator allows them.

use std::collections::BTreeMap;

use crate::kernel::{Actor, Result};

use super::{invalid, named};

named! {
    /// Who may send a report to the author of mailgate.
    Role {
        Guests = "guests",
        Users = "users",
        Admins = "admins",
    }
}

named! {
    /// Where a report goes.
    Target {
        /// The postgate of whoever runs this installation.
        Operator = "operator",
        /// The outpost of mailgate's author.
        Author = "author",
    }
}

named! {
    /// What an installation may tell the author about itself.
    Info {
        Version = "version",
        Platform = "platform",
        Instance = "instance",
        Contact = "contact",
    }
}

/// What an installation tells the author about itself, by the name of the
/// [`Info`].
pub type Told = BTreeMap<&'static str, String>;

/// The operator's choices.
#[derive(Clone, Debug)]
pub struct UpstreamSettings {
    /// Who may send: guests include users, users include admins.
    pub reporters: Role,
    /// What goes along; the wiring fills in the values.
    pub info: Vec<(Info, String)>,
}

impl Default for UpstreamSettings {
    fn default() -> Self {
        UpstreamSettings {
            reporters: Role::Admins,
            info: Vec::new(),
        }
    }
}

impl UpstreamSettings {
    /// mailgate has no guests: everybody is signed in, so guests and users mean
    /// the same here.
    pub(super) fn may_report(&self, actor: &Actor) -> bool {
        self.reporters != Role::Admins || actor.admin
    }

    /// What goes along and is known.
    pub fn told(&self) -> Told {
        let known = self.info.iter().filter(|(_, value)| !value.is_empty());
        known.map(|(i, value)| (i.name(), value.clone())).collect()
    }
}

/// Reads a list such as "version,platform".
pub fn parse_info(list: &str) -> Result<Vec<Info>> {
    let names = list.split(',').map(|name| name.trim().to_lowercase());
    let names = names.filter(|name| !name.is_empty());
    let info = |name: String| {
        Info::named(&name).ok_or_else(|| {
            invalid(format!(
                "unknown upstream info {name:?}; use version, platform, instance, contact"
            ))
        })
    };
    names.map(info).collect()
}
