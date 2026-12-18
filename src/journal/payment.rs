use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::account::AccountId;
use crate::journal::activity::scope::ActivityScope;
use crate::journal::error::JournalResult;
use crate::journal::event::JournalDomainEvent;
use crate::journal::instrument::Instrument;
use crate::journal::line::Line;
use crate::journal::party::PartyId;
use crate::journal::service::stream_lock::{
    append_creation_event_in_tx, assert_multiple_streams_exist, assert_stream_exists,
};
use crate::journal::service::{EventId, JournalService, StreamType};
use crate::journal::transaction::entry::TransactionEntries;
use crate::journal::transaction::memo::Memo;
use crate::journal::transaction::{
    EntryKind, EntrySide, FinancialPeriod, TransactionEntry, TransactionId,
};
use crate::journal::{Date, JournalId, Permissions};
use crate::time::Timestamp;
use chrono::Datelike;

id!(PaymentId, Ident::new16());

impl JournalService {
    #[expect(unused)]
    #[expect(clippy::too_many_arguments)]
    pub async fn create_payment(
        &self,
        payment_id: PaymentId,
        transaction_id: TransactionId,
        journal_id: JournalId,
        account_id: AccountId,
        date: Date,
        payee: PartyId,
        instrument: Instrument,
        lines: Vec<Line>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.check_permissions_in_tx(&mut tx, journal_id, authority, Permissions::CREATE_PAYMENT)
            .await?;

        assert_stream_exists(&mut tx, journal_id, account_id, StreamType::Account).await?;
        assert_stream_exists(&mut tx, journal_id, payee, StreamType::Party).await?;

        let mut activities = Vec::new();
        let mut funds = Vec::new();

        for line in lines.iter() {
            activities.push(line.activity);
            funds.push(line.fund);
        }

        assert_multiple_streams_exist(&mut tx, journal_id, &activities, StreamType::Activity)
            .await?;
        assert_multiple_streams_exist(&mut tx, journal_id, &funds, StreamType::Fund).await?;

        let mut transaction_entries = Vec::new();
        let mut entry_id = 0;
        let mut payment_sum = 0;

        for line in &lines {
            payment_sum += line.amount;

            transaction_entries.push(TransactionEntry {
                entry_id,
                amount: line.amount.unsigned_abs(),
                entry_side: EntrySide::Debit,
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
            amount: payment_sum.unsigned_abs(),
            entry_side: EntrySide::Debit,
            entry_kind: EntryKind::Account { account_id },
        });

        entry_id += 1;

        transaction_entries.push(TransactionEntry {
            entry_id,
            amount: payment_sum.unsigned_abs(),
            entry_side: EntrySide::Credit,
            entry_kind: EntryKind::Party { party_id: payee },
        });

        append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::PaymentCreated {
                payment_id,
                journal_id,
                date,
                account_id,
                payee,
                instrument,
                lines,
                transaction_id,
                transaction_version: 0,
            },
            None,
            authority,
            timestamp,
            None,
        )
        .await?;

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::TransactionCreated {
                transaction_id,
                journal_id,
                entries: TransactionEntries(transaction_entries),
                period: FinancialPeriod::try_from(date.month() as i8)?,
                memo: Some(Memo::try_new(format!(
                    "{} payment",
                    date.format("%Y-%m-%d")
                ))?),
            },
            None,
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;

        Ok(event_id)
    }
}
