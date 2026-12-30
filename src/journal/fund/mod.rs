use crate::organization::OrganizationId;
pub mod commands;
pub mod views;

use crate::authority::Authority;
use crate::id;
use crate::id::Ident;
use crate::journal::Permissions;
use crate::journal::error::JournalResult;
use crate::journal::event::JournalDomainEvent;
use crate::journal::service::stream_lock::append_creation_event_in_tx;
use crate::journal::service::{EventId, EventType, JournalService, StreamType};
use crate::name::Name;
use crate::time::Timestamp;

id!(FundId, Ident::new16());

#[expect(unused)]
pub struct FundState {
    pub fund_id: FundId,
    pub org_id: OrganizationId,
    pub name: Name,
    pub balance: i64,
}

impl JournalService {
    pub async fn create_fund(
        &self,
        org_id: OrganizationId,
        fund_id: FundId,
        name: Name,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::CREATE)
            .await?;

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::FundCreated {
                organization_id: org_id,
                fund_id,
                fund_name: name,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    pub async fn list_funds(
        &self,
        org_id: OrganizationId,
        authority: Authority,
    ) -> JournalResult<Vec<(FundState, Authority, Timestamp)>> {
        self.validate_permissions(org_id, authority, Permissions::READ)
            .await?;

        let funds = sqlx::query!(
            r#"
            SELECT f.id as "fund_id: FundId", f.name as "name: Name", f.balance, e.authority as "authority: Authority", e.timestamp as "timestamp: Timestamp", e.display_timestamp as "display_timestamp: Timestamp"
            FROM funds f
            INNER JOIN journal_events e
                ON e.organization_id = f.organization_id AND e.stream_id = f.id AND e.stream_type = $2 AND e.event_type = $3
            WHERE f.organization_id = $1
            ORDER BY COALESCE(e.display_timestamp, e.timestamp) DESC
            "#,
            org_id as OrganizationId,
            StreamType::Fund as i16,
            EventType::FundCreated as i16,
        )
            .fetch_all(self.pool())
            .await?.into_iter().map(|f| {
            let timestamp = f.display_timestamp.unwrap_or(f.timestamp);

            (FundState {
                fund_id: f.fund_id,
                org_id,
                name: f.name,
                balance: f.balance,
            },
             f.authority, timestamp)
        }).collect();

        Ok(funds)
    }
}
