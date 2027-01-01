import type { OrganizationEvent } from "../../../target/proto/monkesto/organization/organization_pb";

export type Organization = { id: string; name: string; member?: boolean };

/** Replays authorized organization history, retaining names across removal/rejoin. */
export function applyOrganizationEvent(organizations: Map<string, Organization>, event: OrganizationEvent): void {
  switch (event.change.case) {
    case "created": organizations.set(event.organizationId, { id: event.organizationId, name: event.change.value.name }); break;
    case "memberAdded": {
      const org = organizations.get(event.organizationId);
      if (!org) throw new Error("Incomplete organization history");
      org.member = true; break;
    }
    case "memberRemoved": {
      const org = organizations.get(event.organizationId);
      if (org) org.member = false;
      break;
    }
    case "deleted": organizations.delete(event.organizationId); break;
  }
}
