use crate::BackendType;
use crate::StateType;
use crate::authn::get_user;
use crate::authority::{Actor, Authority};
use crate::journal::JournalId;
use crate::journal::error::JournalError;
use crate::journal::layout::organization_layout;
use crate::organization::OrganizationId;
use axum::extract::Path;
use axum::extract::State;
use axum_login::AuthSession;
use maud::Markup;
use maud::html;

pub async fn journal_list(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path(org_id): Path<String>,
) -> Result<Markup, JournalError> {
    let user = get_user(session)?;
    let org_id = org_id.parse::<OrganizationId>()?;

    let authority = Authority::Direct(Actor::User(user.id));
    let journals = state
        .journal_service
        .list_accessible_journals(org_id, authority)
        .await?;

    let content = html! {
        div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-4" {
                    @for (journal, journal_creator, journal_creation_timestamp) in journals {
                        a
                        href=(format!("/journal/{org_id}/{}", journal.journal_id))
                        class="self-start p-4 bg-white dark:bg-gray-800 border border-gray-200 dark:border-gray-700 rounded-xl hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors" {
                            h3 class="text-lg font-semibold text-gray-900 dark:text-white" {
                                (journal.name)
                            }

                            div class="mt-2 text-sm text-gray-600 dark:text-gray-400" {
                                "Created by "

                                @match journal_creator.actor() {
                                    Actor::System => {"System"},
                                    Actor::Anonymous => {"Anonymous"},
                                    Actor::User(creator_id) => {
                                         @match state.authn_service.fetch_user(creator_id).await {
                                            Ok(user) => (user.email.to_string()),

                                            Err(e) => (format!("failed to fetch creator email: {:?}", e)),
                                        }
                                    }
                                }

                                " on "

                                (journal_creation_timestamp.with_timezone(&chrono_tz::America::Chicago).format("%Y-%m-%d %H:%M:%S %Z"))

                            }
                        }
                    }

            form action=(format!("/journal/{org_id}/createjournal")) method="post" class="self-start rounded-xl transition-colors space-y-4" {
                h3 class="text-lg font-semibold text-gray-900 dark:text-white" {
                    "Create New Journal"
                }

                div {
                    input
                    id="journal_name"
                    type="text"
                    name="journal_name"
                    placeholder="Journal name"
                    required
                    class="block w-full rounded-md bg-white px-3 py-1.5 text-base text-gray-900 outline-1 -outline-offset-1 outline-gray-300 placeholder:text-gray-400 focus:outline-2 focus:-outline-offset-2 focus:outline-indigo-600 sm:text-sm/6 dark:bg-white/5 dark:text-white dark:outline-white/10 dark:placeholder:text-gray-500 dark:focus:outline-indigo-500"
                    ;
                }

                button
                type="submit"
                class="w-full rounded-md bg-indigo-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-600 dark:bg-indigo-500 dark:shadow-none dark:hover:bg-indigo-400 dark:focus-visible:outline-indigo-500"{
                    "Create"
                }
            }
        }
    };

    Ok(organization_layout(
        Some("Journals"),
        Some(org_id),
        None,
        content,
    ))
}

pub async fn journal_detail(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path((org_id, journal_id)): Path<(String, String)>,
) -> Result<Markup, JournalError> {
    let user = get_user(session)?;
    let org_id = org_id.parse::<OrganizationId>()?;
    let journal_id = journal_id.parse::<JournalId>()?;
    let (journal, journal_creator, journal_creation_timestamp) = state
        .journal_service
        .get_journal(org_id, journal_id, Authority::Direct(Actor::User(user.id)))
        .await?;

    let pages = [
        ("Accounts", format!("/journal/{org_id}/account")),
        ("Funds", format!("/journal/{org_id}/fund")),
        ("Activities", format!("/journal/{org_id}/activity")),
        (
            "Transactions",
            format!("/journal/{org_id}/{journal_id}/transaction"),
        ),
        ("Files", format!("/journal/{org_id}/{journal_id}/file")),
        ("Organization members", format!("/organization/{org_id}")),
    ];

    let content = html! {
        div class="flex flex-col gap-6" {
            div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-4" {
                @for (title, path) in pages {
                    a href=(path) class="self-start p-4 bg-white dark:bg-gray-800 border border-gray-200 dark:border-gray-700 rounded-xl hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors" {
                        h3 class="text-lg font-semibold text-gray-900 dark:text-white" { (title) }
                    }
                }
            }
            div class="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg" {
                div class="text-sm text-gray-500 dark:text-gray-400" {
                    "Created by "
                    @match journal_creator.actor() {
                        Actor::System => {"System"},
                        Actor::Anonymous => {"Anonymous"},
                        Actor::User(creator_id) => {
                            @match state.authn_service.fetch_user(creator_id).await {
                                Ok(user) => (user.email.to_string()),
                                Err(e) => (format!("failed to fetch creator email: {:?}", e)),
                            }
                        }
                    }
                    " on "
                    (journal_creation_timestamp.with_timezone(&chrono_tz::America::Chicago).format("%Y-%m-%d %H:%M:%S %Z"))
                }
            }
        }
    };
    Ok(organization_layout(
        Some(journal.name.as_ref()),
        Some(org_id),
        Some(journal_id),
        content,
    ))
}
