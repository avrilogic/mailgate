//! The rules and the use cases of mailgate, a module for each part of the
//! business. Nothing in here does input or output; what a module needs from
//! outside is a port (docu/architecture.md).

pub mod account;
pub mod address;
pub mod audit;
pub mod kernel;
pub mod mail;
pub mod oauth;
pub mod pages;
pub mod push;
pub mod report;
pub mod settings;
