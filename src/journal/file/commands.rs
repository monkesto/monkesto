use crate::authn::get_user;
use crate::authority::{Actor, Authority};
use crate::journal::error::JournalError;
use crate::journal::file::{FileId, ObjectStore};
use crate::journal::{JournalId, Permissions};
use crate::organization::OrganizationId;
use crate::time::{DefaultTimeProvider, TimeProvider};
use crate::{BackendType, StateType};
use aws_sdk_s3::presigning::PresigningConfig;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{Request, StatusCode};
use axum::response::Redirect;
use axum_login::AuthSession;
use futures_util::stream::StreamExt;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use std::time::Duration;
use tokio::fs::{File, create_dir_all, remove_file};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Deserialize)]
pub struct UploadFileForm {
    file_name: String,
    file_size: i64,
}

#[derive(Serialize)]
pub struct UploadLink {
    upload_url: String,
    file_key: String,
}

pub async fn upload_file(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path((org_id, journal_id)): Path<(String, String)>,
    Json(form): Json<UploadFileForm>,
) -> Result<Json<UploadLink>, JournalError> {
    if form.file_size > 1024 * 1024 * 50 {
        Err(JournalError::S3("File too large! 50 MB max".to_string()))?;
    }

    let org_id = OrganizationId::from_str(&org_id)?;
    let journal_id = JournalId::from_str(&journal_id)?;
    let user = get_user(session)?;
    let user_authority = Authority::Direct(Actor::User(user.id));

    state
        .journal_service
        .validate_permissions(org_id, user_authority, Permissions::UPLOAD_FILE)
        .await?;
    state
        .journal_service
        .get_journal(org_id, journal_id, user_authority)
        .await?;
    validate_file_name(&form.file_name)?;
    let file_id = FileId::new();
    let file_key = format!("{org_id}/{journal_id}/{file_id}-{}", form.file_name);

    let upload_url = match state.journal_service.object_store() {
        ObjectStore::S3 {
            s3_client,
            bucket_name,
        } => {
            let presign_ttl = Duration::from_secs(60);

            let presign_config = PresigningConfig::expires_in(presign_ttl).expect("valid ttl");

            let presigned_req = s3_client
                .put_object()
                .bucket(bucket_name)
                .key(&file_key)
                .content_length(form.file_size)
                .presigned(presign_config)
                .await
                .map_err(JournalError::from)?;

            presigned_req.uri().to_string()
        }
        ObjectStore::Local { .. } => {
            format!(
                "/journal/{org_id}/{journal_id}/file/localupload?{}",
                url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("file_key", &file_key)
                    .finish()
            )
        }
    };

    Ok(Json(UploadLink {
        upload_url,
        file_key,
    }))
}

#[derive(Deserialize)]
pub struct LocalUploadQuery {
    file_key: String,
}

pub async fn localstore_file_handler(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path((org_id, journal_id)): Path<(String, String)>,
    Query(query): Query<LocalUploadQuery>,
    request: Request<Body>,
) -> Result<StatusCode, JournalError> {
    if let ObjectStore::Local { storage_directory } = state.journal_service.object_store() {
        let org_id = OrganizationId::from_str(&org_id)?;
        let journal_id = JournalId::from_str(&journal_id)?;
        let user = get_user(session)?;
        let user_authority = Authority::Direct(Actor::User(user.id));

        state
            .journal_service
            .validate_permissions(org_id, user_authority, Permissions::UPLOAD_FILE)
            .await?;
        state
            .journal_service
            .get_journal(org_id, journal_id, user_authority)
            .await?;
        parse_file_key(org_id, journal_id, &query.file_key)?;

        let file_path = storage_directory.join(query.file_key);

        if let Some(parent) = file_path.parent() {
            create_dir_all(parent)
                .await
                .map_err(|e| JournalError::S3(e.to_string()))?;
        }

        let mut file = File::create(file_path)
            .await
            .map_err(|e| JournalError::S3(e.to_string()))?;

        let mut request_stream = request.into_body().into_data_stream();
        while let Some(chunk_result) = request_stream.next().await {
            let chunk = chunk_result.map_err(|e| JournalError::S3(e.to_string()))?;
            file.write_all(&chunk)
                .await
                .map_err(|e| JournalError::S3(e.to_string()))?;
        }

        file.flush()
            .await
            .map_err(|e| JournalError::S3(e.to_string()))?;

        Ok(StatusCode::OK)
    } else {
        Err(JournalError::S3("bad request".to_string()))?
    }
}

