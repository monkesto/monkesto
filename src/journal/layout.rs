use crate::authn::layout as app_layout;
use maud::Markup;
use maud::html;

pub fn layout(
    page_title: Option<&str>,
    show_switch_link: bool,
    journal_id: Option<&str>,
    content: Markup,
) -> Markup {
    let journal_path = journal_id.map(|journal_id| format!("/journal/{journal_id}"));
    render(
        page_title,
        journal_path.as_deref(),
        show_switch_link.then_some("/organization/"),
        content,
    )
}

pub fn organization_layout(
    page_title: Option<&str>,
    org_id: Option<crate::organization::OrganizationId>,
    journal_id: Option<crate::journal::JournalId>,
    content: Markup,
) -> Markup {
    let org_path = org_id.map(|org_id| format!("/journal/{org_id}"));
    let journal_path = org_path
        .as_ref()
        .zip(journal_id)
        .map(|(path, journal_id)| format!("{path}/{journal_id}"));
    let switch_path = if journal_id.is_some() {
        org_path.as_deref()
    } else {
        None
    };
    render(page_title, journal_path.as_deref(), switch_path, content)
}

fn render(
    page_title: Option<&str>,
    journal_path: Option<&str>,
    switch_path: Option<&str>,
    content: Markup,
) -> Markup {
    let nav_title = match (page_title, journal_path, switch_path) {
        (Some(title), journal_path, switch_path) => Some(html! {
            div class="flex flex-col items-end justify-center" {
                @if let Some(path) = journal_path {
                    a
                        href=(path)
                        class="text-sm font-medium text-gray-700 dark:text-gray-300 hover:text-gray-900 dark:hover:text-white" {
                        (title)
                    }
                } @else {
                    span class="text-sm font-medium text-gray-700 dark:text-gray-300" {
                        (title)
                    }
                }
                @if let Some(path) = switch_path {
                    a
                        href=(path)
                        class="text-xs text-gray-500 hover:text-gray-700 dark:text-gray-400 dark:hover:text-gray-200" {
                        "Switch"
                    }
                }
            }
        }),
        _ => None,
    };

    app_layout(nav_title, content)
}
