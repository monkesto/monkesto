mod event;
mod storage;

use crate::id;
use crate::id::Ident;
use crate::object_store::ObjectStore;
use crate::organization::OrganizationId;
use axum::body::Bytes;
use event::{FileEvent, FileState};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::{PgPool, Postgres, Transaction};

pub use event::FileMetadata;

id!(FileId, Ident::new16());

/// The current limit for supporting documents submitted through Expense.
pub const MAX_FILE_SIZE: usize = 10 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct FileReference {
    pub service: String,
    pub key: String,
}

pub struct OpenedFile {
    pub metadata: FileMetadata,
    pub bytes: Bytes,
}

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("file or active reference not found")]
    NotFound,
    #[error("a file reference needs a service and key")]
    InvalidReference,
    #[error("file exceeds the upload size limit")]
    TooLarge,
    #[error("expected a PDF, JPEG, or PNG")]
    UnsupportedMediaType,
    #[error("the operation conflicts with the existing file or reference")]
    Conflict,
    #[error("stored bytes do not match the upload")]
    ContentMismatch,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Task(#[from] tokio::task::JoinError),
    #[error("object storage operation failed")]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Trusted application callers authorize access to their records before using File.
#[derive(Clone)]
pub struct FileService {
    pool: PgPool,
    storage: ObjectStore,
}

impl FileService {
    pub fn new(pool: PgPool, storage: ObjectStore) -> Self {
        Self { pool, storage }
    }

    pub fn organization(&self, organization_id: OrganizationId) -> OrganizationFiles {
        OrganizationFiles {
            service: self.clone(),
            organization_id,
        }
    }
}

#[derive(Clone)]
pub struct OrganizationFiles {
    service: FileService,
    organization_id: OrganizationId,
}

impl OrganizationFiles {
    /// Reserve a file ID in this organization before uploading its contents.
    ///
    /// Reuse the same ID when retrying creation.
    pub async fn create_file(&self, file_id: FileId) -> Result<(), FileError> {
        let mut tx = self.service.pool.begin().await?;
        let inserted = sqlx::query!(
            "INSERT INTO file.stream (file_id, organization_id) VALUES ($1, $2)
             ON CONFLICT (file_id) DO NOTHING",
            file_id as FileId,
            self.organization_id as OrganizationId,
        )
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 1 {
            self.append(&mut tx, file_id, FileEvent::Created).await?;
        } else {
            self.lock_file(&mut tx, file_id).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Store immutable bytes for a file created in this organization.
    ///
    /// Retry an interrupted store with the same file ID and bytes.
    /// Retain the file before opening it.
    pub async fn store_file(&self, file_id: FileId, bytes: Bytes) -> Result<FileId, FileError> {
        let metadata = upload_metadata(&bytes)?;

        let (mut tx, state) = self.lock_stream(file_id).await?;
        if let Some(existing) = &state.metadata {
            return if existing == &metadata && !state.is_fully_released() {
                Ok(file_id)
            } else {
                Err(FileError::Conflict)
            };
        }

        let key = self.object_key(file_id);
        if !self
            .service
            .storage
            .create_file(&key, bytes.clone())
            .await?
            && self.service.storage.read_file(&key, metadata.size).await? != bytes
        {
            return Err(FileError::ContentMismatch);
        }
        self.append(&mut tx, file_id, metadata.uploaded()).await?;
        tx.commit().await?;
        Ok(file_id)
    }

    /// Retain an uploaded file for a reference.
    ///
    /// Retry with the same file ID and reference. Use a new reference for a
    /// new claim. A file whose last reference was released cannot be retained again.
    pub async fn retain_file(
        &self,
        file_id: FileId,
        reference: &FileReference,
    ) -> Result<(), FileError> {
        if reference.service.is_empty() || reference.key.is_empty() {
            return Err(FileError::InvalidReference);
        }
        let (mut tx, state) = self.lock_stream(file_id).await?;
        if state.metadata.is_none() {
            return Err(FileError::NotFound);
        }
        if state.is_fully_released() || state.released.contains(reference) {
            return Err(FileError::Conflict);
        }
        if state.active.contains(reference) {
            return Ok(());
        }
        self.append(
            &mut tx,
            file_id,
            FileEvent::Retained {
                reference: reference.clone(),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Read the entire file into memory and return its verified bytes and upload metadata.
    pub async fn open_file(&self, file_id: FileId) -> Result<OpenedFile, FileError> {
        // Hold the lock until the read finishes so the last release cannot race it.
        let (tx, state) = self.lock_stream(file_id).await?;
        let metadata = state
            .metadata
            .filter(|_| !state.active.is_empty())
            .ok_or(FileError::NotFound)?;
        let bytes = self
            .service
            .storage
            .read_file(&self.object_key(file_id), metadata.size)
            .await?;
        if bytes.len() as u64 != metadata.size
            || <[u8; 32]>::from(Sha256::digest(&bytes)) != metadata.sha256
        {
            return Err(FileError::ContentMismatch);
        }
        tx.commit().await?;
        Ok(OpenedFile { metadata, bytes })
    }

    /// Release a reference to a file.
    ///
    /// Once all references have been successfully released, the file will
    /// eventually be deleted.
    /// `FileError::NotFound` means the given reference is unrecognized, and
    /// a retry will fail. All other errors may be temporary and can be
    /// retried with the same file ID and reference.
    pub async fn release_file(
        &self,
        file_id: FileId,
        reference: &FileReference,
    ) -> Result<(), FileError> {
        let (mut tx, mut state) = self.lock_stream(file_id).await?;
        if state.active.remove(reference) {
            self.append(
                &mut tx,
                file_id,
                FileEvent::Released {
                    reference: reference.clone(),
                },
            )
            .await?;
        } else if !state.released.contains(reference) {
            return Err(FileError::NotFound);
        }
        tx.commit().await?;

        // A fully released file ID is terminal. Retrying a release can finish cleanup
        // if storage failed after the event committed.
        if state.active.is_empty() {
            self.service
                .storage
                .delete_file(&self.object_key(file_id))
                .await?;
        }
        Ok(())
    }

    fn object_key(&self, file_id: FileId) -> String {
        format!("organizations/{}/files/{file_id}", self.organization_id)
    }

    async fn lock_stream(
        &self,
        file_id: FileId,
    ) -> Result<(Transaction<'static, Postgres>, FileState), FileError> {
        let mut tx = self.service.pool.begin().await?;
        self.lock_file(&mut tx, file_id).await?;
        let events = sqlx::query_scalar!(
            r#"SELECT payload AS "payload: Json<FileEvent>" FROM file.event
             WHERE organization_id = $1 AND file_id = $2 ORDER BY event_id"#,
            self.organization_id as OrganizationId,
            file_id as FileId,
        )
        .fetch_all(&mut *tx)
        .await?;
        let state = FileState::replay(events.into_iter().map(|event| event.0));
        Ok((tx, state))
    }

    async fn lock_file(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        file_id: FileId,
    ) -> Result<(), FileError> {
        sqlx::query_scalar!(
            r#"SELECT file_id AS "file_id: FileId" FROM file.stream
             WHERE organization_id = $1 AND file_id = $2 FOR UPDATE"#,
            self.organization_id as OrganizationId,
            file_id as FileId,
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(FileError::NotFound)?;
        Ok(())
    }

    async fn append(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        file_id: FileId,
        event: FileEvent,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO file.event (organization_id, file_id, payload) VALUES ($1, $2, $3)",
            self.organization_id as OrganizationId,
            file_id as FileId,
            Json(event) as Json<FileEvent>,
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

fn upload_metadata(bytes: &[u8]) -> Result<FileMetadata, FileError> {
    if bytes.len() > MAX_FILE_SIZE {
        return Err(FileError::TooLarge);
    }
    // Determine the format from the signature, independent of the form's filename or MIME header.
    let media_type = if bytes.starts_with(b"%PDF-") {
        mime::APPLICATION_PDF
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        mime::IMAGE_JPEG
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        mime::IMAGE_PNG
    } else {
        return Err(FileError::UnsupportedMediaType);
    };
    Ok(FileMetadata {
        media_type,
        size: bytes.len() as u64,
        sha256: Sha256::digest(bytes).into(),
    })
}

#[cfg(test)]
mod tests;
