-- Existing organization data is disposable while the model is under development.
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

ALTER TABLE organization.organization_members
    DROP CONSTRAINT organization_members_role_check;
ALTER TABLE organization.organization_members
    ADD CONSTRAINT organization_members_role_check CHECK (role IN ('member', 'admin'));
