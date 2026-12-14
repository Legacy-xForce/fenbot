use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serenity::model::id::{ChannelId, MessageId, UserId};

pub const COOLDOWN_TIME: Duration = Duration::from_secs(15 * 60);
pub const SPAM_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long the buttons and lists of a finished `/fen` stay usable.
pub const RUN_TTL: Duration = Duration::from_secs(15 * 60);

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
    pub started_at: Instant,
}

#[derive(Default)]
pub struct BotState {
    cooldowns: Mutex<HashMap<UserId, Instant>>,
    spam: Mutex<HashMap<UserId, u32>>,
    in_flight: Mutex<HashSet<UserId>>,
    runs: Mutex<HashMap<MessageId, Run>>,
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
    pub fn open_run(&self, message_id: MessageId, channel_id: ChannelId, sent: Vec<String>) {
        lock(&self.runs).insert(
            message_id,
            Run {
                channel_id,
                sent,
                failed: Vec::new(),
                coming: Vec::new(),
                started_at: Instant::now(),
            },
        );
    }

    /// Stores the final outcome of a run once every DM has been attempted.
    pub fn finish_run(&self, message_id: MessageId, sent: Vec<String>, failed: Vec<String>) {
        if let Some(run) = lock(&self.runs).get_mut(&message_id) {
            run.sent = sent;
            run.failed = failed;
        }
    }

    pub fn run(&self, message_id: MessageId) -> Option<Run> {
        lock(&self.runs).get(&message_id).cloned()
    }

    /// Records that `user_id` is coming, replacing any previous answer from the
    /// same user. Returns `false` when the run has already expired.
    pub fn add_coming(
        &self,
        message_id: MessageId,
        user_id: UserId,
        tag: String,
        when: Option<String>,
    ) -> bool {
        let mut runs = lock(&self.runs);
        let Some(run) = runs.get_mut(&message_id) else {
            return false;
        };

        match run
            .coming
            .iter_mut()
            .find(|coming| coming.user_id == user_id)
        {
            Some(entry) => {
                entry.tag = tag;
                entry.when = when;
            }
            None => run.coming.push(Coming { user_id, tag, when }),
        }
        true
    }

    pub fn remove_run(&self, message_id: MessageId) {
        lock(&self.runs).remove(&message_id);
    }

    /// Drops runs whose buttons are past their lifetime. Returns how many were
    /// removed.
    pub fn prune_runs(&self, now: Instant) -> usize {
        let mut runs = lock(&self.runs);
        let before = runs.len();
        runs.retain(|_, run| now.saturating_duration_since(run.started_at) < RUN_TTL);
        before - runs.len()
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

    #[test]
    fn allows_when_no_cooldown_exists() {
        let state = BotState::default();
        assert_eq!(
            state.check_cooldown(user(1), Instant::now()),
            Cooldown::Ready
        );
    }

    #[test]
    fn reports_waiting_and_triggers_on_third_attempt() {
        let state = BotState::default();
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

    #[test]
    fn expired_cooldown_resets_spam_counter() {
        let state = BotState::default();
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

    #[test]
    fn spam_timeout_never_shortens_cooldown() {
        let state = BotState::default();
        let now = Instant::now();
        state.start_cooldown(user(1), now);
        state.apply_spam_timeout(user(1), now);

        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(10 * 60)),
            Cooldown::Wait { minutes: 5 }
        );
    }

    #[test]
    fn spam_timeout_extends_short_cooldown() {
        let state = BotState::default();
        let now = Instant::now();
        let started = now.checked_sub(Duration::from_secs(14 * 60)).unwrap();
        state.start_cooldown(user(1), started);
        state.apply_spam_timeout(user(1), now);

        assert_eq!(
            state.check_cooldown(user(1), now + Duration::from_secs(2 * 60)),
            Cooldown::Wait { minutes: 3 }
        );
    }

    #[test]
    fn rejects_concurrent_runs_for_the_same_user() {
        let state = BotState::default();
        let first = state.try_begin_run(user(1)).expect("first run starts");
        assert!(state.try_begin_run(user(1)).is_none());
        assert!(state.try_begin_run(user(2)).is_some());

        drop(first);
        assert!(state.try_begin_run(user(1)).is_some());
    }

    #[test]
    fn prune_removes_only_expired_cooldowns() {
        let state = BotState::default();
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

    fn message(id: u64) -> MessageId {
        MessageId::new(id)
    }

    #[test]
    fn coming_answers_are_deduplicated() {
        let state = BotState::default();
        state.open_run(message(1), ChannelId::new(2), vec!["pippo".into()]);

        assert!(state.add_coming(message(1), user(3), "pippo".into(), Some("18:30".into())));
        assert!(state.add_coming(message(1), user(3), "pippo".into(), None));

        let run = state.run(message(1)).expect("run exists");
        assert_eq!(run.coming.len(), 1);
        assert_eq!(run.coming[0].when, None);
    }

    #[test]
    fn coming_on_unknown_run_is_rejected() {
        let state = BotState::default();
        assert!(!state.add_coming(message(1), user(3), "pippo".into(), None));
    }

    #[test]
    fn prune_removes_expired_runs() {
        let state = BotState::default();
        state.open_run(message(1), ChannelId::new(2), Vec::new());

        assert_eq!(state.prune_runs(Instant::now()), 0);
        assert_eq!(
            state.prune_runs(Instant::now() + RUN_TTL + Duration::from_secs(1)),
            1
        );
        assert!(state.run(message(1)).is_none());
    }
}
