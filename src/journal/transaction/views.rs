use crate::authn::get_user;
use crate::authority::{Actor, Authority};
use crate::dollars::Dollars;
use crate::journal::error::JournalError;
use crate::journal::transaction::entry::{EntryKind, EntrySide, TransactionEntry};
use crate::journal::ui::{self, ListQuery};
use crate::journal::{JournalId, layout};
use crate::organization::OrganizationId;
use crate::{BackendType, StateType};
use axum::extract::{Path, Query, State};
use axum_login::AuthSession;
use maud::{Markup, html};
use std::collections::HashMap;
use std::str::FromStr;

struct PostingRow<'a> {
    name: &'a str,
    fund: Option<&'a str>,
    debit: Option<i128>,
    credit: Option<i128>,
}

fn group_postings<'a>(
    postings: impl Iterator<Item = (EntryKind, &'a str, Option<&'a str>, EntrySide, u64)>,
) -> Vec<PostingRow<'a>> {
    let mut rows = Vec::new();
    let mut positions = HashMap::new();
    for (kind, name, fund, side, amount) in postings {
        let position = *positions.entry(kind).or_insert_with(|| {
            let position = rows.len();
            rows.push(PostingRow {
                name,
                fund,
                debit: None,
                credit: None,
            });
            position
        });
        let row = &mut rows[position];
        let total = match side {
            EntrySide::Debit => &mut row.debit,
            EntrySide::Credit => &mut row.credit,
        };
        *total.get_or_insert(0) += i128::from(amount);
    }
    rows
}

