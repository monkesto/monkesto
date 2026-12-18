use crate::authn::UserId;
use crate::id::Ident;
use crate::journal::account::{AccountId, AccountType};
use crate::journal::activity::{ActivityId, ActivityKind};
use crate::journal::cancellation::CancellationId;
use crate::journal::deposit::{DepositId, Source, SourceId};
use crate::journal::file::FileId;
use crate::journal::fund::FundId;
use crate::journal::instrument::{Instrument, InstrumentId};
use crate::journal::line::Line;
use crate::journal::party::PartyId;
use crate::journal::payment::PaymentId;
use crate::journal::r#return::{ReturnId, ReturnSource};
use crate::journal::service::{EventAction, EventType, StreamType, Version};
use crate::journal::transaction::entry::TransactionEntries;
use crate::journal::transaction::memo::Memo;
use crate::journal::transaction::{FinancialPeriod, TransactionId};
use crate::journal::{Date, JournalId, Permissions};
use crate::name::Name;
use crate::proto::DecodeError;
use crate::proto::DecodeError::FieldRequired;
use crate::proto::journal::event::journal_event::ProtoJournalDomainEvent;
use crate::proto::journal::event::journal_event::proto_journal_domain_event::{
    JournalDomainEventType, ProtoAccountCreated, ProtoAccountDeleted, ProtoAccountRenamed,
    ProtoActivityCreated, ProtoCancellationCreated, ProtoDepositCreated,
    ProtoDepositInstrumentsAdded, ProtoDepositInstrumentsModified, ProtoDepositInstrumentsRemoved,
    ProtoDepositSourcesAdded, ProtoDepositSourcesModified, ProtoDepositSourcesRemoved,
    ProtoDepositSubmitted, ProtoFileDeleted, ProtoFileUploaded, ProtoFundCreated,
    ProtoJournalCreated, ProtoJournalDeleted, ProtoMemberAdded, ProtoMemberPermissionsUpdated,
    ProtoMemberRemoved, ProtoPartyCreated, ProtoPartyRenamed, ProtoPaymentCreated,
    ProtoReturnCreated, ProtoTransactionCreated, ProtoTransactionEntriesModified,
};
use prost::Message;
use serde::{Deserialize, Serialize};
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::{Database, Decode, Encode, Postgres, Type};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum JournalDomainEvent {
    JournalCreated {
        journal_id: JournalId,
        owner: UserId,
        name: Name,
    },
    JournalDeleted {
        journal_id: JournalId,
    },
    MemberAdded {
        journal_id: JournalId,
        user_id: UserId,
        permissions: Permissions,
    },
    MemberPermissionsUpdated {
        journal_id: JournalId,
        user_id: UserId,
        permissions: Permissions,
    },
    MemberRemoved {
        journal_id: JournalId,
        user_id: UserId,
    },
    AccountCreated {
        account_id: AccountId,
        journal_id: JournalId,
        name: Name,
        account_type: AccountType,
    },
    AccountRenamed {
        account_id: AccountId,
        journal_id: JournalId,
        name: Name,
    },
    AccountDeleted {
        account_id: AccountId,
        journal_id: JournalId,
    },

    FundCreated {
        fund_id: FundId,
        journal_id: JournalId,
        fund_name: Name,
    },

    ActivityCreated {
        activity_id: ActivityId,
        journal_id: JournalId,
        activity_name: Name,
        activity_kind: ActivityKind,
    },

    TransactionCreated {
        transaction_id: TransactionId,
        journal_id: JournalId,
        entries: TransactionEntries,
        period: FinancialPeriod,
        memo: Option<Memo>,
    },

    TransactionEntriesModified {
        transaction_id: TransactionId,
        journal_id: JournalId,
        entries: TransactionEntries,
    },

    FileUploaded {
        file_id: FileId,
        journal_id: JournalId,
        hash: [u8; 16],
        file_name: String,
    },

    FileDeleted {
        file_id: FileId,
        journal_id: JournalId,
    },

    PartyCreated {
        party_id: PartyId,
        journal_id: JournalId,
        name: Name,
    },

    PartyRenamed {
        party_id: PartyId,
        journal_id: JournalId,
        name: Name,
    },

    DepositCreated {
        deposit_id: DepositId,
        journal_id: JournalId,
    },

    DepositInstrumentsAdded {
        deposit_id: DepositId,
        journal_id: JournalId,
        instruments: Vec<Instrument>,
    },

    DepositSourcesAdded {
        deposit_id: DepositId,
        journal_id: JournalId,
        sources: Vec<Source>,
    },

    DepositInstrumentsModified {
        deposit_id: DepositId,
        journal_id: JournalId,
        instruments: Vec<Instrument>,
    },

    DepositSourcesModified {
        deposit_id: DepositId,
        journal_id: JournalId,
        sources: Vec<Source>,
    },

    DepositInstrumentsRemoved {
        deposit_id: DepositId,
        journal_id: JournalId,
        instruments: Vec<InstrumentId>,
    },

    DepositSourcesRemoved {
        deposit_id: DepositId,
        journal_id: JournalId,
        sources: Vec<SourceId>,
    },

    DepositSubmitted {
        deposit_id: DepositId,
        journal_id: JournalId,
        transaction_id: TransactionId,
        account_id: AccountId,
        date: Date,
        transaction_version: Version,
    },

    PaymentCreated {
        payment_id: PaymentId,
        journal_id: JournalId,
        account_id: AccountId,
        payee: PartyId,
        instrument: Instrument,
        lines: Vec<Line>,
        date: Date,
        transaction_id: TransactionId,
        transaction_version: Version,
    },

    ReturnCreated {
        return_id: ReturnId,
        journal_id: JournalId,
        deposit_id: DepositId,
        instrument: Instrument,
        sources: Vec<ReturnSource>,
        date: Date,
        transaction_id: TransactionId,
    },

    CancellationCreated {
        cancellation_id: CancellationId,
        journal_id: JournalId,
        date: Date,
        payment_id: PaymentId,
        lines: Vec<Line>,
        transaction_id: TransactionId,
    },
}

