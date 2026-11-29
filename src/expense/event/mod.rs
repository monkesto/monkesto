// Disintegrate's event macro uses manual swaps.
#![allow(clippy::manual_swap)]

use crate::authn::UserId;
use crate::authority::Authority;
use crate::monkesto::expense::storage::StoredMileageRecorded;
use crate::proto::DecodeError;
use crate::time::Timestamp;
use disintegrate::Event;

pub use crate::monkesto::expense::storage::stored_mileage_recorded::Payload as MileageRecordedPayload;

#[derive(Clone, Debug, PartialEq, Eq, Event)]
pub enum ExpenseEvent {
    MileageRecorded {
        #[id]
        owner_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
        payload: MileageRecordedPayload,
    },
}

impl From<ExpenseEvent> for StoredMileageRecorded {
    fn from(event: ExpenseEvent) -> Self {
        let ExpenseEvent::MileageRecorded {
            owner_id,
            authority,
            timestamp,
            payload,
        } = event;
        Self {
            owner_id: owner_id.to_string(),
            authority: Some(authority.into()),
            timestamp: Some(timestamp.into()),
            payload: Some(payload),
        }
    }
}

impl TryFrom<StoredMileageRecorded> for ExpenseEvent {
    type Error = DecodeError;

    fn try_from(event: StoredMileageRecorded) -> Result<Self, Self::Error> {
        Ok(Self::MileageRecorded {
            owner_id: event.owner_id.parse()?,
            authority: event.authority.try_into()?,
            timestamp: event.timestamp.try_into()?,
            payload: event.payload.ok_or(DecodeError::FieldRequired)?,
        })
    }
}
