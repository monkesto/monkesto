use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::account::AccountId;
use crate::journal::activity::ActivityId;
use crate::journal::activity::scope::ActivityScope;
use crate::journal::error::{JournalError, JournalResult};
use crate::journal::event::JournalDomainEvent;
use crate::journal::fund::FundId;
use crate::journal::instrument::{Instrument, InstrumentId};
use crate::journal::line::Line;
use crate::journal::party::PartyId;
use crate::journal::service::stream_lock::{
    append_creation_event_in_tx, append_modification_event_in_tx, assert_multiple_streams_exist,
    assert_stream_exists, get_stream_handle,
};
use crate::journal::service::{EventId, JournalService, StreamType, Version};
use crate::journal::transaction::entry::TransactionEntries;
use crate::journal::transaction::memo::Memo;
use crate::journal::transaction::{
    EntryKind, EntrySide, FinancialPeriod, TransactionEntry, TransactionId,
};
use crate::journal::{Date, JournalId, Permissions};
use crate::organization::OrganizationId;
use crate::proto::DecodeError;
use crate::proto::journal::deposit::deposit::{ProtoClaim, ProtoSource};
use crate::time::Timestamp;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use std::collections::{HashMap, HashSet};
use thiserror::Error;

id!(DepositId, Ident::new16());
pub type SourceId = i64;
pub type ClaimId = i64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deposit {
    pub deposit_id: DepositId,
    pub date: Date,
    pub account: AccountId,
    pub instruments: HashMap<InstrumentId, Instrument>,
    pub sources: HashMap<SourceId, Source>,
    pub transaction: Option<(TransactionId, Version)>,
}

impl Deposit {
    /// build a deposit from deposit events
    ///
    /// this function assumes that the first
    /// event is a `DepositCreated` event
    pub fn from_events(events: Vec<JournalDomainEvent>) -> JournalResult<Self> {
        let mut deposit = Deposit {
            deposit_id: Default::default(),
            date: Default::default(),
            account: Default::default(),
            instruments: Default::default(),
            sources: Default::default(),
            transaction: None,
        };

        for event in events {
            match event {
                JournalDomainEvent::DepositCreated { deposit_id, .. } => {
                    deposit.deposit_id = deposit_id;
                }
                JournalDomainEvent::DepositInstrumentsAdded { instruments, .. } => {
                    for instrument in instruments {
                        deposit.instruments.insert(instrument.id, instrument);
                    }
                }
                JournalDomainEvent::DepositSourcesAdded { sources, .. } => {
                    for source in sources {
                        deposit.sources.insert(source.id, source);
                    }
                }
                JournalDomainEvent::DepositInstrumentsModified { instruments, .. } => {
                    for instrument in instruments {
                        deposit.instruments.insert(instrument.id, instrument);
                    }
                }
                JournalDomainEvent::DepositSourcesModified { sources, .. } => {
                    for source in sources {
                        deposit.sources.insert(source.id, source);
                    }
                }
                JournalDomainEvent::DepositInstrumentsRemoved { instruments, .. } => {
                    for instrument in instruments {
                        deposit.instruments.remove(&instrument);
                    }
                }
                JournalDomainEvent::DepositSourcesRemoved { sources, .. } => {
                    for source in sources {
                        deposit.sources.remove(&source);
                    }
                }
                JournalDomainEvent::DepositSubmitted {
                    account_id,
                    date,
                    transaction_version,
                    transaction_id,
                    ..
                } => {
                    deposit.account = account_id;
                    deposit.date = date;
                    deposit.transaction = Some((transaction_id, transaction_version));
                }
                _ => {
                    return Err(JournalError::UnexpectedEventType {
                        stream_type: StreamType::Deposit,
                        event_type: event.event_type(),
                    });
                }
            }
        }

        Ok(deposit)
    }

    pub async fn get_from_events(
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        tx: &mut Transaction<'_, Postgres>,
    ) -> JournalResult<Self> {
        Self::from_events(Self::load_events(org_id, journal_id, deposit_id, tx).await?)
    }