impl JournalDomainEvent {
    pub fn stream_type(&self) -> StreamType {
        use JournalDomainEvent::*;
        match self {
            JournalCreated { .. }
            | JournalDeleted { .. }
            | MemberAdded { .. }
            | MemberPermissionsUpdated { .. }
            | MemberRemoved { .. } => StreamType::Journal,

            AccountCreated { .. } | AccountRenamed { .. } | AccountDeleted { .. } => {
                StreamType::Account
            }

            FundCreated { .. } => StreamType::Fund,
            ActivityCreated { .. } => StreamType::Activity,
            TransactionCreated { .. } | TransactionEntriesModified { .. } => {
                StreamType::Transaction
            }

            FileUploaded { .. } | FileDeleted { .. } => StreamType::File,

            PartyCreated { .. } | PartyRenamed { .. } => StreamType::Party,

            DepositCreated { .. }
            | DepositInstrumentsAdded { .. }
            | DepositSourcesAdded { .. }
            | DepositInstrumentsModified { .. }
            | DepositSourcesModified { .. }
            | DepositInstrumentsRemoved { .. }
            | DepositSourcesRemoved { .. }
            | DepositSubmitted { .. } => StreamType::Deposit,

            PaymentCreated { .. } => StreamType::Payment,

            ReturnCreated { .. } => StreamType::Return,

            CancellationCreated { .. } => StreamType::Cancellation,
        }
    }

