use super::FileError;
use crate::object_store::ObjectStore;
use aws_sdk_s3::primitives::ByteStream;
use axum::body::Bytes;
use std::{io::Write, path::Path};
use tokio::io::AsyncReadExt;

impl ObjectStore {
    /// Returns false if another write already created this object.
    pub(super) async fn create_file(&self, key: &str, bytes: Bytes) -> Result<bool, FileError> {
        match self {
            Self::Local { storage_directory } => {
                let path = storage_directory.join(key);
                tokio::task::spawn_blocking(move || create_local(&path, &bytes))
                    .await?
                    .map_err(FileError::from)
            }
            Self::S3 {
                s3_client,
                bucket_name,
            } => {
                let result = s3_client
                    .put_object()
                    .bucket(bucket_name)
                    .key(key)
                    .if_none_match("*")
                    .body(ByteStream::from(bytes))
                    .send()
                    .await;
                match result {
                    Ok(_) => Ok(true),
                    Err(error)
                        if error
                            .raw_response()
                            .is_some_and(|response| response.status().as_u16() == 412) =>
                    {
                        Ok(false)
                    }
                    Err(error) => Err(FileError::Storage(Box::new(error))),
                }
            }
        }
    }

    pub(super) async fn read_file(&self, key: &str, limit: u64) -> Result<Bytes, FileError> {
        let mut bytes = Vec::new();
        match self {
            Self::Local { storage_directory } => {
                tokio::fs::File::open(storage_directory.join(key))
                    .await?
                    .take(limit + 1)
                    .read_to_end(&mut bytes)
                    .await?;
            }
            Self::S3 {
                s3_client,
                bucket_name,
            } => {
                let response = s3_client
                    .get_object()
                    .bucket(bucket_name)
                    .key(key)
                    .send()
                    .await
                    .map_err(|error| FileError::Storage(Box::new(error)))?;
                response
                    .body
                    .into_async_read()
                    .take(limit + 1)
                    .read_to_end(&mut bytes)
                    .await?;
            }
        }
        if bytes.len() as u64 > limit {
            return Err(FileError::ContentMismatch);
        }
        Ok(bytes.into())
    }

    pub(super) async fn delete_file(&self, key: &str) -> Result<(), FileError> {
        match self {
            Self::Local { storage_directory } => {
                match tokio::fs::remove_file(storage_directory.join(key)).await {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Self::S3 {
                s3_client,
                bucket_name,
            } => {
                s3_client
                    .delete_object()
                    .bucket(bucket_name)
                    .key(key)
                    .send()
                    .await
                    .map_err(|error| FileError::Storage(Box::new(error)))?;
            }
        }
        Ok(())
    }
}

fn create_local(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing parent"))?;
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error.error),
    }
}
