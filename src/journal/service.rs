use crate::authn::UserId;
use crate::authority::{Actor, Authority};
use crate::id::Ident;
use crate::journal::account::AccountId;
use crate::journal::activity::ActivityId;
use crate::journal::cancellation::CancellationId;
use crate::journal::deposit::DepositId;
use crate::journal::error::JournalError::InvalidJournal;
use crate::journal::error::{JournalError, JournalResult};
use crate::journal::event::JournalDomainEvent;
use crate::journal::file::{FileId, ObjectStore};
use crate::journal::fund::FundId;
use crate::journal::party::PartyId;
use crate::journal::payment::PaymentId;
use crate::journal::projection;
use crate::journal::r#return::ReturnId;
use crate::journal::transaction::TransactionId;
use crate::journal::{JournalId, Permissions};
use axum_login::tracing::error;
use futures_util::TryFutureExt;
use sqlx::postgres::PgListener;
use sqlx::{PgPool, Postgres, Transaction};
use thiserror::Error;
use tokio::sync::broadcast;

pub type EventId = i64;
pub type Version = i64;

// the methods for getting and using a StreamHandle are placed in a
// submodule to prevent accidental fabrication
pub(crate) mod stream_lock {
    use crate::authn::UserId;
    use crate::authority::Authority;
    use crate::id::Ident;
    use crate::journal::JournalId;
    use crate::journal::account::AccountId;
    use crate::journal::activity::ActivityId;
    use crate::journal::cancellation::CancellationId;
    use crate::journal::deposit::DepositId;
    use crate::journal::error::JournalResult;
    use crate::journal::event::JournalDomainEvent;
    use crate::journal::file::FileId;
    use crate::journal::fund::FundId;
    use crate::journal::party::PartyId;
    use crate::journal::payment::PaymentId;
    use crate::journal::r#return::ReturnId;
    use crate::journal::service::{
        EventAction, EventId, EventType, StreamType, Version, handle_missing_stream,
        handle_unique_violation,
    };
    use crate::journal::transaction::TransactionId;
    use crate::time::Timestamp;
    use sqlx::{Postgres, QueryBuilder, Transaction};
    use std::collections::HashMap;
    use std::ops::Deref;

    pub struct StreamHandle {
        journal_id: JournalId,
        stream_id: Ident,
        stream_type: StreamType,
        pub version: Version,
    }

    #[derive(sqlx::FromRow)]
    struct StreamInfo {
        version: Version,
        valid: bool,
    }

    async fn get_stream_info<I: Copy + Deref<Target = Ident>>(
        tx: &mut Transaction<'_, Postgres>,
        journal_id: JournalId,
        stream_id: I,
        stream_type: StreamType,
        write_lock: bool,
    ) -> JournalResult<Version> {
        let stream_prefix = stream_type.stream_prefix();

        let mut builder: QueryBuilder<Postgres> = QueryBuilder::new("SELECT version, valid FROM ");

        builder.push(stream_prefix);
        builder.push("_stream ");

        builder.push("where journal_id = ");
        builder.push_bind(journal_id);

        if !matches!(stream_type, StreamType::Journal) {
            builder.push(" AND ");
            builder.push(stream_prefix);
            builder.push("_id =  ");
            builder.push_bind(stream_id.deref());
        }

        if write_lock {
            builder.push(" FOR UPDATE");
        } else {
            builder.push(" FOR SHARE");
        }

        let stream_info = builder
            .build_query_as::<StreamInfo>()
            .fetch_optional(&mut **tx)
            .await?;

        if let Some(info) = stream_info
            && info.valid
        {
            Ok(info.version)
        } else {
            Err(handle_missing_stream(*stream_id.deref(), stream_type))
        }
    }

    /// gets a handle on a stream if it exists
    /// returns an error if it doesn't exist or has been deleted
    ///
    /// this method gets a write lock; prefer assert_stream_exists if you do not plan to modify the stream
    pub async fn get_stream_handle<I: Copy + Deref<Target = Ident>>(
        tx: &mut Transaction<'_, Postgres>,
        journal_id: JournalId,
        stream_id: I,
        stream_type: StreamType,
    ) -> JournalResult<StreamHandle> {
        let version = get_stream_info(tx, journal_id, stream_id, stream_type, true).await?;

        Ok(StreamHandle {
            journal_id,
            stream_id: *stream_id.deref(),
            stream_type,
            version,
        })
    }