    pub fn event_type(&self) -> EventType {
        use EventType as ET;
        use JournalDomainEvent::*;
        match self {
            JournalCreated { .. } => ET::JournalCreated,
            JournalDeleted { .. } => ET::JournalDeleted,
            MemberAdded { .. } => ET::MemberAdded,
            MemberPermissionsUpdated { .. } => ET::MemberPermissionsUpdated,
            MemberRemoved { .. } => ET::MemberRemoved,
            AccountCreated { .. } => ET::AccountCreated,
            AccountRenamed { .. } => ET::AccountRenamed,
            AccountDeleted { .. } => ET::AccountDeleted,
            FundCreated { .. } => ET::FundCreated,
            ActivityCreated { .. } => ET::ActivityCreated,
            TransactionCreated { .. } => ET::TransactionCreated,
            TransactionEntriesModified { .. } => ET::TransactionEntriesModified,
            FileUploaded { .. } => ET::FileUploaded,
            FileDeleted { .. } => ET::FileDeleted,
            PartyCreated { .. } => ET::PartyCreated,
            PartyRenamed { .. } => ET::PartyRenamed,
            DepositCreated { .. } => ET::DepositCreated,
            DepositInstrumentsAdded { .. } => ET::DepositInstrumentsAdded,
            DepositSourcesAdded { .. } => ET::DepositSourcesAdded,
            DepositInstrumentsModified { .. } => ET::DepositInstrumentsModified,
            DepositSourcesModified { .. } => ET::DepositSourcesModified,
            DepositInstrumentsRemoved { .. } => ET::DepositInstrumentsRemoved,
            DepositSourcesRemoved { .. } => ET::DepositSourcesRemoved,
            DepositSubmitted { .. } => ET::DepositSubmitted,
            PaymentCreated { .. } => ET::PaymentCreated,
            ReturnCreated { .. } => ET::ReturnCreated,
            CancellationCreated { .. } => ET::CancellationCreated,
        }
    }

    pub fn event_action(&self) -> EventAction {
        use EventAction::*;
        use JournalDomainEvent::*;

        match self {
            JournalCreated { .. } => Created,
            JournalDeleted { .. } => Deleted,

            // member events modify the journal stream
            MemberAdded { .. } => Modified,
            MemberPermissionsUpdated { .. } => Modified,
            MemberRemoved { .. } => Modified,

            AccountCreated { .. } => Created,
            AccountRenamed { .. } => Modified,
            AccountDeleted { .. } => Deleted,

            FundCreated { .. } => Created,

            ActivityCreated { .. } => Created,

            TransactionCreated { .. } => Created,
            TransactionEntriesModified { .. } => Modified,

            FileUploaded { .. } => Created,
            FileDeleted { .. } => Deleted,

            PartyCreated { .. } => Created,
            PartyRenamed { .. } => Modified,

            DepositCreated { .. } => Created,
            DepositInstrumentsAdded { .. }
            | DepositSourcesAdded { .. }
            | DepositInstrumentsModified { .. }
            | DepositSourcesModified { .. }
            | DepositInstrumentsRemoved { .. }
            | DepositSourcesRemoved { .. } => Modified,
            DepositSubmitted { .. } => Submitted,

            PaymentCreated { .. } | ReturnCreated { .. } | CancellationCreated { .. } => Created,
        }
    }

    pub fn journal_id(&self) -> JournalId {
        use JournalDomainEvent::*;

        match self {
            JournalCreated { journal_id, .. }
            | JournalDeleted { journal_id, .. }
            | MemberAdded { journal_id, .. }
            | MemberPermissionsUpdated { journal_id, .. }
            | MemberRemoved { journal_id, .. }
            | AccountCreated { journal_id, .. }
            | AccountRenamed { journal_id, .. }
            | AccountDeleted { journal_id, .. }
            | FundCreated { journal_id, .. }
            | ActivityCreated { journal_id, .. }
            | TransactionCreated { journal_id, .. }
            | FileUploaded { journal_id, .. }
            | FileDeleted { journal_id, .. }
            | PartyCreated { journal_id, .. }
            | PartyRenamed { journal_id, .. }
            | DepositCreated { journal_id, .. }
            | DepositInstrumentsAdded { journal_id, .. }
            | DepositSourcesAdded { journal_id, .. }
            | DepositInstrumentsModified { journal_id, .. }
            | DepositSourcesModified { journal_id, .. }
            | DepositInstrumentsRemoved { journal_id, .. }
            | DepositSourcesRemoved { journal_id, .. }
            | DepositSubmitted { journal_id, .. }
            | PaymentCreated { journal_id, .. }
            | ReturnCreated { journal_id, .. }
            | CancellationCreated { journal_id, .. }
            | TransactionEntriesModified { journal_id, .. } => *journal_id,
        }
    }

