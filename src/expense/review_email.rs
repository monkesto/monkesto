use crate::{
    AppState,
    authn::{AuthnService, EmailBody, EmailService},
    expense::store::{ExpenseEventStore, RequestStatus},
};
use axum::BoxError;
use sqlx::PgPool;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const SEND_TIMEOUT: Duration = Duration::from_secs(15);

struct PendingEmail {
    event_id: i64,
    organization_id: String,
    expense_id: String,
    delivered_to: Vec<String>,
}

pub(crate) async fn run(pool: PgPool, state: AppState, shutdown: CancellationToken) {
    let email = EmailService::new();
    while !shutdown.is_cancelled() {
        let mut processed = false;
        for result in [
            process_next(&pool, &state, &email).await,
            process_next_requester(&pool, &state.expense_store, &state.authn_service, &email).await,
        ] {
            match result {
                Ok(found) => processed |= found,
                Err(error) => crate::tracing::warn!(%error, "expense email processing failed"),
            }
        }
        if processed {
            continue;
        }
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(POLL_INTERVAL) => {}
        }
    }
}

async fn process_next(
    pool: &PgPool,
    state: &AppState,
    email: &EmailService,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let job = sqlx::query_as!(
        PendingEmail,
        "SELECT event_id, organization_id, expense_id, delivered_to
         FROM expense.review_email WHERE next_attempt_at <= now()
         ORDER BY next_attempt_at, event_id LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(mut job) = job else {
        return Ok(false);
    };

    let completed = match deliver(state, email, &mut job).await {
        Ok(completed) => completed,
        Err(error) => {
            crate::tracing::warn!(%error, event_id = job.event_id, "will retry expense review email");
            false
        }
    };
    if completed {
        sqlx::query!(
            "DELETE FROM expense.review_email WHERE event_id = $1",
            job.event_id
        )
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query!(
            "UPDATE expense.review_email
             SET next_attempt_at = clock_timestamp() + interval '1 minute', delivered_to = $2
             WHERE event_id = $1",
            job.event_id,
            &job.delivered_to,
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

async fn deliver(
    state: &AppState,
    email: &EmailService,
    job: &mut PendingEmail,
) -> Result<bool, BoxError> {
    if !email.enabled() {
        return Ok(true);
    }
    let organization = job.organization_id.parse()?;
    let expense = job.expense_id.parse()?;
    let store = state.expense_store.organization(organization);
    let Some(request) = store.expense(expense).await? else {
        // A preceding in-flight write can hold back the event store's read watermark.
        return Ok(false);
    };
    if request.version < job.event_id {
        return Ok(false);
    }
    if request.version != job.event_id || request.status != RequestStatus::Pending {
        return Ok(true);
    }

    let members = state.organization_service.members(organization).await?;
    let recipients: Vec<_> = store
        .department_approvers(request.submission.department_id)
        .await?
        .into_iter()
        .filter(|user| members.contains_key(user))
        .filter(|user| !job.delivered_to.contains(&user.to_string()))
        .collect();
    if recipients.is_empty() {
        return Ok(true);
    }

    let queue = format!("/expense/{organization}/review/");
    let mut completed = true;
    for user in state.authn_service.fetch_users(&recipients).await? {
        if state
            .organization_service
            .membership(organization, user.id)
            .await?
            .is_none()
            || !store
                .approver_departments(user.id)
                .await?
                .contains(&request.submission.department_id)
        {
            continue;
        }
        let Some(current) = store.expense(expense).await? else {
            return Ok(false);
        };
        if current.version != job.event_id || current.status != RequestStatus::Pending {
            return Ok(true);
        }

        let key = format!("expense-review/{expense}/{}/{}", job.event_id, user.id);
        if let Err(error) = send(
            email,
            user.email.as_ref(),
            "Monkesto: Expense awaiting approval",
            "An expense in one of your departments is awaiting approval.",
            &queue,
            &key,
        )
        .await
        {
            crate::tracing::warn!(%error, event_id = job.event_id, "could not send expense review email");
            completed = false;
            continue;
        }
        job.delivered_to.push(user.id.to_string());
    }
    Ok(completed)
}

struct PendingRequesterEmail {
    event_id: i64,
    organization_id: String,
    expense_id: String,
}

async fn process_next_requester(
    pool: &PgPool,
    expense_store: &ExpenseEventStore,
    authn_service: &AuthnService,
    email: &EmailService,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let job = sqlx::query_as!(
        PendingRequesterEmail,
        "SELECT event_id, organization_id, expense_id
         FROM expense.requester_email WHERE next_attempt_at <= now()
         ORDER BY next_attempt_at, event_id LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(job) = job else {
        return Ok(false);
    };

    let completed = match deliver_requester(expense_store, authn_service, email, &job).await {
        Ok(completed) => completed,
        Err(error) => {
            crate::tracing::warn!(%error, event_id = job.event_id, "will retry expense requester email");
            false
        }
    };
    if completed {
        sqlx::query!(
            "DELETE FROM expense.requester_email WHERE event_id = $1",
            job.event_id
        )
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query!(
            "UPDATE expense.requester_email
             SET next_attempt_at = clock_timestamp() + interval '1 minute'
             WHERE event_id = $1",
            job.event_id,
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

async fn deliver_requester(
    expense_store: &ExpenseEventStore,
    authn_service: &AuthnService,
    email: &EmailService,
    job: &PendingRequesterEmail,
) -> Result<bool, BoxError> {
    if !email.enabled() {
        return Ok(true);
    }
    let organization = job.organization_id.parse()?;
    let expense = job.expense_id.parse()?;
    let store = expense_store.organization(organization);
    let Some(request) = store.expense(expense).await? else {
        return Ok(false);
    };
    if request.version < job.event_id {
        return Ok(false);
    }
    // A combined approval and fulfillment writes both events in one transaction.
    // Only the event for the resulting status should send an email.
    if request.version > job.event_id {
        return Ok(true);
    }
    let (subject, message) = match request.status {
        RequestStatus::Approved => (
            "Monkesto: Expense approved",
            "Your expense request was approved.".to_owned(),
        ),
        RequestStatus::Rejected { reason } => (
            "Monkesto: Expense rejected",
            format!("Your expense request was rejected.\n\nReason: {reason}"),
        ),
        RequestStatus::Fulfilled => (
            "Monkesto: Expense check written",
            "The check for your expense request was marked written.".to_owned(),
        ),
        RequestStatus::Pending | RequestStatus::Withdrawn => return Ok(true),
    };
    let users = authn_service.fetch_users(&[request.requester_id]).await?;
    let Some(user) = users.first() else {
        return Ok(true);
    };
    let Some(current) = store.expense(expense).await? else {
        return Ok(false);
    };
    if current.version != job.event_id {
        return Ok(current.version > job.event_id);
    }
    let queue = format!("/expense/{organization}/");
    let key = format!("expense-requester/{expense}/{}/{}", job.event_id, user.id);
    send(email, user.email.as_ref(), subject, &message, &queue, &key).await?;
    Ok(true)
}

async fn send(
    email: &EmailService,
    recipient: &str,
    subject: &str,
    message: &str,
    queue: &str,
    key: &str,
) -> Result<(), BoxError> {
    let send = email.send(
        recipient,
        subject,
        Some(key),
        |site_addr| {
            EmailBody::Text(format!(
                "{message}\n\nOpen Monkesto: {}{queue}",
                site_addr.trim_end_matches('/')
            ))
        },
        || crate::tracing::info!(%recipient, %subject, %queue, "expense email"),
    );
    tokio::time::timeout(SEND_TIMEOUT, send).await??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authn::{AuthnEventStore, CapturedEmail, UserId},
        authority::{Actor, Authority},
        email::Email,
        expense::{
            DepartmentId, ExpenseId,
            event::{Delivery, Submission},
            store::{self, ReviewDecision},
        },
        organization::OrganizationId,
        time::Timestamp,
    };
    use std::sync::{Arc, Mutex};

    const REQUESTER_EMAIL: &str = "requester@example.com";
    const SITE: &str = "https://monkesto.example";

    async fn deliver_decision(
        pool: &PgPool,
        decision: ReviewDecision,
        expected_jobs: usize,
    ) -> Result<(OrganizationId, Vec<CapturedEmail>), BoxError> {
        sqlx::query("CREATE SCHEMA authn").execute(pool).await?;
        let auth_store = AuthnEventStore::try_new(pool.clone()).await?;
        let authn =
            AuthnService::try_new(pool.clone(), &auth_store, EmailService::disabled()).await?;
        let listener = tokio::spawn(crate::authn::event_listener(auth_store, authn.clone()));
        let requester = UserId::new();
        let timestamp = Timestamp(chrono::DateTime::UNIX_EPOCH);
        let user_event = authn
            .create_user(
                requester,
                Email::try_new(REQUESTER_EMAIL)?,
                webauthn_rs::prelude::Uuid::new_v4(),
                Authority::Direct(Actor::System),
                timestamp,
            )
            .await?;
        let projected =
            tokio::time::timeout(Duration::from_secs(5), authn.wait_for(user_event)).await;
        listener.abort();
        projected?;

        let store = store::open(pool).await?;
        let organization = OrganizationId::new();
        let expenses = store.organization(organization);
        let expense = ExpenseId::new();
        expenses
            .submit(
                expense,
                requester,
                Submission {
                    department_id: DepartmentId::new(),
                    amount_cents: 1234,
                    payee: "Jordan Lee".into(),
                    description: "Supplies".into(),
                    delivery: Delivery::Pickup,
                    receipt_file_ids: Vec::new(),
                },
                timestamp,
                false,
            )
            .await?;
        let request = expenses.expense(expense).await?.unwrap();
        expenses
            .record_review(expense, request, UserId::new(), decision, timestamp)
            .await?;

        let messages = Arc::new(Mutex::new(Vec::new()));
        let email = EmailService::capture(SITE, messages.clone());
        for _ in 0..expected_jobs {
            assert!(process_next_requester(pool, &store, &authn, &email).await?);
        }
        assert!(!process_next_requester(pool, &store, &authn, &email).await?);
        let captured = std::mem::take(&mut *messages.lock().unwrap());
        Ok((organization, captured))
    }

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn combined_approval_and_check_written_sends_one_requester_email(
        pool: PgPool,
    ) -> Result<(), BoxError> {
        let (organization, messages) =
            deliver_decision(&pool, ReviewDecision::MarkCheckWritten, 2).await?;
        assert_eq!(
            messages,
            [CapturedEmail {
                recipient: REQUESTER_EMAIL.into(),
                subject: "Monkesto: Expense check written".into(),
                body: format!(
                    "The check for your expense request was marked written.\n\nOpen Monkesto: {SITE}/expense/{organization}/"
                ),
            }]
        );
        Ok(())
    }

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn rejection_email_includes_reason_and_my_requests_link(
        pool: PgPool,
    ) -> Result<(), BoxError> {
        let reason = "Please provide a receipt.";
        let (organization, messages) =
            deliver_decision(&pool, ReviewDecision::Reject(reason.into()), 1).await?;
        assert_eq!(
            messages,
            [CapturedEmail {
                recipient: REQUESTER_EMAIL.into(),
                subject: "Monkesto: Expense rejected".into(),
                body: format!(
                    "Your expense request was rejected.\n\nReason: {reason}\n\nOpen Monkesto: {SITE}/expense/{organization}/"
                ),
            }]
        );
        Ok(())
    }
}
