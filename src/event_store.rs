use sqlx::PgPool;

/// Disintegrate 4.0.1 installs this PL/pgSQL function as VOLATILE. Its MAX(event_id)
/// can then see a commit newer than the surrounding stream SELECT's snapshot.
/// A listener would checkpoint past an event it never received. STABLE makes
/// the epoch and event rows use the same statement snapshot.
/// Apply after store initialization, which reinstalls the function on startup.
pub(crate) async fn stabilize_epoch(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query!("ALTER FUNCTION event_store_current_epoch() STABLE")
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires PostgreSQL disposable test databases"]
    async fn epoch_uses_the_stream_statement_snapshot(pool: PgPool) -> Result<(), axum::BoxError> {
        // Reproduce the library's nested MAX read. Block the outer SELECT after
        // its snapshot is taken, then commit an event before it reads the epoch.
        sqlx::raw_sql("CREATE TABLE event(event_id bigint); CREATE FUNCTION event_store_current_epoch() RETURNS bigint LANGUAGE plpgsql AS $$ BEGIN RETURN (SELECT COALESCE(MAX(event_id), 0) FROM event); END $$;")
            .execute(&pool).await?;
        for stable in [false, true] {
            sqlx::query("TRUNCATE event").execute(&pool).await?;
            if stable {
                stabilize_epoch(&pool).await?;
            }
            let mut blocker = pool.acquire().await?;
            sqlx::query("SELECT pg_advisory_lock(4321987)")
                .execute(&mut *blocker)
                .await?;
            let mut reader = pool.acquire().await?;
            let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *reader)
                .await?;
            let task = tokio::spawn(async move {
                sqlx::query_as::<_, (i64, i64)>("WITH barrier AS MATERIALIZED (SELECT pg_advisory_xact_lock(4321987)) SELECT event_store_current_epoch(), (SELECT count(*) FROM event) FROM barrier")
                    .fetch_one(&mut *reader).await
            });
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM pg_stat_activity WHERE pid=$1 AND wait_event='advisory')").bind(pid).fetch_one(&pool).await.unwrap();
                    if waiting { break; }
                    tokio::task::yield_now().await;
                }
            }).await?;
            sqlx::query("INSERT INTO event VALUES (1)")
                .execute(&pool)
                .await?;
            sqlx::query("SELECT pg_advisory_unlock(4321987)")
                .execute(&mut *blocker)
                .await?;
            let (epoch, count) = task.await??;
            assert_eq!(count, 0, "outer query cannot see the new event");
            assert_eq!(epoch, if stable { 0 } else { 1 });
        }
        Ok(())
    }
}
