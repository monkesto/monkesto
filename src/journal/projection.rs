use crate::journal::service::{EventId, JournalService};
use crate::journal::transaction::entry::EntryKind;
use crate::journal::{JournalDomainEvent, JournalId};
use crate::organization::OrganizationId;
use crate::proto::journal::transaction::entry::entry::ProtoTransactionEntries;
use axum_login::tracing::error;
use prost::Message;
use serde_json::{Value, json};
use sqlx::postgres::PgListener;
use sqlx::types::Json;
use sqlx::{Acquire, PgPool};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::{sleep, timeout};

const BATCH_SIZE: i64 = 250;
const POLL_INTERVAL: Duration = Duration::from_secs(5);
pub(super) const APPLICATION_CHANNEL: &str = "journal_projection";

pub(super) async fn install_sql(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;

    // Serialize startup installs before replacing the triggers used by event writers.
    sqlx::raw_sql("LOCK TABLE journal_events IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    for script in [
        include_str!("projection/sql/assign_journal_event_id.sql"),
        include_str!("projection/sql/signal_journal_events.sql"),
        include_str!("projection/sql/apply_journal_projection_batch.sql"),
    ] {
        sqlx::raw_sql(script).execute(&mut *tx).await?;
    }

    tx.commit().await
}

pub(super) async fn run(pool: PgPool) -> Result<!, sqlx::Error> {
    let mut listener = PgListener::connect_with(&pool).await?;
    listener.listen("journal_events").await?;

    loop {
        match project_incoming_events(&pool).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(err) => {
                error!(%err, "failed to claim or commit journal projection batch");
                sleep(POLL_INTERVAL).await;
                continue;
            }
        }

        tokio::select! {
            _ = sleep(POLL_INTERVAL) => {}
            notification = listener.recv() => {
                if let Err(err) = notification {
                    error!(%err, "failed to receive journal event notification");
                    sleep(POLL_INTERVAL).await;
                }
            }
        }
    }
}

