fn main() {
    prost_build::compile_protos(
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
            "src/journal/donation/donation_entry/donation_entry.proto",
            "proto/monkesto/expense/expense.proto",
            "src/expense/event/storage.proto",
        ],
        &["proto", "src"],
    )
    .expect("failed to compile protos")
}
