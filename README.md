# Official site:

You can connect to [monkesto.com] to try out the latest version.
It is updated with every commit to the main branch. Any user/journal data may be reset at any commit.

[monkesto.com]: https://monkesto.com

## Design notes

- [Expense discovery](src/expense.md)
- [File design](src/file.md)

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
Monkesto requires PostgreSQL at build and runtime. Run db_setup.sql against your database to allow to prepare the schema expected by the sqlx query macros.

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

Start the server once with `SQLX_OFFLINE=true` against a fresh development database before running `cargo sqlx prepare -- --tests`. This installs the projection functions that the checked queries reference.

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

Expense mileage APIs are scoped to `/expense/{organization_id}/mileage` and
`/expense/{organization_id}/events`. Both require a current membership in an
organization that has not been deleted. Members see their own mileage;
organization admins see that organization's mileage. Global-admin status alone
provides no Expense access. The existing page can be opened directly at
`/expense/{organization_id}/`. The picker at `/expense/` lists current memberships
from the Expense-owned `/expense/organizations/events` discovery feed. It uses
organization event IDs, independently of the mileage feed's Expense event IDs.
`/expense/organizations/access` supplies its access revision and selected-organization
eligibility. Discovery never grants global admins access without membership and
never includes invitations or other users' memberships. Switching organizations
closes the mileage view; lost access clears it and returns to the picker.
All organizations currently have Expense enabled. Eligibility is centralized in
Expense for future availability rules; introducing those rules must also include
their durable revision in the access keys to invalidate offline clients.

`GET /expense/{organization_id}/access` supplies the access revision for the
`access` query parameter on the feed. The server checks organization lifecycle and
this user's membership before each batch of up to 64 mileage events, polling once
per second when caught up. Relevant access changes reset and close the stream;
clients clear mileage and fetch a new revision before replaying from zero. Resumed
cursors without a revision also reset. Session logout handling remains enabled.

Run `npm run test:expense` for the Expense discovery reducer tests.