    /// ensures that a stream exists
    ///
    /// returns an error if it does not exist or has been deleted
    ///
    /// this method gets a read lock on the stream if it exists,
    /// ensuring it won't be modified before the transaction is committed
    pub async fn assert_stream_exists<I: Copy + Deref<Target = Ident>>(
        tx: &mut Transaction<'_, Postgres>,
        journal_id: JournalId,
        stream_id: I,
        stream_type: StreamType,
    ) -> JournalResult<()> {
        _ = get_stream_info(tx, journal_id, stream_id, stream_type, false).await?;

        Ok(())
    }

    /// ensures that multiple streams of the same type exists
    ///
    /// does not support journal streams
    ///
    /// returns an error if any element doesn't exist or has been deleted
    ///
    /// this method gets a read lock on the streams if they exist,
    /// ensuring they won't be modified before the transaction is committed
    pub async fn assert_multiple_streams_exist<I: Copy + Deref<Target = Ident>>(
        tx: &mut Transaction<'_, Postgres>,
        journal_id: JournalId,
        stream_ids: &[I],
        stream_type: StreamType,
    ) -> JournalResult<()> {
        assert_ne!(
            stream_type,
            StreamType::Journal,
            "unable to assert that multiple journal streams exist"
        );

        let stream_prefix = stream_type.stream_prefix();

        let mut builder: QueryBuilder<Postgres> = QueryBuilder::new("SELECT valid, ");
        builder.push(stream_prefix);
        builder.push("_id FROM ");

        builder.push(stream_prefix);
        builder.push("_stream ");

        builder.push("where journal_id = ");
        builder.push_bind(journal_id);

        builder.push(" AND ");
        builder.push(stream_prefix);
        builder.push("_id =  ANY(");
        builder.push_bind(
            stream_ids
                .iter()
                .map(|id| id.deref())
                .collect::<Vec<_>>(),
        );
        builder.push(")");

        builder.push(" FOR SHARE");

        let stream_info: HashMap<Ident, bool> = builder
            .build_query_as::<(bool, Ident)>()
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .map(|(valid, id)| (id, valid))
            .collect();

        for id in stream_ids {
            if !stream_info.get(id.deref()).copied().unwrap_or(false) {
                return Err(handle_missing_stream(*id.deref(), stream_type));
            }
        }

        Ok(())
    }

