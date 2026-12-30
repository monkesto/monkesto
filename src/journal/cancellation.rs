use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::account::AccountId;
use crate::journal::activity::scope::ActivityScope;
use crate::journal::error::{JournalError, JournalResult};
use crate::journal::event::JournalDomainEvent;
use crate::journal::line::Line;
use crate::journal::payment::PaymentId;
use crate::journal::service::stream_lock::{append_creation_event_in_tx, assert_stream_exists};
use crate::journal::service::{EventId, JournalService, StreamType};
use crate::journal::transaction::entry::TransactionEntries;
use crate::journal::transaction::memo::Memo;
use crate::journal::transaction::{
    EntryKind, EntrySide, FinancialPeriod, TransactionEntry, TransactionId,
};
use crate::journal::{Date, JournalId, Permissions};
use crate::organization::OrganizationId;
use crate::time::Timestamp;
use chrono::Datelike;

id!(CancellationId, Ident::new16());

#[expect(unused)]
struct Cancellation {
    cancellation_id: CancellationId,
    date: Date,
    account_id: AccountId,
    payment_id: PaymentId,
    lines: Vec<Line>,
    transaction_id: TransactionId,
}

impl JournalService {
    #[expect(unused)]
    #[expect(clippy::too_many_arguments)]
    pub async fn create_cancellation(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        cancellation_id: CancellationId,
        transaction_id: TransactionId,
        date: Date,
        payment_id: PaymentId,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::CREATE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            payment_id,
            StreamType::Payment,
        )
        .await?;

        let last_payment_event = sqlx::query_scalar!(
            r#"SELECT payload as "payload: JournalDomainEvent" from journal_events WHERE organization_id = $4 AND journal_id = $1 AND stream_id = $2 AND stream_type = $3 ORDER BY event_id DESC"#,
            journal_id as JournalId,
            payment_id as PaymentId,
            StreamType::Payment as i16,
            org_id as OrganizationId,
        ).fetch_one(&mut *tx).await?;

        let (payment_lines, payee, account_id) = match last_payment_event {
            JournalDomainEvent::PaymentCreated {
                lines,
                payee,
                account_id,
                ..
            } => (lines, payee, account_id),
            _ => Err(JournalError::UnexpectedEventType {
                stream_type: StreamType::Payment,
                event_type: last_payment_event.event_type(),
            })?,
        };

        append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::CancellationCreated {
                organization_id: org_id,
                cancellation_id,
                payment_id,
                journal_id,
                date,
                lines: payment_lines.clone(),
                transaction_id,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        let mut entry_id = 0;
        let mut cancellation_sum = 0i64;
        let mut transaction_entries = Vec::new();

        for line in &payment_lines {
            cancellation_sum += line.amount;

            transaction_entries.push(TransactionEntry {
                entry_id,
                amount: line.amount.unsigned_abs(),
                entry_side: EntrySide::Credit,
                entry_kind: EntryKind::Activity {
                    activity_id: line.activity,
                    fund_id: line.fund,
                    scope: ActivityScope::External,
                },
            });

            entry_id += 1;
        }

        transaction_entries.push(TransactionEntry {
            entry_id,
            amount: cancellation_sum.unsigned_abs(),
            entry_side: EntrySide::Credit,
            entry_kind: EntryKind::Account { account_id },
        });

        entry_id += 1;

        transaction_entries.push(TransactionEntry {
            entry_id,
            amount: cancellation_sum.unsigned_abs(),
            entry_side: EntrySide::Debit,
            entry_kind: EntryKind::Party { party_id: payee },
        });

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::TransactionCreated {
                organization_id: org_id,
                transaction_id,
                journal_id,
                entries: TransactionEntries(transaction_entries),
                period: FinancialPeriod::try_from(date.month() as i8)?,
                memo: Some(Memo::try_new(format!(
                    "{} cancellation",
                    date.format("%Y-%m-%d")
                ))?),
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;

        Ok(event_id)
    }
}
