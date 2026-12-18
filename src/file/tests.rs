use super::*;
use std::error::Error;

const PDF: &[u8] = b"%PDF-1.7\nexpense document";
const OTHER_PDF: &[u8] = b"%PDF-1.7\nanother expense document";

fn expense_reference(key: &str) -> FileReference {
    FileReference {
        service: "expense".to_owned(),
        key: key.to_owned(),
    }
}

async fn setup(pool: PgPool) -> Result<(FileService, tempfile::TempDir), Box<dyn Error>> {
    sqlx::raw_sql(include_str!("../../migrations/20261215000004_file.sql"))
        .execute(&pool)
        .await?;
    let directory = tempfile::tempdir()?;
    let storage = ObjectStore::Local {
        storage_directory: directory.path().to_owned(),
    };
    Ok((FileService::new(pool, storage), directory))
}

#[test]
fn detects_supported_formats_and_applies_size_limit() -> Result<(), FileError> {
    assert_eq!(upload_metadata(PDF)?.media_type, mime::APPLICATION_PDF);
    assert_eq!(
        upload_metadata(b"\xff\xd8\xff\xe0")?.media_type,
        mime::IMAGE_JPEG
    );
    assert_eq!(
        upload_metadata(b"\x89PNG\r\n\x1a\n")?.media_type,
        mime::IMAGE_PNG
    );
    assert!(matches!(
        upload_metadata(b"<html>not a receipt</html>"),
        Err(FileError::UnsupportedMediaType)
    ));
    assert!(matches!(
        upload_metadata(&vec![0; MAX_FILE_SIZE + 1]),
        Err(FileError::TooLarge)
    ));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires PostgreSQL with permission to create disposable databases"]
async fn stores_opens_and_releases_files_within_their_organization(
    pool: PgPool,
) -> Result<(), Box<dyn Error>> {
    let (service, directory) = setup(pool.clone()).await?;
    let files = service.organization(OrganizationId::new());
    let other = service.organization(OrganizationId::new());
    let id = FileId::new();
    let reference = expense_reference("submission-a/document-a");
    let second_reference = expense_reference("submission-a/document-b");
    let wrong_reference = expense_reference("submission-a/document-c");
    let bytes = Bytes::from_static(PDF);

    assert!(matches!(
        files.store_file(id, bytes.clone()).await,
        Err(FileError::NotFound)
    ));
    files.create_file(id).await?;
    files.create_file(id).await?;
    assert!(matches!(
        other.create_file(id).await,
        Err(FileError::NotFound)
    ));
    files.store_file(id, bytes.clone()).await?;
    assert_eq!(files.store_file(id, bytes.clone()).await?, id);
    assert!(matches!(
        files.open_file(id).await,
        Err(FileError::NotFound)
    ));
    files.retain_file(id, &reference).await?;
    files.retain_file(id, &reference).await?;
    files.retain_file(id, &second_reference).await?;
    assert!(matches!(
        other.retain_file(id, &reference).await,
        Err(FileError::NotFound)
    ));
    assert!(matches!(
        other.store_file(id, bytes.clone()).await,
        Err(FileError::NotFound)
    ));
    assert!(matches!(
        other.open_file(id).await,
        Err(FileError::NotFound)
    ));
    assert!(matches!(
        other.release_file(id, &reference).await,
        Err(FileError::NotFound)
    ));
    assert!(matches!(
        files.release_file(id, &wrong_reference).await,
        Err(FileError::NotFound)
    ));
    let uploaded = files.open_file(id).await?;
    assert_eq!(uploaded.bytes, bytes);
    assert_eq!(uploaded.metadata, upload_metadata(PDF)?);

    let object = directory.path().join(files.object_key(id));
    assert!(object.exists());
    files.release_file(id, &reference).await?;
    assert!(object.exists());
    assert_eq!(files.open_file(id).await?.bytes, bytes);
    assert!(matches!(
        files.retain_file(id, &reference).await,
        Err(FileError::Conflict)
    ));
    files.release_file(id, &reference).await?;
    files.release_file(id, &second_reference).await?;
    assert!(!object.exists());
    assert!(matches!(
        files.retain_file(id, &wrong_reference).await,
        Err(FileError::Conflict)
    ));
    assert!(matches!(
        files.open_file(id).await,
        Err(FileError::NotFound)
    ));
    assert!(matches!(
        files.store_file(id, bytes).await,
        Err(FileError::Conflict)
    ));
    let events = sqlx::query_scalar!(
        r#"SELECT payload->>'type' AS "kind!" FROM file.event ORDER BY event_id"#
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(
        events,
        [
            "created", "uploaded", "retained", "retained", "released", "released"
        ]
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires PostgreSQL with permission to create disposable databases"]
async fn recovers_pending_writes_and_serializes_concurrent_stores(
    pool: PgPool,
) -> Result<(), Box<dyn Error>> {
    let (service, _directory) = setup(pool).await?;
    let files = service.organization(OrganizationId::new());
    let pending = FileId::new();
    files.create_file(pending).await?;
    let reference = expense_reference("submission-b/document-a");
    assert!(matches!(
        files.retain_file(pending, &reference).await,
        Err(FileError::NotFound)
    ));
    let key = files.object_key(pending);
    assert!(
        service
            .storage
            .create_file(&key, Bytes::from_static(PDF))
            .await?
    );
    assert!(
        !service
            .storage
            .create_file(&key, Bytes::from_static(OTHER_PDF))
            .await?
    );
    assert!(matches!(
        files
            .store_file(pending, Bytes::from_static(OTHER_PDF))
            .await,
        Err(FileError::ContentMismatch)
    ));
    files.store_file(pending, Bytes::from_static(PDF)).await?;

    let concurrent = FileId::new();
    files.create_file(concurrent).await?;
    let reference = expense_reference("submission-b/document-b");
    let (first, second) = tokio::join!(
        files.store_file(concurrent, Bytes::from_static(PDF)),
        files.store_file(concurrent, Bytes::from_static(OTHER_PDF)),
    );
    let winner = match (first, second) {
        (Ok(_), Err(FileError::Conflict)) => PDF,
        (Err(FileError::Conflict), Ok(_)) => OTHER_PDF,
        outcomes => panic!("expected one store and one conflict, got {outcomes:?}"),
    };
    files.retain_file(concurrent, &reference).await?;
    assert_eq!(files.open_file(concurrent).await?.bytes.as_ref(), winner);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires PostgreSQL with permission to create disposable databases"]
async fn can_retry_cleanup_after_a_committed_release(pool: PgPool) -> Result<(), Box<dyn Error>> {
    let (service, directory) = setup(pool).await?;
    let files = service.organization(OrganizationId::new());
    let id = FileId::new();
    let reference = expense_reference("submission-c/document-a");
    files.create_file(id).await?;
    files.store_file(id, Bytes::from_static(PDF)).await?;
    files.retain_file(id, &reference).await?;

    let object = directory.path().join(files.object_key(id));
    let displaced = directory.path().join("displaced");
    std::fs::rename(&object, &displaced)?;
    std::fs::create_dir(&object)?;
    assert!(matches!(
        files.release_file(id, &reference).await,
        Err(FileError::Io(_))
    ));
    assert!(matches!(
        files.open_file(id).await,
        Err(FileError::NotFound)
    ));

    std::fs::remove_dir(&object)?;
    std::fs::rename(displaced, &object)?;
    files.release_file(id, &reference).await?;
    assert!(!object.exists());
    Ok(())
}
