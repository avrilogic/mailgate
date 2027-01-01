//! The dependency rule of the constitution as a test. The crate boundary does
//! most of the work: `mailgate-core` cannot use what its Cargo.toml does not
//! name. This test guards that list and the borders between modules. A failing
//! test means the code is in the wrong place. Widening the rule is a change of
//! the constitution, not a fix.

use std::fs;
use std::path::{Path, PathBuf};

/// What the core may depend on: nothing that does input or output.
const CORE_CRATES: &[&str] = &["async-trait", "base64", "sha2", "time", "url", "uuid"];

/// What the core gets from its service or from a port instead.
const NOT_IN_CORE: &[(&str, &str)] = &[
    ("now_utc", "use the service's `now`"),
    ("SystemTime", "use the service's `now`"),
    ("Instant", "use the service's `now`"),
    ("Uuid::now_v7", "use the service's `new_id`"),
    ("Uuid::new_v", "use the service's `new_id`"),
    ("std::fs", "put it behind a port"),
    ("std::net", "put it behind a port"),
    ("std::env", "put it behind a port"),
    ("std::process", "put it behind a port"),
];

/// What a module says to the world outside: `mail/pg.rs` or the files of `mail/pg/`.
const ADAPTERS: &[&str] = &[
    "autoconfig",
    "files",
    "google",
    "imap",
    "mcp",
    "pg",
    "postgate",
    "rpc",
    "smtp",
    "web",
    "webpush",
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Every Rust file below `dir` with its path relative to it, without
/// comments and without the tests at its end.
fn sources(dir: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(next) = open.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = fs::read_to_string(&path).unwrap();
                let code: Vec<&str> = text
                    .lines()
                    .take_while(|l| l.trim() != "#[cfg(test)]")
                    .filter(|l| !l.trim_start().starts_with("//"))
                    .collect();
                let name = path.strip_prefix(dir).unwrap().to_string_lossy();
                found.push((name.replace('\\', "/"), one_by_one(&code.join("\n"))));
            }
        }
    }
    assert!(found.len() > 5, "the test looks in the wrong place");
    found
}

/// Adds what an import in braces takes, name by name: `a::{b, c::d}` also as
/// `a::b` and `a::c::d`.
fn one_by_one(code: &str) -> String {
    let mut all = code.to_owned();
    for path in ["crate::", "super::", "mailgate_core::"] {
        for (at, _) in code.match_indices(&format!("{path}{{")) {
            let (mut depth, mut start) = (0, 0);
            let list = &code[at + path.len() + 1..];
            for (i, c) in list.char_indices() {
                if depth == 0 && matches!(c, ',' | '}') {
                    all += &format!("\n{path}{}", list[start..i].trim());
                    start = i + 1;
                }
                match c {
                    '{' => depth += 1,
                    '}' if depth == 0 => break,
                    '}' => depth -= 1,
                    _ => {}
                }
            }
        }
    }
    all
}

/// The modules of the core: its folders and files, without what all share.
fn modules() -> Vec<String> {
    let entries = fs::read_dir(crates().join("core/src")).unwrap();
    let names = entries.map(|e| e.unwrap().path());
    let names = names.map(|p| p.file_stem().unwrap().to_string_lossy().into_owned());
    let mut list: Vec<String> = names
        .filter(|m| !["lib", "kernel", "address"].contains(&m.as_str()))
        .collect();
    list.push("live".into());
    list.sort();
    list
}