#[derive(Deserialize)]
pub struct RecordFileUploadForm {
    file_key: String,
}

pub async fn record_file_upload(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path((org_id, journal_id)): Path<(String, String)>,
    Json(form): Json<RecordFileUploadForm>,
) -> Result<Redirect, JournalError> {
    let callback_url = &format!("/journal/{org_id}/{journal_id}/file");

    let org_id = OrganizationId::from_str(&org_id)?;
    let journal_id = JournalId::from_str(&journal_id)?;
    let user = get_user(session)?;
    let user_authority = Authority::Direct(Actor::User(user.id));
    state
        .journal_service
        .validate_permissions(org_id, user_authority, Permissions::UPLOAD_FILE)
        .await?;
    state
        .journal_service
        .get_journal(org_id, journal_id, user_authority)
        .await?;
    let (file_id, file_name) = parse_file_key(org_id, journal_id, &form.file_key)?;

    let hash = match state.journal_service.object_store() {
        ObjectStore::S3 {
            s3_client,
            bucket_name,
        } => {
            let head = s3_client
                .head_object()
                .bucket(bucket_name)
                .key(&form.file_key)
                .send()
                .await
                .map_err(JournalError::from)?;

            let hash = head
                .e_tag()
                .ok_or_else(|| JournalError::S3("no MD5 checksum found".to_string()))?
                .trim_matches('"');

            hex::decode(hash)
                .map_err(|e| JournalError::S3(format!("failed to decode file hash: {}", e)))?
        }
        ObjectStore::Local { storage_directory } => {
            let mut file = File::open(storage_directory.join(&form.file_key))
                .await
                .map_err(|e| JournalError::S3(e.to_string()))?;

            let mut buf = Vec::new();

            file.read_to_end(&mut buf)
                .await
                .map_err(|e| JournalError::S3(e.to_string()))?;

            let digest = md5::compute(buf);

            digest.to_vec()
        }
    };

    let event_id = state
        .journal_service
        .upload_file(
            org_id,
            journal_id,
            file_id,
            *hash.as_array::<16>().ok_or_else(|| {
                JournalError::S3("incorrect file hash length, expected 16 bytes".to_string())
            })?,
            file_name.to_string(),
            user_authority,
            DefaultTimeProvider.get_time(),
        )
        .await?;

    state.journal_service.wait_for(event_id).await;

    Ok(Redirect::to(callback_url))
}

pub async fn delete_file(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path((org_id, journal_id, file_id)): Path<(String, String, String)>,
) -> Result<Redirect, JournalError> {
    let callback_url = &format!("/journal/{org_id}/{journal_id}/file");
    let org_id = OrganizationId::from_str(&org_id)?;

    let journal_id = JournalId::from_str(&journal_id)?;
    let file_id = FileId::from_str(&file_id)?;
    let user = get_user(session)?;
    let user_authority = Authority::Direct(Actor::User(user.id));

    let file_key = state
        .journal_service
        .get_file(org_id, journal_id, file_id, user_authority)
        .await?
        .key();

    let event_id = state
        .journal_service
        .delete_file(
            org_id,
            journal_id,
            file_id,
            user_authority,
            DefaultTimeProvider.get_time(),
        )
        .await?;

    match state.journal_service.object_store() {
        ObjectStore::S3 {
            s3_client,
            bucket_name,
        } => {
            s3_client
                .delete_object()
                .bucket(bucket_name)
                .key(&file_key)
                .send()
                .await
                .map_err(|e| JournalError::S3(e.to_string()))?;
        }
        ObjectStore::Local { storage_directory } => {
            remove_file(storage_directory.join(&file_key))
                .await
                .map_err(|e| JournalError::S3(e.to_string()))?;
        }
    }

    state.journal_service.wait_for(event_id).await;

    Ok(Redirect::to(callback_url))
}

fn validate_file_name(file_name: &str) -> Result<(), JournalError> {
    if file_name.is_empty() || file_name.contains(['/', '\\', '\0']) {
        return Err(JournalError::InvalidFileKey);
    }
    Ok(())
}

fn parse_file_key(
    org_id: OrganizationId,
    journal_id: JournalId,
    key: &str,
) -> Result<(FileId, &str), JournalError> {
    let (file_id, file_name) = key
        .strip_prefix(&format!("{org_id}/{journal_id}/"))
        .and_then(|name| name.split_once('-'))
        .ok_or(JournalError::InvalidFileKey)?;
    validate_file_name(file_name)?;
    Ok((file_id.parse()?, file_name))
}