    pub(super) async fn load_events(
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        tx: &mut Transaction<'_, Postgres>,
    ) -> JournalResult<Vec<JournalDomainEvent>> {
        let payloads = sqlx::query_scalar!(
            "SELECT payload FROM journal_events
             WHERE organization_id = $1 AND journal_id = $2 AND stream_id = $3 AND stream_type = $4
             ORDER BY event_id",
            org_id as OrganizationId,
            journal_id as JournalId,
            deposit_id as DepositId,
            StreamType::Deposit as i16,
        )
        .fetch_all(&mut **tx)
        .await?;

        payloads
            .into_iter()
            .map(|payload| Ok(JournalDomainEvent::decode_payload(&payload, org_id)?))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub id: ClaimId,
    pub instrument: InstrumentId,
    pub amount: i64,
}

impl From<Claim> for ProtoClaim {
    fn from(claim: Claim) -> Self {
        ProtoClaim {
            id: claim.id,
            instrument: claim.instrument,
            amount: claim.amount,
        }
    }
}

impl From<ProtoClaim> for Claim {
    fn from(claim: ProtoClaim) -> Self {
        Claim {
            id: claim.id,
            instrument: claim.instrument,
            amount: claim.amount,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: SourceId,
    pub from: PartyId,
    pub lines: Vec<Line>,
    pub claims: Vec<Claim>,
}

impl From<Source> for ProtoSource {
    fn from(source: Source) -> Self {
        ProtoSource {
            id: source.id,
            from: source.from.into(),
            lines: source.lines.into_iter().map(|line| line.into()).collect(),
            claims: source
                .claims
                .into_iter()
                .map(|claim| claim.into())
                .collect(),
        }
    }
}

impl TryFrom<ProtoSource> for Source {
    type Error = DecodeError;

    fn try_from(source: ProtoSource) -> Result<Self, Self::Error> {
        Ok(Source {
            id: source.id,
            from: source.from.try_into()?,
            lines: source
                .lines
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            claims: source.claims.into_iter().map(Into::into).collect(),
        })
    }
}

#[derive(Debug, Error)]
pub enum DepositValidationError {
    #[error("found multiple sources with the same id : {0}")]
    SourceIdCollision(SourceId),
    #[error("could not find an instrument with the id: {0}")]
    InstrumentNotFound(InstrumentId),
    #[error("found multiple instruments with the same id : {0}")]
    InstrumentIdCollision(InstrumentId),
    #[error("could not find a source with the id: {0}")]
    SourceNotFound(SourceId),
    #[error("the sum of the lines for source {0} do not match the sum of the source's claims")]
    SourceSumMismatch(SourceId),
    #[error("instrument {0}'s amount does not match the sum of the sources' claims")]
    InstrumentAmountMismatch(InstrumentId),
    #[error("the transaction id changed between submissions")]
    TransactionIdModification {
        expected: TransactionId,
        found: TransactionId,
    },
    #[error("tried to resubmit a deposit with no modifications")]
    UnchangedResubmission(DepositId),
}

impl IntoResponse for DepositValidationError {
    fn into_response(self) -> axum::response::Response {
        use DepositValidationError::*;
        match self {
            // these ids should be decided by the server, not the client
            SourceIdCollision(_) | InstrumentIdCollision(_) => {
                (StatusCode::BAD_REQUEST, "source or line id collision").into_response()
            }
            InstrumentNotFound(_) | SourceNotFound(_) => {
                (StatusCode::BAD_REQUEST, "invalid source or instrument").into_response()
            }
            SourceSumMismatch(_) => (
                StatusCode::BAD_REQUEST,
                "a source's lines do not match it's claims",
            )
                .into_response(),
            InstrumentAmountMismatch(_) => (
                StatusCode::BAD_REQUEST,
                "an instrument's amount do not match it's claims",
            )
                .into_response(),
            TransactionIdModification { .. } => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "tried to submit a deposit using an incorrect transaction id",
            )
                .into_response(),
            UnchangedResubmission(_) => (
                StatusCode::BAD_REQUEST,
                "a deposit must be modified before resubmission",
            )
                .into_response(),
        }
    }
}

impl JournalService {
    #[expect(unused)]
    pub async fn create_deposit(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<EventId, JournalError> {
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

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::DepositCreated {
                organization_id: org_id,
                deposit_id,
                journal_id,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;

        Ok(event_id)
    }

    #[expect(unused)]
    pub async fn add_deposit_instruments(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        instruments: Vec<Instrument>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::UPDATE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        let deposit_stream = get_stream_handle(
            &mut tx,
            org_id,
            Some(journal_id),
            deposit_id,
            StreamType::Deposit,
        )
        .await?;

        let mut deposit = Deposit::get_from_events(org_id, journal_id, deposit_id, &mut tx).await?;

        // additional instruments should not have conflicting ids with existing instruments
        // instrument modification is a separate events
        for instrument in &instruments {
            if deposit
                .instruments
                .insert(instrument.id, instrument.clone())
                .is_some()
            {
                Err(DepositValidationError::InstrumentIdCollision(instrument.id))?;
            }
        }

        let event_id = append_modification_event_in_tx(
            &mut tx,
            deposit_stream,
            JournalDomainEvent::DepositInstrumentsAdded {
                organization_id: org_id,
                deposit_id,
                journal_id,
                instruments,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;

        Ok(event_id)
    }

    #[expect(unused)]
    pub async fn add_deposit_sources(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        sources: Vec<Source>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::UPDATE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        let deposit_stream = get_stream_handle(
            &mut tx,
            org_id,
            Some(journal_id),
            deposit_id,
            StreamType::Deposit,
        )
        .await?;

        let deposit = Deposit::get_from_events(org_id, journal_id, deposit_id, &mut tx).await?;

        let mut source_ids = HashSet::new();
        let mut parties = HashSet::new();
        let mut funds = HashSet::new();
        let mut activities = HashSet::new();

        // existing deposit sources
        for (source_id, _) in deposit.sources {
            source_ids.insert(source_id);
        }

        for source in &sources {
            if !source_ids.insert(source.id) {
                Err(DepositValidationError::SourceIdCollision(source.id))?
            }
            parties.insert(source.from);

            for line in &source.lines {
                funds.insert(line.fund);
                activities.insert(line.activity);
            }
        }

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &funds.into_iter().collect::<Vec<_>>(),
            StreamType::Fund,
        )
        .await?;

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &activities.into_iter().collect::<Vec<_>>(),
            StreamType::Activity,
        )
        .await?;

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &parties.into_iter().collect::<Vec<_>>(),
            StreamType::Party,
        )
        .await?;

        let event_id = append_modification_event_in_tx(
            &mut tx,
            deposit_stream,
            JournalDomainEvent::DepositSourcesAdded {
                organization_id: org_id,
                deposit_id,
                journal_id,
                sources,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;

        Ok(event_id)
    }

    #[expect(unused)]
    pub async fn modify_deposit_instruments(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        instruments: Vec<Instrument>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::UPDATE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        let deposit_stream = get_stream_handle(
            &mut tx,
            org_id,
            Some(journal_id),
            deposit_id,
            StreamType::Deposit,
        )
        .await?;

        let deposit = Deposit::get_from_events(org_id, journal_id, deposit_id, &mut tx).await?;

        // validate that the old instruments exist
        for instrument in &instruments {
            if !deposit.instruments.contains_key(&instrument.id) {
                Err(DepositValidationError::InstrumentNotFound(instrument.id))?
            }
        }

        let event_id = append_modification_event_in_tx(
            &mut tx,
            deposit_stream,
            JournalDomainEvent::DepositInstrumentsModified {
                organization_id: org_id,
                deposit_id,
                journal_id,
                instruments,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;

        Ok(event_id)
    }

    #[expect(unused)]
    pub async fn modify_deposit_source(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        sources: Vec<Source>,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::UPDATE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        let deposit_stream = get_stream_handle(
            &mut tx,
            org_id,
            Some(journal_id),
            deposit_id,
            StreamType::Deposit,
        )
        .await?;

        let deposit = Deposit::get_from_events(org_id, journal_id, deposit_id, &mut tx).await?;

        let mut parties = HashSet::new();
        let mut activities = HashSet::new();
        let mut funds = HashSet::new();

        for source in &sources {
            // validate that the old instrument exists
            if !deposit.sources.contains_key(&source.id) {
                Err(DepositValidationError::SourceNotFound(source.id))?
            }

            parties.insert(source.from);

            for line in &source.lines {
                funds.insert(line.fund);
                activities.insert(line.activity);
            }
        }

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &parties.into_iter().collect::<Vec<_>>(),
            StreamType::Party,
        )
        .await?;

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &funds.into_iter().collect::<Vec<_>>(),
            StreamType::Fund,
        )
        .await?;

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &activities.into_iter().collect::<Vec<_>>(),
            StreamType::Activity,
        )
        .await?;

        let event_id = append_modification_event_in_tx(
            &mut tx,
            deposit_stream,
            JournalDomainEvent::DepositSourcesModified {
                organization_id: org_id,
                deposit_id,
                journal_id,
                sources,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;

        Ok(event_id)
    }

    #[expect(unused)]
    #[expect(clippy::too_many_arguments)]
    pub async fn submit_deposit(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        transaction_id: TransactionId,
        account_id: AccountId,
        date: Date,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<EventId, JournalError> {
        use DepositValidationError::*;

        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::UPDATE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        assert_stream_exists(&mut tx, org_id, None, account_id, StreamType::Account).await?;

        let deposit_handle = get_stream_handle(
            &mut tx,
            org_id,
            Some(journal_id),
            deposit_id,
            StreamType::Deposit,
        )
        .await?;

        let deposit_payloads =
            Deposit::load_events(org_id, journal_id, deposit_id, &mut tx).await?;

        if matches!(
            deposit_payloads.last(),
            Some(JournalDomainEvent::DepositSubmitted { .. })
        ) {
            Err(UnchangedResubmission(deposit_id))?
        }

        let deposit = Deposit::from_events(deposit_payloads)?;

        let version = if let Some((_, old_tx_version)) = deposit.transaction {
            old_tx_version + 1
        } else {
            0
        };

        let mut parties = HashSet::new();
        let mut activities = HashSet::new();
        let mut funds = HashSet::new();

        // a party, activity, or fund may have been invalidated since they were added
        for source in deposit.sources.values() {
            // validate that the old instrument exists
            if !deposit.sources.contains_key(&source.id) {
                Err(SourceNotFound(source.id))?
            }

            parties.insert(source.from);

            for line in &source.lines {
                funds.insert(line.fund);
                activities.insert(line.activity);
            }
        }

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &parties.into_iter().collect::<Vec<_>>(),
            StreamType::Party,
        )
        .await?;

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &funds.into_iter().collect::<Vec<_>>(),
            StreamType::Fund,
        )
        .await?;

        assert_multiple_streams_exist(
            &mut tx,
            org_id,
            None,
            &activities.into_iter().collect::<Vec<_>>(),
            StreamType::Activity,
        )
        .await?;

        append_modification_event_in_tx(
            &mut tx,
            deposit_handle,
            JournalDomainEvent::DepositSubmitted {
                organization_id: org_id,
                deposit_id,
                journal_id,
                transaction_id,
                account_id,
                date,
                transaction_version: version,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        let entries = {
            let mut deposit_total = 0i64;

            let mut instruments = deposit.instruments;

            let mut party_amounts: HashMap<PartyId, i64> = HashMap::new();
            let mut fund_amounts: HashMap<(FundId, ActivityId), i64> = HashMap::new();

            for (_, source) in deposit.sources {
                // a source's claims must sum exactly to the same amount as its lines
                let party_amount = {
                    let claims_sum = source.claims.iter().map(|s| s.amount).sum::<i64>();
                    let lines_sum = source.lines.iter().map(|l| l.amount).sum::<i64>();

                    if claims_sum == lines_sum {
                        claims_sum
                    } else {
                        Err(SourceSumMismatch(source.id))?
                    }
                };

                *party_amounts.entry(source.from).or_default() += party_amount;

                for claim in source.claims {
                    instruments
                        .get_mut(&claim.instrument)
                        .ok_or(InstrumentNotFound(claim.instrument))?
                        .amount += claim.amount;
                }

                for line in source.lines {
                    *fund_amounts.entry((line.fund, line.activity)).or_default() += line.amount;
                    deposit_total += line.amount;
                }
            }

            // all instruments should be fully claimed
            for (_, instrument) in instruments {
                if instrument.amount != 0 {
                    Err(InstrumentAmountMismatch(instrument.id))?
                }
            }

            let mut entries = Vec::new();
            let mut entry_id = 0;

            entries.push(TransactionEntry {
                entry_id,
                amount: deposit_total.unsigned_abs(),
                entry_side: EntrySide::Credit,
                entry_kind: EntryKind::Account { account_id },
            });

            for (party_id, amount) in party_amounts {
                if amount != 0 {
                    entry_id += 1;
                    entries.push(TransactionEntry {
                        entry_id,
                        amount: amount.unsigned_abs(),
                        entry_side: EntrySide::Debit,
                        entry_kind: EntryKind::Party { party_id },
                    })
                }
            }

            for ((fund_id, activity_id), amount) in fund_amounts {
                if amount != 0 {
                    entry_id += 1;
                    entries.push(TransactionEntry {
                        entry_id,
                        amount: amount.unsigned_abs(),
                        entry_side: EntrySide::Credit,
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

        let event_id = if let Some((old_transaction_id, old_tx_version)) = deposit.transaction {
            if old_transaction_id != transaction_id {
                Err(TransactionIdModification {
                    expected: old_transaction_id,
                    found: transaction_id,
                })?
            }

            let tx_handle = get_stream_handle(
                &mut tx,
                org_id,
                Some(journal_id),
                transaction_id,
                StreamType::Transaction,
            )
            .await?;

            // there shouldn't ever be a case where this is out of sync
            // unless the transaction is modified outside the deposit process
            assert_eq!(old_tx_version, tx_handle.version);

            append_modification_event_in_tx(
                &mut tx,
                tx_handle,
                JournalDomainEvent::TransactionEntriesModified {
                    organization_id: org_id,
                    transaction_id,
                    journal_id,
                    entries: TransactionEntries(entries),
                },
                authority,
                timestamp,
                None,
            )
            .await?
        } else {
            append_creation_event_in_tx(
                &mut tx,
                JournalDomainEvent::TransactionCreated {
                    organization_id: org_id,
                    transaction_id,
                    journal_id,
                    entries: TransactionEntries(entries),
                    period: FinancialPeriod::try_from(date.month() as i8)?,
                    memo: Some(Memo::try_new(format!(
                        "{} deposit",
                        date.format("%Y-%m-%d")
                    ))?),
                },
                authority,
                timestamp,
                None,
            )
            .await?
        };

        tx.commit().await?;

        Ok(event_id)
    }
}
