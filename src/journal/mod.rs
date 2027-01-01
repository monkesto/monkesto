pub mod account;
pub mod activity;
mod cancellation;
pub mod commands;
mod deposit;
pub mod error;
pub mod event;
#[expect(unused)]
mod file;
pub mod fund;
pub mod instrument;
pub mod jewel;
pub mod layout;
mod line;
mod party;
mod payment;
mod projection;
mod r#return;
pub mod service;
pub mod transaction;
pub(crate) mod ui;
pub(crate) mod view;
pub mod views;

use crate::id::Ident;
use crate::journal::event::JournalDomainEvent;
use std::cmp::PartialEq;

use axum::Router;
use axum::routing::{get, post, put};
use axum_login::login_required;

id!(JournalId, Ident::new16());

pub fn router() -> Router<crate::StateType> {
    Router::new()
        .route("/journal/{org_id}", get(views::journal_list))
        .route(
            "/journal/{org_id}/createjournal",
            post(commands::create_journal),
        )
        .route("/journal/{org_id}/{journal_id}", get(views::journal_detail))
        .route("/journal/{org_id}/fund", get(fund::views::fund_list_page))
        .route(
            "/journal/{org_id}/createfund",
            post(fund::commands::create_fund),
        )
        .route(
            "/journal/{org_id}/activity",
            get(activity::views::activity_list_page),
        )
        .route(
            "/journal/{org_id}/createactivity",
            post(activity::commands::create_activity),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file",
            get(file::views::file_list_page),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/upload",
            post(file::commands::upload_file),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/localupload",
            put(file::commands::localstore_file_handler)
                .layer(DefaultBodyLimit::max(50 * 1024 * 1024)),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/recordupload",
            post(file::commands::record_file_upload),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/{file_id}",
            get(file::views::download_file),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/{file_id}/jewel",
            get(jewel::view_db),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/{file_id}/import_jewel",
            get(jewel::views::import_jewel_page),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/{file_id}/import_jewel/start",
            post(jewel::commands::start_import),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/{file_id}/import_jewel/status",
            get(jewel::commands::import_status),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/{file_id}/import_jewel/confirm",
            post(jewel::commands::confirm_import),
        )
        .route(
            "/journal/{org_id}/{journal_id}/file/{file_id}/delete",
            post(delete_file),
        )
        .route_layer(login_required!(crate::BackendType, login_url = "/signin"))
}

use crate::authn::UserId;
use crate::authority::Authority;
use crate::id;
use crate::journal::error::JournalError::InvalidJournal;
use crate::journal::error::JournalResult;
use crate::journal::file::commands::delete_file;
use crate::journal::fund::FundId;
use crate::journal::party::PartyId;
use crate::journal::service::stream_lock::{
    append_creation_event_in_tx, append_modification_event_in_tx,
};
use crate::journal::service::{EventId, EventType, JournalService, StreamType};
use crate::name::Name;
use crate::organization::OrganizationId;
use crate::time::Timestamp;
use axum::extract::DefaultBodyLimit;
use bitflags::bitflags;
use serde::Deserialize;
use serde::Serialize;
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::{Database, Decode, Encode, Postgres, Type};
use std::fmt::Display;
use std::fmt::Formatter;
use std::str::FromStr;
use thiserror::Error;

pub type Date = chrono::NaiveDate;

bitflags! {
    #[derive(Hash, Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Permissions: i32 {
        const READ = 1 << 0;
        const CREATE = 1 << 1;
        const UPDATE = 1 << 2;
        const DELETE = 1 << 3;
        const UPLOAD_FILE = 1 << 4;
        const ADMIN = 1 << 5;
    }
}

impl Type<Postgres> for Permissions {
    fn type_info() -> <Postgres as Database>::TypeInfo {
        <i32 as Type<Postgres>>::type_info()
    }
}

impl<'q> Encode<'q, Postgres> for Permissions {
    fn encode_by_ref(
        &self,
        buf: &mut <Postgres as Database>::ArgumentBuffer<'q>,
    ) -> Result<IsNull, BoxDynError> {
        <i32 as Encode<Postgres>>::encode(self.bits(), buf)
    }
}

