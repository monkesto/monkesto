//! Open streams must consult persisted session state, not the request's cached session.
use axum::response::sse::Event;
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tower_sessions::{
    Session, SessionStore,
    session::{self, Id},
};

// Configure axum-login explicitly with this key as well.
pub(crate) const AUTH_SESSION_KEY: &str = "axum-login.data";

pub(crate) struct SessionGuard {
    id: Id,
    auth: Value,
    store: Arc<dyn SessionStore>,
}

impl SessionGuard {
    pub async fn capture(
        session: &Session,
        store: Arc<dyn SessionStore>,
    ) -> Result<Option<Self>, session::Error> {
        let Some(id) = session.id() else {
            return Ok(None);
        };
        let Some(auth) = session.get::<Value>(AUTH_SESSION_KEY).await? else {
            return Ok(None);
        };
        Ok(Some(Self { id, auth, store }))
    }

    pub async fn active(&self) -> Result<bool, tower_sessions::session_store::Error> {
        // load() excludes expired records. Never save or refresh a session from a stream.
        Ok(self
            .store
            .load(&self.id)
            .await?
            .is_some_and(|record| record.data.get(AUTH_SESSION_KEY) == Some(&self.auth)))
    }
}

pub(crate) fn guard_stream<S>(
    stream: S,
    guard: SessionGuard,
) -> impl Stream<Item = Result<Event, axum::BoxError>> + Send
where
    S: Stream<Item = Result<Event, axum::BoxError>> + Send + 'static,
{
    async_stream::try_stream! {
        let mut stream = Box::pin(stream);
        loop {
            // Check before each delivery, and also when the underlying feed is idle.
            let item = tokio::select! {
                item = stream.next() => Some(item),
                _ = tokio::time::sleep(Duration::from_secs(1)) => None,
            };
            if !guard.active().await? {
                yield Event::default().event("session-ended").data("{}");
                break;
            }
            match item {
                Some(Some(event)) => yield event?,
                Some(None) => break,
                None => {}
            }
        }
    }
}

impl super::AuthnService {
    pub(crate) async fn stream_guard(
        &self,
        session: &Session,
    ) -> Result<Option<SessionGuard>, session::Error> {
        SessionGuard::capture(
            session,
            Arc::new(tower_sessions_sqlx_store::PostgresStore::new(
                self.projection_pool.clone(),
            )),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::to_bytes,
        response::{IntoResponse, sse::Sse},
    };
    use tower_sessions::MemoryStore;

    async fn signed_in(store: Arc<MemoryStore>) -> Session {
        let session = Session::new(None, store, None);
        session
            .insert(
                AUTH_SESSION_KEY,
                serde_json::json!({"user_id":"user", "auth_hash":[]}),
            )
            .await
            .unwrap();
        session.save().await.unwrap();
        session
    }

    #[tokio::test]
    async fn logout_in_another_request_invalidates_only_that_session() {
        let store = Arc::new(MemoryStore::default());
        let first = signed_in(store.clone()).await;
        let other_device = signed_in(store.clone()).await;
        let guard = SessionGuard::capture(&first, store.clone())
            .await
            .unwrap()
            .unwrap();
        let other_guard = SessionGuard::capture(&other_device, store.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(guard.active().await.unwrap());
        let logout_request = Session::new(first.id(), store, None);
        logout_request.load().await.unwrap();
        logout_request.flush().await.unwrap();
        // The original request remains cached; guards must read the shared store.
        assert!(
            first
                .get::<Value>(AUTH_SESSION_KEY)
                .await
                .unwrap()
                .is_some()
        );
        assert!(!guard.active().await.unwrap());
        assert!(other_guard.active().await.unwrap());
    }

    #[tokio::test]
    async fn expiry_invalidates_the_stream_without_refreshing_the_session() {
        use tower_sessions::{
            Expiry,
            cookie::time::{Duration as CookieDuration, OffsetDateTime},
        };
        let store = Arc::new(MemoryStore::default());
        let session = signed_in(store.clone()).await;
        let guard = SessionGuard::capture(&session, store.clone())
            .await
            .unwrap()
            .unwrap();
        session.set_expiry(Some(Expiry::AtDateTime(
            OffsetDateTime::now_utc() - CookieDuration::seconds(1),
        )));
        session.save().await.unwrap();
        assert!(!guard.active().await.unwrap());
    }

    #[tokio::test]
    async fn replaced_authentication_invalidates_existing_streams() {
        let store = Arc::new(MemoryStore::default());
        let session = signed_in(store.clone()).await;
        let guard = SessionGuard::capture(&session, store.clone())
            .await
            .unwrap()
            .unwrap();
        let other_request = Session::new(session.id(), store, None);
        other_request
            .insert(
                AUTH_SESSION_KEY,
                serde_json::json!({"user_id":"different-user", "auth_hash":[]}),
            )
            .await
            .unwrap();
        other_request.save().await.unwrap();
        assert!(!guard.active().await.unwrap());
    }

    #[tokio::test]
    async fn revoked_session_emits_terminal_control_without_delivering_data() {
        let store = Arc::new(MemoryStore::default());
        let session = signed_in(store.clone()).await;
        let guard = SessionGuard::capture(&session, store)
            .await
            .unwrap()
            .unwrap();
        session.flush().await.unwrap();
        let source =
            futures_util::stream::iter([Ok(Event::default().event("private").data("secret"))]);
        let response = Sse::new(guard_stream(source, guard)).into_response();
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let text = std::str::from_utf8(&body).unwrap();
        assert!(text.contains("event: session-ended"));
        assert!(!text.contains("secret"));
    }

    #[tokio::test]
    async fn logout_closes_an_idle_stream() {
        let store = Arc::new(MemoryStore::default());
        let session = signed_in(store.clone()).await;
        let guard = SessionGuard::capture(&session, store)
            .await
            .unwrap()
            .unwrap();
        let body = Sse::new(guard_stream(futures_util::stream::pending(), guard))
            .into_response()
            .into_body();
        let reader = tokio::spawn(async move { to_bytes(body, 4096).await.unwrap() });
        session.flush().await.unwrap();
        let bytes = tokio::time::timeout(Duration::from_secs(3), reader)
            .await
            .unwrap()
            .unwrap();
        assert!(
            std::str::from_utf8(&bytes)
                .unwrap()
                .contains("event: session-ended")
        );
    }
}
