use crate::AppState;
use crate::authn::UserId;
use crate::authn::user::{DEV_USERS, UserError};
use crate::authority::{Actor, Authority};
use crate::email::Email;
use crate::journal::JournalId;
use crate::journal::account::{AccountId, AccountType};
use crate::journal::error::{JournalError, JournalResult};
use crate::journal::transaction::entry::{EntryKind, EntrySide, TransactionEntries};
use crate::journal::transaction::memo::Memo;
use crate::journal::transaction::{FinancialPeriod, TransactionEntry, TransactionId};
use crate::name::Name;
use crate::organization::{
    InviteId, MembershipRole, MembershipRoles, OrganizationError, OrganizationId,
};
use crate::time::{IncrementalTimeProvider, TimeProvider};
use std::collections::HashMap;
use std::str::FromStr;

pub(crate) async fn seed_dev_data(state: &AppState) -> JournalResult<()> {
    let time_provider = IncrementalTimeProvider::new();

    let mut latest_user_event = 0;

    for (email, (user_id, webauthn_uuid)) in DEV_USERS.clone() {
        match state
            .authn_service
            .create_user(
                user_id,
                email.clone(),
                webauthn_uuid,
                Authority::Direct(Actor::System),
                time_provider.get_time(),
            )
            .await
        {
            Ok(ev_id) => latest_user_event = ev_id,

            // the user was already seeded
            Err(UserError::IdCollision(_)) => {}

            Err(e) => return Err(e)?,
        }
    }

    state.authn_service.wait_for(latest_user_event).await;

    let pacioli_id = UserId::from_str("zk8m3p5q7r2n4v6x")?;
    let wedgwood_id = UserId::from_str("yj7l2o4p6q8s0u1w")?;

    let pacioli_authority = Authority::Direct(Actor::User(pacioli_id));

    let maple_ridge_academy_id = JournalId::from_str("ab1cd2ef3g")?;
    let smith_and_sons_id = JournalId::from_str("hi4jk5lm6n")?;
    let green_valley_id = JournalId::from_str("op7qr8st9u")?;

    let assets_id = AccountId::from_str("ac1assets0")?;
    let revenue_id = AccountId::from_str("ac4revenue")?;
    let expenses_id = AccountId::from_str("ac5expense")?;

    let mut latest_journal_events = HashMap::new();

    let org_id = OrganizationId::from_str("testorg123")?;
    let pacioli_invite = InviteId::from_str("pacioliinv")?;

    let organizations = &state.organization_service;
    match organizations
        .create_organization(
            org_id,
            pacioli_invite,
            Email::try_new("pacioli@monkesto.com")?,
            Name::try_new("dev organization".to_string())?,
            // pacioli may not be an admin
            Authority::Direct(Actor::System),
            time_provider.get_time(),
            &state.hmac_key,
        )
        .await
    {
        Ok(event_id) => organizations.wait_for(event_id).await,
        Err(OrganizationError::OrganizationIdConflict(_)) => {}
        Err(e) => return Err(e.into()),
    }

    if organizations
        .membership(org_id, pacioli_id)
        .await?
        .is_none()
    {
        organizations
            .accept_invite(org_id, pacioli_invite, pacioli_id, time_provider.get_time())
            .await?;
    }

    if organizations
        .membership(org_id, wedgwood_id)
        .await?
        .is_none()
    {
        let wedgwood_invite = InviteId::from_str("wedginvite")?;
        match organizations
            .invite_user(
                &state.hmac_key,
                org_id,
                wedgwood_invite,
                Email::try_new("wedgwood@monkesto.com")?,
                MembershipRoles::from([MembershipRole::Member]),
                pacioli_authority,
                time_provider.get_time(),
            )
            .await
        {
            Ok(_) | Err(OrganizationError::InviteIdConflict(_)) => {}
            Err(e) => return Err(e.into()),
        }
        organizations
            .accept_invite(
                org_id,
                wedgwood_invite,
                wedgwood_id,
                time_provider.get_time(),
            )
            .await?;
    }

    let journals = [
        (
            maple_ridge_academy_id,
            Name::try_new("Maple Ridge Academy".to_string())?,
        ),
        (
            smith_and_sons_id,
            Name::try_new("Smith & Sons Bakery".to_string())?,
        ),
        (
            green_valley_id,
            Name::try_new("Green Valley Farm Co.".to_string())?,
        ),
    ];

    for (id, name) in journals {
        match state
            .journal_service
            .create_journal(
                org_id,
                id,
                pacioli_id,
                name,
                pacioli_authority,
                time_provider.get_time(),
            )
            .await
        {
            Ok(ev_id) => {
                latest_journal_events.insert(id, ev_id);
            }
            // journal already exists, ignore
            Err(JournalError::IdCollision(_)) => {}
            Err(e) => return Err(e),
        }
    }

    let accounts = [
        (
            assets_id,
            Name::try_new("Assets".to_string())?,
            AccountType::Asset,
        ),
        (
            AccountId::from_str("ac2liabili")?,
            Name::try_new("Liabilities".to_string())?,
            AccountType::Liability,
        ),
        (
            AccountId::from_str("ac3equity0")?,
            Name::try_new("Equity".to_string())?,
            AccountType::Asset,
        ),
        (
            revenue_id,
            Name::try_new("Revenue".to_string())?,
            AccountType::Asset,
        ),
        (
            expenses_id,
            Name::try_new("Expenses".to_string())?,
            AccountType::Liability,
        ),
    ];

    for (id, name, account_type) in accounts {
        match state
            .journal_service
            .create_account(
                org_id,
                id,
                name,
                account_type,
                pacioli_authority,
                time_provider.get_time(),
            )
            .await
        {
            Ok(ev_id) => {
                latest_journal_events.insert(maple_ridge_academy_id, ev_id);
            }
            Err(JournalError::AccountIdCollision(_)) => {}
            Err(e) => return Err(e),
        }
    }

    let transactions = [
        (
            TransactionId::from_str("t1tuition0000001")?,
            Memo::try_new("Tuition Payment".to_string()).map_err(JournalError::from)?,
            vec![
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 0,
                    entry_kind: EntryKind::Account {
                        account_id: assets_id,
                    },
                    amount: 500000,
                    entry_side: EntrySide::Debit,
                },
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 1,
                    entry_kind: EntryKind::Account {
                        account_id: revenue_id,
                    },
                    amount: 500000,
                    entry_side: EntrySide::Credit,
                },
            ],
        ),
        (
            TransactionId::from_str("t2salary00000002")?,
            Memo::try_new("Salary".to_string()).map_err(JournalError::from)?,
            vec![
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 0,
                    entry_kind: EntryKind::Account {
                        account_id: expenses_id,
                    },
                    amount: 320000,
                    entry_side: EntrySide::Debit,
                },
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 1,
                    entry_kind: EntryKind::Account {
                        account_id: assets_id,
                    },
                    amount: 320000,
                    entry_side: EntrySide::Credit,
                },
            ],
        ),
        (
            TransactionId::from_str("t3textbooks00003")?,
            Memo::try_new("Textbooks".to_string()).map_err(JournalError::from)?,
            vec![
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 0,
                    entry_kind: EntryKind::Account {
                        account_id: expenses_id,
                    },
                    amount: 85000,
                    entry_side: EntrySide::Debit,
                },
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 1,
                    entry_kind: EntryKind::Account {
                        account_id: assets_id,
                    },
                    amount: 85000,
                    entry_side: EntrySide::Credit,
                },
            ],
        ),
        (
            TransactionId::from_str("t4tuition0000004")?,
            Memo::try_new("Tuition Payment".to_string()).map_err(JournalError::from)?,
            vec![
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 0,
                    entry_kind: EntryKind::Account {
                        account_id: assets_id,
                    },
                    amount: 450000,
                    entry_side: EntrySide::Debit,
                },
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 1,
                    entry_kind: EntryKind::Account {
                        account_id: revenue_id,
                    },
                    amount: 450000,
                    entry_side: EntrySide::Credit,
                },
            ],
        ),
        (
            TransactionId::from_str("t6chkdeposit0005")?,
            Memo::try_new("Check Deposit".to_string()).map_err(JournalError::from)?,
            vec![
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 0,
                    entry_kind: EntryKind::Account {
                        account_id: expenses_id,
                    },
                    amount: 64000,
                    entry_side: EntrySide::Debit,
                },
                TransactionEntry {
                    journal_id: maple_ridge_academy_id,
                    entry_id: 1,
                    entry_kind: EntryKind::Account {
                        account_id: assets_id,
                    },
                    amount: 64000,
                    entry_side: EntrySide::Credit,
                },
            ],
        ),
    ];

    // unix epoch in utc
    let period = FinancialPeriod::January;

    for (id, memo, entries) in transactions {
        match state
            .journal_service
            .create_transaction(
                org_id,
                id,
                TransactionEntries(entries),
                period,
                Some(memo),
                pacioli_authority,
                time_provider.get_time(),
            )
            .await
        {
            Ok(ev_id) => {
                latest_journal_events.insert(maple_ridge_academy_id, ev_id);
            }
            Err(JournalError::TransactionIdCollision(_)) => {}
            Err(e) => return Err(e),
        }
    }

    // Wait for the journal projections to update.
    for event_id in latest_journal_events.into_values() {
        state.journal_service.wait_for(event_id).await;
    }

    Ok(())
}
