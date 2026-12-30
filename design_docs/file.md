# File design

File is a shared service for storing immutable files, opening them, and tracking which records need them. Expense is the first caller. Journal already has [S3-compatible and local storage](../src/journal/file/mod.rs) and uses [direct uploads](../src/journal/file/upload.js), including for Jewel database imports.

## Identity and references

A globally unique `FileId` identifies one file owned by one organization. Callers act within an authorized `OrganizationId`. Persist the organization with the event stream and its projections so data can be selected for an organization move. File can derive the object key as `organizations/{organization_id}/files/{file_id}`. Separate organization-owned copies have separate IDs even when their bytes match.

A reference has two string fields, `service` and `key`. For example, Expense can use `expense` and `submissions/123/documents/456`. File treats the pair as opaque. The owning service decides who can access its record. Each reference keeps the bytes alive independently, and File can reclaim them after the last release.

## Events

The stream supplies the `FileId`, and the persisted event envelope supplies the organization scope.

| Event | Payload |
| --- | --- |
| `Created` | No additional fields. Allocates the identity before the bytes are written. |
| `Uploaded` | Verified `media_type` (a `mime::Mime` encoded as a string), `size` in bytes, and the SHA-256 digest in `sha256`. |
| `Retained` | The `FileReference` that keeps the file alive. |
| `Released` | The `FileReference` that was released. |

## First integration

File exposes `create_file`, `store_file`, `retain_file`, `open_file`, and `release_file` through an organization-bound handle. The first upload policy accepts PDF, JPEG, and PNG signatures, with a 10 MiB limit per file. `open_file` returns the verified media type for serving the content.

The browser sends one native multipart form POST to Expense. After validating the form, Expense can create, store, and retain each document in that request, then record `Submitted` with the file IDs and optional display names. For each document, use a stable file ID and reference so the calls can be retried independently.

Creation reserves the file ID in the organization. Storage requires that reservation and writes the object with an atomic create-only operation. If bytes are already present before `Uploaded` was recorded, File compares them with the retry. Retention commits separately and makes the file available to open. Each reference keeps the file alive independently. After the last reference is released, File deletes the object, and the file ID cannot be used to retain or store it again. Retrying the release can finish a failed deletion.

Expense can release retained documents after a confirmed submission failure. If the commit outcome is uncertain, check whether the submission exists before releasing. An interruption can leave behind a pending upload, an uploaded file without a reference, or a reference for a submission that never committed.

## Future expiry

File should sweep abandoned pending uploads and completed uploads that remain unretained after a retention window. Expiry and retain must be mutually exclusive for a given file. For Expense v1, unretained files can linger until a sweeper exists.

## Tenant placement

Start with a shared database and explicit organization scope. [Expense's organization-bound store](../src/expense/store.rs) is the API precedent. Tenant placement and moves are future work. When needed, use Expense to test a move between databases, then use File to test moving both events and objects while preserving file identities and references. At cutover the feed can require clients to discard cached server events and reload. Any unsent local writes should survive the reset.
