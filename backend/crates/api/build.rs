//! Turns the checked-in descriptor set into messages and service traits.
//! `npm run gen` in webui/ writes it from proto/, so building this crate needs
//! neither buf nor protoc. CI checks that it is up to date.

fn main() {
    println!("cargo:rerun-if-changed=mailgate.binpb");
    connectrpc_build::Config::new()
        .files(&[
            "mailgate/v1/account.proto",
            "mailgate/v1/admin.proto",
            "mailgate/v1/audit.proto",
            "mailgate/v1/connection.proto",
            "mailgate/v1/draft.proto",
            "mailgate/v1/live.proto",
            "mailgate/v1/mailbox.proto",
            "mailgate/v1/page.proto",
            "mailgate/v1/push.proto",
            "mailgate/v1/report.proto",
        ])
        .descriptor_set("mailgate.binpb")
        .include_file("_connectrpc.rs")
        .compile()
        .expect("generate code from mailgate.binpb");
}