    /// Append the event and update its stream in the same transaction.
    #[allow(clippy::too_many_arguments)]
    pub async fn append_creation_event_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        payload: JournalDomainEvent,
        user_id: Option<UserId>,
        authority: Authority,
        timestamp: Timestamp,
        display_timestamp: Option<Timestamp>,
    ) -> JournalResult<EventId> {
        let event_action = payload.event_action();

        // creation events should go through the `append_creation_event_in_tx` function
        assert_eq!(event_action, EventAction::Created);

        let journal_id = payload.journal_id();
        let stream_id = payload.stream_id();
        let stream_type = payload.stream_type();
        let version = 0;

        let event_id = sqlx::query_scalar!(
            r#"
            INSERT INTO journal_events (journal_id, stream_type, stream_id, version, event_type, payload, user_id, authority, timestamp, display_timestamp) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING event_id
            "#,
            journal_id as JournalId,
            stream_type as i16,
            stream_id as Ident,
            version,
            payload.event_type() as i16,
            payload as JournalDomainEvent,
            user_id as Option<UserId>,
            authority as Authority,
            timestamp as Timestamp,
            display_timestamp as Option<Timestamp>
        ).fetch_one(&mut **tx)
            .await
            .map_err(|e| handle_unique_violation(e, stream_type, stream_id))?;

        let stream_prefix = stream_type.stream_prefix();

        // insert into the stream
        let mut builder: QueryBuilder<Postgres> = QueryBuilder::new("INSERT INTO ");

        builder.push(stream_prefix);
        builder.push("_stream ");

        if matches!(stream_type, StreamType::Journal) {
            builder.push("(journal_id, version, valid) VALUES (");
            let mut sep = builder.separated(", ");
            sep.push_bind(journal_id);
            sep.push_bind(0);
            sep.push_bind(true);
            sep.push_unseparated(")");
        } else {
            builder.push("(journal_id, version, valid, ");
            builder.push(stream_prefix);
            builder.push("_id");

            builder.push(") VALUES (");

            let mut sep = builder.separated(", ");
            sep.push_bind(journal_id);
            sep.push_bind(0);
            sep.push_bind(true);
            sep.push_bind(stream_id);
            sep.push_unseparated(")");
        }

        builder.build().execute(&mut **tx).await?;

        Ok(event_id)
    }

    /// Append new streams in bulk, including additions and submission for new deposits.
    /// A deposit must be created earlier in the same batch before it can be extended.
    /// Panics if an event is incompatible with a new stream.
    pub async fn batch_append_creation_submission_event_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        events: impl Iterator<
            Item = (
                JournalDomainEvent,
                Option<UserId>,
                Authority,
                Timestamp,
                Option<Timestamp>,
            ),
        >,
    ) -> JournalResult<(EventId, EventId)> {
        use EventType::*;

        let mut journal_streams: Vec<JournalId> = Vec::new();
        let mut account_streams: Vec<(JournalId, AccountId)> = Vec::new();
        let mut fund_streams: Vec<(JournalId, FundId)> = Vec::new();
        let mut activity_streams: Vec<(JournalId, ActivityId)> = Vec::new();
        let mut transaction_streams: Vec<(JournalId, TransactionId)> = Vec::new();
        let mut party_streams: Vec<(JournalId, PartyId)> = Vec::new();
        let mut deposit_streams: HashMap<(JournalId, DepositId), Version> = HashMap::new();
        let mut payment_streams: HashMap<(JournalId, PaymentId), Version> = HashMap::new();
        let mut return_streams: HashMap<(JournalId, ReturnId), Version> = HashMap::new();
        let mut cancellation_streams: HashMap<(JournalId, CancellationId), Version> =
            HashMap::new();
        let mut file_streams: Vec<(JournalId, FileId)> = Vec::new();

        let mut event_builder: QueryBuilder<Postgres> = QueryBuilder::new(
            "INSERT INTO journal_events (journal_id, stream_type, stream_id, version, event_type, payload, user_id, authority, timestamp, display_timestamp) ",
        );
        event_builder.push_values(
            events,
            |mut row, (payload, user_id, authority, timestamp, display_timestamp)| {
                let mut version = 0;

                match payload.event_type() {
                    JournalCreated => {
                        journal_streams.push(JournalId(payload.stream_id()))
                    }
                    AccountCreated => {
                        account_streams.push((payload.journal_id(), AccountId(payload.stream_id())))
                    }
                    FundCreated => {
                        fund_streams.push((payload.journal_id(), FundId(payload.stream_id())))
                    }
                    ActivityCreated => activity_streams
                        .push((payload.journal_id(), ActivityId(payload.stream_id()))),
                    TransactionCreated => transaction_streams
                        .push((payload.journal_id(), TransactionId(payload.stream_id()))),
                    FileUploaded => {
                        file_streams.push((payload.journal_id(), FileId(payload.stream_id())))
                    }
                    PartyCreated => {
                        party_streams.push((payload.journal_id(), PartyId(payload.stream_id())))
                    }
                    DepositCreated => {
                        deposit_streams.insert((payload.journal_id(), DepositId(payload.stream_id())), 0);
                    }
                    DepositInstrumentsAdded
                    | DepositSourcesAdded
                    | DepositSubmitted => {
                        let stream_version = deposit_streams
                            .get_mut(&(payload.journal_id(), DepositId(payload.stream_id())))
                            .expect("deposit must be created in the same batch");
                        *stream_version += 1;
                        version = *stream_version;
                    }
                    PaymentCreated => {
                        payment_streams.insert((payload.journal_id(), PaymentId(payload.stream_id())), 0);
                    }
                    ReturnCreated => {
                        return_streams.insert((payload.journal_id(), ReturnId(payload.stream_id())), 0);
                    }
                    CancellationCreated => {
                        cancellation_streams.insert((payload.journal_id(), CancellationId(payload.stream_id())), 0);
                    }

                    JournalDeleted
                    // member events are journal modification events
                    | MemberAdded
                    | MemberPermissionsUpdated
                    | MemberRemoved
                    | AccountRenamed
                    | AccountDeleted
                    | FileDeleted
                    | PartyRenamed
                    | DepositInstrumentsModified
                    | DepositSourcesModified
                    | DepositInstrumentsRemoved
                    | DepositSourcesRemoved
                    | TransactionEntriesModified
                     => unreachable!(),
                }

                row.push_bind(payload.journal_id());
                row.push_bind(payload.stream_type() as i16);
                row.push_bind(payload.stream_id());
                row.push_bind(version);
                row.push_bind(payload.event_type() as i16);
                row.push_bind(payload);
                row.push_bind(user_id);
                row.push_bind(authority);
                row.push_bind(timestamp);
                row.push_bind(display_timestamp);
            },
        );
        event_builder.push(" RETURNING event_id");

        let event_ids: Vec<EventId> = event_builder
            .build_query_scalar()
            .fetch_all(&mut **tx)
            .await?;

        if !journal_streams.is_empty() {
            let mut journal_builder: QueryBuilder<Postgres> =
                QueryBuilder::new("INSERT INTO journal_stream (journal_id, version, valid) ");
            journal_builder.push_values(journal_streams, |mut row, journal_id| {
                row.push_bind(journal_id);
                row.push_bind(0);
                row.push_bind(true);
            });
            journal_builder.build().execute(&mut **tx).await?;
        }

        if !account_streams.is_empty() {
            let mut account_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO account_stream (journal_id, account_id, version, valid) ",
            );
            account_builder.push_values(account_streams, |mut row, (journal_id, account_id)| {
                row.push_bind(journal_id);
                row.push_bind(account_id);
                row.push_bind(0);
                row.push_bind(true);
            });
            account_builder.build().execute(&mut **tx).await?;
        }

        if !fund_streams.is_empty() {
            let mut fund_builder: QueryBuilder<Postgres> =
                QueryBuilder::new("INSERT INTO fund_stream (journal_id, fund_id, version, valid) ");
            fund_builder.push_values(fund_streams, |mut row, (journal_id, fund_id)| {
                row.push_bind(journal_id);
                row.push_bind(fund_id);
                row.push_bind(0);
                row.push_bind(true);
            });
            fund_builder.build().execute(&mut **tx).await?;
        }

        if !activity_streams.is_empty() {
            let mut activity_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO activity_stream (journal_id, activity_id, version, valid) ",
            );
            activity_builder.push_values(activity_streams, |mut row, (journal_id, activity_id)| {
                row.push_bind(journal_id);
                row.push_bind(activity_id);
                row.push_bind(0);
                row.push_bind(true);
            });
            activity_builder.build().execute(&mut **tx).await?;
        }

        if !transaction_streams.is_empty() {
            let mut transaction_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO transaction_stream (journal_id, transaction_id, version, valid) ",
            );
            transaction_builder.push_values(
                transaction_streams,
                |mut row, (journal_id, transaction_id)| {
                    row.push_bind(journal_id);
                    row.push_bind(transaction_id);
                    row.push_bind(0);
                    row.push_bind(true);
                },
            );
            transaction_builder.build().execute(&mut **tx).await?;
        }

        if !file_streams.is_empty() {
            let mut file_builder: QueryBuilder<Postgres> =
                QueryBuilder::new("INSERT INTO file_stream (journal_id, file_id, version, valid) ");
            file_builder.push_values(file_streams, |mut row, (journal_id, file_id)| {
                row.push_bind(journal_id);
                row.push_bind(file_id);
                row.push_bind(0);
                row.push_bind(true);
            });
            file_builder.build().execute(&mut **tx).await?;
        }

        if !party_streams.is_empty() {
            let mut party_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO party_stream (journal_id, party_id, version, valid) ",
            );
            party_builder.push_values(party_streams, |mut row, (journal_id, party_id)| {
                row.push_bind(journal_id);
                row.push_bind(party_id);
                row.push_bind(0);
                row.push_bind(true);
            });
            party_builder.build().execute(&mut **tx).await?;
        }

        if !deposit_streams.is_empty() {
            let mut deposit_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO deposit_stream (journal_id, deposit_id, version, valid) ",
            );
            deposit_builder.push_values(
                deposit_streams,
                |mut row, ((journal_id, deposit_id), version)| {
                    row.push_bind(journal_id);
                    row.push_bind(deposit_id);
                    row.push_bind(version);
                    row.push_bind(true);
                },
            );
            deposit_builder.build().execute(&mut **tx).await?;
        }

        if !payment_streams.is_empty() {
            let mut payment_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO payment_stream (journal_id, payment_id, version, valid) ",
            );
            payment_builder.push_values(
                payment_streams,
                |mut row, ((journal_id, payment_id), version)| {
                    row.push_bind(journal_id);
                    row.push_bind(payment_id);
                    row.push_bind(version);
                    row.push_bind(true);
                },
            );
            payment_builder.build().execute(&mut **tx).await?;
        }

        if !return_streams.is_empty() {
            let mut deposit_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO return_stream (journal_id, return_id, version, valid) ",
            );
            deposit_builder.push_values(
                return_streams,
                |mut row, ((journal_id, return_id), version)| {
                    row.push_bind(journal_id);
                    row.push_bind(return_id);
                    row.push_bind(version);
                    row.push_bind(true);
                },
            );
            deposit_builder.build().execute(&mut **tx).await?;
        }

        if !cancellation_streams.is_empty() {
            let mut deposit_builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO cancellation_stream (journal_id, cancellation_id, version, valid) ",
            );
            deposit_builder.push_values(
                cancellation_streams,
                |mut row, ((journal_id, cancellation_id), version)| {
                    row.push_bind(journal_id);
                    row.push_bind(cancellation_id);
                    row.push_bind(version);
                    row.push_bind(true);
                },
            );
            deposit_builder.build().execute(&mut **tx).await?;
        }

        let mut ids = event_ids.into_iter();
        let first_id = ids
            .next()
            .expect("a bulk append must insert at least one event");
        Ok(ids.fold((first_id, first_id), |(min, max), id| {
            (min.min(id), max.max(id))
        }))
    }

    /// Append the event and update its stream in the same transaction.
    #[allow(clippy::too_many_arguments)]
    pub async fn append_modification_event_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        stream_handle: StreamHandle,
        payload: JournalDomainEvent,
        user_id: Option<UserId>,
        authority: Authority,
        timestamp: Timestamp,
        display_timestamp: Option<Timestamp>,
    ) -> JournalResult<EventId> {
        let event_action = payload.event_action();

        // creation events should go through the `append_creation_event_in_tx` function
        assert_ne!(event_action, EventAction::Created);

        let journal_id = stream_handle.journal_id;
        let stream_id = stream_handle.stream_id;
        let stream_type = stream_handle.stream_type;
        let version = stream_handle.version + 1;

        // ensure the stream handle matches the payload info
        assert_eq!(payload.journal_id(), journal_id);
        assert_eq!(payload.stream_type(), stream_type);
        assert_eq!(payload.stream_id(), stream_id);

        let event_id = sqlx::query_scalar!(
            r#"
            INSERT INTO journal_events (journal_id, stream_type, stream_id, version, event_type, payload, user_id, authority, timestamp, display_timestamp) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING event_id
            "#,
            journal_id as JournalId,
            stream_type as i16,
            stream_id as Ident,
            version,
            payload.event_type() as i16,
            payload as JournalDomainEvent,
            user_id as Option<UserId>,
            authority as Authority,
            timestamp as Timestamp,
            display_timestamp as Option<Timestamp>
        ).fetch_one(&mut **tx)
            .await
            .map_err(|e| handle_unique_violation(e, stream_type, stream_id))?;

        let stream_prefix = stream_type.stream_prefix();

        // update the relevant stream
        let mut builder: QueryBuilder<Postgres> = QueryBuilder::new("UPDATE ");

        builder.push(stream_prefix);
        builder.push("_stream ");

        builder.push("SET version = ");
        builder.push_bind(version);

        if matches!(event_action, EventAction::Deleted) {
            builder.push(", valid = false");
        }

        builder.push(" WHERE journal_id = ");
        builder.push_bind(journal_id);

        if !matches!(stream_type, StreamType::Journal) {
            builder.push(" AND ");
            builder.push(stream_prefix);
            builder.push("_id=");
            builder.push_bind(stream_id);
        }

        builder.build().execute(&mut **tx).await?;

        Ok(event_id)
    }
}

