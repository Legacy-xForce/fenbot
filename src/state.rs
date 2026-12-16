use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use color_eyre::eyre::{Result, WrapErr};
use serde::{Deserialize, Serialize};
use serenity::model::id::{ChannelId, MessageId, UserId};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

pub const COOLDOWN_TIME: Duration = Duration::from_secs(15 * 60);
pub const SPAM_TIMEOUT: Duration = Duration::from_secs(5 * 60);

const CREATE_RUNS_TABLE: &str = "
CREATE TABLE IF NOT EXISTS runs (
    message_id INTEGER PRIMARY KEY NOT NULL,
    channel_id INTEGER NOT NULL,
    sent TEXT NOT NULL,
    failed TEXT NOT NULL,
    coming TEXT NOT NULL
)";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cooldown {
    Ready,
    Wait { minutes: u64 },
    SpamLimit,
}

/// A member who pressed the "coming" button of a run.
#[derive(Clone, Debug)]
pub struct Coming {
    pub user_id: UserId,
    pub tag: String,
    pub when: Option<String>,
}

/// Everything a finished `/fen` needs to keep answering its buttons.
#[derive(Clone, Debug)]
pub struct Run {
    pub channel_id: ChannelId,
    pub sent: Vec<String>,
    pub failed: Vec<String>,
    pub coming: Vec<Coming>,
}

#[derive(Serialize, Deserialize)]
struct StoredComing {
    user_id: u64,
    tag: String,
    when: Option<String>,
}

impl From<StoredComing> for Coming {
    fn from(stored: StoredComing) -> Self {
        Self {
            user_id: UserId::new(stored.user_id),
            tag: stored.tag,
            when: stored.when,
        }
    }
}

impl From<&Coming> for StoredComing {
    fn from(coming: &Coming) -> Self {
        Self {
            user_id: coming.user_id.get(),
            tag: coming.tag.clone(),
            when: coming.when.clone(),
        }
    }
}

pub struct BotState {
    pool: SqlitePool,
    cooldowns: Mutex<HashMap<UserId, Instant>>,
    spam: Mutex<HashMap<UserId, u32>>,
    in_flight: Mutex<HashSet<UserId>>,
    ready: AtomicBool,
}

/// Holds a per-user run reservation for as long as it is alive.
///
/// Two `/fen` interactions from the same user can be dispatched concurrently
/// by the gateway, and the cooldown is only consumed after validation. Without
/// a reservation, both could pass the cooldown check and fan out DMs twice.
pub struct RunGuard<'a> {
    state: &'a BotState,
    user_id: UserId,
}

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        lock(&self.state.in_flight).remove(&self.user_id);
    }
}

