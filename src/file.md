# File design

File is a shared service for storing immutable files, opening them, and tracking which records need them. Expense is the first caller. Journal already has [S3-compatible and local storage](journal/file/mod.rs) and uses [direct uploads](journal/file/upload.js), including for Jewel database imports.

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

Implement `store_file`, `open_file`, and `release_file` for Expense. The browser sends one native multipart form POST to Expense. Expense validates the request and stores the files near the end of the POST, then records `Submitted` with their IDs. Expense can preserve an optional display filename on the submission. `open_file` returns the verified media type for serving the content.

For each document, Expense supplies a `FileId` it can reuse on retry. File writes the object with an atomic create-only operation. If the bytes are already present, File checks them against the retry before completing the upload. A retry with different bytes conflicts. File appends `Uploaded` and the initial `Retained` together. Expense releases references after a confirmed submission failure. If the commit outcome is uncertain, check whether the submission exists before releasing. An interruption can still leave an unused reference.

Journal's direct-to-storage transfer and a separate retain operation for sharing can use the same file lifecycle when needed.

## Tenant placement

Start with a shared database and explicit organization scope. [Expense's organization-bound store](expense/store.rs) is the API precedent. Tenant placement and moves are future work. When needed, use Expense to test a move between databases, then use File to test moving both events and objects while preserving file identities and references. At cutover the feed can require clients to discard cached server events and reload. Any unsent local writes should survive the reset.
