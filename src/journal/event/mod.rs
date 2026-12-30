use crate::authn::UserId;
use crate::file::FileId;
use crate::id::Ident;
use crate::journal::account::{AccountId, AccountType};
use crate::journal::activity::{ActivityId, ActivityKind};
use crate::journal::cancellation::CancellationId;
use crate::journal::deposit::{DepositId, Source, SourceId};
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
use crate::journal::{Date, JournalId};
use crate::name::Name;
use crate::organization::OrganizationId;
use crate::proto::DecodeError;
use crate::proto::DecodeError::EnumRequired;
use crate::proto::journal::event::journal_event::ProtoJournalDomainEvent;
use crate::proto::journal::event::journal_event::proto_journal_domain_event::{
    JournalDomainEventType, ProtoAccountCreated, ProtoAccountDeleted, ProtoAccountRenamed,
    ProtoActivityCreated, ProtoCancellationCreated, ProtoDepositCreated,
    ProtoDepositInstrumentsAdded, ProtoDepositInstrumentsModified, ProtoDepositInstrumentsRemoved,
    ProtoDepositSourcesAdded, ProtoDepositSourcesModified, ProtoDepositSourcesRemoved,
    ProtoDepositSubmitted, ProtoFileDeleted, ProtoFileUploaded, ProtoFundCreated,
    ProtoJournalCreated, ProtoJournalDeleted, ProtoPartyCreated, ProtoPartyRenamed,
    ProtoPaymentCreated, ProtoReturnCreated, ProtoTransactionCreated,
    ProtoTransactionEntriesModified,
};
use prost::Message;
use serde::{Deserialize, Serialize};
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::{Database, Decode, Encode, Postgres, Type};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum JournalDomainEvent {
    JournalCreated {
        organization_id: OrganizationId,
        journal_id: JournalId,
        owner: UserId,
        name: Name,
    },
    JournalDeleted {
        organization_id: OrganizationId,
        journal_id: JournalId,
    },
    AccountCreated {
        organization_id: OrganizationId,
        account_id: AccountId,
        name: Name,
        account_type: AccountType,
    },
    AccountRenamed {
        organization_id: OrganizationId,
        account_id: AccountId,
        name: Name,
    },
    AccountDeleted {
        organization_id: OrganizationId,
        account_id: AccountId,
    },

    FundCreated {
        organization_id: OrganizationId,
        fund_id: FundId,
        fund_name: Name,
    },

    ActivityCreated {
        organization_id: OrganizationId,
        activity_id: ActivityId,
        activity_name: Name,
        activity_kind: ActivityKind,
    },

    TransactionCreated {
        organization_id: OrganizationId,
        journal_id: JournalId,
        transaction_id: TransactionId,
        entries: TransactionEntries,
        period: FinancialPeriod,
        memo: Option<Memo>,
    },

    TransactionEntriesModified {
        organization_id: OrganizationId,
        transaction_id: TransactionId,
        journal_id: JournalId,
        entries: TransactionEntries,
    },

    FileUploaded {
        organization_id: OrganizationId,
        journal_id: JournalId,
        file_id: FileId,
        hash: [u8; 16],
        file_name: String,
    },

    FileDeleted {
        organization_id: OrganizationId,
        journal_id: JournalId,
        file_id: FileId,
    },

    PartyCreated {
        organization_id: OrganizationId,
        party_id: PartyId,
        name: Name,
    },

    PartyRenamed {
        organization_id: OrganizationId,
        party_id: PartyId,
        name: Name,
    },

    DepositCreated {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
    },

    DepositInstrumentsAdded {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        instruments: Vec<Instrument>,
    },

    DepositSourcesAdded {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        sources: Vec<Source>,
    },

    DepositInstrumentsModified {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        instruments: Vec<Instrument>,
    },

    DepositSourcesModified {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        sources: Vec<Source>,
    },

    DepositInstrumentsRemoved {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        instruments: Vec<InstrumentId>,
    },

    DepositSourcesRemoved {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        sources: Vec<SourceId>,
    },

    DepositSubmitted {
        organization_id: OrganizationId,
        journal_id: JournalId,
        deposit_id: DepositId,
        transaction_id: TransactionId,
        account_id: AccountId,
        date: Date,
        transaction_version: Version,
    },

    PaymentCreated {
        organization_id: OrganizationId,
        journal_id: JournalId,
        payment_id: PaymentId,
        account_id: AccountId,
        payee: PartyId,
        instrument: Instrument,
        lines: Vec<Line>,
        date: Date,
        transaction_id: TransactionId,
        transaction_version: Version,
    },

    ReturnCreated {
        organization_id: OrganizationId,
        return_id: ReturnId,
        journal_id: JournalId,
        deposit_id: DepositId,
        instrument: Instrument,
        sources: Vec<ReturnSource>,
        date: Date,
        transaction_id: TransactionId,
    },

    CancellationCreated {
        organization_id: OrganizationId,
        journal_id: JournalId,
        cancellation_id: CancellationId,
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
            JournalCreated { .. } | JournalDeleted { .. } => StreamType::Journal,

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
    pub fn organization_id(&self) -> OrganizationId {
        use JournalDomainEvent::*;

        match self {
            JournalCreated {
                organization_id, ..
            }
            | JournalDeleted {
                organization_id, ..
            }
            | AccountCreated {
                organization_id, ..
            }
            | AccountRenamed {
                organization_id, ..
            }
            | AccountDeleted {
                organization_id, ..
            }
            | FundCreated {
                organization_id, ..
            }
            | ActivityCreated {
                organization_id, ..
            }
            | TransactionCreated {
                organization_id, ..
            }
            | TransactionEntriesModified {
                organization_id, ..
            }
            | FileUploaded {
                organization_id, ..
            }
            | FileDeleted {
                organization_id, ..
            }
            | PartyCreated {
                organization_id, ..
            }
            | PartyRenamed {
                organization_id, ..
            }
            | DepositCreated {
                organization_id, ..
            }
            | DepositInstrumentsAdded {
                organization_id, ..
            }
            | DepositSourcesAdded {
                organization_id, ..
            }
            | DepositInstrumentsModified {
                organization_id, ..
            }
            | DepositSourcesModified {
                organization_id, ..
            }
            | DepositInstrumentsRemoved {
                organization_id, ..
            }
            | DepositSourcesRemoved {
                organization_id, ..
            }
            | DepositSubmitted {
                organization_id, ..
            }
            | PaymentCreated {
                organization_id, ..
            }
            | ReturnCreated {
                organization_id, ..
            }
            | CancellationCreated {
                organization_id, ..
            } => *organization_id,
        }
    }

    pub fn journal_id(&self) -> Option<JournalId> {
        use JournalDomainEvent::*;

        match self {
            JournalCreated { journal_id, .. }
            | JournalDeleted { journal_id, .. }
            | TransactionCreated { journal_id, .. }
            | FileUploaded { journal_id, .. }
            | FileDeleted { journal_id, .. }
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
            | TransactionEntriesModified { journal_id, .. } => Some(*journal_id),

            PartyCreated { .. }
            | PartyRenamed { .. }
            | AccountCreated { .. }
            | AccountRenamed { .. }
            | AccountDeleted { .. }
            | FundCreated { .. }
            | ActivityCreated { .. } => None,
        }
    }

    pub fn stream_id(&self) -> Ident {
        use JournalDomainEvent::*;

        match self {
            JournalCreated { journal_id, .. } | JournalDeleted { journal_id, .. } => **journal_id,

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
                organization_id,
                journal_id,
                owner,
                name,
            } => JournalDomainEventType::JournalCreated(ProtoJournalCreated {
                organization_id: organization_id.into(),
                journal_id: journal_id.into(),
                owner_id: owner.into(),
                name: name.to_string(),
            }),
            JournalDomainEvent::JournalDeleted {
                organization_id,
                journal_id,
            } => JournalDomainEventType::JournalDeleted(ProtoJournalDeleted {
                organization_id: organization_id.into(),
                journal_id: journal_id.into(),
            }),
            JournalDomainEvent::AccountCreated {
                organization_id,
                account_id,
                name,
                account_type,
            } => JournalDomainEventType::AccountCreated(ProtoAccountCreated {
                organization_id: organization_id.into(),
                account_id: account_id.into(),
                name: name.to_string(),
                account_type: account_type as i32,
            }),
            JournalDomainEvent::AccountRenamed {
                organization_id,
                account_id,
                name: new_name,
            } => JournalDomainEventType::AccountRenamed(ProtoAccountRenamed {
                organization_id: organization_id.into(),
                account_id: account_id.into(),
                new_name: new_name.to_string(),
            }),
            JournalDomainEvent::AccountDeleted {
                organization_id,
                account_id,
            } => JournalDomainEventType::AccountDeleted(ProtoAccountDeleted {
                organization_id: organization_id.into(),
                account_id: account_id.into(),
            }),
            JournalDomainEvent::FundCreated {
                organization_id,
                fund_id,
                fund_name,
            } => JournalDomainEventType::FundCreated(ProtoFundCreated {
                organization_id: organization_id.into(),
                fund_id: fund_id.into(),
                fund_name: fund_name.to_string(),
            }),
            JournalDomainEvent::TransactionCreated {
                organization_id,
                transaction_id,
                journal_id,
                period,
                entries,
                memo,
            } => JournalDomainEventType::TransactionCreated(ProtoTransactionCreated {
                organization_id: organization_id.into(),
                transaction_id: transaction_id.into(),
                journal_id: journal_id.into(),
                financial_period: period as i32,
                memo: memo.map(|memo| memo.into()),
                entries: entries.into(),
            }),
            JournalDomainEvent::FileUploaded {
                organization_id,
                file_id,
                journal_id,
                hash,
                file_name,
            } => JournalDomainEventType::FileUploaded(ProtoFileUploaded {
                organization_id: organization_id.into(),
                file_id: file_id.into(),
                journal_id: journal_id.into(),
                hash: hash.into(),
                file_name,
            }),
            JournalDomainEvent::ActivityCreated {
                organization_id,
                activity_id,
                activity_name,
                activity_kind,
            } => JournalDomainEventType::ActivityCreated(ProtoActivityCreated {
                organization_id: organization_id.into(),
                activity_id: activity_id.into(),
                activity_name: activity_name.to_string(),
                activity_kind: activity_kind as i32,
            }),
            JournalDomainEvent::FileDeleted {
                organization_id,
                file_id,
                journal_id,
            } => JournalDomainEventType::FileDeleted(ProtoFileDeleted {
                organization_id: organization_id.into(),
                file_id: file_id.into(),
                journal_id: journal_id.into(),
            }),

            JournalDomainEvent::PartyCreated {
                organization_id,
                party_id,
                name,
            } => JournalDomainEventType::PartyCreated(ProtoPartyCreated {
                organization_id: organization_id.into(),
                party_id: party_id.into(),
                name: name.to_string(),
            }),
            JournalDomainEvent::PartyRenamed {
                organization_id,
                party_id,
                name,
            } => JournalDomainEventType::PartyRenamed(ProtoPartyRenamed {
                organization_id: organization_id.into(),
                party_id: party_id.into(),
                name: name.to_string(),
            }),
            JournalDomainEvent::DepositCreated {
                organization_id,
                deposit_id,
                journal_id,
            } => JournalDomainEventType::DepositCreated(ProtoDepositCreated {
                organization_id: organization_id.into(),
                deposit_id: deposit_id.into(),
                journal_id: journal_id.into(),
            }),
            JournalDomainEvent::DepositInstrumentsAdded {
                organization_id,
                deposit_id,
                journal_id,
                instruments,
            } => JournalDomainEventType::DepositInstrumentsAdded(ProtoDepositInstrumentsAdded {
                organization_id: organization_id.into(),
                deposit_id: deposit_id.into(),
                journal_id: journal_id.into(),
                instruments: instruments.into_iter().map(Into::into).collect(),
            }),
            JournalDomainEvent::DepositSourcesAdded {
                organization_id,
                deposit_id,
                journal_id,
                sources,
            } => JournalDomainEventType::DepositSourcesAdded(ProtoDepositSourcesAdded {
                organization_id: organization_id.into(),
                deposit_id: deposit_id.into(),
                journal_id: journal_id.into(),
                sources: sources.into_iter().map(Into::into).collect(),
            }),
            JournalDomainEvent::DepositInstrumentsModified {
                organization_id,
                deposit_id,
                journal_id,
                instruments,
            } => JournalDomainEventType::DepositInstrumentsModified(
                ProtoDepositInstrumentsModified {
                    organization_id: organization_id.into(),
                    deposit_id: deposit_id.into(),
                    journal_id: journal_id.into(),
                    instruments: instruments.into_iter().map(Into::into).collect(),
                },
            ),
            JournalDomainEvent::DepositSourcesModified {
                organization_id,
                deposit_id,
                journal_id,
                sources,
            } => JournalDomainEventType::DepositSourcesModified(ProtoDepositSourcesModified {
                organization_id: organization_id.into(),
                deposit_id: deposit_id.into(),
                journal_id: journal_id.into(),
                sources: sources.into_iter().map(Into::into).collect(),
            }),
            JournalDomainEvent::DepositInstrumentsRemoved {
                organization_id,
                deposit_id,
                journal_id,
                instruments,
            } => {
                JournalDomainEventType::DepositInstrumentsRemoved(ProtoDepositInstrumentsRemoved {
                    organization_id: organization_id.into(),
                    deposit_id: deposit_id.into(),
                    journal_id: journal_id.into(),
                    instruments,
                })
            }

            JournalDomainEvent::DepositSourcesRemoved {
                organization_id,
                deposit_id,
                journal_id,
                sources,
            } => JournalDomainEventType::DepositSourcesRemoved(ProtoDepositSourcesRemoved {
                organization_id: organization_id.into(),
                deposit_id: deposit_id.into(),
                journal_id: journal_id.into(),
                sources,
            }),

            JournalDomainEvent::DepositSubmitted {
                organization_id: _,
                deposit_id,
                journal_id,
                transaction_id,
                account_id,
                date,
                transaction_version,
            } => JournalDomainEventType::DepositSubmitted(ProtoDepositSubmitted {
                deposit_id: deposit_id.into(),
                journal_id: journal_id.into(),
                transaction_id: transaction_id.into(),
                account_id: account_id.into(),
                date: date.to_epoch_days(),
                transaction_version,
            }),
            JournalDomainEvent::PaymentCreated {
                organization_id,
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
                organization_id: organization_id.into(),
                payment_id: payment_id.into(),
                journal_id: journal_id.into(),
                account_id: account_id.into(),
                payee: payee.into(),
                instrument: instrument.into(),
                lines: lines.into_iter().map(Into::into).collect(),
                date: date.to_epoch_days(),
                transaction_id: transaction_id.into(),
                transaction_version,
            }),
            JournalDomainEvent::ReturnCreated {
                organization_id,
                return_id,
                journal_id,
                deposit_id,
                instrument,
                sources,
                date,
                transaction_id,
            } => JournalDomainEventType::ReturnCreated(ProtoReturnCreated {
                organization_id: organization_id.into(),
                return_id: return_id.into(),
                journal_id: journal_id.into(),
                deposit_id: deposit_id.into(),
                instrument: instrument.into(),
                sources: sources.into_iter().map(Into::into).collect(),
                date: date.to_epoch_days(),
                transaction_id: transaction_id.into(),
            }),
            JournalDomainEvent::CancellationCreated {
                organization_id,
                cancellation_id,
                journal_id,
                date,
                payment_id,
                lines,
                transaction_id,
            } => JournalDomainEventType::CancellationCreated(ProtoCancellationCreated {
                organization_id: organization_id.into(),
                cancellation_id: cancellation_id.into(),
                journal_id: journal_id.into(),
                date: date.to_epoch_days(),
                payment_id: payment_id.into(),
                lines: lines.into_iter().map(Into::into).collect(),
                transaction_id: transaction_id.into(),
            }),
            JournalDomainEvent::TransactionEntriesModified {
                organization_id,
                transaction_id,
                journal_id,
                entries,
            } => JournalDomainEventType::TransactionEntriesModified(
                ProtoTransactionEntriesModified {
                    organization_id: organization_id.into(),
                    transaction_id: transaction_id.into(),
                    journal_id: journal_id.into(),
                    entries: entries.into(),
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
        Self::from_proto(event, None)
    }
}

impl JournalDomainEvent {
    // DepositSubmitted stores its organization in the event row.
    pub(crate) fn decode_payload(
        bytes: &[u8],
        organization_id: OrganizationId,
    ) -> Result<Self, DecodeError> {
        Self::from_proto(
            ProtoJournalDomainEvent::decode(bytes)?,
            Some(organization_id),
        )
    }

    fn from_proto(
        event: ProtoJournalDomainEvent,
        row_organization_id: Option<OrganizationId>,
    ) -> Result<Self, DecodeError> {
        let event = match event.journal_domain_event_type.ok_or(EnumRequired)? {
            JournalDomainEventType::JournalCreated(ev) => JournalDomainEvent::JournalCreated {
                organization_id: ev.organization_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                owner: ev.owner_id.try_into()?,
                name: Name::try_new(ev.name)?,
            },
            JournalDomainEventType::JournalDeleted(ev) => JournalDomainEvent::JournalDeleted {
                organization_id: ev.organization_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
            },
            JournalDomainEventType::AccountCreated(ev) => JournalDomainEvent::AccountCreated {
                organization_id: ev.organization_id.try_into()?,
                account_id: ev.account_id.try_into()?,
                name: Name::try_new(ev.name)?,
                account_type: (ev.account_type as i8).try_into()?,
            },
            JournalDomainEventType::AccountRenamed(ev) => JournalDomainEvent::AccountRenamed {
                organization_id: ev.organization_id.try_into()?,
                account_id: ev.account_id.try_into()?,
                name: Name::try_new(ev.new_name)?,
            },
            JournalDomainEventType::AccountDeleted(ev) => JournalDomainEvent::AccountDeleted {
                organization_id: ev.organization_id.try_into()?,
                account_id: ev.account_id.try_into()?,
            },
            JournalDomainEventType::FundCreated(ev) => JournalDomainEvent::FundCreated {
                organization_id: ev.organization_id.try_into()?,
                fund_id: ev.fund_id.try_into()?,
                fund_name: Name::try_new(ev.fund_name)?,
            },
            JournalDomainEventType::TransactionCreated(ev) => {
                JournalDomainEvent::TransactionCreated {
                    organization_id: ev.organization_id.try_into()?,
                    transaction_id: ev.transaction_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    period: (ev.financial_period as i8).try_into()?,
                    entries: ev.entries.try_into()?,
                    memo: ev.memo.map(|m| m.try_into()).transpose()?,
                }
            }
            JournalDomainEventType::FileUploaded(ev) => JournalDomainEvent::FileUploaded {
                organization_id: ev.organization_id.try_into()?,
                file_id: ev.file_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                hash: ev.hash.try_into().map_err(|_| DecodeError::Deserialize)?,
                file_name: ev.file_name,
            },
            JournalDomainEventType::ActivityCreated(ev) => JournalDomainEvent::ActivityCreated {
                organization_id: ev.organization_id.try_into()?,
                activity_id: ev.activity_id.try_into()?,
                activity_name: Name::try_new(ev.activity_name)?,
                activity_kind: ActivityKind::try_from(ev.activity_kind as i8)?,
            },
            JournalDomainEventType::FileDeleted(ev) => JournalDomainEvent::FileDeleted {
                organization_id: ev.organization_id.try_into()?,
                file_id: ev.file_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
            },
            JournalDomainEventType::PartyCreated(ev) => JournalDomainEvent::PartyCreated {
                organization_id: ev.organization_id.try_into()?,
                party_id: ev.party_id.try_into()?,
                name: Name::try_new(ev.name)?,
            },
            JournalDomainEventType::PartyRenamed(ev) => JournalDomainEvent::PartyRenamed {
                organization_id: ev.organization_id.try_into()?,
                party_id: ev.party_id.try_into()?,
                name: Name::try_new(ev.name)?,
            },
            JournalDomainEventType::DepositCreated(ev) => JournalDomainEvent::DepositCreated {
                organization_id: ev.organization_id.try_into()?,
                deposit_id: ev.deposit_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
            },
            JournalDomainEventType::DepositInstrumentsAdded(ev) => {
                JournalDomainEvent::DepositInstrumentsAdded {
                    organization_id: ev.organization_id.try_into()?,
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
                    organization_id: ev.organization_id.try_into()?,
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
                    organization_id: ev.organization_id.try_into()?,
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
                    organization_id: ev.organization_id.try_into()?,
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
                    organization_id: ev.organization_id.try_into()?,
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    instruments: ev.instruments,
                }
            }

            JournalDomainEventType::DepositSourcesRemoved(ev) => {
                JournalDomainEvent::DepositSourcesRemoved {
                    organization_id: ev.organization_id.try_into()?,
                    deposit_id: ev.deposit_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    sources: ev.sources,
                }
            }

            JournalDomainEventType::DepositSubmitted(ev) => JournalDomainEvent::DepositSubmitted {
                organization_id: row_organization_id
                    .ok_or(DecodeError::MissingDepositOrganization)?,
                deposit_id: ev.deposit_id.try_into()?,
                journal_id: ev.journal_id.try_into()?,
                transaction_id: ev.transaction_id.try_into()?,
                account_id: ev.account_id.try_into()?,
                date: Date::from_epoch_days(ev.date).ok_or(DecodeError::Deserialize)?,
                transaction_version: ev.transaction_version,
            },
            JournalDomainEventType::PaymentCreated(ev) => JournalDomainEvent::PaymentCreated {
                organization_id: ev.organization_id.try_into()?,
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
                organization_id: ev.organization_id.try_into()?,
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
                    organization_id: ev.organization_id.try_into()?,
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
                    organization_id: ev.organization_id.try_into()?,
                    transaction_id: ev.transaction_id.try_into()?,
                    journal_id: ev.journal_id.try_into()?,
                    entries: ev.entries.try_into()?,
                }
            }
        };

        Ok(event)
    }
}
