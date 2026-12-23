use crate::{AppState, authn::EmailService, expense::store::RequestStatus};
use axum::BoxError;
use resend_rs::types::CreateEmailBaseOptions;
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
            process_next_requester(&pool, &state, &email).await,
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
    if matches!(email, EmailService::None) {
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

    let roles = state
        .organization_service
        .member_roles(organization)
        .await?;
    let recipients: Vec<_> = store
        .department_approvers(request.submission.department_id)
        .await?
        .into_iter()
        .filter(|user| super::current_member(roles.get(user).copied()))
        .filter(|user| !job.delivered_to.contains(&user.to_string()))
        .collect();
    if recipients.is_empty() {
        return Ok(true);
    }

    let queue = format!("/expense/{organization}/review/");
    let mut completed = true;
    for user in state.authn_service.fetch_users(&recipients).await? {
        if !super::current_member(
            state
                .organization_service
                .membership(organization, user.id)
                .await?,
        ) || !store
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
    state: &AppState,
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

    let completed = match deliver_requester(state, email, &job).await {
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
    state: &AppState,
    email: &EmailService,
    job: &PendingRequesterEmail,
) -> Result<bool, BoxError> {
    if matches!(email, EmailService::None) {
        return Ok(true);
    }
    let organization = job.organization_id.parse()?;
    let expense = job.expense_id.parse()?;
    let store = state.expense_store.organization(organization);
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
    let users = state
        .authn_service
        .fetch_users(&[request.requester_id])
        .await?;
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
    match email {
        EmailService::Email {
            resend_client,
            resend_email,
            site_addr,
        } => {
            let message = format!(
                "{message}\n\nOpen Monkesto: {}{queue}",
                site_addr.trim_end_matches('/')
            );
            let mail = CreateEmailBaseOptions::new(resend_email, [recipient], subject)
                .with_text(&message)
                .with_idempotency_key(key);
            tokio::time::timeout(SEND_TIMEOUT, resend_client.emails.send(mail)).await??;
        }
        EmailService::Log => crate::tracing::info!(%recipient, %subject, %queue, "expense email"),
        EmailService::None => {}
    }
    Ok(())
}