#[derive(Clone)]
pub struct JournalService {
    pub pool: PgPool,
    pub object_store: ObjectStore,
    pub(super) projection_applications: broadcast::Sender<JournalId>,
    pub(crate) jewel_imports: crate::journal::jewel::jobs::ImportJobs,
}

#[repr(i16)]
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum StreamType {
    Journal = 1,
    Account = 2,
    Activity = 3,
    Fund = 4,
    Transaction = 5,
    File = 6,
    Party = 7,
    Deposit = 8,
    Payment = 9,
    Return = 10,
    Cancellation = 11,
}
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum EventAction {
    Created,
    Modified,
    Submitted,
    Deleted,
}

impl StreamType {
    pub const fn stream_prefix(&self) -> &'static str {
        match self {
            StreamType::Journal => "journal",
            StreamType::Account => "account",
            StreamType::Activity => "activity",
            StreamType::Fund => "fund",
            StreamType::Transaction => "transaction",
            StreamType::File => "file",
            StreamType::Party => "party",
            StreamType::Deposit => "deposit",
            StreamType::Payment => "payment",
            StreamType::Return => "return",
            StreamType::Cancellation => "cancellation",
        }
    }
}

#[derive(Error, Debug)]
#[error("invalid stream type: {0}")]
pub struct StreamTypeFromIntError(i16);

