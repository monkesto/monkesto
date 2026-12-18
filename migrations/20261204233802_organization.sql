CREATE SCHEMA IF NOT EXISTS organization;

CREATE TABLE organization.organizations (
    organization_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL
);

CREATE TABLE organization.pending_direct_id_organization_invitations (
    organization_id TEXT,
    invite_id TEXT,
    invitee_id TEXT NOT NULL,
    PRIMARY KEY (organization_id, invite_id)
);

CREATE INDEX direct_id_org_invites ON organization.pending_direct_id_organization_invitations(invitee_id);

CREATE TABLE organization.pending_direct_email_organization_invitations (
    organization_id TEXT,
    invite_id TEXT,
    invitee_email TEXT NOT NULL,
    PRIMARY KEY (organization_id, invite_id)
);

CREATE INDEX direct_id_email_invites ON organization.pending_direct_email_organization_invitations(invitee_email);

CREATE TABLE organization.organization_members (
    organization_id TEXT NOT NULL,
    member_id TEXT NOT NULL,
    PRIMARY KEY (organization_id, member_id)
);