use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::account::AccountId;
use crate::journal::activity::ActivityId;
use crate::journal::activity::scope::ActivityScope;
use crate::journal::deposit::{Deposit, DepositId, SourceId};
use crate::journal::error::JournalError;
use crate::journal::event::JournalDomainEvent;
use crate::journal::fund::FundId;
use crate::journal::instrument::InstrumentId;
use crate::journal::line::Line;
use crate::journal::party::PartyId;
use crate::journal::service::stream_lock::{append_creation_event_in_tx, assert_stream_exists};
use crate::journal::service::{EventId, JournalService, StreamType};
use crate::journal::transaction::entry::TransactionEntries;
use crate::journal::transaction::memo::Memo;
use crate::journal::transaction::{
    EntryKind, EntrySide, FinancialPeriod, TransactionEntry, TransactionId,
};
use crate::journal::{Date, JournalId, Permissions};
use crate::organization::OrganizationId;
use crate::proto::DecodeError;
use crate::proto::journal::r#return::r#return::ProtoReturnSource;
use crate::time::Timestamp;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;

id!(ReturnId, Ident::new16());

#[derive(Debug, Error)]
pub enum ReturnValidationError {
    #[error("attempted to create a return on an unsubmitted deposit: {0}")]
    DepositUnsubmitted(DepositId),
    #[error("could not find an instrument: {0}")]
    InstrumentNotFound(InstrumentId),
    #[error("could not find a source: {0}")]
    SourceNotFound(SourceId),
    #[error(
        "could not find a deposit line for source {source_id} for the fund {fund} and activity {activity}"
    )]
    LineNotFound {
        source_id: SourceId,
        fund: FundId,
        activity: ActivityId,
    },
    #[error(
        "the deposit line for source {source_id}, fund {fund} and activity, {activity} was smaller than expected (delta of {delta})"
    )]
    LineMismatch {
        source_id: SourceId,
        fund: FundId,
        activity: ActivityId,
        delta: i64,
    },
    #[error("the sum of the lines in a ReturnSource did not match the original source's claim")]
    LineClaimMismatch {
        source_id: SourceId,
        reversed_line_sum: i64,
        claim_sum: i64,
    },
    #[error("the sum of the reversal lines do not match the original source's claim amount")]
    InstrumentSumMismatch { delta: i64 },
}

impl IntoResponse for ReturnValidationError {
    fn into_response(self) -> Response {
        use ReturnValidationError::*;
        match self {
            DepositUnsubmitted(_) => (
                StatusCode::BAD_REQUEST,
                "can't create a return on an unsubmitted deposit",
            )
                .into_response(),
            InstrumentNotFound(_) => {
                (StatusCode::BAD_REQUEST, "could not find an instrument").into_response()
            }
            SourceNotFound(_) => {
                (StatusCode::BAD_REQUEST, "could not find a source").into_response()
            }
            LineNotFound { .. } => {
                (StatusCode::BAD_REQUEST, "missing a line in the deposit").into_response()
            }
            LineMismatch { .. } => {
                (StatusCode::BAD_REQUEST, "deposit line too small").into_response()
            }
            LineClaimMismatch { .. } => {
                (StatusCode::BAD_REQUEST, "lines do not match claim'").into_response()
            }
            InstrumentSumMismatch { .. } => (
                StatusCode::BAD_REQUEST,
                "the reversal lines do not match the source's sum",
            )
                .into_response(),
        }
    }
}

