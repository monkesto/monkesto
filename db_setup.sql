-- sqlx expects all tables to be in the public schema
-- these tables are stubs: they will be re-created in
-- their respective schemas through migrations or upon
-- application startup

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    webauthn_uuid UUID NOT NULL
);

CREATE TABLE IF NOT EXISTS passkeys (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    passkey TEXT NOT NULL,
    credential_id BYTEA NOT NULL
);

CREATE TABLE IF NOT EXISTS verification_codes (
    email TEXT NOT NULL,
    code int4 NOT NULL,
    timestamp TIMESTAMP NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS authz_role (
id TEXT PRIMARY KEY,
name BYTEA NOT NULL,
latest_event_id BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS authz_role_actor (
role_id TEXT NOT NULL,
actor BYTEA NOT NULL,
PRIMARY KEY (role_id, actor)
);


CREATE TABLE IF NOT EXISTS organizations (
    organization_id TEXT NOT NULL,
    name TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_direct_id_organization_invitations (
    organization_id TEXT NOT NULL,
    invite_id TEXT NOT NULL,
    invitee_id TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_direct_email_organization_invitations (
    organization_id TEXT NOT NULL,
    invite_id TEXT NOT NULL,
    invitee_email TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS organization_members (
    organization_id TEXT NOT NULL,
    member_id TEXT NOT NULL,
    roles TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[]
);