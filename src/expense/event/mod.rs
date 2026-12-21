// Disintegrate's event macro uses manual swaps.
#![allow(clippy::manual_swap)]

use super::DepartmentId;
use crate::authority::Authority;
use crate::monkesto::expense::storage::StoredDepartmentCreated;
use crate::monkesto::expense::storage::stored_department_created::Payload;
use crate::organization::OrganizationId;
use crate::proto::DecodeError;
use crate::time::Timestamp;
use disintegrate::Event;

#[derive(Clone, Debug, PartialEq, Eq, Event)]
#[stream(DepartmentEvent, [DepartmentCreated])]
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
}

impl From<ExpenseEvent> for StoredDepartmentCreated {
    fn from(event: ExpenseEvent) -> Self {
        let ExpenseEvent::DepartmentCreated {
            organization_id,
            department_id,
            authority,
            timestamp,
            name,
        } = event;
        Self {
            organization_id: organization_id.to_string(),
            authority: authority.into(),
            timestamp: timestamp.into(),
            payload: Payload {
                id: department_id.to_string(),
                name,
            },
        }
    }
}

impl TryFrom<StoredDepartmentCreated> for ExpenseEvent {
    type Error = DecodeError;

    fn try_from(event: StoredDepartmentCreated) -> Result<Self, Self::Error> {
        let payload = event.payload;
        Ok(Self::DepartmentCreated {
            organization_id: event.organization_id.parse()?,
            department_id: payload.id.parse()?,
            authority: event.authority.try_into()?,
            timestamp: event.timestamp.try_into()?,
            name: payload.name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authn::UserId, authority::Actor};
    use prost::Message;

    #[test]
    fn department_round_trip_preserves_metadata() {
        let event = ExpenseEvent::DepartmentCreated {
            organization_id: OrganizationId::new(),
            department_id: DepartmentId::new(),
            authority: Authority::Direct(Actor::User(UserId::new())),
            timestamp: Timestamp(chrono::DateTime::UNIX_EPOCH),
            name: "Hospitality".to_owned(),
        };
        let bytes = StoredDepartmentCreated::from(event.clone()).encode_to_vec();
        let decoded = StoredDepartmentCreated::decode(bytes.as_slice()).unwrap();
        assert_eq!(ExpenseEvent::try_from(decoded).unwrap(), event);
    }
}
