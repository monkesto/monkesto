use super::{
    DepartmentId, ExpenseId,
    event::Delivery,
    store::{
        ExpenseRequest, ExpenseTransitionError, RequestStatus, ReviewDecision, apply_expense_event,
    },
    submission::{organization, organization_id},
};
use crate::{
    AppState,
    authn::{AuthSession, UserId},
    file::{FileError, FileId},
    organization::OrganizationId,
    time::{DefaultTimeProvider, TimeProvider},
};
use axum::{
    BoxError, Form, Router,
    extract::{Extension, Path, State},
    http::{StatusCode, header},
    response::{
        IntoResponse, Redirect, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use disintegrate::StreamItem;
use futures_util::{StreamExt, TryStreamExt};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub(super) fn router(shutdown: CancellationToken) -> Router<AppState> {
    Router::new()
        .route("/expense/{organization_id}/review/", get(page))
        .route("/expense/{organization_id}/review/events", get(events))
        .route(
            "/expense/{organization_id}/review/{expense_id}/decision",
            post(decide),
        )
        .route(
            "/expense/{organization_id}/review/{expense_id}/receipt/{file_id}",
            get(receipt),
        )
        .layer(Extension(shutdown))
}

pub(super) fn server_error(error: impl std::fmt::Display) -> StatusCode {
    crate::tracing::error!(%error, "expense review operation failed");
    StatusCode::INTERNAL_SERVER_ERROR
}

pub(super) async fn eligible_departments(
    state: &AppState,
    organization: OrganizationId,
    user: UserId,
) -> Result<HashSet<DepartmentId>, BoxError> {
    if !super::current_member(
        state
            .organization_service
            .membership(organization, user)
            .await?,
    ) {
        return Ok(HashSet::new());
    }
    Ok(state
        .expense_store
        .organization(organization)
        .approver_departments(user)
        .await?)
}

#[derive(Default, PartialEq, Eq)]
struct QueueAccess {
    admin: bool,
    treasury: bool,
    departments: HashSet<DepartmentId>,
}

impl QueueAccess {
    fn has_access(&self) -> bool {
        self.treasury || !self.departments.is_empty()
    }

    fn can_view(&self, department: DepartmentId) -> bool {
        self.treasury || self.departments.contains(&department)
    }
}

async fn queue_access(
    state: &AppState,
    organization: OrganizationId,
    user: UserId,
) -> Result<QueueAccess, BoxError> {
    let role = state
        .organization_service
        .membership(organization, user)
        .await?;
    let store = state.expense_store.organization(organization);
    let current_member = super::current_member(role);
    let admin = super::admin_access(organization, role).is_some();
    let treasury = current_member && store.has_treasury_assignment(user).await?;
    let departments = if current_member {
        store.approver_departments(user).await?
    } else {
        HashSet::new()
    };
    Ok(QueueAccess {
        admin,
        treasury,
        departments,
    })
}

async fn page(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    session: AuthSession,
) -> Result<Response, StatusCode> {
    let id = organization_id(&raw)?;
    let Some(user) = session.user else {
        return Ok(
            Redirect::to(&format!("/signin?next=%2Fexpense%2F{id}%2Freview%2F")).into_response(),
        );
    };
    organization(&state, id).await?;
    if !queue_access(&state, id, user.id)
        .await
        .map_err(server_error)?
        .has_access()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        super::view::bootstrap().await,
    )
        .into_response())
}

