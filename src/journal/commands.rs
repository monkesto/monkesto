use crate::BackendType;
use crate::StateType;
use crate::authn::get_user;
use crate::authority::{Actor, Authority};
use crate::journal::JournalId;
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

#[derive(Deserialize)]
pub struct CreateJournalForm {
    journal_name: String,
}
pub async fn create_journal(
    State(state): State<StateType>,
    session: AuthSession<BackendType>,
    Path(org_id): Path<String>,
    Form(form): Form<CreateJournalForm>,
) -> Result<Redirect, JournalError> {
    let org_id = org_id.parse::<OrganizationId>()?;
    let user = get_user(session)?;

    let name = Name::try_new(form.journal_name)?;

    let event_id = state
        .journal_service
        .create_journal(
            org_id,
            JournalId::new(),
            user.id,
            name,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await?;

    state.journal_service.wait_for(event_id).await;

    Ok(Redirect::to(&format!("/journal/{org_id}")))
}
