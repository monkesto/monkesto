use crate::AppState;
use crate::authn::user::UserError;
use crate::authn::{AuthSession, get_user};
use crate::authority::{Actor, Authority};
use crate::email::Email;
use crate::name::Name;
use crate::organization::invitation::{InvitationKind, verify_direct_invite};
use crate::organization::{
    InviteId, MembershipRole, MembershipRoles, OrganizationError, OrganizationId,
};
use crate::theme::theme_with_head;
use crate::time::{DefaultTimeProvider, TimeProvider};
use axum::Form;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use maud::html;
use serde::Deserialize;
use std::str::FromStr;

#[derive(Deserialize)]
pub struct CreateOrganizationForm {
    name: String,
    admin_email: String,
}

pub async fn create_organization(
    session: AuthSession,
    State(state): State<AppState>,
    Form(form): Form<CreateOrganizationForm>,
) -> Result<StatusCode, OrganizationError> {
    let user_id = get_user(session)?.id;
    let name = Name::try_new(form.name)?;

    let event_id = state
        .organization_service
        .create_organization(
            OrganizationId::new(),
            InviteId::new(),
            Email::try_new(form.admin_email)?,
            name,
            Authority::Direct(Actor::User(user_id)),
            DefaultTimeProvider.get_time(),
            &state.hmac_key,
        )
        .await?;

    state.organization_service.wait_for(event_id).await;

    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
pub struct InviteOrganizationMemberForm {
    organization_id: String,
    invitee_email: String,
    #[serde(default)]
    role: RoleSelection,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(super) enum RoleSelection {
    None,
    #[default]
    Member,
    Admin,
    Both,
}

impl From<RoleSelection> for MembershipRoles {
    fn from(selection: RoleSelection) -> Self {
        match selection {
            RoleSelection::None => Self::new(),
            RoleSelection::Member => Self::from([MembershipRole::Member]),
            RoleSelection::Admin => Self::from([MembershipRole::Admin]),
            RoleSelection::Both => Self::from([MembershipRole::Member, MembershipRole::Admin]),
        }
    }
}

pub async fn invite_user(
    session: AuthSession,
    State(state): State<AppState>,
    Form(form): Form<InviteOrganizationMemberForm>,
) -> Result<StatusCode, OrganizationError> {
    let user_id = get_user(session)?.id;
    let organization_id = OrganizationId::from_str(&form.organization_id)?;
    let invitee_email = Email::try_new(form.invitee_email)?;

    let event_id = state
        .organization_service
        .invite_user(
            &state.hmac_key,
            organization_id,
            InviteId::new(),
            invitee_email,
            form.role.into(),
            Authority::Direct(Actor::User(user_id)),
            DefaultTimeProvider.get_time(),
        )
        .await?;

    state.organization_service.wait_for(event_id).await;

    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
pub struct AcceptOrgInvitationQuery {
    org_id: String,
    invite_id: String,
    sig: String,
    expires_at: i64,
}

pub async fn accept_org_invitation_get(
    mut session: AuthSession,
    State(state): State<AppState>,
    Query(query): Query<AcceptOrgInvitationQuery>,
) -> Result<Response, OrganizationError> {
    let org_service = state.organization_service;

    let org_id = OrganizationId::from_str(&query.org_id)?;
    let invite_id = InviteId::from_str(&query.invite_id)?;

    verify_direct_invite(
        &state.hmac_key,
        org_id,
        invite_id,
        &query.sig,
        query.expires_at,
    )?;

    let user_id = match session.user {
        // have the user create an account if they don't have one already
        // if their account does exist, we can log them in by fetching the user
        // id associated with the invite
        None => {
            let invitation = org_service.get_invite(org_id, invite_id).await?;

            match invitation.invitation_kind {
                InvitationKind::User(user_id) => {
                    // log the user in since we know they have access to their email
                    let user = org_service.authn_service.fetch_user(user_id).await?;
                    session.login(&user).await.map_err(UserError::from)?;
                    user_id
                }
                InvitationKind::Email(email)
                    if let Ok(user_id) = org_service.authn_service.lookup_user_id(&email).await =>
                {
                    // the user was invited by email, but they already have an account
                    let user = state.authn_service.fetch_user(user_id).await?;
                    session.login(&user).await.map_err(UserError::from)?;
                    user_id
                }
                InvitationKind::Email(email) => {
                    // the user needs to signup
                    // we can pass the invite details to the signup handler
                    // so they can skip the email confirmation
                    let html = html! {
                            div class="flex min-h-full flex-col justify-center px-6 py-12 lg:px-8" {
                            div class="sm:mx-auto sm:w-full sm:max-w-sm" {
                                img src="/logo.svg" alt="Monkesto" class="mx-auto h-36 w-auto";

                                p {
                                   "You must sign up to join organizations."
                                }

                                br;

                                h2 class="mt-10 text-center text-2xl/9 font-bold tracking-tight text-gray-900 dark:text-white" {
                                    "Sign up"
                                }
                            }

                            div class="mt-10 sm:mx-auto sm:w-full sm:max-w-sm" {
                                p class="block w-full rounded-md bg-white px-3 py-1.5 text-base text-gray-900 outline-1 -outline-offset-1 outline-gray-300 placeholder:text-gray-400 focus:outline-2 focus:-outline-offset-2 focus:outline-indigo-600 sm:text-sm/6 dark:bg-white/5 dark:text-white dark:outline-white/10 dark:placeholder:text-gray-500 dark:focus:outline-indigo-500" {
                                        "email: " (email.as_ref())
                                    }

                                form method="POST" action="/signup" class="space-y-6" {
                                    input
                                    name="email"
                                    type="hidden"
                                    value=(email.as_ref());

                                     input
                                     name="org_id"
                                     type="hidden"
                                     value=(org_id.as_str());

                                    input
                                    name="invite_id"
                                    type="hidden"
                                    value=(invite_id.as_str());

                                    input
                                    name="invite_sig"
                                    type="hidden"
                                    value=(query.sig.as_str());

                                    input
                                    name="invite_expires_at"
                                    type="hidden"
                                    value=(query.expires_at);

                                    div {
                                        button
                                        type="submit"
                                        class="flex w-full justify-center rounded-md bg-indigo-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-600 dark:bg-indigo-500 dark:shadow-none dark:hover:bg-indigo-400 dark:focus-visible:outline-indigo-500" {
                                            "Continue"
                                        }
                                    }
                                }
                            }
                        }
                    };

                    return Ok(theme_with_head(None, html! {}, html).into_response());
                }
            }
        }
        Some(user) => user.id,
    };

    let event_id = org_service
        .accept_invite(org_id, invite_id, user_id, DefaultTimeProvider.get_time())
        .await?;

    org_service.wait_for(event_id).await;

    Ok(Redirect::to(&format!("/organization/{org_id}")).into_response())
}

#[derive(Deserialize)]
pub struct InvitationForm {
    organization_id: String,
    invite_id: String,
}

pub async fn accept_invitation(
    session: AuthSession,
    State(state): State<AppState>,
    Form(form): Form<InvitationForm>,
) -> Result<StatusCode, OrganizationError> {
    let user = get_user(session)?;
    let id = state
        .organization_service
        .accept_invite(
            form.organization_id.parse()?,
            form.invite_id.parse()?,
            user.id,
            DefaultTimeProvider.get_time(),
        )
        .await?;
    state.organization_service.wait_for(id).await;
    Ok(StatusCode::OK)
}

pub async fn revoke_invitation(
    session: AuthSession,
    State(state): State<AppState>,
    Form(form): Form<InvitationForm>,
) -> Result<StatusCode, OrganizationError> {
    let user = get_user(session)?;
    let id = state
        .organization_service
        .revoke_invitation(
            form.organization_id.parse()?,
            form.invite_id.parse()?,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await?;
    state.organization_service.wait_for(id).await;
    Ok(StatusCode::OK)
}