impl BotState {
    /// Opens (creating it if missing) the SQLite database backing the runs.
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).wrap_err_with(|| {
                format!("Failed to create database directory {}", parent.display())
            })?;
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));

        Self::open_with(options).await
    }

    #[cfg(test)]
    pub async fn in_memory() -> Result<Self> {
        Self::open_with(SqliteConnectOptions::new().in_memory(true)).await
    }

    async fn open_with(options: SqliteConnectOptions) -> Result<Self> {
        // A single connection keeps the tiny workload serialized, so SQLite
        // never sees write-lock contention and in-memory tests share one DB.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .wrap_err("Failed to open SQLite database")?;

        sqlx::query(CREATE_RUNS_TABLE)
            .execute(&pool)
            .await
            .wrap_err("Failed to initialize SQLite schema")?;

        Ok(Self {
            pool,
            cooldowns: Mutex::default(),
            spam: Mutex::default(),
            in_flight: Mutex::default(),
            ready: AtomicBool::new(false),
        })
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::SeqCst);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    /// Reserves a run slot for `user_id`, returning `None` when another run for
    /// the same user is still in progress.
    pub fn try_begin_run(&self, user_id: UserId) -> Option<RunGuard<'_>> {
        if lock(&self.in_flight).insert(user_id) {
            Some(RunGuard {
                state: self,
                user_id,
            })
        } else {
            None
        }
    }

    /// Checks a user's cooldown, incrementing their spam counter when they are
    /// still on cooldown. Expired cooldowns are cleared lazily.
    pub fn check_cooldown(&self, user_id: UserId, now: Instant) -> Cooldown {
        let mut cooldowns = lock(&self.cooldowns);
        let mut spam = lock(&self.spam);

        let Some(deadline) = cooldowns.get(&user_id).copied() else {
            return Cooldown::Ready;
        };

        if now >= deadline {
            cooldowns.remove(&user_id);
            spam.remove(&user_id);
            return Cooldown::Ready;
        }

        let attempts = spam.entry(user_id).or_insert(0);
        let previous = *attempts;
        *attempts = previous.saturating_add(1);

        if previous >= 2 {
            Cooldown::SpamLimit
        } else {
            let remaining = deadline.duration_since(now);
            Cooldown::Wait {
                minutes: remaining.as_millis().div_ceil(60_000) as u64,
            }
        }
    }

    pub fn start_cooldown(&self, user_id: UserId, now: Instant) {
        lock(&self.cooldowns).insert(user_id, now + COOLDOWN_TIME);
        lock(&self.spam).remove(&user_id);
    }

    /// Applies the spam timeout cooldown without ever shortening one that is
    /// already further away.
    pub fn apply_spam_timeout(&self, user_id: UserId, now: Instant) {
        {
            let mut cooldowns = lock(&self.cooldowns);
            let deadline = cooldowns.get(&user_id).copied().unwrap_or(now);
            cooldowns.insert(user_id, deadline.max(now + SPAM_TIMEOUT));
        }
        lock(&self.spam).remove(&user_id);
    }

    /// Drops expired cooldowns and the spam counters that belong to them.
    ///
    /// Entries are otherwise only removed when the same user invokes the
    /// command again, so users who never come back would leak a map entry each.
    /// Returns the number of cooldown entries that were removed.
    pub fn prune_expired(&self, now: Instant) -> usize {
        let mut cooldowns = lock(&self.cooldowns);
        let before = cooldowns.len();
        cooldowns.retain(|_, deadline| *deadline > now);

        let mut spam = lock(&self.spam);
        spam.retain(|user_id, _| cooldowns.contains_key(user_id));

        before - cooldowns.len()
    }

    /// Registers the summary message of a `/fen` run so its buttons can be
    /// served later, keyed by the message they belong to.
    pub async fn open_run(
        &self,
        message_id: MessageId,
        channel_id: ChannelId,
        sent: Vec<String>,
    ) -> Result<()> {
        let sent = serde_json::to_string(&sent).wrap_err("Failed to serialize sent list")?;
        sqlx::query(
            "INSERT OR REPLACE INTO runs (message_id, channel_id, sent, failed, coming)
             VALUES (?, ?, ?, '[]', '[]')",
        )
        .bind(message_id.get() as i64)
        .bind(channel_id.get() as i64)
        .bind(sent)
        .execute(&self.pool)
        .await
        .wrap_err("Failed to store run")?;
        Ok(())
    }

    /// Stores the final outcome of a run once every DM has been attempted.
    pub async fn finish_run(
        &self,
        message_id: MessageId,
        sent: Vec<String>,
        failed: Vec<String>,
    ) -> Result<()> {
        let sent = serde_json::to_string(&sent).wrap_err("Failed to serialize sent list")?;
        let failed = serde_json::to_string(&failed).wrap_err("Failed to serialize failed list")?;
        sqlx::query("UPDATE runs SET sent = ?, failed = ? WHERE message_id = ?")
            .bind(sent)
            .bind(failed)
            .bind(message_id.get() as i64)
            .execute(&self.pool)
            .await
            .wrap_err("Failed to update run outcome")?;
        Ok(())
    }

    pub async fn run(&self, message_id: MessageId) -> Result<Option<Run>> {
        let row: Option<(i64, String, String, String)> = sqlx::query_as(
            "SELECT channel_id, sent, failed, coming FROM runs WHERE message_id = ?",
        )
        .bind(message_id.get() as i64)
        .fetch_optional(&self.pool)
        .await
        .wrap_err("Failed to load run")?;

        let Some((channel_id, sent, failed, coming)) = row else {
            return Ok(None);
        };

        let sent: Vec<String> =
            serde_json::from_str(&sent).wrap_err("Failed to deserialize sent list")?;
        let failed: Vec<String> =
            serde_json::from_str(&failed).wrap_err("Failed to deserialize failed list")?;
        let coming: Vec<StoredComing> =
            serde_json::from_str(&coming).wrap_err("Failed to deserialize coming list")?;

        Ok(Some(Run {
            channel_id: ChannelId::new(channel_id as u64),
            sent,
            failed,
            coming: coming.into_iter().map(Coming::from).collect(),
        }))
    }

    /// Records that `user_id` is coming, replacing any previous answer from the
    /// same user. Returns `false` when the run does not exist.
    pub async fn add_coming(
        &self,
        message_id: MessageId,
        user_id: UserId,
        tag: String,
        when: Option<String>,
    ) -> Result<bool> {
        let mut tx = self
            .pool
            .begin()
            .await
            .wrap_err("Failed to begin transaction")?;

        let row: Option<(String,)> = sqlx::query_as("SELECT coming FROM runs WHERE message_id = ?")
            .bind(message_id.get() as i64)
            .fetch_optional(&mut *tx)
            .await
            .wrap_err("Failed to load coming list")?;

        let Some((coming,)) = row else {
            return Ok(false);
        };

        let mut coming: Vec<StoredComing> =
            serde_json::from_str(&coming).wrap_err("Failed to deserialize coming list")?;

        let new_entry = StoredComing {
            user_id: user_id.get(),
            tag,
            when,
        };
        match coming
            .iter_mut()
            .find(|entry| entry.user_id == user_id.get())
        {
            Some(entry) => *entry = new_entry,
            None => coming.push(new_entry),
        }

        let coming = serde_json::to_string(&coming).wrap_err("Failed to serialize coming list")?;
        sqlx::query("UPDATE runs SET coming = ? WHERE message_id = ?")
            .bind(coming)
            .bind(message_id.get() as i64)
            .execute(&mut *tx)
            .await
            .wrap_err("Failed to update coming list")?;

        tx.commit().await.wrap_err("Failed to commit transaction")?;
        Ok(true)
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u64) -> UserId {
        UserId::new(id)
    }

    fn message(id: u64) -> MessageId {
        MessageId::new(id)
    }

    #[tokio::test]
    async fn allows_when_no_cooldown_exists() {
        let state = BotState::in_memory().await.unwrap();
        assert_eq!(
            state.check_cooldown(user(1), Instant::now()),
            Cooldown::Ready
        );
    }

    #[tokio::test]
    async fn reports_waiting_and_triggers_on_third_attempt() {
        let state = BotState::in_memory().await.unwrap();
        let now = Instant::now();
        state.start_cooldown(user(1), now);

        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(60)),
            Cooldown::Wait { minutes: 14 }
        );
        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(60)),
            Cooldown::Wait { minutes: 14 }
        );
        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(60)),
            Cooldown::SpamLimit
        );
    }

    #[tokio::test]
    async fn expired_cooldown_resets_spam_counter() {
        let state = BotState::in_memory().await.unwrap();
        let now = Instant::now();
        state.start_cooldown(user(1), now);

        let _ = state.check_cooldown(user(1), now + Duration::from_secs(60));
        let _ = state.check_cooldown(user(1), now + Duration::from_secs(60));

        let after_expiry = now + COOLDOWN_TIME + Duration::from_secs(1);
        assert_eq!(state.check_cooldown(user(1), after_expiry), Cooldown::Ready);

        state.start_cooldown(user(1), after_expiry);
        assert_eq!(
            state.check_cooldown(user(1), after_expiry + Duration::from_secs(60)),
            Cooldown::Wait { minutes: 14 }
        );
    }

    #[tokio::test]
    async fn spam_timeout_never_shortens_cooldown() {
        let state = BotState::in_memory().await.unwrap();
        let now = Instant::now();
        state.start_cooldown(user(1), now);
        state.apply_spam_timeout(user(1), now);

        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(10 * 60)),
            Cooldown::Wait { minutes: 5 }
        );
    }

    #[tokio::test]
    async fn spam_timeout_extends_short_cooldown() {
        let state = BotState::in_memory().await.unwrap();
        let now = Instant::now();
        let started = now.checked_sub(Duration::from_secs(14 * 60)).unwrap();
        state.start_cooldown(user(1), started);
        state.apply_spam_timeout(user(1), now);

        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(2 * 60)),
            Cooldown::Wait { minutes: 3 }
        );
    }

    #[tokio::test]
    async fn rejects_concurrent_runs_for_the_same_user() {
        let state = BotState::in_memory().await.unwrap();
        let first = state.try_begin_run(user(1)).expect("first run starts");
        assert!(state.try_begin_run(user(1)).is_none());
        assert!(state.try_begin_run(user(2)).is_some());

        drop(first);
        assert!(state.try_begin_run(user(1)).is_some());
    }

    #[tokio::test]
    async fn prune_removes_only_expired_cooldowns() {
        let state = BotState::in_memory().await.unwrap();
        let now = Instant::now();
        state.start_cooldown(user(1), now);
        state.start_cooldown(user(2), now);
        let _ = state.check_cooldown(user(1), now + Duration::from_secs(60));

        assert_eq!(state.prune_expired(now + Duration::from_secs(60)), 0);
        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(61)),
            Cooldown::Wait { minutes: 14 }
        );

        assert_eq!(
            state.prune_expired(now + COOLDOWN_TIME + Duration::from_secs(1)),
            2
        );
        assert_eq!(
            state.check_cooldown(user(1), now + COOLDOWN_TIME + Duration::from_secs(1)),
            Cooldown::Ready
        );
    }

    #[tokio::test]
    async fn coming_answers_are_deduplicated() {
        let state = BotState::in_memory().await.unwrap();
        state
            .open_run(message(1), ChannelId::new(2), vec!["pippo".into()])
            .await
            .unwrap();

        assert!(
            state
                .add_coming(message(1), user(3), "pippo".into(), Some("18:30".into()))
                .await
                .unwrap()
        );
        assert!(
            state
                .add_coming(message(1), user(3), "pippo".into(), None)
                .await
                .unwrap()
        );

        let run = state.run(message(1)).await.unwrap().expect("run exists");
        assert_eq!(run.coming.len(), 1);
        assert_eq!(run.coming[0].when, None);
    }

    #[tokio::test]
    async fn coming_on_unknown_run_is_rejected() {
        let state = BotState::in_memory().await.unwrap();
        assert!(
            !state
                .add_coming(message(1), user(3), "pippo".into(), None)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn runs_are_persisted_across_reopen() {
        let path = std::env::temp_dir().join(format!(
            "fenbot-test-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        {
            let state = BotState::open(&path).await.unwrap();
            state
                .open_run(message(1), ChannelId::new(2), vec!["pippo".into()])
                .await
                .unwrap();
            state
                .finish_run(message(1), vec!["pippo".into()], vec!["pluto".into()])
                .await
                .unwrap();
            state
                .add_coming(message(1), user(3), "pippo".into(), Some("18:30".into()))
                .await
                .unwrap();
        }

        let state = BotState::open(&path).await.unwrap();
        let run = state.run(message(1)).await.unwrap().expect("run persisted");
        assert_eq!(run.channel_id, ChannelId::new(2));
        assert_eq!(run.sent, vec!["pippo"]);
        assert_eq!(run.failed, vec!["pluto"]);
        assert_eq!(run.coming.len(), 1);
        assert_eq!(run.coming[0].when.as_deref(), Some("18:30"));

        drop(state);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }
}