pub async fn transaction_list_page(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path((org_id, journal_id)): Path<(String, String)>,
    Query(query): Query<ListQuery>,
) -> Result<Markup, JournalError> {
    let user = get_user(session)?;
    let authority = Authority::Direct(Actor::User(user.id));
    let org_id = OrganizationId::from_str(&org_id)?;
    let journal_id = JournalId::from_str(&journal_id)?;
    let mut transactions = state
        .journal_service
        .list_journal_transactions(org_id, journal_id, authority)
        .await?;
    let accounts: HashMap<_, _> = state
        .journal_service
        .list_accounts(org_id, authority)
        .await?
        .into_iter()
        .map(|(item, _, _)| (item.account_id, item.name.to_string()))
        .collect();
    let activities: HashMap<_, _> = state
        .journal_service
        .list_activities(org_id, authority)
        .await?
        .into_iter()
        .map(|(item, _, _)| (item.activity_id, item.name.to_string()))
        .collect();
    let funds: HashMap<_, _> = state
        .journal_service
        .list_funds(org_id, authority)
        .await?
        .into_iter()
        .map(|(item, _, _)| (item.fund_id, item.name.to_string()))
        .collect();
    let (journal, _, _) = state
        .journal_service
        .get_journal(org_id, journal_id, authority)
        .await?;
    let path = format!("/journal/{org_id}/{journal_id}/transaction");
    let posting = |entry: &TransactionEntry| {
        let (name, fund) = match entry.entry_kind {
            EntryKind::Account { account_id } => (
                accounts
                    .get(&account_id)
                    .map_or("Unknown account", String::as_str),
                None,
            ),
            EntryKind::Activity {
                activity_id,
                fund_id,
            } => (
                activities
                    .get(&activity_id)
                    .map_or("Unknown activity", String::as_str),
                Some(funds.get(&fund_id).map_or("Unknown fund", String::as_str)),
            ),
        };
        (entry.entry_kind, name, fund, entry.entry_side, entry.amount)
    };
    let all = transactions.len();
    let needle = query.q.trim().to_lowercase();
    transactions.retain(|(transaction, _, date)| {
        needle.is_empty()
            || transaction
                .transaction_id
                .to_string()
                .to_lowercase()
                .contains(&needle)
            || date.format("%Y-%m-%d").to_string().contains(&needle)
            || transaction
                .memo
                .as_ref()
                .is_some_and(|memo| memo.as_ref().to_lowercase().contains(&needle))
            || transaction
                .entries
                .iter()
                .map(posting)
                .any(|(_, name, fund, _, _)| {
                    name.to_lowercase().contains(&needle)
                        || fund.is_some_and(|fund| fund.to_lowercase().contains(&needle))
                })
    });
    ui::sort_history(&mut transactions, &query, |transaction| {
        transaction.transaction_id.to_string()
    });
    let total = transactions.len();
    let page = &transactions[query.range(total)];
    let authors = ui::authors(&state, page.iter().map(|(_, authority, _)| *authority)).await?;
    let content = html! {
        div class="mx-auto flex w-full max-w-6xl flex-col gap-6" {
            (ui::header(org_id, Some(journal_id), "transaction", "Transactions", "Review account movements and fund activity. Expand a transaction to see its debits and credits.", None))
            (ui::controls(&path, &query, false, "Memo, account, activity, fund, or YYYY-MM-DD…"))
            div id="list-results" data-list-results role="region" aria-label="Search results" tabindex="-1" class="flex flex-col gap-6" {
                (ui::pagination(&path, &query, total, all, false))
                @if transactions.is_empty() {
                    div class=(ui::PANEL) { (ui::empty(!needle.is_empty(), "No transactions yet", "Transactions will appear here when they are recorded.", &path)) }
                }
                div class="space-y-3" {
                    @for (transaction, authority, timestamp) in page {
                        @let rows = group_postings(transaction.entries.iter().map(posting));
                        @let debits: i128 = rows.iter().filter_map(|row| row.debit).sum();
                        @let credits: i128 = rows.iter().filter_map(|row| row.credit).sum();
                        details class="group overflow-hidden rounded-xl border border-gray-200 bg-white shadow-xs open:border-indigo-300 dark:border-gray-700 dark:bg-gray-800 dark:open:border-indigo-600" {
                            summary class="flex cursor-pointer list-none flex-wrap items-center gap-4 p-4 select-none hover:bg-gray-50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-indigo-500 sm:p-5 dark:hover:bg-gray-700/40 [&::-webkit-details-marker]:hidden" {
                                span aria-hidden="true" class="text-gray-400 transition-transform group-open:rotate-90" { "▸" }
                                div class="min-w-0 grow basis-48" {
                                    h2 class="break-words text-base font-semibold text-gray-900 dark:text-white" {
                                        (transaction.memo.as_ref().map(|memo| memo.as_ref()).filter(|memo| !memo.trim().is_empty()).unwrap_or("Transaction"))
                                    }
                                    p class="mt-1 text-sm text-gray-500 dark:text-gray-400" { (ui::date(*timestamp)) " · " (rows.len()) " entries" }
                                }
                                div class="ml-auto text-right" {
                                    p class="text-lg font-semibold tabular-nums text-gray-900 dark:text-white" { (Dollars(debits)) }
                                    p class="mt-1 text-xs text-gray-500 dark:text-gray-400" { "Total debits" }
                                }
                                span class="sr-only" { "Expand transaction details" }
                            }
                            div class="border-t border-gray-100 dark:border-gray-700" {
                                div class="overflow-x-auto" {
                                    table class="w-full" {
                                        caption class="sr-only" { "Transaction entries" }
                                        thead class="bg-gray-50 dark:bg-gray-900/40" {
                                            tr {
                                                th scope="col" class=(ui::TH) { "Account / activity" }
                                                th scope="col" class="px-4 py-3 text-right text-xs font-semibold uppercase tracking-wide text-gray-500 dark:text-gray-400" { "Debit" }
                                                th scope="col" class="px-4 py-3 text-right text-xs font-semibold uppercase tracking-wide text-gray-500 dark:text-gray-400" { "Credit" }
                                            }
                                        }
                                        tbody class="divide-y divide-gray-100 dark:divide-gray-700" {
                                            @for row in rows {
                                                tr {
                                                    th scope="row" class="min-w-48 px-4 py-3 text-left text-sm font-medium text-gray-900 dark:text-white" {
                                                        (row.name)
                                                        @if let Some(fund) = row.fund {
                                                            span class="mt-1 block text-xs font-normal text-gray-500 dark:text-gray-400" { (fund) }
                                                        }
                                                    }
                                                    td class="whitespace-nowrap px-4 py-3 text-right text-sm tabular-nums text-gray-900 dark:text-gray-100" {
                                                        @if let Some(amount) = row.debit { (Dollars(amount)) } @else { span class="text-gray-400" { "—" } }
                                                    }
                                                    td class="whitespace-nowrap px-4 py-3 text-right text-sm tabular-nums text-gray-900 dark:text-gray-100" {
                                                        @if let Some(amount) = row.credit { (Dollars(amount)) } @else { span class="text-gray-400" { "—" } }
                                                    }
                                                }
                                            }
                                        }
                                        tfoot class="border-t border-gray-200 bg-gray-50 text-sm font-semibold text-gray-900 dark:border-gray-700 dark:bg-gray-900/40 dark:text-white" {
                                            tr {
                                                th scope="row" class="px-4 py-3 text-left" { "Totals" }
                                                td class="whitespace-nowrap px-4 py-3 text-right tabular-nums" { (Dollars(debits)) }
                                                td class="whitespace-nowrap px-4 py-3 text-right tabular-nums" { (Dollars(credits)) }
                                            }
                                        }
                                    }
                                }
                                footer class="flex flex-wrap justify-between gap-2 border-t border-gray-100 px-4 py-3 text-xs text-gray-500 dark:border-gray-700 dark:text-gray-400" {
                                    p { "Recorded by " (ui::author(*authority, &authors)) }
                                    p class="break-all font-mono" { "ID: " (transaction.transaction_id) }
                                }
                            }
                        }
                    }
                }
                @if total > 50 { (ui::pagination(&path, &query, total, all, false)) }
            }
        }
    };
    Ok(layout::organization_layout(
        Some(journal.name.as_ref()),
        Some(org_id),
        Some(journal_id),
        content,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::activity::ActivityId;
    use crate::journal::fund::FundId;

    #[test]
    fn groups_activity_postings_within_the_same_fund() {
        let activity_id = ActivityId::new();
        let outreach = EntryKind::Activity {
            activity_id,
            fund_id: FundId::new(),
        };
        let general = EntryKind::Activity {
            activity_id,
            fund_id: FundId::new(),
        };
        let rows = group_postings(
            [
                (
                    outreach,
                    "Donation",
                    Some("Outreach"),
                    EntrySide::Credit,
                    75,
                ),
                (
                    outreach,
                    "Donation",
                    Some("Outreach"),
                    EntrySide::Credit,
                    25,
                ),
                (outreach, "Donation", Some("Outreach"), EntrySide::Debit, 10),
                (general, "Donation", Some("General"), EntrySide::Credit, 30),
            ]
            .into_iter(),
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].fund, Some("Outreach"));
        assert_eq!((rows[0].debit, rows[0].credit), (Some(10), Some(100)));
        assert_eq!(rows[1].fund, Some("General"));
        assert_eq!((rows[1].debit, rows[1].credit), (None, Some(30)));
    }
}