/// Whether the code names this module of a crate, not one that begins alike.
fn names(code: &str, path: &str) -> bool {
    code.match_indices(path).any(|(at, _)| {
        let next = code[at + path.len()..].chars().next();
        !next.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// The rules a file of the core breaks.
fn core_breaks(name: &str, code: &str, modules: &[String]) -> Vec<String> {
    let own = name.split('/').next().unwrap().trim_end_matches(".rs");
    let mut broken: Vec<String> = NOT_IN_CORE
        .iter()
        .filter(|(word, _)| code.contains(word))
        .map(|(word, instead)| format!("core/{name} uses {word}: {instead}"))
        .collect();
    for m in modules.iter().filter(|m| *m != own) {
        if names(code, &format!("crate::{m}")) {
            broken.push(format!(
                "core/{name} reaches into {m}: modules do not know each other"
            ));
        }
    }
    broken
}

/// The rules a file of the server breaks.
fn server_breaks(name: &str, code: &str, modules: &[String]) -> Vec<String> {
    let mut broken = Vec::new();
    let mut check = |bad: bool, why: &str| {
        if bad {
            broken.push(format!("server/{name}: {why}"));
        }
    };
    let parts: Vec<&str> = name.trim_end_matches(".rs").split('/').collect();
    let own = parts[0];
    // The wiring knows everything.
    if ["lib", "main", "admin", "ties"].contains(&own) {
        return broken;
    }
    if !modules.iter().any(|m| m == own) {
        check(
            names(code, "mailgate_api"),
            "protobuf types stay in the rpc files",
        );
        for m in modules {
            let core = names(code, &format!("mailgate_core::{m}"));
            check(
                core || names(code, &format!("crate::{m}")),
                &format!("platform code serves every module and does not know {m}"),
            );
        }
        return broken;
    }
    let adapter = parts.get(1).copied().unwrap_or("mod");
    check(
        names(code, "mailgate_api") && adapter != "rpc",
        "protobuf types stay in the rpc files",
    );
    check(
        names(code, "sqlx") && adapter != "pg",
        "SQL stays in the pg files",
    );
    for m in modules.iter().filter(|m| *m != own) {
        check(
            names(code, &format!("crate::{m}")) || names(code, &format!("mailgate_core::{m}")),
            &format!("a module does not reach into {m}"),
        );
    }
    for other in ADAPTERS.iter().filter(|a| **a != adapter) {
        check(
            names(code, &format!("crate::{own}::{other}"))
                || (parts.len() == 2 && names(code, &format!("super::{other}"))),
            "adapters of a module do not know each other",
        );
    }
    broken
}

#[test]
fn the_core_depends_on_nothing_that_does_input_or_output() {
    let manifest = fs::read_to_string(crates().join("core/Cargo.toml")).unwrap();
    let (_, rest) = manifest.split_once("[dependencies]").unwrap();
    let section = rest.split("\n[").next().unwrap();
    let named: Vec<&str> = section
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split(['.', ' ', '=']).next().unwrap())
        .collect();
    assert!(!named.is_empty());
    for name in named {
        assert!(
            CORE_CRATES.contains(&name),
            "mailgate-core depends on {name}: put it behind a port"
        );
    }
}

#[test]
fn every_file_keeps_to_its_place() {
    let modules = modules();
    let mut broken = Vec::new();
    for (name, code) in sources(&crates().join("core/src")) {
        broken.extend(core_breaks(&name, &code, &modules));
    }
    for (name, code) in sources(&crates().join("server/src")) {
        broken.extend(server_breaks(&name, &code, &modules));
    }
    assert!(broken.is_empty(), "\n{}", broken.join("\n"));
}

/// The rules themselves, so that nobody loosens them by accident.
#[test]
fn rules() {
    let modules = ["account", "audit", "live", "mail", "oauth", "report"].map(str::to_owned);
    assert!(modules.iter().all(|m| self::modules().contains(m)));
    let core = |name, code| core_breaks(name, code, &modules).is_empty();
    assert!(core("mail/service.rs", "use crate::kernel::Actor;"));
    assert!(core("mail/service.rs", "use crate::mail::Draft;"));
    assert!(!core("mail/service.rs", "use crate::account::Account;"));
    assert!(!core("audit.rs", "use crate::account::Account;"));
    assert!(!core("mail/draft.rs", "let now = Time::now_utc();"));
    assert!(!core("account/service.rs", "std::env::var(name)"));

    let server = |name, code| server_breaks(name, code, &modules).is_empty();
    assert!(server("mail/pg/drafts.rs", "use sqlx::PgPool;"));
    assert!(server("audit/pg.rs", "use sqlx::PgPool;"));
    assert!(!server("mail/rpc/drafts.rs", "use sqlx::PgPool;"));
    assert!(server("mail/rpc/mod.rs", "use mailgate_api::v1 as pb;"));
    assert!(!server("mail/pg/mod.rs", "use mailgate_api::v1 as pb;"));
    assert!(!server("mail/pg/mod.rs", "use crate::account::pg::Store;"));
    assert!(!server("mail/imap/mod.rs", "use mailgate_core::oauth::X;"));
    assert!(!server("mail/rpc/mod.rs", "use crate::mail::pg::Store;"));
    assert!(!server("audit/rpc.rs", "use super::pg::Store;"));
    assert!(!server("config.rs", "use mailgate_api::v1 as pb;"));
    assert!(server("db.rs", "use sqlx::PgPool;"));
    assert!(!server("rpcx.rs", "use mailgate_core::mail::Draft;"));
    let several = one_by_one("use mailgate_core::{kernel::{self, Kind}, mail};");
    assert!(!server("rpcx.rs", &several));
    assert!(server("admin.rs", "use mailgate_api::v1 as pb;"));
}