impl TryFrom<i16> for StreamType {
    type Error = StreamTypeFromIntError;
    fn try_from(value: i16) -> Result<Self, Self::Error> {
        match value {
            x if x == StreamType::Journal as i16 => Ok(StreamType::Journal),
            x if x == StreamType::Account as i16 => Ok(StreamType::Account),
            x if x == StreamType::Activity as i16 => Ok(StreamType::Activity),
            x if x == StreamType::Fund as i16 => Ok(StreamType::Fund),
            x if x == StreamType::File as i16 => Ok(StreamType::File),
            x if x == StreamType::Party as i16 => Ok(StreamType::Party),
            x if x == StreamType::Deposit as i16 => Ok(StreamType::Deposit),
            x if x == StreamType::Payment as i16 => Ok(StreamType::Payment),
            x if x == StreamType::Return as i16 => Ok(StreamType::Return),
            x if x == StreamType::Cancellation as i16 => Ok(StreamType::Cancellation),
            _ => Err(StreamTypeFromIntError(value)),
        }
    }
}

#[repr(i16)]
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum EventType {
    JournalCreated = 101,
    JournalDeleted = 102,
    MemberAdded = 103,
    MemberPermissionsUpdated = 104,
    MemberRemoved = 105,
    AccountCreated = 201,
    AccountRenamed = 202,
    AccountDeleted = 203,
    FundCreated = 301,
    ActivityCreated = 401,
    TransactionCreated = 501,
    TransactionEntriesModified = 502,
    FileUploaded = 601,
    FileDeleted = 602,
    PartyCreated = 701,
    PartyRenamed = 702,
    DepositCreated = 801,
    DepositInstrumentsAdded = 802,
    DepositSourcesAdded = 803,
    DepositInstrumentsModified = 804,
    DepositSourcesModified = 805,
    DepositInstrumentsRemoved = 806,
    DepositSourcesRemoved = 807,
    DepositSubmitted = 808,
    PaymentCreated = 901,
    ReturnCreated = 1001,
    CancellationCreated = 1101,
}

