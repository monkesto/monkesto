# Official site:

You can connect to [monkesto.com] to try out the latest version.
It is updated with every commit to the main branch. Any user/journal data may be reset at any commit.

[monkesto.com]: https://monkesto.com

## Design notes

- [Expense discovery](design_docs/expense.md)
- [File design](design_docs/file.md)

# Or build from source:

## Clone the repo:

```
git clone https://github.com/monkesto/monkesto.git
cd monkesto
```

## install build dependencies:

### Node.js

Building the Expense view requires Node.js 26 LTS with npm and `protoc` (the Protocol Buffers compiler) on your PATH.

### tailwind css
Arch
```bash
yay -S tailwindcss-bin
```

MacOS/other linux distros
```bash
brew install tailwindcss
```

other cargo dependencies

```
cargo install cargo-watch
cargo install cargo-make
cargo install sqlx-cli
```

`mdbtools` and `sqlite3` are required for importing Jewel databases

---

### linker

Monkesto uses the [mold](https://github.com/rui314/mold) linker on linux. It must be installed and in your $PATH for the
build to succeed.

---

## Configure the environment:

### postgres
Monkesto requires PostgreSQL at runtime. The checked-in SQLx cache supports builds without a database connection. To refresh the cache, start the server once against a development database to initialize the real application schemas.

```dotenv
DATABASE_URL=postgres://monkesto:monkesto@localhost:5432/monkesto
```

---

### base url
Webauthn requires the base url of the deployed site. This is defined with the `RAILWAY_PULBIC_DOMAIN` environment arg. 

If it is not present, `localhost:3000` will be assumed. 

If the base url is incorrect, passkey creation and login will not work.

---

### email
Monkesto uses [Resend](https://resend.com/) for email verification and sending authentication codes.

- `RESEND_EMAIL` is the address to send the email from ('Monkesto <noreply@monkesto.com>', for example).
- `RESEND_API_KEY` is the api key used to send said emails.

If either of these values are missing or invalid, the application will panic at startup. 

To explicitly opt out of emailing authentication codes:
- `RESEND_EMAIL=LOG` to log verification codes at the `INFO` level
- `RESEND_EMAIL=NONE` to skip verification entirely

`RESEND_API_KEY` can be omitted when using `NONE` or `LOG`

---

### object storage
Monkesto uses the S3 api to store uploaded files such as images. 
The following variables are needed from an S3-compatible service:

- `AWS_DEFAULT_REGION`
- `AWS_ENDPOINT_URL`
- `AWS_S3_BUCKET_NAME`
- `AWS_ACCESS_KEY_ID`
- `AWS_SECRET_ACCESS_KEY`

If any of these variables are missing, the application will panic at startup.

Setting `AWS_DEFAULT_LOCATION` to `'localstore'` will allow the application to use the local file system for object storage.
The local store may not be secure and should only be used in dev environments.

---

### dev logins
Set `DEV_LOGINS=true` to enable dev logins.

---

### admins

Any user can be set as an admin by placing their email in a comma-separated list in the `ADMINS` environment variable.
For example:
`ADMINS=admin1@example.com,admin2@example.com`

## Start the server:

```
cargo make
```

`cargo make` sets `DEFAULT_ENV_FILE=.env.development`,
so the server uses the contents of `.env.development`
as non-secret default settings that are suitable for local development.
The `.env` file is not checked in, so any secret settings should be set there.
Both files can be overridden with environment variables.

For a direct run, use `DEFAULT_ENV_FILE=.env.development cargo run`.
With `DEFAULT_ENV_FILE` unset,
the server reads its configuration from the process environment.

## Journal projection SQL

The server uses PostgreSQL 14 or later to install the SQL in `src/journal/projection/sql/` after applying schema migrations and before starting projection workers. Edit `apply_journal_projection_batch.sql` for a new event handler, rebuild the server, and restart it to install the definition. Use migrations for schema changes and data backfills.

This refactor changes the projection migration checksum. Recreate a disposable database that already ran the earlier version of `20261120000000_journal_projection_batches.sql` before starting the server. For future function updates, restart all instances on the new build before writers emit new event types. Each startup installs the definitions bundled in that build.

For a new development database, start the server once with `SQLX_OFFLINE=true` before refreshing the SQLx cache. This initializes the schemas and installs the projection functions used by checked queries. Then point `DATABASE_URL` at that same database and run:

```sh
cargo sqlx prepare -- --tests
```

The queries name their application schemas directly. The standard PostgreSQL search path works for preparation.

The Disintegrate stores mark `event_store_current_epoch()` as `STABLE` after
initialization so a stream's checkpoint and event rows share one PostgreSQL
statement snapshot. This prevents concurrent commits from being skipped during
replay. The PostgreSQL regression test can be run with a development
`DATABASE_URL` using `cargo test event_store::tests -- --ignored` (it creates a
disposable test database).

## pre-commit hooks
`scripts/pre-commit.sh` contains several important steps that correspond with the github CI:

- `cargo fmt` will ensure that the code is properly formatted
- `cargo sqlx prepare -- --tests && git add .sqlx` ensures that the sqlx query cache is up to date
- `cargo clippy -- -D warnings` ensures that there are no compiler errors or warnings

### installation
You can set these commands to be run automatically before each commit by running `sh scripts/install-hooks.sh` on a unix-based OS. 

### Organization management

Open `/organization/` for the Remix component app, served by the Rust server.
`npm run build` builds Expense and Organizations; `cargo make dev` builds both
before starting the development watchers. Global admins configured in `ADMINS`
can create an organization and invite its initial admin. Global and organization admins can
invite members or admins and revoke pending invitations. Invitees can accept from
the app or the signed email link.

`GET /organization/session` returns the signed-in user's capabilities and an
opaque access revision. Pass that revision as `access` to
`GET /organization/events`. Domain messages use public Protobuf JSON payloads
and original organization event IDs as SSE cursors. The server applies current
permissions to both replay and live delivery. A changed revision sends `reset`
and closes the stream; clients must discard local state and reconnect from zero
with a fresh session revision. A resumed cursor without an access revision also
resets. No organization state or cursor is persisted by this app across reloads.

Both organization and Expense feeds recheck the persisted session before delivering
messages and once per second while idle. Logout, expiry, or replacement of that
session sends `session-ended` and closes the connection. Clients clear their data
and show sign-in without reconnecting. Other login sessions are unaffected.

The Expense picker at `/expense/` replays its organization list from
`/expense/organizations/events` on each connection.
Share `/expense/{organization_id}/` for check requests. Signed-in users can
submit without organization membership. The form posts one expense with
optional PDF, JPEG, or PNG receipts in a single multipart request. The File
service limits each receipt to 10 MiB and the request is limited to 50 MiB.
Expense records `ExpenseSubmitted` after storing the receipts. My Requests
replays a single organization- and requester-filtered event stream at
`/expense/{organization_id}/events`. Requesters can withdraw a pending expense
from My Requests. The list retains the request and shows it as Withdrawn.

Organization admins can open `/expense/{organization_id}/department/` to
list and add departments. A POST to that URL appends `DepartmentCreated`
with the department ID and name. Names must be nonblank and may repeat.

The department page reads `/expense/{organization_id}/department/events`
with no query parameters. Each connection replays department events for the
selected organization. The feed checks current admin access before each batch
and closes when access is lost.
Organization admins can assign current members as department approvers and
remove assignments. Membership changes do not remove assignments. The
department page shows when an assigned approver is no longer a member.

Current members with active department approver assignments can open
`/expense/{organization_id}/review/` to review requests and open receipts for
their assigned departments. They can approve a pending request or reject it
with a reason. Eligible submitters automatically approve their own requests
as part of submission. Members with treasury access use the same queue to see all
organization requests and mark checks written. An admin who can also approve
the request can mark a pending request's check written in one step. Department
approvers can revoke an approval before fulfillment. Admins with treasury access can undo a
check-written confirmation to return the expense to Approved. From Departments,
admins can grant treasury access to current members, including themselves, to view organization requests,
open receipts, and mark checks written.

New pending expenses and revoked approvals queue a review email for current
department approvers with a link to the Expense queue. Requesters receive a link
to My Requests when an expense is approved, rejected with a reason, or marked
check written. A combined approval and check-written action queues delivery of
the check-written message only. The worker skips superseded notifications and
retries failed deliveries independently of the expense command.
`RESEND_EMAIL=LOG` logs expense emails locally.

Global admin status alone does not grant access.

Run `npm run test:expense` for the Expense discovery reducer tests.

### Journal frontend preview

Open `/journal-next/` to choose an organization with Journal read access.
Its `/journal-next/organizations/events` feed replays authorized organization
history and resets when membership changes. The picker never grants access;
organization pages and actions check permissions independently.

Open `/journal-next/{organization_id}/journal/` to list and create journals.
The existing `/journal/` routes remain available. Organization members and admins
can read and create journals; global admin status alone grants no access.

`npm run build:journal` builds the preview bundle. Its SSE feed at
`/journal-next/{organization_id}/events` replays journal and account creation, rename, and
deletion events from zero on each connection, then sends `replayed`. A membership
revision change sends `reset`; lost access sends `access-ended`. The shared
session guard sends `session-ended` on logout or expiry. The client clears its
state on each of these controls and reconnects only for `reset` or network loss.
No journal state or event cursor is persisted in the browser.

Run `node --test scripts/journal-state.test.mjs` for the journal reducer tests.

Accounts are managed at `/journal-next/{organization_id}/account/` with a name
and Asset or Liability type. The Journal frontend owns one organization feed
and retains it when switching between Journals and Accounts, including browser
back/forward navigation. The organization-management app is unchanged.

Activities are managed at `/journal-next/{organization_id}/activity/` with a name
and Income or Expense kind. `ActivityCreated` shares the organization feed with
journal and account events. Balances and activity editing are outside this view.

Funds are managed at `/journal-next/{organization_id}/fund/` with a required
name. `FundCreated` joins the same organization feed; fund balances and editing
are outside this view.

### Transaction entry journals (breaking change)

Transactions are organization-scoped. Every transaction entry requires its own
journal; creation and entry replacement validate each journal independently.
Transaction events no longer carry a transaction-level journal. Deposits,
payments, returns, cancellations, and Jewel imports write the journal on each
entry. Journal transaction lists select the transaction's matching entries.

The migration resets Journal data once: old transaction payloads lack required
entry journals and are intentionally unsupported. It preserves authentication,
organizations, Expense, and shared file-service records, changes transaction
stream keys, and adds per-journal entry and balance projections. Back up the
database and stop old application replicas before deploying. Do not run old
writers or readers alongside this build. Subsequent restarts do not reset data.

Run the PostgreSQL projection regression with a development `DATABASE_URL`:
`cargo test projects_and_replaces_entries_across_journals -- --ignored`.

Manual transactions are listed and created at
`/journal-next/{organization_id}/transaction/`. Each entry chooses its journal
and an account or activity/fund pair. Amounts are positive whole cents; the form
shows totals for each journal and the server validates balancing and references.
The selected date is stored as the event's effective timestamp; its audit
timestamp remains the time of creation. Period is a separately selectable month.
Creation and entry-replacement events replay on the shared organization feed.
Editing transactions is not exposed in this frontend yet.

Run `npm run test:journal` for replay and exact-amount/balance tests.