impl<'r> Decode<'r, Postgres> for Permissions {
    fn decode(value: <Postgres as Database>::ValueRef<'r>) -> Result<Self, BoxDynError> {
        let val = <i32 as Decode<Postgres>>::decode(value)?;
        Ok(Permissions::from_bits(val).ok_or(PermissionDecodeError(val))?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Error, PartialEq)]
pub struct PermissionDecodeError(pub i32);

impl Display for PermissionDecodeError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "an unknown bit was set in the permission value: {}",
            self.0
        )
    }
}

pub struct JournalState {
    pub journal_id: JournalId,
    pub name: Name,
}

impl JournalService {
    pub async fn create_journal(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        owner: UserId,
        name: Name,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        self.validate_permissions(org_id, authority, Permissions::CREATE)
            .await?;
        let mut tx = self.pool.begin().await?;

        let mut event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::JournalCreated {
                organization_id: org_id,
                journal_id,
                owner,
                name,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        // The journal append serializes writers in this organization until commit.
        // Provision the shared defaults once, including when journals are created concurrently.
        for payload in [
            JournalDomainEvent::FundCreated {
                organization_id: org_id,
                fund_id: FundId::from_str("gfund")?,
                fund_name: Name::try_new("General".to_string())?,
            },
            JournalDomainEvent::PartyCreated {
                organization_id: org_id,
                party_id: PartyId::from_str("annon")?,
                name: Name::try_new("Anonymous".to_string())?,
            },
        ] {
            let stream_exists = sqlx::query_scalar!(
                r#"SELECT EXISTS (SELECT FROM journal_events
                 WHERE organization_id = $1 AND stream_type = $2 AND stream_id = $3) as "exists!" "#,
                org_id as OrganizationId,
                payload.stream_type() as i16,
                payload.stream_id() as Ident
            )
            .fetch_one(&mut *tx)
            .await?;
            if !stream_exists {
                event_id =
                    append_creation_event_in_tx(&mut tx, payload, authority, timestamp, None)
                        .await?;
            }
        }

        tx.commit().await?;
        Ok(event_id)
    }

    #[expect(unused)]
    pub async fn delete_journal(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        self.validate_permissions(org_id, authority, Permissions::DELETE)
            .await?;
        let mut tx = self.pool.begin().await?;

        let stream_handle = service::stream_lock::get_stream_handle(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        let event_id = append_modification_event_in_tx(
            &mut tx,
            stream_handle,
            JournalDomainEvent::JournalDeleted {
                organization_id: org_id,
                journal_id,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    pub async fn get_journal(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        authority: Authority,
    ) -> JournalResult<(JournalState, Authority, Timestamp)> {
        let mut journals = self
            .read_journals(org_id, Some(journal_id), authority)
            .await?;
        journals.pop().ok_or(InvalidJournal(journal_id))
    }

    pub async fn list_accessible_journals(
        &self,
        org_id: OrganizationId,
        authority: Authority,
    ) -> JournalResult<Vec<(JournalState, Authority, Timestamp)>> {
        self.read_journals(org_id, None, authority).await
    }

    async fn read_journals(
        &self,
        org_id: OrganizationId,
        journal_id: Option<JournalId>,
        authority: Authority,
    ) -> JournalResult<Vec<(JournalState, Authority, Timestamp)>> {
        self.validate_permissions(org_id, authority, Permissions::READ)
            .await?;

        let journals = sqlx::query!(
            r#"
            SELECT j.id as "journal_id: JournalId",
                   j.name as "name: Name", e.authority as "authority: Authority",
                   e.timestamp as "timestamp: Timestamp", e.display_timestamp as "display_timestamp: Timestamp"
            FROM journals j
            INNER JOIN journal_events e
                ON e.organization_id = j.organization_id AND e.journal_id = j.id
                AND e.stream_type = $3 AND e.event_type = $4
            WHERE j.organization_id = $1 AND ($2::text IS NULL OR j.id = $2)
            "#,
            org_id as OrganizationId,
            journal_id as Option<JournalId>,
            StreamType::Journal as i16,
            EventType::JournalCreated as i16,
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(journals
            .into_iter()
            .map(|journal| {
                (
                    JournalState {
                        journal_id: journal.journal_id,
                        name: journal.name,
                    },
                    journal.authority,
                    journal.display_timestamp.unwrap_or(journal.timestamp),
                )
            })
            .collect())
    }
}
