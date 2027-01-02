use crate::organization::OrganizationId;
pub mod entry;
pub mod memo;
pub mod views;
use crate::id::Ident;
use axum::Router;
use axum::routing::get;
use axum_login::login_required;
use std::collections::HashSet;

id!(TransactionId, Ident::new16());

pub fn router() -> Router<crate::StateType> {
    Router::new()
        .route(
            "/journal/{org_id}/{journal_id}/transaction",
            get(views::transaction_list_page),
        )
        .route_layer(login_required!(crate::BackendType, login_url = "/signin"))
}

use crate::authority::Authority;
use crate::id;
use crate::journal::error::{JournalResult, TransactionValidationError};
use crate::journal::event::JournalDomainEvent;
use crate::journal::service::stream_lock::{
    append_creation_event_in_tx, assert_multiple_streams_exist, assert_stream_exists,
};
use crate::journal::service::{EventId, EventType, JournalService, StreamType};
use crate::journal::transaction::entry::TransactionEntries;
pub(crate) use crate::journal::transaction::entry::{EntryKind, EntrySide, TransactionEntry};
use crate::journal::transaction::memo::Memo;
use crate::journal::{JournalId, Permissions};
use crate::time::Timestamp;
use chrono::{DateTime, Datelike, Utc};
use serde::Deserialize;
use serde::Serialize;
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::{Database, Decode, Encode, Postgres, Type};
use std::fmt::Debug;
use thiserror::Error;

#[repr(i8)]
#[derive(Copy, Clone, Default, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub enum FinancialPeriod {
    #[default]
    January = 1,
    February,
    March,
    April,
    May,
    June,
    July,
    August,
    September,
    October,
    November,
    December,
}

#[derive(Debug, Error, PartialEq)]
#[error("{0}")]
pub struct FinancialPeriodFromIntError(pub i8);

impl From<DateTime<Utc>> for FinancialPeriod {
    fn from(timestamp: DateTime<Utc>) -> Self {
        Self::try_from(timestamp.month() as i8)
            .expect("chrono timestamps should always have a valid month")
    }
}

impl TryFrom<i8> for FinancialPeriod {
    type Error = FinancialPeriodFromIntError;

    fn try_from(value: i8) -> Result<Self, Self::Error> {
        match value {
            x if x == FinancialPeriod::January as i8 => Ok(FinancialPeriod::January),
            x if x == FinancialPeriod::February as i8 => Ok(FinancialPeriod::February),
            x if x == FinancialPeriod::March as i8 => Ok(FinancialPeriod::March),
            x if x == FinancialPeriod::April as i8 => Ok(FinancialPeriod::April),
            x if x == FinancialPeriod::May as i8 => Ok(FinancialPeriod::May),
            x if x == FinancialPeriod::June as i8 => Ok(FinancialPeriod::June),
            x if x == FinancialPeriod::July as i8 => Ok(FinancialPeriod::July),
            x if x == FinancialPeriod::August as i8 => Ok(FinancialPeriod::August),
            x if x == FinancialPeriod::September as i8 => Ok(FinancialPeriod::September),
            x if x == FinancialPeriod::October as i8 => Ok(FinancialPeriod::October),
            x if x == FinancialPeriod::November as i8 => Ok(FinancialPeriod::November),
            x if x == FinancialPeriod::December as i8 => Ok(FinancialPeriod::December),
            _ => Err(FinancialPeriodFromIntError(value)),
        }
    }
}

impl Type<Postgres> for FinancialPeriod {
    fn type_info() -> <Postgres as Database>::TypeInfo {
        <&i16 as Type<Postgres>>::type_info()
    }
}

impl<'q> Encode<'q, Postgres> for FinancialPeriod {
    fn encode_by_ref(
        &self,
        buf: &mut <Postgres as Database>::ArgumentBuffer<'q>,
    ) -> Result<IsNull, BoxDynError> {
        <i16 as Encode<Postgres>>::encode(*self as i16, buf)
    }
}

impl<'r> Decode<'r, Postgres> for FinancialPeriod {
    fn decode(value: <Postgres as Database>::ValueRef<'r>) -> Result<Self, BoxDynError> {
        let int16 = <i16 as Decode<Postgres>>::decode(value)?;
        Ok(Self::try_from(int16 as i8)?)
    }
}

