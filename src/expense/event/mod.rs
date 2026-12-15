// Disintegrate's event macro uses manual swaps.
#![allow(clippy::manual_swap)]

use crate::authn::UserId;
use crate::authority::Authority;
use crate::monkesto::expense::storage::StoredMileageRecorded;
use crate::monkesto::expense::storage::stored_mileage_recorded::Payload;
use crate::organization::OrganizationId;
use crate::proto::DecodeError;
use crate::time::Timestamp;
use disintegrate::Event;

#[derive(Clone, Debug, PartialEq, Eq, Event)]
pub enum ExpenseEvent {
    MileageRecorded {
        #[id]
        organization_id: OrganizationId,
        #[id]
        owner_id: UserId,
        #[id]
        mileage_id: String,
        authority: Authority,
        timestamp: Timestamp,
        distance_miles: String,
    },
}

impl From<ExpenseEvent> for StoredMileageRecorded {
    fn from(event: ExpenseEvent) -> Self {
        let ExpenseEvent::MileageRecorded {
            organization_id,
            owner_id,
            mileage_id,
            authority,
            timestamp,
            distance_miles,
        } = event;
        Self {
            organization_id: organization_id.to_string(),
            owner_id: owner_id.to_string(),
            authority: authority.into(),
            timestamp: timestamp.into(),
            payload: Payload {
                id: mileage_id,
                distance_miles,
            },
        }
    }
}

impl TryFrom<StoredMileageRecorded> for ExpenseEvent {
    type Error = DecodeError;

    fn try_from(event: StoredMileageRecorded) -> Result<Self, Self::Error> {
        let payload = event.payload;
        Ok(Self::MileageRecorded {
            organization_id: event.organization_id.parse()?,
            owner_id: event.owner_id.parse()?,
            mileage_id: payload.id,
            authority: event.authority.try_into()?,
            timestamp: event.timestamp.try_into()?,
            distance_miles: payload.distance_miles,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authority::Actor;
    use prost::Message;

    #[test]
    fn mileage_round_trip_preserves_organization_and_claimant() {
        let owner_id = UserId::new();
        let event = ExpenseEvent::MileageRecorded {
            organization_id: OrganizationId::new(),
            owner_id,
            mileage_id: "mileage".to_owned(),
            authority: Authority::Direct(Actor::User(owner_id)),
            timestamp: Timestamp(chrono::DateTime::UNIX_EPOCH),
            distance_miles: "12.5".to_owned(),
        };
        let bytes = StoredMileageRecorded::from(event.clone()).encode_to_vec();
        let decoded = StoredMileageRecorded::decode(bytes.as_slice()).unwrap();
        assert_eq!(ExpenseEvent::try_from(decoded).unwrap(), event);
    }
}