#[derive(Error, Debug)]
#[error("invalid event type: {0}")]
pub struct EventTypeFromIntError(i16);

impl TryFrom<i16> for EventType {
    type Error = EventTypeFromIntError;
    fn try_from(value: i16) -> Result<Self, Self::Error> {
        use EventType::*;

        let event_type = match value {
            x if x == JournalCreated as i16 => JournalCreated,
            x if x == JournalDeleted as i16 => JournalDeleted,
            x if x == MemberAdded as i16 => MemberAdded,
            x if x == MemberPermissionsUpdated as i16 => MemberPermissionsUpdated,
            x if x == MemberRemoved as i16 => MemberRemoved,
            x if x == AccountCreated as i16 => AccountCreated,
            x if x == AccountRenamed as i16 => AccountRenamed,
            x if x == AccountDeleted as i16 => AccountDeleted,
            x if x == FundCreated as i16 => FundCreated,
            x if x == ActivityCreated as i16 => ActivityCreated,
            x if x == TransactionCreated as i16 => TransactionCreated,
            x if x == FileUploaded as i16 => FileUploaded,
            x if x == FileDeleted as i16 => FileDeleted,

            x if x == PartyCreated as i16 => PartyCreated,
            x if x == PartyRenamed as i16 => PartyRenamed,

            x if x == DepositCreated as i16 => DepositCreated,
            x if x == DepositInstrumentsAdded as i16 => DepositInstrumentsAdded,
            x if x == DepositSourcesAdded as i16 => DepositSourcesAdded,
            x if x == DepositInstrumentsModified as i16 => DepositInstrumentsModified,
            x if x == DepositSourcesModified as i16 => DepositSourcesModified,
            x if x == DepositInstrumentsRemoved as i16 => DepositInstrumentsRemoved,
            x if x == DepositSourcesRemoved as i16 => DepositSourcesRemoved,

            x if x == DepositInstrumentsRemoved as i16 => DepositInstrumentsRemoved,
            x if x == DepositSubmitted as i16 => DepositSubmitted,
            x if x == PaymentCreated as i16 => PaymentCreated,
            x if x == ReturnCreated as i16 => ReturnCreated,
            x if x == CancellationCreated as i16 => CancellationCreated,
            x if x == TransactionEntriesModified as i16 => TransactionEntriesModified,
            _ => return Err(EventTypeFromIntError(value)),
        };

        Ok(event_type)
    }
}