async fn project_incoming_events(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let Some(claim) = sqlx::query!(
        r#"SELECT p.organization_id AS "organization_id: OrganizationId", p.last_processed_event_id
         FROM journal_projection_checkpoint p
         WHERE p.retry_after <= now() AND EXISTS (
             SELECT 1 FROM journal_events e
             WHERE e.organization_id = p.organization_id AND e.event_id > p.last_processed_event_id
         )
         ORDER BY p.last_processed_event_id, p.organization_id
         LIMIT 1
         FOR UPDATE OF p SKIP LOCKED"#,
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        tx.rollback().await?;
        return Ok(false);
    };

    let org_id = claim.organization_id;
    let checkpoint = claim.last_processed_event_id;

    // Keep the organization checkpoint lock while recording a retry after a failed batch.
    let mut batch = tx.begin().await?;
    let applied = async {
        let events = sqlx::query!(
            r#"SELECT event_id, journal_id AS "journal_id: JournalId", payload FROM journal_events
         WHERE organization_id = $1 AND event_id > $2
         ORDER BY event_id
         LIMIT $3"#,
            org_id as OrganizationId,
            checkpoint,
            BATCH_SIZE,
        )
        .fetch_all(&mut *batch)
        .await?;

        if events.is_empty() {
            return Ok(());
        }

        let mut records = Vec::with_capacity(events.len());
        for row in events {
            let payload = JournalDomainEvent::decode_payload(&row.payload, org_id)
                .map_err(|err| sqlx::Error::Decode(Box::new(err)))?;
            if payload.organization_id() != org_id || payload.journal_id() != row.journal_id {
                return Err(sqlx::Error::Protocol(format!(
                    "organization {org_id} event {} has a different scope in its payload",
                    row.event_id,
                )));
            }
            let mut record = projection_record(row.event_id, payload);
            record["journal_id"] = json!(row.journal_id.map(|journal_id| journal_id.to_string()));
            records.push(record);
        }

        sqlx::query!(
            "WITH advanced AS (
                 UPDATE journal_projection_checkpoint
                 SET last_processed_event_id = apply_journal_projection_batch($1, $2),
                     retry_after = '-infinity'
                 WHERE organization_id = $1
                 RETURNING organization_id
             )
             SELECT pg_notify($3, organization_id) FROM advanced",
            org_id as OrganizationId,
            Json(records) as Json<Vec<Value>>,
            APPLICATION_CHANNEL,
        )
        .execute(&mut *batch)
        .await?;
        Ok(())
    }
    .await;

    match applied {
        Ok(()) => batch.commit().await?,
        Err(err) => {
            batch.rollback().await?;
            error!(%err, %org_id, checkpoint, "failed to apply journal projection batch");
            sqlx::query!(
                "UPDATE journal_projection_checkpoint
                 SET retry_after = now() + interval '5 seconds'
                 WHERE organization_id = $1",
                org_id as OrganizationId,
            )
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

pub(super) async fn forward_applications(
    mut listener: PgListener,
    applications: broadcast::Sender<OrganizationId>,
) {
    loop {
        match listener.recv().await {
            Ok(notification) => {
                if let Ok(org_id) = notification.payload().parse() {
                    let _ = applications.send(org_id);
                }
            }
            Err(sqlx::Error::PoolClosed) => return,
            Err(err) => {
                error!(%err, "failed to receive journal projection notification");
                sleep(POLL_INTERVAL).await;
            }
        }
    }
}

impl JournalService {
    pub async fn wait_for(&self, event_id: EventId) {
        if event_id == 0 {
            return;
        }

        // Subscribe before checking the checkpoint so a concurrent commit can wake this waiter.
        let mut applications = self.projection_applications.subscribe();
        loop {
            let progress = sqlx::query!(
                r#"SELECT e.organization_id AS "organization_id: OrganizationId",
                          p.last_processed_event_id >= e.event_id AS "projected!"
                   FROM journal_events e
                   JOIN journal_projection_checkpoint p USING (organization_id)
                   WHERE e.event_id = $1"#,
                event_id,
            )
            .fetch_optional(&self.pool)
            .await;
            let organization_id = match progress {
                Ok(Some(progress)) if progress.projected => return,
                Ok(Some(progress)) => Some(progress.organization_id),
                Ok(None) => None,
                Err(err) => {
                    error!(%err, event_id, "failed to read journal projection checkpoint");
                    None
                }
            };

            let _ = timeout(Duration::from_secs(1), async {
                loop {
                    match applications.recv().await {
                        Ok(applied) if organization_id.is_none_or(|org_id| org_id == applied) => {
                            break;
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            })
            .await;
        }
    }
}

fn projection_record(event_id: EventId, event: JournalDomainEvent) -> Value {
    use JournalDomainEvent::*;

    let (transaction_kind, transaction_period, transaction_memo) = match &event {
        TransactionCreated { period, memo, .. } => (
            "TransactionCreated",
            Some(*period as i16),
            memo.as_ref().map(|m| m.to_string()),
        ),
        _ => ("TransactionEntriesModified", None, None),
    };
    match event {
        JournalCreated { name, .. } => json!({
            "event_id": event_id, "kind": "JournalCreated",
            "name": name.as_ref()
        }),
        JournalDeleted { .. } => json!({ "event_id": event_id, "kind": "JournalDeleted" }),
        AccountCreated {
            account_id,
            name,
            account_type,
            ..
        } => json!({
            "event_id": event_id, "kind": "AccountCreated", "id": account_id.as_str(),
            "name": name.as_ref(), "account_type": account_type as i16
        }),
        AccountRenamed {
            account_id,
            name: new_name,
            ..
        } => json!({
            "event_id": event_id, "kind": "AccountRenamed", "id": account_id.as_str(),
            "name": new_name.as_ref()
        }),
        AccountDeleted { account_id, .. } => json!({
            "event_id": event_id, "kind": "AccountDeleted", "id": account_id.as_str()
        }),
        TransactionCreated {
            transaction_id,
            entries,
            ..
        }
        | TransactionEntriesModified {
            transaction_id,
            entries,
            ..
        } => {
            let balance_entries: Vec<_> = entries
                .iter()
                .map(|entry| {
                    let (account, activity, fund) = match &entry.entry_kind {
                        EntryKind::Account { account_id } => {
                            (Some(account_id.as_str()), None, None)
                        }
                        EntryKind::Activity {
                            activity_id,
                            fund_id,
                            ..
                        } => (None, Some(activity_id.as_str()), Some(fund_id.as_str())),
                    };
                    json!({
                        "entry_id": entry.entry_id, "journal_id": entry.journal_id.to_string(),
                        "amount": entry.amount, "entry_side": entry.entry_side as i16,
                        "account_id": account, "activity_id": activity, "fund_id": fund
                    })
                })
                .collect();
            json!({
                "event_id": event_id, "kind": transaction_kind, "id": transaction_id.as_str(),
                "financial_period": transaction_period, "memo": transaction_memo,
                "entries": hex::encode(ProtoTransactionEntries::from(entries).encode_to_vec()),
                "balance_entries": balance_entries
            })
        }
        FileUploaded {
            file_id,
            hash,
            file_name,
            ..
        } => json!({
            "event_id": event_id, "kind": "FileUploaded", "id": file_id.as_str(),
            "hash": hex::encode(hash), "name": file_name
        }),
        FileDeleted { file_id, .. } => json!({
            "event_id": event_id, "kind": "FileDeleted", "id": file_id.as_str()
        }),
        FundCreated {
            fund_id, fund_name, ..
        } => json!({
            "event_id": event_id, "kind": "FundCreated", "id": fund_id.as_str(),
            "name": fund_name.as_ref()
        }),
        ActivityCreated {
            activity_id,
            activity_name,
            activity_kind,
            ..
        } => json!({
            "event_id": event_id, "kind": "ActivityCreated", "id": activity_id.as_str(),
            "name": activity_name.as_ref(), "activity_kind": activity_kind as i16
        }),

        // TODO(Gabriel) this projection setup is temporary, so I'm skipping the party/deposit/payment events here
        _ => {
            json!({
                "event_id": event_id, "kind": "Unused"
            })
        }
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    use crate::journal::account::AccountId;
    use crate::journal::transaction::entry::{EntrySide, TransactionEntries, TransactionEntry};
    use crate::journal::transaction::{FinancialPeriod, TransactionId};

    fn entries(
        a: JournalId,
        b: JournalId,
        bank: AccountId,
        other: AccountId,
        amount: u64,
    ) -> TransactionEntries {
        TransactionEntries(vec![
            TransactionEntry {
                entry_id: 1,
                journal_id: a,
                amount: 100,
                entry_side: EntrySide::Debit,
                entry_kind: EntryKind::Account { account_id: bank },
            },
            TransactionEntry {
                entry_id: 2,
                journal_id: a,
                amount: 100,
                entry_side: EntrySide::Credit,
                entry_kind: EntryKind::Account { account_id: other },
            },
            TransactionEntry {
                entry_id: 3,
                journal_id: b,
                amount,
                entry_side: EntrySide::Credit,
                entry_kind: EntryKind::Account { account_id: bank },
            },
            TransactionEntry {
                entry_id: 4,
                journal_id: b,
                amount,
                entry_side: EntrySide::Debit,
                entry_kind: EntryKind::Account { account_id: other },
            },
        ])
    }

    #[sqlx::test]
    #[ignore = "requires PostgreSQL disposable test databases"]
    async fn projects_and_replaces_entries_across_journals(
        pool: PgPool,
    ) -> Result<(), axum::BoxError> {
        install_sql(&pool).await?;
        let org = OrganizationId::new();
        let a = JournalId::new();
        let b = JournalId::new();
        let c = JournalId::new();
        let bank = AccountId::new();
        let other = AccountId::new();
        let id = TransactionId::new();
        for account in [bank, other] {
            sqlx::query!("INSERT INTO accounts (organization_id,id,name,account_type,balance) VALUES ($1,$2,'Account',1,0)", org as OrganizationId, account as AccountId).execute(&pool).await?;
        }
        for journal in [a, b, c] {
            sqlx::query!("INSERT INTO journal_stream (organization_id,journal_id,version,valid) VALUES ($1,$2,0,true)", org as OrganizationId, journal as JournalId).execute(&pool).await?;
        }
        for account in [bank, other] {
            sqlx::query!("INSERT INTO account_stream (organization_id,account_id,version,valid) VALUES ($1,$2,0,true)", org as OrganizationId, account as AccountId).execute(&pool).await?;
        }
        let event = JournalDomainEvent::TransactionCreated {
            organization_id: org,
            transaction_id: id,
            period: FinancialPeriod::January,
            memo: None,
            entries: entries(a, b, bank, other, 200),
        };
        assert_eq!(event.journal_id(), None);
        use crate::authority::{Actor, Authority};
        use crate::journal::service::StreamType;
        use crate::journal::service::stream_lock::{
            append_creation_event_in_tx, append_modification_event_in_tx, get_stream_handle,
        };
        let authority = Authority::Direct(Actor::System);
        let timestamp = crate::time::Timestamp(chrono::DateTime::UNIX_EPOCH);
        let mut tx = pool.begin().await?;
        let event_id =
            append_creation_event_in_tx(&mut tx, event.clone(), authority, timestamp, None).await?;
        tx.commit().await?;
        let mut tx = pool.begin().await?;
        assert!(
            append_creation_event_in_tx(&mut tx, event.clone(), authority, timestamp, None)
                .await
                .is_err(),
            "transaction IDs are unique across the organization"
        );
        tx.rollback().await?;
        let missing = JournalDomainEvent::TransactionCreated {
            organization_id: org,
            transaction_id: TransactionId::new(),
            period: FinancialPeriod::January,
            memo: None,
            entries: entries(a, JournalId::new(), bank, other, 200),
        };
        let mut tx = pool.begin().await?;
        assert!(
            append_creation_event_in_tx(&mut tx, missing, authority, timestamp, None)
                .await
                .is_err(),
            "every entry journal must exist in the organization"
        );
        tx.rollback().await?;
        let record = projection_record(event_id, event);
        sqlx::query!(
            "SELECT apply_journal_projection_batch($1,$2)",
            org as OrganizationId,
            Json(vec![record]) as _
        )
        .fetch_one(&pool)
        .await?;
        let balances = sqlx::query!(r#"SELECT journal_id AS "journal_id!", balance::bigint AS "balance!" FROM journal_account_balances WHERE organization_id=$1 AND account_id=$2"#, org as OrganizationId, bank as AccountId).fetch_all(&pool).await?;
        assert_eq!(balances.len(), 2);
        assert!(
            balances
                .iter()
                .any(|row| row.journal_id == a.to_string() && row.balance == 100)
        );
        assert!(
            balances
                .iter()
                .any(|row| row.journal_id == b.to_string() && row.balance == -200)
        );
        let event = JournalDomainEvent::TransactionEntriesModified {
            organization_id: org,
            transaction_id: id,
            entries: entries(a, c, bank, other, 300),
        };
        let mut tx = pool.begin().await?;
        let handle = get_stream_handle(&mut tx, org, None, id, StreamType::Transaction).await?;
        let event_id = append_modification_event_in_tx(
            &mut tx,
            handle,
            event.clone(),
            authority,
            timestamp,
            None,
        )
        .await?;
        tx.commit().await?;
        let record = projection_record(event_id, event);
        // Reapplying an identical replacement must not double its balance effects.
        for _ in 0..2 {
            sqlx::query!(
                "SELECT apply_journal_projection_batch($1,$2)",
                org as OrganizationId,
                Json(vec![record.clone()]) as _
            )
            .fetch_one(&pool)
            .await?;
        }
        let rows = sqlx::query!("SELECT journal_id FROM transaction_entries WHERE organization_id=$1 AND transaction_id=$2", org as OrganizationId, id as TransactionId).fetch_all(&pool).await?;
        assert_eq!(rows.len(), 4);
        assert!(!rows.iter().any(|row| row.journal_id == b.to_string()));
        let balance = sqlx::query!(
            "SELECT balance FROM accounts WHERE organization_id=$1 AND id=$2",
            org as OrganizationId,
            bank as AccountId
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(balance.balance, -200);
        Ok(())
    }
}