async fn authorized_request(
    state: &AppState,
    organization: OrganizationId,
    expense: ExpenseId,
    access: &QueueAccess,
) -> Result<ExpenseRequest, StatusCode> {
    state
        .expense_store
        .organization(organization)
        .expense(expense)
        .await
        .map_err(server_error)?
        .filter(|request| access.can_view(request.submission.department_id))
        .ok_or(StatusCode::NOT_FOUND)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionForm {
    decision: String,
    reason: Option<String>,
    version: Option<i64>,
}

async fn decide(
    State(state): State<AppState>,
    Path((raw_org, raw_expense)): Path<(String, String)>,
    session: AuthSession,
    Form(form): Form<DecisionForm>,
) -> Result<StatusCode, (StatusCode, &'static str)> {
    let user = session
        .user
        .ok_or((StatusCode::UNAUTHORIZED, "Sign in to review expenses."))?;
    let org = organization_id(&raw_org).map_err(|status| (status, "Invalid organization."))?;
    let expense = raw_expense
        .parse()
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid expense."))?;
    let decision = match form.decision.as_str() {
        "approve" => ReviewDecision::Approve,
        "reject" => {
            let reason = form.reason.as_deref().unwrap_or_default().trim();
            if reason.is_empty() || reason.len() > 4096 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Enter a rejection reason of up to 4 KiB.",
                ));
            }
            ReviewDecision::Reject(reason.to_owned())
        }
        "revoke_approval" => ReviewDecision::RevokeApproval,
        "mark_check_written" => ReviewDecision::MarkCheckWritten,
        "undo_fulfillment" => ReviewDecision::UndoFulfillment,
        _ => return Err((StatusCode::BAD_REQUEST, "Invalid expense decision.")),
    };
    let access = queue_access(&state, org, user.id)
        .await
        .map_err(|error| (server_error(error), "Could not check review access."))?;
    let request = authorized_request(&state, org, expense, &access)
        .await
        .map_err(|status| (status, "Could not open this expense for review."))?;
    let can_approve = access
        .departments
        .contains(&request.submission.department_id);
    let permitted = match decision {
        ReviewDecision::MarkCheckWritten => {
            access.treasury && (request.status != RequestStatus::Pending || can_approve)
        }
        ReviewDecision::UndoFulfillment => access.admin && access.treasury,
        _ => can_approve,
    };
    if !permitted {
        return Err((
            StatusCode::FORBIDDEN,
            "You cannot take this action on the request.",
        ));
    }
    if matches!(
        decision,
        ReviewDecision::RevokeApproval
            | ReviewDecision::MarkCheckWritten
            | ReviewDecision::UndoFulfillment
    ) && form.version.is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Reload the queue before taking this action.",
        ));
    }
    if form
        .version
        .is_some_and(|version| version != request.version)
    {
        return Err((
            StatusCode::CONFLICT,
            "This request changed. Check its current status.",
        ));
    }
    state
        .expense_store
        .organization(org)
        .record_review(
            expense,
            request,
            user.id,
            decision,
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| match error {
            ExpenseTransitionError::Conflict => (
                StatusCode::CONFLICT,
                "This request changed or is no longer eligible for this action.",
            ),
            ExpenseTransitionError::NotFound => (StatusCode::NOT_FOUND, "Expense not found."),
            ExpenseTransitionError::Store(error) => {
                (server_error(error), "Could not record the decision.")
            }
        })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn receipt(
    State(state): State<AppState>,
    Path((raw_org, raw_expense, raw_file)): Path<(String, String, String)>,
    session: AuthSession,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org = organization_id(&raw_org)?;
    let expense = raw_expense.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    let file: FileId = raw_file.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    let access = queue_access(&state, org, user.id)
        .await
        .map_err(server_error)?;
    let request = authorized_request(&state, org, expense, &access).await?;
    if !request.submission.receipt_file_ids.contains(&file) {
        return Err(StatusCode::NOT_FOUND);
    }
    let opened = state
        .file_service
        .organization(org)
        .open_file(file)
        .await
        .map_err(|error| match error {
            FileError::NotFound => StatusCode::NOT_FOUND,
            error => server_error(error),
        })?;
    Ok((
        [
            (header::CONTENT_TYPE, opened.metadata.media_type.to_string()),
            (header::CACHE_CONTROL, "private, no-store".into()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::CONTENT_DISPOSITION, "inline".into()),
        ],
        opened.bytes,
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewRow<'a> {
    id: String,
    timestamp: String,
    department_name: &'a str,
    amount: String,
    payee: &'a str,
    description: &'a str,
    delivery: &'static str,
    mailing_recipient: Option<&'a str>,
    mailing_address: Option<&'a str>,
    receipts: Vec<String>,
    status: &'a RequestStatus,
    version: String,
    can_approve: bool,
    can_mark_check_written: bool,
    can_undo_fulfillment: bool,
}

async fn events(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Extension(shutdown): Extension<CancellationToken>,
    session: AuthSession,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org = organization_id(&raw)?;
    if !queue_access(&state, org, user.id)
        .await
        .map_err(server_error)?
        .has_access()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let guard = state
        .authn_service
        .stream_guard(&session.session)
        .await
        .map_err(server_error)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let store = state.expense_store.organization(org);
    let stream = async_stream::try_stream! {
        yield Event::default().comment("connected");
        let mut cursor = 0;
        let mut previous_access = QueueAccess::default();
        let mut requests = HashMap::new();
        'poll: loop {
            let mut changed = false;
            {
                let events = store.lifecycle_events(cursor);
                futures_util::pin_mut!(events);
                while let Some(item) = events.try_next().await? {
                    match item {
                        StreamItem::End(head) if head < cursor => {
                            cursor = 0;
                            requests.clear();
                            previous_access = QueueAccess::default();
                            yield Event::default().event("reset").data("{}");
                            continue 'poll;
                        }
                        StreamItem::End(head) => cursor = head,
                        StreamItem::Event(event) => {
                            cursor = event.id();
                            apply_expense_event(&mut requests, cursor, event.into_inner());
                            changed = true;
                        }
                    }
                }
            }
            let access = queue_access(&state, org, user.id).await?;
            if !access.has_access() {
                yield Event::default().event("access-ended").data("{}");
                break;
            }
            if changed || access != previous_access {
                let names: HashMap<_, _> = store.departments().await?.into_iter().collect();
                let mut rows = requests.iter()
                    .filter(|(_, request)| access.can_view(request.submission.department_id))
                    .map(|(id, request)| {
                        let submission = &request.submission;
                        let (delivery, recipient, address) = match &submission.delivery {
                            Delivery::Pickup => ("Pickup", None, None),
                            Delivery::Mail { recipient, address } => ("Mail", Some(recipient.as_str()), Some(address.as_str())),
                        };
                        let can_approve = access.departments.contains(&submission.department_id);
                        ReviewRow {
                            id: id.to_string(),
                            timestamp: request.timestamp.to_rfc3339(),
                            department_name: names.get(&submission.department_id).map(String::as_str).unwrap_or("Department unavailable"),
                            amount: format!("{:.2}", Decimal::new(submission.amount_cents, 2)),
                            payee: &submission.payee,
                            description: &submission.description,
                            delivery,
                            mailing_recipient: recipient,
                            mailing_address: address,
                            receipts: submission.receipt_file_ids.iter().map(ToString::to_string).collect(),
                            status: &request.status,
                            version: request.version.to_string(),
                            can_approve,
                            can_mark_check_written: access.treasury && (request.status == RequestStatus::Approved || (request.status == RequestStatus::Pending && can_approve)),
                            can_undo_fulfillment: access.admin && access.treasury && request.status == RequestStatus::Fulfilled,
                        }
                    }).collect::<Vec<_>>();
                rows.sort_by(|a, b| {
                    b.timestamp.cmp(&a.timestamp)
                        .then_with(|| a.id.cmp(&b.id))
                });
                yield Event::default().event("ReviewQueue").json_data(rows)?;
                previous_access = access;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    let stream = crate::authn::stream::guard_stream(stream, guard)
        .take_until(shutdown.cancelled_owned())
        .inspect_err(
            |error: &BoxError| crate::tracing::warn!(%error, "expense review stream failed"),
        );
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Sse::new(stream).keep_alive(KeepAlive::new()),
    ))
}
