use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::error::JournalError::InvalidJournal;
use crate::journal::error::JournalResult;
use crate::journal::event::JournalDomainEvent;
use crate::journal::service::stream_lock::append_creation_event_in_tx;
use crate::journal::service::{EventId, JournalService, StreamType};
use crate::journal::{JournalId, Permissions};
use crate::name::Name;
use crate::time::Timestamp;
use std::collections::HashMap;

id!(PartyId, Ident::new16());

#[expect(unused)]
pub struct Party {
    id: PartyId,
    name: Name,
}

impl JournalService {
    #[expect(unused)]
    pub async fn create_party(
        &self,
        party_id: PartyId,
        journal_id: JournalId,
        name: Name,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.check_permissions_in_tx(&mut tx, journal_id, authority, Permissions::CREATE_PARTY)
            .await?;

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::PartyCreated {
                journal_id,
                party_id,
                name,
            },
            None,
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    // TODO(Gabriel): temporarily building from events here
    pub async fn list_journal_parties(
        &self,
        journal_id: JournalId,
        authority: Authority,
    ) -> JournalResult<HashMap<PartyId, Name>> {
        if !self
            .get_effective_permissions(journal_id, authority)
            .await?
            .contains(Permissions::READ)
        {
            return Err(InvalidJournal(journal_id));
        }

        let mut funds = HashMap::new();

        let fund_events = sqlx::query_scalar!(
            r#"
            SELECT payload as "payload: JournalDomainEvent"
            FROM journal_events
                WHERE journal_id = $1 AND stream_type = $2
            "#,
            journal_id as JournalId,
            StreamType::Party as i16,
        )
        .fetch_all(self.pool())
        .await?;

        for event in fund_events {
            match event {
                JournalDomainEvent::PartyCreated { party_id, name, .. }
                | JournalDomainEvent::PartyRenamed { party_id, name, .. } => {
                    funds.insert(party_id, name);
                }
                _ => unreachable!("party events are filtered by the stream type"),
            }
        }

        Ok(funds)
    }
}
