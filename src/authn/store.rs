use super::AuthnEvent;
use crate::proto::authn::event::authn::ProtoAuthnEvent;
use disintegrate::serde::prost::Prost;
use disintegrate_postgres::PgEventStore;
use sqlx::PgPool;

pub(super) type PgAuthnEventStore = PgEventStore<AuthnEvent, Prost<AuthnEvent, ProtoAuthnEvent>>;

#[derive(Clone)]
pub struct AuthnEventStore {
    pub(super) event_store: PgAuthnEventStore,
}

impl AuthnEventStore {
    pub async fn try_new(pool: PgPool) -> Result<Self, disintegrate_postgres::Error> {
        let event_store = PgEventStore::try_new(
            pool.clone(),
            Prost::<AuthnEvent, ProtoAuthnEvent>::default(),
        )
        .await?;
        crate::event_store::stabilize_epoch(&pool).await?;
        Ok(Self { event_store })
    }
}
