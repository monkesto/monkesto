import { createRoot } from "@remix-run/component";
import { OrganizationsPage } from "./page";
const container = document.getElementById("organizations");
if (container) createRoot(container).render(<OrganizationsPage />);
