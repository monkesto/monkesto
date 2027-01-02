import { on } from "@remix-run/component";
import type { Handle, RemixNode } from "@remix-run/component";

type Props = { organizationId: string; organizationName?: string; section: "journal" | "account" | "activity" | "fund" | "transaction"; navigate: (section: "journal" | "account" | "activity" | "fund" | "transaction") => void; children: RemixNode };

export function OrganizationLayout(handle: Handle<Props>) {
  return () => {
    const props = handle.props;
    return <div className="mx-auto w-full max-w-5xl space-y-6 px-4 py-6 sm:px-6">
    <header className="flex flex-wrap items-start justify-between gap-4 border-b border-gray-200 pb-5 dark:border-gray-700">
      <div className="min-w-0 space-y-1">
        <a href="/journal-next/" className="text-sm font-medium text-gray-500 dark:text-gray-400">Monkesto Journal</a>
        <p className="break-words text-xl font-semibold">{props.organizationName ?? "Organization"}</p>
      </div>
      <a href="/journal-next/" className="text-sm font-medium text-indigo-600 underline dark:text-indigo-400">Switch organization</a>
    </header>
    <nav aria-label="Organization sections" className="flex flex-wrap gap-4 border-b border-gray-200 dark:border-gray-700">
      {([['journal', 'Journals'], ['account', 'Accounts'], ['activity', 'Activities'], ['fund', 'Funds'], ['transaction', 'Transactions']] as const).map(([section, label]) => <a key={section} href={`/journal-next/${encodeURIComponent(props.organizationId)}/${section}/`} aria-current={props.section === section ? "page" : undefined} mix={on<HTMLAnchorElement, "click">("click", event => {
        if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault(); props.navigate(section);
      })} className={`border-b-2 px-1 pb-3 font-medium ${props.section === section ? "border-indigo-600 text-indigo-600 dark:text-indigo-400" : "border-transparent text-gray-600 dark:text-gray-400"}`}>{label}</a>)}
    </nav>
    <main className="max-w-2xl space-y-6">{props.children}</main>
  </div>;
  };
}
