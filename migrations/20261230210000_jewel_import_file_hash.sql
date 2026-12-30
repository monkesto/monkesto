ALTER TABLE jewel_imports ADD COLUMN file_hash BYTEA;

-- Keep every previous receipt, but use the earliest receipt per upload hash
-- to prevent additional copies from being imported.
WITH uploaded_files AS (
    SELECT DISTINCT ON (organization_id, id) organization_id, id, hash
    FROM files
    ORDER BY organization_id, id, journal_id
), first_imports AS (
    SELECT DISTINCT ON (receipt.organization_id, file.hash)
        receipt.organization_id, receipt.file_id, file.hash
    FROM jewel_imports receipt
    JOIN uploaded_files file
      ON file.organization_id = receipt.organization_id AND file.id = receipt.file_id
    ORDER BY receipt.organization_id, file.hash, receipt.created_at, receipt.file_id
)
UPDATE jewel_imports receipt
SET file_hash = first_imports.hash
FROM first_imports
WHERE receipt.organization_id = first_imports.organization_id
  AND receipt.file_id = first_imports.file_id;

CREATE UNIQUE INDEX jewel_imports_org_file_hash
    ON jewel_imports (organization_id, file_hash)
    WHERE file_hash IS NOT NULL;