    pub fn stream_id(&self) -> Ident {
        use JournalDomainEvent::*;

        match self {
            JournalCreated { journal_id, .. }
            | JournalDeleted { journal_id, .. }
            | MemberAdded { journal_id, .. }
            | MemberPermissionsUpdated { journal_id, .. }
            | MemberRemoved { journal_id, .. } => **journal_id,

            AccountCreated { account_id, .. }
            | AccountRenamed { account_id, .. }
            | AccountDeleted { account_id, .. } => **account_id,

            FundCreated { fund_id, .. } => **fund_id,

            ActivityCreated { activity_id, .. } => **activity_id,

            TransactionCreated { transaction_id, .. } => **transaction_id,
            TransactionEntriesModified { transaction_id, .. } => **transaction_id,

            FileUploaded { file_id, .. } | FileDeleted { file_id, .. } => **file_id,

            PartyCreated { party_id, .. } | PartyRenamed { party_id, .. } => **party_id,

            DepositCreated { deposit_id, .. }
            | DepositInstrumentsAdded { deposit_id, .. }
            | DepositSourcesAdded { deposit_id, .. }
            | DepositInstrumentsModified { deposit_id, .. }
            | DepositSourcesModified { deposit_id, .. }
            | DepositInstrumentsRemoved { deposit_id, .. }
            | DepositSourcesRemoved { deposit_id, .. }
            | DepositSubmitted { deposit_id, .. } => **deposit_id,

            PaymentCreated { payment_id, .. } => **payment_id,

            ReturnCreated { return_id, .. } => **return_id,

            CancellationCreated {
                cancellation_id, ..
            } => **cancellation_id,
        }
    }
}

impl Type<Postgres> for JournalDomainEvent {
    fn type_info() -> <Postgres as Database>::TypeInfo {
        <&[u8] as Type<Postgres>>::type_info()
    }
}

impl<'q> Encode<'q, Postgres> for JournalDomainEvent {
    fn encode_by_ref(
        &self,
        buf: &mut <Postgres as Database>::ArgumentBuffer<'q>,
    ) -> Result<IsNull, BoxDynError> {
        let bytes = ProtoJournalDomainEvent::from(self.clone()).encode_to_vec();
        <Vec<u8> as Encode<Postgres>>::encode(bytes, buf)
    }
}

impl<'r> Decode<'r, Postgres> for JournalDomainEvent {
    fn decode(value: <Postgres as Database>::ValueRef<'r>) -> Result<Self, BoxDynError> {
        let bytes = <&[u8] as Decode<Postgres>>::decode(value)?;
        Ok(ProtoJournalDomainEvent::decode(bytes)?.try_into()?)
    }
}

