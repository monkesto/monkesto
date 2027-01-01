use std::{env, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let descriptors = PathBuf::from(env::var("OUT_DIR")?).join("monkesto-descriptors.bin");

    prost_build::Config::new()
        .file_descriptor_set_path(&descriptors)
        .compile_protos(
            &[
                "src/id/ident.proto",
                "proto/monkesto/authority/authority.proto",
                "src/journal/transaction/entry/entry.proto",
                "src/time/timestamp.proto",
                "src/authn/event/authn.proto",
                "src/authz/event/authz.proto",
                "src/journal/event/journal.proto",
                "src/name/name.proto",
                "src/journal/transaction/memo/memo.proto",
                "src/journal/instrument/instrument.proto",
                "src/journal/line/line.proto",
                "src/journal/deposit/deposit.proto",
                "src/journal/return/return.proto",
                "proto/monkesto/expense/expense.proto",
                "proto/monkesto/journal/journal.proto",
                "proto/monkesto/organization/organization.proto",
                "src/expense/event/storage.proto",
                "src/organization/event/storage.proto",
            ],
            &["proto", "src"],
        )?;

    Ok(())
}
