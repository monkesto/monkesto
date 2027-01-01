import type { Handle, RemixNode } from "@remix-run/component";

type Props = { organizationId: string; organizationName?: string; section: "journals"; children: RemixNode };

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
    <nav aria-label="Organization sections" className="flex gap-4 border-b border-gray-200 dark:border-gray-700">
      <a href={`/journal-next/${encodeURIComponent(props.organizationId)}/journal/`} aria-current={props.section === "journals" ? "page" : undefined} className="border-b-2 border-indigo-600 px-1 pb-3 font-medium text-indigo-600 dark:text-indigo-400">Journals</a>
    </nav>
    <main className="max-w-2xl space-y-6">{props.children}</main>
  </div>;
  };
}