#[expect(unused)]
pub struct Return {
    return_id: ReturnId,
    date: Date,
    account: AccountId,
    deposit: DepositId,
    instrument: InstrumentId,
    sources: Vec<ReturnSource>,
    transaction: Option<TransactionId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReturnSource {
    source: SourceId,
    lines: Vec<Line>,
}

impl ReturnSource {
    pub(crate) fn new(source: SourceId, lines: Vec<Line>) -> Self {
        Self { source, lines }
    }
}

impl From<ReturnSource> for ProtoReturnSource {
    fn from(source: ReturnSource) -> Self {
        ProtoReturnSource {
            source: source.source,
            lines: source.lines.into_iter().map(Into::into).collect(),
        }
    }
}

impl TryFrom<ProtoReturnSource> for ReturnSource {
    type Error = DecodeError;
    fn try_from(source: ProtoReturnSource) -> Result<Self, Self::Error> {
        Ok(ReturnSource {
            source: source.source,
            lines: source
                .lines
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
        })
    }
}

impl JournalService {
    #[expect(unused)]
    #[expect(clippy::too_many_arguments)]
    pub async fn create_return(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        return_id: ReturnId,
        transaction_id: TransactionId,
        date: Date,
        deposit_id: DepositId,
        instrument: InstrumentId,
        sources: Vec<ReturnSource>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<EventId, JournalError> {
        use ReturnValidationError::*;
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
            deposit_id,
            StreamType::Deposit,
        )
        .await?;

        let mut deposit_events =
            Deposit::load_events(org_id, journal_id, deposit_id, &mut tx).await?;

        // TODO(Gabriel): for now, we are ignoring deposit modifications since the last submission
        while let Some(ev) = deposit_events.last()
            && !matches!(ev, JournalDomainEvent::DepositSubmitted { .. })
        {
            deposit_events.pop();
        }

        let deposit = Deposit::from_events(deposit_events)?;

        if deposit.transaction.is_none() {
            Err(DepositUnsubmitted(deposit_id))?
        }

        let reversed_instrument = deposit
            .instruments
            .get(&instrument)
            .ok_or(InstrumentNotFound(instrument))?;

        let mut reversed_instrument_amount = reversed_instrument.amount;

        let mut source_parties: HashMap<PartyId, i64> = HashMap::new();
        let mut source_funds: HashMap<(FundId, ActivityId), i64> = HashMap::new();

        for source in &sources {
            let reversed_source = deposit
                .sources
                .get(&source.source)
                .ok_or(SourceNotFound(source.source))?;

            let reversed_source_claim_sum = reversed_source
                .claims
                .iter()
                .filter(|c| c.instrument == instrument)
                .map(|i| i.amount)
                .sum::<i64>();

            reversed_instrument_amount -= reversed_source_claim_sum;

            let reversed_line_sum = source.lines.iter().map(|s| s.amount).sum::<i64>();
            if reversed_line_sum != reversed_source_claim_sum {
                Err(LineClaimMismatch {
                    source_id: source.source,
                    reversed_line_sum,
                    claim_sum: reversed_source_claim_sum,
                })?
            }

            *source_parties.entry(reversed_source.from).or_default() += reversed_source_claim_sum;

            let mut reversed_lines_map: HashMap<(FundId, ActivityId), i64> = HashMap::new();

            for reversed_source_line in &reversed_source.lines {
                *reversed_lines_map
                    .entry((reversed_source_line.fund, reversed_source_line.activity))
                    .or_default() += reversed_source_line.amount;
            }

            for line in &source.lines {
                *source_funds.entry((line.fund, line.activity)).or_default() += line.amount;

                // the original deposit line must have at least the reversed amount
                let reversed_deposit_line = *reversed_lines_map
                    .get(&(line.fund, line.activity))
                    .ok_or(LineNotFound {
                        source_id: source.source,
                        fund: line.fund,
                        activity: line.activity,
                    })?;

                if reversed_deposit_line < line.amount {
                    Err(LineMismatch {
                        source_id: source.source,
                        fund: line.fund,
                        activity: line.activity,
                        delta: line.amount - reversed_deposit_line,
                    })?
                }
            }
        }

        if reversed_instrument_amount != 0 {
            Err(InstrumentSumMismatch {
                delta: reversed_instrument_amount,
            })?
        }

        append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::ReturnCreated {
                organization_id: org_id,
                return_id,
                journal_id,
                deposit_id,
                instrument: reversed_instrument.clone(),
                sources,
                date,
                transaction_id,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        let transaction_entries = {
            let mut entry_id = 0;
            let mut entries = Vec::new();

            // bank account
            entries.push(TransactionEntry {
                entry_id,
                amount: reversed_instrument.amount.unsigned_abs(),
                entry_side: EntrySide::Debit,
                entry_kind: EntryKind::Account {
                    account_id: deposit.account,
                },
            });

            // parties
            for (party_id, amount) in source_parties {
                if amount != 0 {
                    entry_id += 1;
                    entries.push(TransactionEntry {
                        entry_id,
                        amount: amount.unsigned_abs(),
                        entry_side: EntrySide::Credit,
                        entry_kind: EntryKind::Party { party_id },
                    })
                }
            }

            // activities/funds
            for ((fund_id, activity_id), amount) in source_funds {
                if amount != 0 {
                    entry_id += 1;
                    entries.push(TransactionEntry {
                        entry_id,
                        amount: amount.unsigned_abs(),
                        entry_side: EntrySide::Debit,
                        entry_kind: EntryKind::Activity {
                            activity_id,
                            fund_id,
                            scope: ActivityScope::External,
                        },
                    })
                }
            }

            entries
        };

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::TransactionCreated {
                organization_id: org_id,
                transaction_id,
                journal_id,
                entries: TransactionEntries(transaction_entries),
                period: FinancialPeriod::try_from(date.month() as i8)?,
                memo: Some(Memo::try_new(format!(
                    "{} return",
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