impl From<JournalDomainEvent> for ProtoJournalDomainEvent {
    fn from(event: JournalDomainEvent) -> Self {
        let event = match event {
            JournalDomainEvent::JournalCreated {
                journal_id,
                owner,
                name,
            } => JournalDomainEventType::JournalCreated(ProtoJournalCreated {
                journal_id: Some(journal_id.into()),
                owner_id: Some(owner.into()),
                name: name.to_string(),
            }),
            JournalDomainEvent::JournalDeleted { journal_id } => {
                JournalDomainEventType::JournalDeleted(ProtoJournalDeleted {
                    journal_id: Some(journal_id.into()),
                })
            }
            JournalDomainEvent::MemberAdded {
                journal_id,
                user_id,
                permissions,
            } => JournalDomainEventType::MemberAdded(ProtoMemberAdded {
                journal_id: Some(journal_id.into()),
                user_id: Some(user_id.into()),
                permissions: permissions.bits(),
            }),
            JournalDomainEvent::MemberPermissionsUpdated {
                journal_id,
                user_id,
                permissions,
            } => JournalDomainEventType::MemberPermissionsUpdated(ProtoMemberPermissionsUpdated {
                journal_id: Some(journal_id.into()),
                user_id: Some(user_id.into()),
                permissions: permissions.bits(),
            }),
            JournalDomainEvent::MemberRemoved {
                journal_id,
                user_id,
            } => JournalDomainEventType::MemberRemoved(ProtoMemberRemoved {
                journal_id: Some(journal_id.into()),
                user_id: Some(user_id.into()),
            }),
            JournalDomainEvent::AccountCreated {
                account_id,
                journal_id,
                name,
                account_type,
            } => JournalDomainEventType::AccountCreated(ProtoAccountCreated {
                account_id: Some(account_id.into()),
                journal_id: Some(journal_id.into()),
                name: name.to_string(),
                account_type: account_type as i32,
            }),
            JournalDomainEvent::AccountRenamed {
                account_id,
                journal_id,
                name: new_name,
            } => JournalDomainEventType::AccountRenamed(ProtoAccountRenamed {
                account_id: Some(account_id.into()),
                journal_id: Some(journal_id.into()),
                new_name: new_name.to_string(),
            }),
            JournalDomainEvent::AccountDeleted {
                account_id,
                journal_id,
            } => JournalDomainEventType::AccountDeleted(ProtoAccountDeleted {
                account_id: Some(account_id.into()),
                journal_id: Some(journal_id.into()),
            }),
            JournalDomainEvent::FundCreated {
                fund_id,
                journal_id,
                fund_name,
            } => JournalDomainEventType::FundCreated(ProtoFundCreated {
                fund_id: Some(fund_id.into()),
                journal_id: Some(journal_id.into()),
                fund_name: fund_name.to_string(),
            }),
            JournalDomainEvent::TransactionCreated {
                transaction_id,
                journal_id,
                period,
                entries,
                memo,
            } => JournalDomainEventType::TransactionCreated(ProtoTransactionCreated {
                transaction_id: Some(transaction_id.into()),
                journal_id: Some(journal_id.into()),
                financial_period: period as i32,
                memo: memo.map(|memo| memo.into()),
                entries: Some(entries.into()),
            }),
            JournalDomainEvent::FileUploaded {
                file_id,
                journal_id,
                hash,
                file_name,
            } => JournalDomainEventType::FileUploaded(ProtoFileUploaded {
                file_id: Some(file_id.into()),
                journal_id: Some(journal_id.into()),
                hash: hash.into(),
                file_name,
            }),
            JournalDomainEvent::ActivityCreated {
                activity_id,
                journal_id,
                activity_name,
                activity_kind,
            } => JournalDomainEventType::ActivityCreated(ProtoActivityCreated {
                activity_id: Some(activity_id.into()),
                journal_id: Some(journal_id.into()),
                activity_name: activity_name.to_string(),
                activity_kind: activity_kind as i32,
            }),
            JournalDomainEvent::FileDeleted {
                file_id,
                journal_id,
            } => JournalDomainEventType::FileDeleted(ProtoFileDeleted {
                file_id: Some(file_id.into()),
                journal_id: Some(journal_id.into()),
            }),

            JournalDomainEvent::PartyCreated {
                party_id,
                journal_id,
                name,
            } => JournalDomainEventType::PartyCreated(ProtoPartyCreated {
                party_id: Some(party_id.into()),
                journal_id: Some(journal_id.into()),
                name: name.to_string(),
            }),
            JournalDomainEvent::PartyRenamed {
                party_id,
                journal_id,
                name,
            } => JournalDomainEventType::PartyRenamed(ProtoPartyRenamed {
                party_id: Some(party_id.into()),
                journal_id: Some(journal_id.into()),
                name: name.to_string(),
            }),
            JournalDomainEvent::DepositCreated {
                deposit_id,
                journal_id,
            } => JournalDomainEventType::DepositCreated(ProtoDepositCreated {
                deposit_id: Some(deposit_id.into()),
                journal_id: Some(journal_id.into()),
            }),
            JournalDomainEvent::DepositInstrumentsAdded {
                deposit_id,
                journal_id,
                instruments,
            } => JournalDomainEventType::DepositInstrumentsAdded(ProtoDepositInstrumentsAdded {
                deposit_id: Some(deposit_id.into()),
                journal_id: Some(journal_id.into()),
                instruments: instruments.into_iter().map(Into::into).collect(),
            }),
            JournalDomainEvent::DepositSourcesAdded {
                deposit_id,
                journal_id,
                sources,
            } => JournalDomainEventType::DepositSourcesAdded(ProtoDepositSourcesAdded {
                deposit_id: Some(deposit_id.into()),
                journal_id: Some(journal_id.into()),
                sources: sources.into_iter().map(Into::into).collect(),
            }),
            JournalDomainEvent::DepositInstrumentsModified {
                deposit_id,
                journal_id,
                instruments,
            } => JournalDomainEventType::DepositInstrumentsModified(
                ProtoDepositInstrumentsModified {
                    deposit_id: Some(deposit_id.into()),
                    journal_id: Some(journal_id.into()),
                    instruments: instruments.into_iter().map(Into::into).collect(),
                },
            ),
            JournalDomainEvent::DepositSourcesModified {
                deposit_id,
                journal_id,
                sources,
            } => JournalDomainEventType::DepositSourcesModified(ProtoDepositSourcesModified {
                deposit_id: Some(deposit_id.into()),
                journal_id: Some(journal_id.into()),
                sources: sources.into_iter().map(Into::into).collect(),
            }),
            JournalDomainEvent::DepositInstrumentsRemoved {
                deposit_id,
                journal_id,
                instruments,
            } => {
                JournalDomainEventType::DepositInstrumentsRemoved(ProtoDepositInstrumentsRemoved {
                    deposit_id: Some(deposit_id.into()),
                    journal_id: Some(journal_id.into()),
                    instruments,
                })
            }

            JournalDomainEvent::DepositSourcesRemoved {
                deposit_id,
                journal_id,
                sources,
            } => JournalDomainEventType::DepositSourcesRemoved(ProtoDepositSourcesRemoved {
                deposit_id: Some(deposit_id.into()),
                journal_id: Some(journal_id.into()),
                sources,
            }),

            JournalDomainEvent::DepositSubmitted {
                deposit_id,
                journal_id,
                transaction_id,
                account_id,
                date,
                transaction_version,
            } => JournalDomainEventType::DepositSubmitted(ProtoDepositSubmitted {
                deposit_id: Some(deposit_id.into()),
                journal_id: Some(journal_id.into()),
                transaction_id: Some(transaction_id.into()),
                account_id: Some(account_id.into()),
                date: date.to_epoch_days(),
                transaction_version,
            }),
            JournalDomainEvent::PaymentCreated {
                payment_id,
                journal_id,
                account_id,
                payee,
                instrument,
                lines,
                date,
                transaction_id,
                transaction_version,
            } => JournalDomainEventType::PaymentCreated(ProtoPaymentCreated {
                payment_id: Some(payment_id.into()),
                journal_id: Some(journal_id.into()),
                account_id: Some(account_id.into()),
                payee: Some(payee.into()),
                instrument: Some(instrument.into()),
                lines: lines.into_iter().map(Into::into).collect(),
                date: date.to_epoch_days(),
                transaction_id: Some(transaction_id.into()),
                transaction_version,
            }),
            JournalDomainEvent::ReturnCreated {
                return_id,
                journal_id,
                deposit_id,
                instrument,
                sources,
                date,
                transaction_id,
            } => JournalDomainEventType::ReturnCreated(ProtoReturnCreated {
                return_id: Some(return_id.into()),
                journal_id: Some(journal_id.into()),
                deposit_id: Some(deposit_id.into()),
                instrument: Some(instrument.into()),
                sources: sources.into_iter().map(Into::into).collect(),
                date: date.to_epoch_days(),
                transaction_id: Some(transaction_id.into()),
            }),
            JournalDomainEvent::CancellationCreated {
                cancellation_id,
                journal_id,
                date,
                payment_id,
                lines,
                transaction_id,
            } => JournalDomainEventType::CancellationCreated(ProtoCancellationCreated {
                cancellation_id: Some(cancellation_id.into()),
                journal_id: Some(journal_id.into()),
                date: date.to_epoch_days(),
                payment_id: Some(payment_id.into()),
                lines: lines.into_iter().map(Into::into).collect(),
                transaction_id: Some(transaction_id.into()),
            }),
            JournalDomainEvent::TransactionEntriesModified {
                transaction_id,
                journal_id,
                entries,
            } => JournalDomainEventType::TransactionEntriesModified(
                ProtoTransactionEntriesModified {
                    transaction_id: Some(transaction_id.into()),
                    journal_id: Some(journal_id.into()),
                    entries: Some(entries.into()),
                },
            ),
        };

        ProtoJournalDomainEvent {
            journal_domain_event_type: Some(event),
        }
    }
}