pub struct TransactionState {
    pub transaction_id: TransactionId,
    pub entries: TransactionEntries,
    pub memo: Option<Memo>,
}

impl JournalService {
    #[allow(clippy::too_many_arguments)]
    pub async fn create_transaction(
        &self,
        org_id: OrganizationId,
        transaction_id: TransactionId,
        entries: TransactionEntries,
        period: FinancialPeriod,
        memo: Option<Memo>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::CREATE)
            .await?;
        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::TransactionCreated {
                organization_id: org_id,
                transaction_id,
                period,
                memo,
                entries,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_transaction_on_date(
        &self,
        org_id: OrganizationId,
        transaction_id: TransactionId,
        entries: TransactionEntries,
        period: FinancialPeriod,
        date: crate::journal::Date,
        memo: Option<Memo>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::CREATE)
            .await?;
        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::TransactionCreated {
                organization_id: org_id,
                transaction_id,
                period,
                memo,
                entries,
            },
            authority,
            timestamp,
            Some(Timestamp(
                date.and_hms_opt(0, 0, 0).expect("midnight").and_utc(),
            )),
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    pub async fn list_journal_transactions(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        authority: Authority,
    ) -> JournalResult<Vec<(TransactionState, Authority, Timestamp)>> {
        self.validate_permissions(org_id, authority, Permissions::READ)
            .await?;

        // TODO(Gabriel): pagination
        let transactions = sqlx::query!(
            r#"
            SELECT t.id as "transaction_id: TransactionId", t.memo as "memo: Memo", t.entries as "entries: TransactionEntries", e.authority as "authority: Authority", e.timestamp as "timestamp: Timestamp", e.display_timestamp as "display_timestamp: Timestamp"
            FROM transactions t
            INNER JOIN journal_events e
                ON e.organization_id = t.organization_id AND e.stream_id = t.id AND e.stream_type = $2 AND e.event_type = $3
            WHERE t.organization_id = $4 AND EXISTS (SELECT FROM transaction_entries te WHERE te.organization_id = t.organization_id AND te.transaction_id = t.id AND te.journal_id = $1)
            ORDER BY COALESCE(e.display_timestamp, e.timestamp) DESC
            "#,
            journal_id as JournalId,
            StreamType::Transaction as i16,
            EventType::TransactionCreated as i16,
            org_id as OrganizationId,
        )
            .fetch_all(self.pool())
            .await?.into_iter().map(|t| {
            let timestamp = t.display_timestamp.unwrap_or(t.timestamp);

            (TransactionState {
                transaction_id: t.transaction_id,
                entries: TransactionEntries(t.entries.0.into_iter().filter(|entry| entry.journal_id == journal_id).collect()),
                memo: t.memo,
            }, t.authority, timestamp)
        }).collect();

        Ok(transactions)
    }
}

/// Every journal in an organization transaction must balance independently.
pub(crate) fn validate_entries(entries: &TransactionEntries) -> JournalResult<Vec<JournalId>> {
    use std::collections::HashMap;
    if entries.0.is_empty() {
        return Err(TransactionValidationError::NoTransactionEntries.into());
    }
    let mut ids = HashSet::new();
    let mut balances: HashMap<JournalId, i128> = HashMap::new();
    for entry in &entries.0 {
        if !ids.insert(entry.entry_id) {
            return Err(TransactionValidationError::EntryIdCollision(entry.entry_id).into());
        }
        if entry.amount > i64::MAX as u64 {
            return Err(TransactionValidationError::OutOfRange(entry.amount.to_string()).into());
        }
        let delta = i128::from(entry.amount)
            * if entry.entry_side == EntrySide::Debit {
                1
            } else {
                -1
            };
        *balances.entry(entry.journal_id).or_default() += delta;
    }
    let mut journals: Vec<_> = balances.keys().copied().collect();
    journals.sort_by_key(ToString::to_string);
    for journal in &journals {
        if balances[journal] != 0 {
            return Err(TransactionValidationError::ImbalancedJournal(*journal).into());
        }
    }
    Ok(journals)
}

pub(crate) async fn validate_event_entries(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    event: &JournalDomainEvent,
) -> JournalResult<()> {
    let entries = match event {
        JournalDomainEvent::TransactionCreated { entries, .. }
        | JournalDomainEvent::TransactionEntriesModified { entries, .. } => entries,
        _ => return Ok(()),
    };
    let org = event.organization_id();
    for journal in validate_entries(entries)? {
        assert_stream_exists(tx, org, Some(journal), journal, StreamType::Journal).await?;
    }
    let mut accounts = Vec::new();
    let mut activities = Vec::new();
    let mut funds = Vec::new();
    for entry in &entries.0 {
        match entry.entry_kind {
            EntryKind::Account { account_id } => accounts.push(account_id),
            EntryKind::Activity {
                activity_id,
                fund_id,
            } => {
                activities.push(activity_id);
                funds.push(fund_id);
            }
        }
    }
    accounts.sort_by_key(ToString::to_string);
    accounts.dedup();
    activities.sort_by_key(ToString::to_string);
    activities.dedup();
    funds.sort_by_key(ToString::to_string);
    funds.dedup();
    assert_multiple_streams_exist(tx, org, None, &accounts, StreamType::Account).await?;
    assert_multiple_streams_exist(tx, org, None, &activities, StreamType::Activity).await?;
    assert_multiple_streams_exist(tx, org, None, &funds, StreamType::Fund).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::account::AccountId;
    use prost::Message;

    fn entry(id: i64, journal: JournalId, side: EntrySide, amount: u64) -> TransactionEntry {
        TransactionEntry {
            journal_id: journal,
            entry_id: id,
            amount,
            entry_side: side,
            entry_kind: EntryKind::Account {
                account_id: AccountId::default(),
            },
        }
    }

    #[test]
    fn organization_total_cannot_hide_unbalanced_journals() {
        let a = JournalId::new();
        let b = JournalId::new();
        let entries = TransactionEntries(vec![
            entry(1, a, EntrySide::Debit, 100),
            entry(2, b, EntrySide::Credit, 100),
        ]);
        assert!(matches!(
            validate_entries(&entries),
            Err(crate::journal::error::JournalError::TransactionValidation(
                TransactionValidationError::ImbalancedJournal(_)
            ))
        ));
    }

    #[test]
    fn independent_journals_balance_and_roundtrip_in_the_same_transaction() {
        let a = JournalId::new();
        let b = JournalId::new();
        let entries = TransactionEntries(vec![
            entry(1, a, EntrySide::Debit, 100),
            entry(2, a, EntrySide::Credit, 100),
            entry(3, b, EntrySide::Debit, 200),
            entry(4, b, EntrySide::Credit, 200),
        ]);
        assert_eq!(validate_entries(&entries).unwrap().len(), 2);
        let proto = crate::proto::journal::transaction::entry::entry::ProtoTransactionEntries::from(
            entries.clone(),
        );
        let decoded =
            crate::proto::journal::transaction::entry::entry::ProtoTransactionEntries::decode(
                proto.encode_to_vec().as_slice(),
            )
            .unwrap();
        assert_eq!(TransactionEntries::try_from(decoded).unwrap(), entries);
    }

    #[test]
    fn entries_without_a_journal_are_not_accepted_as_legacy_data() {
        let proto = crate::proto::journal::transaction::entry::entry::ProtoTransactionEntry::from(
            entry(1, JournalId::new(), EntrySide::Debit, 100),
        );
        let length = proto.journal_id.encoded_len();
        assert!(length < 128);
        let mut bytes = proto.encode_to_vec();
        // Field 5 is last: strip its tag, length, and nested journal message.
        bytes.truncate(bytes.len() - 2 - length);
        if let Ok(decoded) =
            crate::proto::journal::transaction::entry::entry::ProtoTransactionEntry::decode(
                bytes.as_slice(),
            )
        {
            assert!(TransactionEntry::try_from(decoded).is_err());
        }
    }

    #[test]
    fn empty_duplicate_and_out_of_range_entries_are_rejected() {
        let journal = JournalId::new();
        assert!(validate_entries(&TransactionEntries(vec![])).is_err());
        assert!(
            validate_entries(&TransactionEntries(vec![
                entry(1, journal, EntrySide::Debit, 100),
                entry(1, journal, EntrySide::Credit, 100)
            ]))
            .is_err()
        );
        assert!(
            validate_entries(&TransactionEntries(vec![
                entry(1, journal, EntrySide::Debit, u64::MAX),
                entry(2, journal, EntrySide::Credit, u64::MAX)
            ]))
            .is_err()
        );
    }
}