fn handle_unique_violation(
    error: sqlx::Error,
    stream_type: StreamType,
    stream_id: Ident,
) -> JournalError {
    if let sqlx::Error::Database(ref db_error) = error
        && db_error.is_unique_violation()
    {
        return match stream_type {
            StreamType::Journal => JournalError::IdCollision(JournalId(stream_id)),
            StreamType::Account => JournalError::AccountIdCollision(AccountId(stream_id)),
            StreamType::Activity => JournalError::ActivityIdCollision(ActivityId(stream_id)),
            StreamType::Fund => JournalError::FundIdCollision(FundId(stream_id)),
            StreamType::Transaction => {
                JournalError::TransactionIdCollision(TransactionId(stream_id))
            }
            StreamType::File => JournalError::FileIdCollision(FileId(stream_id)),
            StreamType::Party => JournalError::PartyIdCollision(PartyId(stream_id)),
            StreamType::Deposit => JournalError::DepositIdCollision(DepositId(stream_id)),
            StreamType::Payment => JournalError::PaymentIdCollision(PaymentId(stream_id)),
            StreamType::Return => JournalError::ReturnIdCollision(ReturnId(stream_id)),
            StreamType::Cancellation => {
                JournalError::CancellationIdCollision(CancellationId(stream_id))
            }
        };
    }
    JournalError::from(error)
}

fn handle_missing_stream(stream_id: Ident, stream_type: StreamType) -> JournalError {
    use JournalError::*;

    match stream_type {
        StreamType::Journal => InvalidJournal(JournalId(stream_id)),
        StreamType::Account => InvalidAccount(AccountId(stream_id)),
        StreamType::Activity => InvalidActivity(ActivityId(stream_id)),
        StreamType::Fund => InvalidFund(FundId(stream_id)),
        StreamType::Transaction => InvalidTransaction(TransactionId(stream_id)),
        StreamType::File => InvalidFile(FileId(stream_id)),
        StreamType::Party => InvalidParty(PartyId(stream_id)),
        StreamType::Deposit => InvalidDeposit(DepositId(stream_id)),
        StreamType::Payment => InvalidPayment(PaymentId(stream_id)),
        StreamType::Return => InvalidReturn(ReturnId(stream_id)),
        StreamType::Cancellation => InvalidCancellation(CancellationId(stream_id)),
    }
}

pub(crate) enum MemberPayload {
    CreatedJournal,
    AddedToJournal(Permissions),
    PermissionsUpdated(Permissions),
    RemovedFromJournal,
}