impl TryFrom<ProtoJournalDomainEvent> for JournalDomainEvent {
    type Error = DecodeError;

    fn try_from(event: ProtoJournalDomainEvent) -> Result<Self, Self::Error> {
        let event = match event.journal_domain_event_type.ok_or(FieldRequired)? {
            JournalDomainEventType::JournalCreated(ev) => JournalDomainEvent::JournalCreated {
                journal_id: ev.journal_id.try_into()?,
                owner: ev.owner_id.try_into()?,
                name: Name::try_new(ev.name)?,
            },
            JournalDomainEventType::JournalDeleted(ev) => JournalDomainEvent::JournalDeleted {
                journal_id: ev.journal_id.try_into()?,
            },
            JournalDomainEventType::MemberAdded(ev) => JournalDomainEvent::MemberAdded {
                journal_id: ev.journal_id.try_into()?,
                user_id: ev.user_id.try_into()?,
                permissions: Permissions::from_bits(ev.permissions)
                    .ok_or(DecodeError::PermissionDecode(ev.permissions))?,
            },
            JournalDomainEventType::MemberPermissionsUpdated(ev) => {
                JournalDomainEvent::MemberPermissionsUpdated {
                    journal_id: ev.journal_id.try_into()?,
                    user_id: ev.user_id.try_into()?,
                    permissions: Permissions::from_bits(ev.permissions)
                        .ok_or(DecodeError::PermissionDecode(ev.permissions))?,
                }
            }
            JournalDomainEventType::MemberRemoved(ev) => JournalDomainEvent::MemberRemoved {
                journal_id: ev.journal_id.try_into()?,
                user_id: ev.user_id.try_into()?,
            },
            JournalDomainEventType::AccountCreated(ev) => JournalDomainEvent::AccountCreated {
                account_id: ev.account_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                name: Name::try_new(ev.name)?,
                account_type: (ev.account_type as i8).try_into()?,
            },
            JournalDomainEventType::AccountRenamed(ev) => JournalDomainEvent::AccountRenamed {
                account_id: ev.account_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                name: Name::try_new(ev.new_name)?,
            },
            JournalDomainEventType::AccountDeleted(ev) => JournalDomainEvent::AccountDeleted {
                account_id: ev.account_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
            },
            JournalDomainEventType::FundCreated(ev) => JournalDomainEvent::FundCreated {
                fund_id: ev.fund_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                fund_name: Name::try_new(ev.fund_name)?,
            },
            JournalDomainEventType::TransactionCreated(ev) => {
                JournalDomainEvent::TransactionCreated {
                    transaction_id: ev.transaction_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    period: (ev.financial_period as i8).try_into()?,
                    entries: ev.entries.try_into()?,
                    memo: ev.memo.map(|m| m.try_into()).transpose()?,
                }
            }
            JournalDomainEventType::FileUploaded(ev) => JournalDomainEvent::FileUploaded {
                file_id: ev.file_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                hash: ev.hash.try_into().map_err(|_| DecodeError::Deserialize)?,
                file_name: ev.file_name,
            },
            JournalDomainEventType::ActivityCreated(ev) => JournalDomainEvent::ActivityCreated {
                activity_id: ev.activity_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                activity_name: Name::try_new(ev.activity_name)?,
                activity_kind: ActivityKind::try_from(ev.activity_kind as i8)?,
            },
            JournalDomainEventType::FileDeleted(ev) => JournalDomainEvent::FileDeleted {
                file_id: ev.file_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
            },
            JournalDomainEventType::PartyCreated(ev) => JournalDomainEvent::PartyCreated {
                party_id: ev.party_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                name: Name::try_new(ev.name)?,
            },
            JournalDomainEventType::PartyRenamed(ev) => JournalDomainEvent::PartyRenamed {
                party_id: ev.party_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                name: Name::try_new(ev.name)?,
            },
            JournalDomainEventType::DepositCreated(ev) => JournalDomainEvent::DepositCreated {
                deposit_id: ev.deposit_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
            },
            JournalDomainEventType::DepositInstrumentsAdded(ev) => {
                JournalDomainEvent::DepositInstrumentsAdded {
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    instruments: ev
                        .instruments
                        .into_iter()
                        .map(TryInto::try_into)
                        .collect::<Result<_, _>>()?,
                }
            }
            JournalDomainEventType::DepositSourcesAdded(ev) => {
                JournalDomainEvent::DepositSourcesAdded {
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    sources: ev
                        .sources
                        .into_iter()
                        .map(TryInto::try_into)
                        .collect::<Result<_, _>>()?,
                }
            }
            JournalDomainEventType::DepositInstrumentsModified(ev) => {
                JournalDomainEvent::DepositInstrumentsModified {
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    instruments: ev
                        .instruments
                        .into_iter()
                        .map(TryInto::try_into)
                        .collect::<Result<_, _>>()?,
                }
            }
            JournalDomainEventType::DepositSourcesModified(ev) => {
                JournalDomainEvent::DepositSourcesModified {
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    sources: ev
                        .sources
                        .into_iter()
                        .map(TryInto::try_into)
                        .collect::<Result<_, _>>()?,
                }
            }

            JournalDomainEventType::DepositInstrumentsRemoved(ev) => {
                JournalDomainEvent::DepositInstrumentsRemoved {
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    instruments: ev.instruments,
                }
            }

            JournalDomainEventType::DepositSourcesRemoved(ev) => {
                JournalDomainEvent::DepositSourcesRemoved {
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    sources: ev.sources,
                }
            }

            JournalDomainEventType::DepositSubmitted(ev) => JournalDomainEvent::DepositSubmitted {
                deposit_id: ev.deposit_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                transaction_id: ev.transaction_id.try_into()?,
                account_id: ev.account_id.try_into()?,
                date: Date::from_epoch_days(ev.date).ok_or(DecodeError::Deserialize)?,
                transaction_version: ev.transaction_version,
            },
            JournalDomainEventType::PaymentCreated(ev) => JournalDomainEvent::PaymentCreated {
                payment_id: ev.payment_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                account_id: ev.account_id.try_into()?,
                payee: ev.payee.try_into()?,
                instrument: ev.instrument.try_into()?,
                lines: ev
                    .lines
                    .into_iter()
                    .map(TryInto::try_into)
                    .collect::<Result<_, _>>()?,
                date: Date::from_epoch_days(ev.date).ok_or(DecodeError::Deserialize)?,
                transaction_id: ev.transaction_id.try_into()?,
                transaction_version: ev.transaction_version,
            },
            JournalDomainEventType::ReturnCreated(ev) => JournalDomainEvent::ReturnCreated {
                return_id: ev.return_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                deposit_id: ev.deposit_id.try_into()?,
                instrument: ev.instrument.try_into()?,
                sources: ev
                    .sources
                    .into_iter()
                    .map(TryInto::try_into)
                    .collect::<Result<_, _>>()?,
                date: Date::from_epoch_days(ev.date).ok_or(DecodeError::Deserialize)?,
                transaction_id: ev.transaction_id.try_into()?,
            },
            JournalDomainEventType::CancellationCreated(ev) => {
                JournalDomainEvent::CancellationCreated {
                    cancellation_id: ev.cancellation_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    date: Date::from_epoch_days(ev.date).ok_or(DecodeError::Deserialize)?,
                    payment_id: ev.payment_id.try_into()?,
                    lines: ev
                        .lines
                        .into_iter()
                        .map(TryInto::try_into)
                        .collect::<Result<_, _>>()?,
                    transaction_id: ev.transaction_id.try_into()?,
                }
            }
            JournalDomainEventType::TransactionEntriesModified(ev) => {
                JournalDomainEvent::TransactionEntriesModified {
                    transaction_id: ev.transaction_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    entries: ev.entries.try_into()?,
                }
            }
        };

        Ok(event)
    }
}
