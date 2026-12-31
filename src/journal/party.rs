use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::Permissions;
use crate::journal::error::JournalResult;
use crate::journal::event::JournalDomainEvent;
use crate::journal::service::stream_lock::append_creation_event_in_tx;
use crate::journal::service::{EventId, JournalService, StreamType};
use crate::name::Name;
use crate::organization::OrganizationId;
use crate::time::Timestamp;
use std::collections::HashMap;

id!(PartyId, Ident::new16());

#[expect(unused)]
pub struct Party {
    party_id: PartyId,
    name: Name,
}

impl JournalService {
    #[expect(unused)]
    pub async fn create_party(
        &self,
        org_id: OrganizationId,
        party_id: PartyId,
        name: Name,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::CREATE)
            .await?;

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::PartyCreated {
                organization_id: org_id,
                party_id,
                name,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    // TODO(Gabriel): temporarily building from events here
    #[expect(unused)]
    pub async fn list_parties(
        &self,
        org_id: OrganizationId,
        authority: Authority,
    ) -> JournalResult<HashMap<PartyId, Name>> {
        self.validate_permissions(org_id, authority, Permissions::READ)
            .await?;

        let mut parties = HashMap::new();

        let party_events = sqlx::query_scalar!(
            r#"
            SELECT payload as "payload: JournalDomainEvent"
            FROM journal_events
                WHERE organization_id = $1 AND stream_type = $2
            ORDER BY event_id
            "#,
            org_id as OrganizationId,
            StreamType::Party as i16,
        )
        .fetch_all(self.pool())
        .await?;

        for event in party_events {
            match event {
                JournalDomainEvent::PartyCreated { party_id, name, .. }
                | JournalDomainEvent::PartyRenamed { party_id, name, .. } => {
                    parties.insert(party_id, name);
                }
                _ => unreachable!("party events are filtered by the stream type"),
            }
        }

        Ok(parties)
    }
}
