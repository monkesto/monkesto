-- Organization history is intentionally reset for the membership ownership model.
TRUNCATE organization.organizations,
    organization.organization_members,
    organization.pending_direct_id_organization_invitations,
    organization.pending_direct_email_organization_invitations;

-- These tables are created on first service startup and may not exist yet.
DO $$
BEGIN
    IF to_regclass('organization.event') IS NOT NULL THEN
        TRUNCATE organization.event;
    END IF;
    IF to_regclass('organization.snapshot') IS NOT NULL THEN
        TRUNCATE organization.snapshot;
    END IF;
    IF to_regclass('organization.event_listener') IS NOT NULL THEN
        DELETE FROM organization.event_listener;
    END IF;
END $$;

ALTER TABLE organization.organizations DROP COLUMN owner;
ALTER TABLE organization.organization_members
    ADD COLUMN role TEXT NOT NULL CHECK (role IN ('member', 'owner'));
