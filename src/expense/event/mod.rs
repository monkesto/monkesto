// Disintegrate's event macro uses manual swaps.
#![allow(clippy::manual_swap)]

use crate::authn::UserId;
use crate::authority::Authority;
use crate::monkesto::expense::storage::StoredMileageRecorded;
use crate::monkesto::expense::storage::stored_mileage_recorded::Payload;
use crate::proto::DecodeError;
use crate::time::Timestamp;
use disintegrate::Event;

#[derive(Clone, Debug, PartialEq, Eq, Event)]
pub enum ExpenseEvent {
    MileageRecorded {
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
            owner_id,
            mileage_id,
            authority,
            timestamp,
            distance_miles,
        } = event;
        Self {
            owner_id: owner_id.to_string(),
            authority: Some(authority.into()),
            timestamp: Some(timestamp.into()),
            payload: Some(Payload {
                id: mileage_id,
                distance_miles,
            }),
        }
    }
}

impl TryFrom<StoredMileageRecorded> for ExpenseEvent {
    type Error = DecodeError;

    fn try_from(event: StoredMileageRecorded) -> Result<Self, Self::Error> {
        let payload = event.payload.ok_or(DecodeError::FieldRequired)?;
        Ok(Self::MileageRecorded {
            owner_id: event.owner_id.parse()?,
            mileage_id: payload.id,
            authority: event.authority.try_into()?,
            timestamp: event.timestamp.try_into()?,
            distance_miles: payload.distance_miles,
        })
    }
}
