import { createRoot } from "@remix-run/component";
import { JournalApp } from "./app";
import { OrganizationPicker } from "./picker";
const route = /^\/journal-next\/([^/]+)\/(journal|account|activity|fund|transaction)\/$/.exec(location.pathname);
const container = document.getElementById("journal");
if (route && container) createRoot(container).render(<JournalApp organizationId={decodeURIComponent(route[1])} initialSection={route[2] as "journal" | "account" | "activity" | "fund" | "transaction"} />);

else if (container && location.pathname === "/journal-next/") createRoot(container).render(<OrganizationPicker />);
