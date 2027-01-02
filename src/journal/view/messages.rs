use crate::journal::event::JournalDomainEvent;
use crate::journal::transaction::entry::{EntryKind, TransactionEntry};
use crate::monkesto::journal as public;

fn entry(entry: TransactionEntry) -> public::TransactionEntry {
    let mut message = public::TransactionEntry {
        id: entry.entry_id.to_string(),
        journal_id: entry.journal_id.to_string(),
        amount: entry.amount,
        side: entry.entry_side as i32,
        ..Default::default()
    };
    match entry.entry_kind {
        EntryKind::Account { account_id } => message.account_id = account_id.to_string(),
        EntryKind::Activity {
            activity_id,
            fund_id,
        } => {
            message.activity_id = activity_id.to_string();
            message.fund_id = fund_id.to_string();
        }
    }
    message
}

pub(super) fn public_event(
    event: JournalDomainEvent,
    date: String,
) -> Option<(&'static str, public::JournalEvent)> {
    use public::journal_event::Change;
    let mut message = public::JournalEvent {
        organization_id: event.organization_id().to_string(),
        ..Default::default()
    };
    let (kind, change) = match event {
        JournalDomainEvent::JournalCreated {
            journal_id, name, ..
        } => {
            message.journal_id = journal_id.to_string();
            (
                "JournalCreated",
                Change::Created(public::JournalCreated {
                    name: name.to_string(),
                }),
            )
        }
        JournalDomainEvent::JournalDeleted { journal_id, .. } => {
            message.journal_id = journal_id.to_string();
            ("JournalDeleted", Change::Deleted(public::JournalDeleted {}))
        }
        JournalDomainEvent::AccountCreated {
            account_id,
            name,
            account_type,
            ..
        } => {
            message.account_id = account_id.to_string();
            (
                "AccountCreated",
                Change::AccountCreated(public::AccountCreated {
                    name: name.to_string(),
                    account_type: account_type as i32,
                }),
            )
        }
        JournalDomainEvent::AccountRenamed {
            account_id, name, ..
        } => {
            message.account_id = account_id.to_string();
            (
                "AccountRenamed",
                Change::AccountRenamed(public::AccountRenamed {
                    name: name.to_string(),
                }),
            )
        }
        JournalDomainEvent::AccountDeleted { account_id, .. } => {
            message.account_id = account_id.to_string();
            (
                "AccountDeleted",
                Change::AccountDeleted(public::AccountDeleted {}),
            )
        }
        JournalDomainEvent::ActivityCreated {
            activity_id,
            activity_name,
            activity_kind,
            ..
        } => {
            message.activity_id = activity_id.to_string();
            (
                "ActivityCreated",
                Change::ActivityCreated(public::ActivityCreated {
                    name: activity_name.to_string(),
                    kind: activity_kind as i32,
                }),
            )
        }
        JournalDomainEvent::FundCreated {
            fund_id, fund_name, ..
        } => {
            message.fund_id = fund_id.to_string();
            (
                "FundCreated",
                Change::FundCreated(public::FundCreated {
                    name: fund_name.to_string(),
                }),
            )
        }
        JournalDomainEvent::TransactionCreated {
            transaction_id,
            entries,
            period,
            memo,
            ..
        } => {
            message.transaction_id = transaction_id.to_string();
            (
                "TransactionCreated",
                Change::TransactionCreated(public::TransactionCreated {
                    date,
                    period: period as i32,
                    memo: memo.map(|memo| memo.to_string()).unwrap_or_default(),
                    entries: entries.0.into_iter().map(entry).collect(),
                }),
            )
        }
        JournalDomainEvent::TransactionEntriesModified {
            transaction_id,
            entries,
            ..
        } => {
            message.transaction_id = transaction_id.to_string();
            (
                "TransactionEntriesModified",
                Change::TransactionEntriesModified(public::TransactionEntriesModified {
                    entries: entries.0.into_iter().map(entry).collect(),
                }),
            )
        }
        _ => return None,
    };
    message.change = Some(change);
    Some((kind, message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        journal::{
            JournalId,
            account::AccountId,
            transaction::{
                FinancialPeriod, TransactionId,
                entry::{EntrySide, TransactionEntries},
            },
        },
        organization::OrganizationId,
    };

    #[test]
    fn transaction_wire_preserves_entry_journals_date_and_large_amounts() {
        let org = OrganizationId::new();
        let journal = JournalId::new();
        let id = TransactionId::new();
        let event = JournalDomainEvent::TransactionCreated {
            organization_id: org,
            transaction_id: id,
            period: FinancialPeriod::January,
            memo: Some(
                crate::journal::transaction::memo::Memo::try_new("Donation".to_owned()).unwrap(),
            ),
            entries: TransactionEntries(vec![TransactionEntry {
                entry_id: i64::MAX,
                journal_id: journal,
                amount: i64::MAX as u64,
                entry_side: EntrySide::Debit,
                entry_kind: EntryKind::Account {
                    account_id: AccountId::new(),
                },
            }]),
        };
        let (kind, message) = public_event(event, "2026-12-31".to_owned()).unwrap();
        assert_eq!(kind, "TransactionCreated");
        assert_eq!(message.organization_id, org.to_string());
        assert_eq!(message.transaction_id, id.to_string());
        assert!(message.journal_id.is_empty());
        let pool = prost_reflect::DescriptorPool::decode(
            include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice(),
        )
        .unwrap();
        let mut payload = prost_reflect::DynamicMessage::new(
            pool.get_message_by_name("monkesto.journal.JournalEvent")
                .unwrap(),
        );
        payload.transcode_from(&message).unwrap();
        let json = serde_json::to_value(payload).unwrap();
        assert_eq!(json["transactionCreated"]["date"], "2026-12-31");
        assert_eq!(json["transactionCreated"]["period"], 1);
        assert_eq!(
            json["transactionCreated"]["entries"][0]["journalId"],
            journal.to_string()
        );
        assert_eq!(
            json["transactionCreated"]["entries"][0]["amount"],
            i64::MAX.to_string()
        );
    }
}
