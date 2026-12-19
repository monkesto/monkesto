ALTER TABLE organization.organization_members
    DROP CONSTRAINT organization_members_role_check,
    ADD CONSTRAINT organization_members_role_check CHECK (role IN ('member', 'admin', 'pending'));
