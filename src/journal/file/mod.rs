use crate::organization::OrganizationId;
pub mod commands;
pub mod views;

use crate::authority::Authority;
use crate::journal::error::{JournalError, JournalResult};
use crate::journal::event::JournalDomainEvent;
use crate::journal::service::stream_lock::{
    append_creation_event_in_tx, append_modification_event_in_tx, assert_stream_exists,
    get_stream_handle,
};
use crate::journal::service::{EventId, EventType, JournalService, StreamType};
use crate::journal::{JournalId, Permissions};
use crate::time::Timestamp;

pub use crate::file::FileId;

pub use crate::object_store::ObjectStore;

pub struct FileState {
    pub file_id: FileId,
    pub organization_id: OrganizationId,
    pub journal_id: JournalId,
    pub hash: [u8; 16],
    pub name: String,
}

impl FileState {
    pub fn key(&self) -> String {
        format!(
            "{}/{}/{}-{}",
            self.organization_id, self.journal_id, self.file_id, self.name
        )
    }
}

impl JournalService {
    #[expect(clippy::too_many_arguments)]
    pub async fn upload_file(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        file_id: FileId,
        file_hash: [u8; 16],
        file_name: String,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::UPLOAD_FILE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        let event_id = append_creation_event_in_tx(
            &mut tx,
            JournalDomainEvent::FileUploaded {
                organization_id: org_id,
                file_id,
                journal_id,
                hash: file_hash,
                file_name,
            },
            authority,
            timestamp,
            None,
        )
        .await?;

        tx.commit().await?;
        Ok(event_id)
    }

    pub async fn delete_file(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        file_id: FileId,
        authority: Authority,
        timestamp: Timestamp,
    ) -> JournalResult<EventId> {
        let mut tx = self.pool.begin().await?;

        self.validate_permissions(org_id, authority, Permissions::DELETE)
            .await?;
        assert_stream_exists(
            &mut tx,
            org_id,
            Some(journal_id),
            journal_id,
            StreamType::Journal,
        )
        .await?;

        let stream_handle =
            get_stream_handle(&mut tx, org_id, Some(journal_id), file_id, StreamType::File).await?;

        let event_id = append_modification_event_in_tx(
            &mut tx,
            stream_handle,
            JournalDomainEvent::FileDeleted {
                organization_id: org_id,
                file_id,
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

    pub async fn list_journal_files(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        authority: Authority,
    ) -> JournalResult<Vec<(FileState, Authority, Timestamp)>> {
        self.validate_permissions(org_id, authority, Permissions::READ)
            .await?;

        let files = sqlx::query!(
            r#"
            SELECT f.id as "file_id: FileId", f.journal_id as "journal_id: JournalId", f.hash as "hash: [u8; 16]", f.name, e.authority as "authority: Authority", e.timestamp as "timestamp: Timestamp", e.display_timestamp as "display_timestamp: Timestamp"
            FROM files f
            INNER JOIN journal_events e
                ON e.organization_id = f.organization_id AND e.journal_id = f.journal_id AND e.stream_id = f.id AND e.stream_type = $2 AND e.event_type = $3
            WHERE f.organization_id = $4 AND f.journal_id = $1
            ORDER BY COALESCE(e.display_timestamp, e.timestamp) DESC
            "#,
            journal_id as JournalId,
            StreamType::File as i16,
            EventType::FileUploaded as i16,
            org_id as OrganizationId,
        )
            .fetch_all(self.pool())
            .await?.into_iter().map(|f| {
            let timestamp = f.display_timestamp.unwrap_or(f.timestamp);

            (FileState {
                organization_id: org_id,
                file_id: f.file_id,
                journal_id,
                hash: f.hash,
                name: f.name,
            }, f.authority, timestamp)}).collect();

        Ok(files)
    }

    pub(crate) async fn get_file(
        &self,
        org_id: OrganizationId,
        journal_id: JournalId,
        file_id: FileId,
        authority: Authority,
    ) -> JournalResult<FileState> {
        self.validate_permissions(org_id, authority, Permissions::READ)
            .await?;

        let file = sqlx::query_as!(
            FileState,
            r#"
            SELECT f.organization_id as "organization_id: OrganizationId", f.id as "file_id: FileId", f.journal_id as "journal_id: JournalId", f.hash as "hash: [u8; 16]", f.name
            FROM files f
            WHERE f.organization_id = $3 AND f.journal_id = $1 AND f.id = $2
            "#,
            journal_id as JournalId,
            file_id as FileId,
            org_id as OrganizationId,
        )
            .fetch_optional(self.pool())
            .await?;

        if let Some(file) = file {
            return Ok(file);
        }

        Err(JournalError::InvalidFile(file_id))
    }
}
