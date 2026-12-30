use crate::BackendType;
use crate::StateType;
use crate::authn::get_user;
use crate::authority::{Actor, Authority};
use crate::journal::activity::{ActivityId, ActivityKind};
use crate::journal::error::JournalError;
use crate::name::Name;
use crate::organization::OrganizationId;
use crate::time::{DefaultTimeProvider, TimeProvider};
use axum::extract::Path;
use axum::extract::State;
use axum::response::Redirect;
use axum_extra::extract::Form;
use axum_login::AuthSession;
use serde::Deserialize;
use std::str::FromStr;

#[derive(Deserialize)]
pub struct CreateActivityForm {
    activity_name: String,
    activity_kind: i8,
}

pub async fn create_activity(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path(org_id): Path<String>,
    Form(form): Form<CreateActivityForm>,
) -> Result<Redirect, JournalError> {
    let org_id = OrganizationId::from_str(&org_id)?;

    let user = get_user(session)?;

    let name = Name::try_new(form.activity_name)?;
    let kind = ActivityKind::try_from(form.activity_kind)?;

    let event_id = state
        .journal_service
        .create_activity(
            org_id,
            ActivityId::new(),
            name,
            kind,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await?;

    state.journal_service.wait_for(event_id).await;

    Ok(Redirect::to(&format!("/journal/{org_id}/activity")))
}
