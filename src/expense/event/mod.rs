// Disintegrate's event macro uses manual swaps.
#![allow(clippy::manual_swap)]

use super::{DepartmentId, ExpenseId};
use crate::authority::Authority;
use crate::monkesto::expense::storage::stored_expense_event::Department as DepartmentPayload;
use crate::monkesto::expense::storage::{StoredExpenseEvent, stored_expense_event};
use crate::organization::OrganizationId;
use crate::proto::DecodeError;
use crate::time::Timestamp;
use crate::{authn::UserId, file::FileId};
use disintegrate::Event;

#[derive(Clone, Debug, PartialEq, Eq, Event)]
#[stream(DepartmentEvent, [DepartmentCreated, DepartmentApproverAssigned, DepartmentApproverRemoved])]
#[stream(ExpenseLifecycleEvent, [ExpenseSubmitted, ExpenseWithdrawn, ExpenseApproved, ExpenseRejected, ExpenseApprovalRevoked, ExpenseFulfilled, ExpenseFulfillmentUndone])]
#[stream(TreasuryEvent, [TreasuryAccessGranted, TreasuryAccessRemoved])]
#[stream(ExpenseSettingsEvent, [DepartmentCreated, DepartmentApproverAssigned, DepartmentApproverRemoved, TreasuryAccessGranted, TreasuryAccessRemoved])]
pub enum ExpenseEvent {
    DepartmentCreated {
        #[id]
        organization_id: OrganizationId,
        #[id]
        department_id: DepartmentId,
        authority: Authority,
        timestamp: Timestamp,
        name: String,
    },
    DepartmentApproverAssigned {
        #[id]
        organization_id: OrganizationId,
        #[id]
        department_id: DepartmentId,
        user_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    DepartmentApproverRemoved {
        #[id]
        organization_id: OrganizationId,
        #[id]
        department_id: DepartmentId,
        user_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    ExpenseSubmitted {
        #[id]
        organization_id: OrganizationId,
        #[id]
        expense_id: ExpenseId,
        #[id]
        requester_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
        submission: Submission,
    },
    ExpenseWithdrawn {
        #[id]
        organization_id: OrganizationId,
        #[id]
        expense_id: ExpenseId,
        #[id]
        requester_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    ExpenseApproved {
        #[id]
        organization_id: OrganizationId,
        #[id]
        expense_id: ExpenseId,
        #[id]
        requester_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
        approver_id: UserId,
        automatic: bool,
    },
    ExpenseRejected {
        #[id]
        organization_id: OrganizationId,
        #[id]
        expense_id: ExpenseId,
        #[id]
        requester_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
        reason: String,
    },
    ExpenseApprovalRevoked {
        #[id]
        organization_id: OrganizationId,
        #[id]
        expense_id: ExpenseId,
        #[id]
        requester_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    ExpenseFulfilled {
        #[id]
        organization_id: OrganizationId,
        #[id]
        expense_id: ExpenseId,
        #[id]
        requester_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    ExpenseFulfillmentUndone {
        #[id]
        organization_id: OrganizationId,
        #[id]
        expense_id: ExpenseId,
        #[id]
        requester_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    TreasuryAccessGranted {
        #[id]
        organization_id: OrganizationId,
        #[id]
        user_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    TreasuryAccessRemoved {
        #[id]
        organization_id: OrganizationId,
        #[id]
        user_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submission {
    pub department_id: DepartmentId,
    pub amount_cents: i64,
    pub payee: String,
    pub description: String,
    pub delivery: Delivery,
    pub receipt_file_ids: Vec<FileId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    Pickup,
    Mail { recipient: String, address: String },
}

impl From<ExpenseEvent> for StoredExpenseEvent {
    fn from(event: ExpenseEvent) -> Self {
        use stored_expense_event::{
            Approver, ExpenseOwner, MailingAddress, Payload, Submitted, submitted,
        };
        let (organization_id, authority, timestamp, payload) = match event {
            ExpenseEvent::DepartmentCreated {
                organization_id,
                department_id,
                authority,
                timestamp,
                name,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::DepartmentCreated(DepartmentPayload {
                    id: department_id.to_string(),
                    name,
                }),
            ),
            ExpenseEvent::DepartmentApproverAssigned {
                organization_id,
                department_id,
                user_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::DepartmentApproverAssigned(Approver {
                    department_id: department_id.to_string(),
                    user_id: user_id.to_string(),
                }),
            ),
            ExpenseEvent::DepartmentApproverRemoved {
                organization_id,
                department_id,
                user_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::DepartmentApproverRemoved(Approver {
                    department_id: department_id.to_string(),
                    user_id: user_id.to_string(),
                }),
            ),
            ExpenseEvent::ExpenseSubmitted {
                organization_id,
                expense_id,
                requester_id,
                authority,
                timestamp,
                submission,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::ExpenseSubmitted(Submitted {
                    expense_id: expense_id.to_string(),
                    requester_id: requester_id.to_string(),
                    department_id: submission.department_id.to_string(),
                    amount_cents: submission.amount_cents,
                    payee: submission.payee,
                    description: submission.description,
                    receipt_file_ids: submission
                        .receipt_file_ids
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                    delivery: Some(match submission.delivery {
                        Delivery::Pickup => submitted::Delivery::Pickup(true),
                        Delivery::Mail { recipient, address } => {
                            submitted::Delivery::Mail(MailingAddress { recipient, address })
                        }
                    }),
                }),
            ),
            ExpenseEvent::ExpenseWithdrawn {
                organization_id,
                expense_id,
                requester_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::ExpenseWithdrawn(ExpenseOwner {
                    expense_id: expense_id.to_string(),
                    requester_id: requester_id.to_string(),
                }),
            ),
            ExpenseEvent::ExpenseApproved {
                organization_id,
                expense_id,
                requester_id,
                authority,
                timestamp,
                approver_id,
                automatic,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::ExpenseApproved(stored_expense_event::Approved {
                    expense_id: expense_id.to_string(),
                    requester_id: requester_id.to_string(),
                    approver_id: approver_id.to_string(),
                    automatic,
                }),
            ),
            ExpenseEvent::ExpenseRejected {
                organization_id,
                expense_id,
                requester_id,
                authority,
                timestamp,
                reason,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::ExpenseRejected(stored_expense_event::Rejected {
                    expense_id: expense_id.to_string(),
                    requester_id: requester_id.to_string(),
                    reason,
                }),
            ),
            ExpenseEvent::ExpenseApprovalRevoked {
                organization_id,
                expense_id,
                requester_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::ExpenseApprovalRevoked(ExpenseOwner {
                    expense_id: expense_id.to_string(),
                    requester_id: requester_id.to_string(),
                }),
            ),
            ExpenseEvent::ExpenseFulfilled {
                organization_id,
                expense_id,
                requester_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::ExpenseFulfilled(ExpenseOwner {
                    expense_id: expense_id.to_string(),
                    requester_id: requester_id.to_string(),
                }),
            ),
            ExpenseEvent::ExpenseFulfillmentUndone {
                organization_id,
                expense_id,
                requester_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::ExpenseFulfillmentUndone(ExpenseOwner {
                    expense_id: expense_id.to_string(),
                    requester_id: requester_id.to_string(),
                }),
            ),
            ExpenseEvent::TreasuryAccessGranted {
                organization_id,
                user_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::TreasuryAccessGranted(stored_expense_event::TreasuryMember {
                    user_id: user_id.to_string(),
                }),
            ),
            ExpenseEvent::TreasuryAccessRemoved {
                organization_id,
                user_id,
                authority,
                timestamp,
            } => (
                organization_id,
                authority,
                timestamp,
                Payload::TreasuryAccessRemoved(stored_expense_event::TreasuryMember {
                    user_id: user_id.to_string(),
                }),
            ),
        };
        Self {
            organization_id: organization_id.to_string(),
            authority: authority.into(),
            timestamp: timestamp.into(),
            payload: Some(payload),
        }
    }
}

impl TryFrom<StoredExpenseEvent> for ExpenseEvent {
    type Error = DecodeError;

    fn try_from(event: StoredExpenseEvent) -> Result<Self, Self::Error> {
        use stored_expense_event::{Payload, submitted};
        let organization_id = event.organization_id.parse()?;
        let authority = event.authority.try_into()?;
        let timestamp = event.timestamp.try_into()?;
        Ok(match event.payload.ok_or(DecodeError::EnumRequired)? {
            Payload::DepartmentCreated(payload) => Self::DepartmentCreated {
                organization_id,
                authority,
                timestamp,
                department_id: payload.id.parse()?,
                name: payload.name,
            },
            Payload::DepartmentApproverAssigned(payload) => Self::DepartmentApproverAssigned {
                organization_id,
                authority,
                timestamp,
                department_id: payload.department_id.parse()?,
                user_id: payload.user_id.parse()?,
            },
            Payload::DepartmentApproverRemoved(payload) => Self::DepartmentApproverRemoved {
                organization_id,
                authority,
                timestamp,
                department_id: payload.department_id.parse()?,
                user_id: payload.user_id.parse()?,
            },
            Payload::ExpenseSubmitted(payload) => Self::ExpenseSubmitted {
                organization_id,
                authority,
                timestamp,
                expense_id: payload.expense_id.parse()?,
                requester_id: payload.requester_id.parse()?,
                submission: Submission {
                    department_id: payload.department_id.parse()?,
                    amount_cents: payload.amount_cents,
                    payee: payload.payee,
                    description: payload.description,
                    receipt_file_ids: payload
                        .receipt_file_ids
                        .iter()
                        .map(|id| id.parse())
                        .collect::<Result<_, _>>()?,
                    delivery: match payload.delivery.ok_or(DecodeError::EnumRequired)? {
                        submitted::Delivery::Pickup(true) => Delivery::Pickup,
                        submitted::Delivery::Pickup(false) => {
                            return Err(DecodeError::EnumRequired);
                        }
                        submitted::Delivery::Mail(mail) => Delivery::Mail {
                            recipient: mail.recipient,
                            address: mail.address,
                        },
                    },
                },
            },
            Payload::ExpenseWithdrawn(payload) => Self::ExpenseWithdrawn {
                organization_id,
                authority,
                timestamp,
                expense_id: payload.expense_id.parse()?,
                requester_id: payload.requester_id.parse()?,
            },
            Payload::ExpenseApproved(payload) => Self::ExpenseApproved {
                organization_id,
                authority,
                timestamp,
                expense_id: payload.expense_id.parse()?,
                requester_id: payload.requester_id.parse()?,
                approver_id: payload.approver_id.parse()?,
                automatic: payload.automatic,
            },
            Payload::ExpenseRejected(payload) => Self::ExpenseRejected {
                organization_id,
                authority,
                timestamp,
                expense_id: payload.expense_id.parse()?,
                requester_id: payload.requester_id.parse()?,
                reason: payload.reason,
            },
            Payload::ExpenseApprovalRevoked(payload) => Self::ExpenseApprovalRevoked {
                organization_id,
                authority,
                timestamp,
                expense_id: payload.expense_id.parse()?,
                requester_id: payload.requester_id.parse()?,
            },
            Payload::ExpenseFulfilled(payload) => Self::ExpenseFulfilled {
                organization_id,
                authority,
                timestamp,
                expense_id: payload.expense_id.parse()?,
                requester_id: payload.requester_id.parse()?,
            },
            Payload::ExpenseFulfillmentUndone(payload) => Self::ExpenseFulfillmentUndone {
                organization_id,
                authority,
                timestamp,
                expense_id: payload.expense_id.parse()?,
                requester_id: payload.requester_id.parse()?,
            },
            Payload::TreasuryAccessGranted(payload) => Self::TreasuryAccessGranted {
                organization_id,
                authority,
                timestamp,
                user_id: payload.user_id.parse()?,
            },
            Payload::TreasuryAccessRemoved(payload) => Self::TreasuryAccessRemoved {
                organization_id,
                authority,
                timestamp,
                user_id: payload.user_id.parse()?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authn::UserId, authority::Actor};
    use prost::Message;

    #[derive(prost::Message)]
    struct LegacyDepartmentCreated {
        #[prost(message, required, tag = "3")]
        payload: DepartmentPayload,
        #[prost(message, required, tag = "4")]
        authority: crate::monkesto::authority::Authority,
        #[prost(message, required, tag = "5")]
        timestamp: crate::proto::time::timestamp::ProtoTimestamp,
        #[prost(string, required, tag = "6")]
        organization_id: String,
    }

    #[test]
    fn replays_legacy_department_events() {
        let event = ExpenseEvent::DepartmentCreated {
            organization_id: OrganizationId::new(),
            department_id: DepartmentId::new(),
            authority: Authority::Direct(Actor::User(UserId::new())),
            timestamp: Timestamp(chrono::DateTime::UNIX_EPOCH),
            name: "Hospitality".to_owned(),
        };
        let ExpenseEvent::DepartmentCreated {
            organization_id,
            department_id,
            authority,
            timestamp,
            name,
        } = event.clone()
        else {
            unreachable!()
        };
        let bytes = LegacyDepartmentCreated {
            organization_id: organization_id.to_string(),
            authority: authority.into(),
            timestamp: timestamp.into(),
            payload: DepartmentPayload {
                id: department_id.to_string(),
                name,
            },
        }
        .encode_to_vec();
        let decoded = StoredExpenseEvent::decode(bytes.as_slice()).unwrap();
        assert_eq!(ExpenseEvent::try_from(decoded).unwrap(), event);
    }

    #[test]
    fn expense_round_trip_preserves_owner_actor_and_delivery() {
        let event = ExpenseEvent::ExpenseSubmitted {
            organization_id: OrganizationId::new(),
            expense_id: ExpenseId::new(),
            requester_id: UserId::new(),
            authority: Authority::Direct(Actor::User(UserId::new())),
            timestamp: Timestamp(chrono::DateTime::UNIX_EPOCH),
            submission: Submission {
                department_id: DepartmentId::new(),
                amount_cents: 8427,
                payee: "Jordan Lee".into(),
                description: "Fellowship lunch supplies".into(),
                delivery: Delivery::Mail {
                    recipient: "Jordan Lee".into(),
                    address: "123 Example Lane".into(),
                },
                receipt_file_ids: vec![FileId::new(), FileId::new()],
            },
        };
        let bytes = StoredExpenseEvent::from(event.clone()).encode_to_vec();
        let decoded = StoredExpenseEvent::decode(bytes.as_slice()).unwrap();
        assert_eq!(ExpenseEvent::try_from(decoded).unwrap(), event);
    }
}
