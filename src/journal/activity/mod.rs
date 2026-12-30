use crate::organization::OrganizationId;
pub mod commands;
pub mod kind;
pub mod scope;
pub mod views;

use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::Permissions;
pub(crate) use crate::journal::activity::kind::ActivityKind;
use crate::journal::error::JournalResult;
use crate::journal::event::JournalDomainEvent;
use crate::journal::service::stream_lock::append_creation_event_in_tx;
use crate::journal::service::{EventId, EventType, JournalService, StreamType};
use crate::name::Name;
use crate::time::Timestamp;

id!(ActivityId, Ident::new16());

#[expect(unused)]
pub struct ActivityState {
    pub activity_id: ActivityId,
    pub org_id: OrganizationId,
    pub name: Name,
    pub activity_type: ActivityKind,
    pub balance: i64,
}

impl JournalService {
    pub async fn create_activity(
        &self,
        org_id: OrganizationId,
        activity_id: ActivityId,
        name: Name,
        activity_kind: ActivityKind,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::CREATE)
            .await?;

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::ActivityCreated {
                organization_id: org_id,
                activity_id,
                activity_name: name,
                activity_kind,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    pub async fn list_activities(
        &self,
        org_id: OrganizationId,
        authority: Authority,
    ) -> JournalResult<Vec<(ActivityState, Authority, Timestamp)>> {
        self.validate_permissions(org_id, authority, Permissions::READ)
            .await?;

        let activities = sqlx::query!(
            r#"
            SELECT a.id as "activity_id: ActivityId", a.name as "name: Name", a.activity_kind as "activity_kind: ActivityKind", a.balance, e.authority as "authority: Authority", e.timestamp as "timestamp: Timestamp", e.display_timestamp as "display_timestamp: Timestamp"
            FROM activities a
            INNER JOIN journal_events e
                ON e.organization_id = a.organization_id AND e.stream_id = a.id AND e.stream_type = $2 AND e.event_type = $3
            WHERE a.organization_id = $1
            ORDER BY COALESCE(e.display_timestamp, e.timestamp) DESC
            "#,
            org_id as OrganizationId,
            StreamType::Activity as i16,
            EventType::ActivityCreated as i16,
        )
            .fetch_all(self.pool())
            .await?.into_iter().map(|a| {
            let timestamp = a.display_timestamp.unwrap_or(a.timestamp);
            (ActivityState {
                activity_id: a.activity_id,
                org_id,
                name: a.name,
                activity_type: a.activity_kind,
                balance: a.balance,
            }, a.authority, timestamp)
        }).collect();

        Ok(activities)
    }
}
