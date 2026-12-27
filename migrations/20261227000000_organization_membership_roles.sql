ALTER TABLE organization.organization_members
    ADD COLUMN roles TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    ADD CONSTRAINT organization_members_roles_check
        CHECK (roles <@ ARRAY['member', 'admin']::TEXT[]);

UPDATE organization.organization_members
SET roles = ARRAY[role]
WHERE role IN ('member', 'admin');

-- Keep the previous projection writer working during the deployment handoff.
ALTER TABLE organization.organization_members ALTER COLUMN role DROP NOT NULL;

CREATE FUNCTION organization.copy_legacy_membership_role()
RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.role IS NOT NULL THEN
        NEW.roles := CASE WHEN NEW.role = 'pending' THEN ARRAY[]::TEXT[]
                          ELSE ARRAY[NEW.role] END;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER copy_legacy_membership_role
BEFORE INSERT OR UPDATE OF role ON organization.organization_members
FOR EACH ROW EXECUTE FUNCTION organization.copy_legacy_membership_role();