pub(crate) async fn get_latest_member_payload(
    tx: &mut Transaction<'_, Postgres>,
    journal_id: JournalId,
    user_id: UserId,
) -> JournalResult<Option<MemberPayload>> {
    let payload = sqlx::query_scalar!(
        r#"
        SELECT payload as "payload: JournalDomainEvent" FROM journal_events WHERE journal_id = $1 AND stream_id = $1 AND stream_type = $2 AND event_type = ANY($3) AND user_id = $4
        ORDER BY version DESC
        LIMIT 1
        "#,
        journal_id as JournalId,
        StreamType::Journal as i16,
        &[EventType::JournalCreated as i16, EventType::MemberAdded as i16, EventType::MemberPermissionsUpdated as i16, EventType::MemberRemoved as i16],
        user_id as UserId,
    ).fetch_optional(&mut **tx).await?;

    Ok(payload.map(|payload| match payload {
        JournalDomainEvent::JournalCreated { .. } => MemberPayload::CreatedJournal,
        JournalDomainEvent::MemberAdded { permissions, .. } => {
            MemberPayload::AddedToJournal(permissions)
        }
        JournalDomainEvent::MemberPermissionsUpdated { permissions, .. } => {
            MemberPayload::PermissionsUpdated(permissions)
        }
        JournalDomainEvent::MemberRemoved { .. } => MemberPayload::RemovedFromJournal,
        _ => unreachable!("Event types are filtered by the query"),
    }))
}

impl JournalService {
    pub async fn try_new(pool: PgPool) -> Result<Self, sqlx::Error> {
        sqlx::migrate!("./migrations").run(&pool).await?;
        projection::install_sql(&pool).await?;

        let mut listener = PgListener::connect_with(&pool).await?;
        listener.listen(projection::APPLICATION_CHANNEL).await?;
        let (projection_applications, _) = broadcast::channel(128);
        tokio::spawn(projection::forward_applications(
            listener,
            projection_applications.clone(),
        ));

        let worker_pool = pool.clone();
        tokio::spawn(async move {
            projection::run(worker_pool)
                .inspect_err(|e| error!("projection failed: {:#?}", e))
                .await
        });

        Ok(Self {
            pool,
            object_store: ObjectStore::new().await,
            projection_applications,
            jewel_imports: Default::default(),
        })
    }

    /// checks permissions and acquires a read lock on the journal stream to ensure they will remain valid
    ///
    /// returns Ok(()) if the user has at least the expected permissions
    ///
    /// returns Err(JournalError(Permissions)) if the user doesn't have the expected permissions
    ///
    /// returns Err(JournalError(InvalidJournal)) if the user is not a member of the journal
    ///
    /// returns Err(JournalError(InvalidJournal)) if the journal has been deleted
    pub(crate) async fn check_permissions_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        journal_id: JournalId,
        authority: Authority,
        expected_permissions: Permissions,
    ) -> JournalResult<()> {
        // get a read lock to prevent anyone from appending to the journal stream until the transaction is finished
        let journal_valid = sqlx::query_scalar!(
            r#"
            SELECT valid from journal_stream WHERE journal_id = $1
            FOR SHARE
            "#,
            journal_id as JournalId,
        )
        .fetch_one(&mut **tx)
        .await?;

        if !journal_valid {
            return Err(InvalidJournal(journal_id));
        }

        match authority.actor() {
            Actor::User(user_id) => {
                let payload = get_latest_member_payload(tx, journal_id, user_id)
                    .await?
                    .ok_or(InvalidJournal(journal_id))?;
                match payload {
                    MemberPayload::CreatedJournal => Ok(()),
                    MemberPayload::AddedToJournal(permissions)
                    | MemberPayload::PermissionsUpdated(permissions) => {
                        if permissions.contains(expected_permissions) {
                            Ok(())
                        } else {
                            Err(JournalError::Permissions(expected_permissions))
                        }
                    }
                    MemberPayload::RemovedFromJournal => Err(InvalidJournal(journal_id)),
                }
            }
            Actor::System => Ok(()),
            Actor::Anonymous => Err(JournalError::Permissions(expected_permissions)),
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn object_store(&self) -> &ObjectStore {
        &self.object_store
    }
}
