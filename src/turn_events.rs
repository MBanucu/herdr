//! Agent-owned typed turn events: per-pane tracker plus the exact
//! `agent prompt --wait` state machine for turn-event-capable panes.
//!
//! Three planes stay distinct: identity (`report-agent-session`), state
//! snapshot (`report-agent`), and turn events (`report-turn-event`). Turn
//! events carry a `turn_id` and share one monotonic `seq` space per source
//! with state reports. Idle is only reached via `turn_completed` (or the
//! initial state); `turn_blocked` is a sub-state of an open turn, and
//! `done` remains the completed-but-unseen snapshot status.

use std::collections::{HashMap, VecDeque};

use crate::api::schema::{
    AgentStatus, AgentTurnInfo, TurnBlockedKind, TurnEventKind, TurnEventRecord, TurnOutcome,
    TurnPhase,
};

pub(crate) const TURN_EVENT_RING_CAPACITY: usize = 64;

#[derive(Debug, Default)]
pub struct TurnEventTracker {
    capable_source: Option<String>,
    capable_agent: Option<String>,
    turn_id: Option<String>,
    phase: Option<TurnPhase>,
    blocked_kind: Option<TurnBlockedKind>,
    outcome: Option<TurnOutcome>,
    message: Option<String>,
    last_seq_by_source: HashMap<String, u64>,
    recent: VecDeque<TurnEventRecord>,
}

impl TurnEventTracker {
    pub fn declare_capability(&mut self, source: &str, agent: &str) {
        if self.capable_source.as_deref() != Some(source) && self.turn_id.is_some() {
            // A different reporter took the pane; the old turn is not its.
            self.turn_id = None;
            self.phase = None;
            self.blocked_kind = None;
            self.outcome = None;
            self.message = None;
        }
        self.capable_source = Some(source.to_string());
        self.capable_agent = Some(agent.to_string());
    }

    /// Accept one event. Stale or duplicate seq for the source is dropped
    /// idempotently (`false`); the caller must not emit it. Unknown-turn
    /// blocked/completed events are adopted, and a new `turn_started`
    /// supersedes whatever turn was open, so a waiter never wedges on
    /// imperfect reporter bookkeeping.
    pub fn apply(&mut self, record: TurnEventRecord) -> bool {
        if self
            .last_seq_by_source
            .get(&record.source)
            .is_some_and(|last| record.seq <= *last)
        {
            return false;
        }
        self.last_seq_by_source
            .insert(record.source.clone(), record.seq);
        self.declare_capability(&record.source, &record.agent);
        self.turn_id = Some(record.turn_id.clone());
        self.message = record.message.clone();
        match record.event {
            TurnEventKind::PromptAccepted => {
                self.phase = Some(TurnPhase::Accepted);
                self.blocked_kind = None;
                self.outcome = None;
            }
            TurnEventKind::TurnStarted | TurnEventKind::TurnResumed => {
                self.phase = Some(TurnPhase::Running);
                self.blocked_kind = None;
                self.outcome = None;
            }
            TurnEventKind::TurnBlocked => {
                self.phase = Some(TurnPhase::Blocked);
                self.blocked_kind = record.kind;
                self.outcome = None;
            }
            TurnEventKind::TurnCompleted => {
                self.phase = Some(TurnPhase::Completed);
                self.blocked_kind = None;
                self.outcome = record.outcome;
            }
        }
        self.recent.push_back(record);
        while self.recent.len() > TURN_EVENT_RING_CAPACITY {
            self.recent.pop_front();
        }
        true
    }

    pub fn info(&self) -> Option<AgentTurnInfo> {
        let source = self.capable_source.clone()?;
        Some(AgentTurnInfo {
            capable: true,
            last_seq: self.last_seq_by_source.get(&source).copied().unwrap_or(0),
            source,
            agent: self.capable_agent.clone().unwrap_or_default(),
            turn_id: self.turn_id.clone(),
            phase: self.phase,
            blocked_kind: self.blocked_kind,
            outcome: self.outcome,
            message: self.message.clone(),
        })
    }

    pub fn recent(&self) -> impl Iterator<Item = &TurnEventRecord> {
        self.recent.iter()
    }
}

/// Snapshot status implied by a turn event, used to keep the state plane
/// coherent with the turn plane under the shared seq.
pub(crate) fn implied_agent_state(event: TurnEventKind) -> crate::detect::AgentState {
    match event {
        TurnEventKind::PromptAccepted | TurnEventKind::TurnStarted | TurnEventKind::TurnResumed => {
            crate::detect::AgentState::Working
        }
        TurnEventKind::TurnBlocked => crate::detect::AgentState::Blocked,
        TurnEventKind::TurnCompleted => crate::detect::AgentState::Idle,
    }
}

/// What settled an exact prompt wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TurnWaitSettle {
    /// `turn_started`/`turn_resumed` when `--until` asks only for working.
    Working { turn_id: String },
    Blocked {
        turn_id: String,
        kind: Option<TurnBlockedKind>,
    },
    Completed {
        turn_id: String,
        outcome: Option<TurnOutcome>,
    },
}

/// Exact prompt-wait state machine. Only turn events with `seq > baseline`
/// count; state-snapshot flicker (working/idle/working) can never settle
/// it. `--until` mapping: empty (default) settles on blocked or completed;
/// `idle`/`done` settles on completed (any outcome, reported in the
/// result) and not on blocked; `blocked` settles on blocked, and a
/// completed turn still settles rather than timing out; `working` alone
/// settles as soon as the turn starts/resumes.
#[derive(Debug)]
pub(crate) struct TurnPromptWait {
    baseline_seq: u64,
    until: Vec<AgentStatus>,
    turn_id: Option<String>,
    submission_verified: bool,
}

impl TurnPromptWait {
    pub(crate) fn new(baseline_seq: u64, until: Vec<AgentStatus>) -> Self {
        Self {
            baseline_seq,
            until,
            turn_id: None,
            submission_verified: false,
        }
    }

    pub(crate) fn submission_verified(&self) -> bool {
        self.submission_verified
    }

    fn wants_blocked(&self) -> bool {
        self.until.is_empty() || self.until.contains(&AgentStatus::Blocked)
    }

    fn wants_working_only(&self) -> bool {
        self.until.contains(&AgentStatus::Working)
            && !self.until.iter().any(|status| {
                matches!(
                    status,
                    AgentStatus::Idle | AgentStatus::Done | AgentStatus::Blocked
                )
            })
    }

    pub(crate) fn observe(&mut self, record: &TurnEventRecord) -> Option<TurnWaitSettle> {
        if record.seq <= self.baseline_seq {
            return None;
        }
        match record.event {
            TurnEventKind::PromptAccepted => {
                // A queued prompt for a later turn does not steal the wait
                // once a turn is established.
                if self.turn_id.is_none() {
                    self.turn_id = Some(record.turn_id.clone());
                    self.submission_verified = true;
                }
                None
            }
            TurnEventKind::TurnStarted => {
                // A new turn supersedes: the prompt may have been folded
                // into it, and waiting on the old turn would wedge.
                self.turn_id = Some(record.turn_id.clone());
                self.submission_verified = true;
                self.wants_working_only().then(|| TurnWaitSettle::Working {
                    turn_id: record.turn_id.clone(),
                })
            }
            TurnEventKind::TurnResumed => {
                if self.turn_id.as_deref() == Some(record.turn_id.as_str())
                    || self.turn_id.is_none()
                {
                    self.turn_id = Some(record.turn_id.clone());
                    self.submission_verified = true;
                    if self.wants_working_only() {
                        return Some(TurnWaitSettle::Working {
                            turn_id: record.turn_id.clone(),
                        });
                    }
                }
                None
            }
            TurnEventKind::TurnBlocked => {
                if self.turn_id.is_some()
                    && self.turn_id.as_deref() != Some(record.turn_id.as_str())
                {
                    return None;
                }
                // Unknown-turn blocked is adopted: it proves submission and
                // must never wedge the waiter.
                self.turn_id = Some(record.turn_id.clone());
                self.submission_verified = true;
                self.wants_blocked().then(|| TurnWaitSettle::Blocked {
                    turn_id: record.turn_id.clone(),
                    kind: record.kind,
                })
            }
            TurnEventKind::TurnCompleted => {
                if self.turn_id.is_some()
                    && self.turn_id.as_deref() != Some(record.turn_id.as_str())
                {
                    return None;
                }
                self.turn_id = Some(record.turn_id.clone());
                self.submission_verified = true;
                Some(TurnWaitSettle::Completed {
                    turn_id: record.turn_id.clone(),
                    outcome: record.outcome,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(event: TurnEventKind, turn_id: &str, seq: u64) -> TurnEventRecord {
        TurnEventRecord {
            source: "freebuff".into(),
            agent: "freebuff".into(),
            event,
            turn_id: turn_id.into(),
            seq,
            kind: (event == TurnEventKind::TurnBlocked).then_some(TurnBlockedKind::Question),
            outcome: (event == TurnEventKind::TurnCompleted).then_some(TurnOutcome::Done),
            message: None,
        }
    }

    #[test]
    fn tracker_drops_stale_and_duplicate_seq_idempotently() {
        let mut tracker = TurnEventTracker::default();
        assert!(tracker.apply(record(TurnEventKind::TurnStarted, "t1", 5)));
        assert!(!tracker.apply(record(TurnEventKind::TurnCompleted, "t1", 5)));
        assert!(!tracker.apply(record(TurnEventKind::TurnCompleted, "t1", 3)));
        let info = tracker.info().unwrap();
        assert_eq!(info.phase, Some(TurnPhase::Running));
        assert_eq!(info.last_seq, 5);
        assert_eq!(tracker.recent().count(), 1);
    }

    #[test]
    fn tracker_adopts_unknown_turn_and_supersedes_on_new_start() {
        let mut tracker = TurnEventTracker::default();
        assert!(tracker.apply(record(TurnEventKind::TurnCompleted, "ghost", 1)));
        assert_eq!(tracker.info().unwrap().outcome, Some(TurnOutcome::Done));
        assert!(tracker.apply(record(TurnEventKind::TurnStarted, "t2", 2)));
        assert!(tracker.apply(record(TurnEventKind::TurnBlocked, "t2", 3)));
        let info = tracker.info().unwrap();
        assert_eq!(info.turn_id.as_deref(), Some("t2"));
        assert_eq!(info.phase, Some(TurnPhase::Blocked));
        assert_eq!(info.blocked_kind, Some(TurnBlockedKind::Question));
        assert!(tracker.apply(record(TurnEventKind::TurnResumed, "t2", 4)));
        assert_eq!(tracker.info().unwrap().phase, Some(TurnPhase::Running));
    }

    #[test]
    fn tracker_ring_buffer_keeps_last_64() {
        let mut tracker = TurnEventTracker::default();
        for seq in 1..=70 {
            assert!(tracker.apply(record(TurnEventKind::TurnStarted, "t", seq)));
        }
        assert_eq!(tracker.recent().count(), TURN_EVENT_RING_CAPACITY);
        assert_eq!(tracker.recent().next().unwrap().seq, 7);
    }

    #[test]
    fn capability_declaration_alone_exposes_info_with_zero_seq() {
        let mut tracker = TurnEventTracker::default();
        assert!(tracker.info().is_none());
        tracker.declare_capability("freebuff", "freebuff");
        let info = tracker.info().unwrap();
        assert!(info.capable);
        assert_eq!(info.last_seq, 0);
        assert_eq!(info.phase, None);
    }

    #[test]
    fn exact_wait_ignores_snapshot_flicker_and_settles_only_on_completed() {
        // Baseline seq 10 at submission. Snapshot flicker working -> idle ->
        // working is not even an input to this machine; only the typed
        // events below can settle it, and idle-looking gaps between them
        // (no event) settle nothing.
        let mut wait = TurnPromptWait::new(10, vec![]);
        assert_eq!(
            wait.observe(&record(TurnEventKind::TurnCompleted, "old", 10)),
            None,
            "seq at baseline is pre-submission"
        );
        assert!(!wait.submission_verified());
        assert_eq!(
            wait.observe(&record(TurnEventKind::PromptAccepted, "t1", 11)),
            None
        );
        assert!(wait.submission_verified());
        assert_eq!(
            wait.observe(&record(TurnEventKind::TurnStarted, "t1", 12)),
            None
        );
        // A completed event for some other turn does not settle this wait.
        assert_eq!(
            wait.observe(&record(TurnEventKind::TurnCompleted, "other", 13)),
            None
        );
        assert_eq!(
            wait.observe(&record(TurnEventKind::TurnCompleted, "t1", 14)),
            Some(TurnWaitSettle::Completed {
                turn_id: "t1".into(),
                outcome: Some(TurnOutcome::Done),
            })
        );
    }

    #[test]
    fn exact_wait_blocked_settles_by_default_but_not_for_idle_only() {
        let mut wait = TurnPromptWait::new(0, vec![]);
        wait.observe(&record(TurnEventKind::TurnStarted, "t1", 1));
        assert_eq!(
            wait.observe(&record(TurnEventKind::TurnBlocked, "t1", 2)),
            Some(TurnWaitSettle::Blocked {
                turn_id: "t1".into(),
                kind: Some(TurnBlockedKind::Question),
            })
        );

        let mut wait = TurnPromptWait::new(0, vec![AgentStatus::Idle, AgentStatus::Done]);
        wait.observe(&record(TurnEventKind::TurnStarted, "t1", 1));
        assert_eq!(
            wait.observe(&record(TurnEventKind::TurnBlocked, "t1", 2)),
            None
        );
        assert!(matches!(
            wait.observe(&record(TurnEventKind::TurnCompleted, "t1", 3)),
            Some(TurnWaitSettle::Completed { .. })
        ));
    }

    #[test]
    fn exact_wait_unknown_turn_terminal_events_never_wedge() {
        let mut wait = TurnPromptWait::new(0, vec![AgentStatus::Blocked]);
        // No started ever arrives; completed still settles (terminal).
        assert!(matches!(
            wait.observe(&record(TurnEventKind::TurnCompleted, "ghost", 1)),
            Some(TurnWaitSettle::Completed { .. })
        ));
        assert!(wait.submission_verified());

        let mut wait = TurnPromptWait::new(0, vec![]);
        assert!(matches!(
            wait.observe(&record(TurnEventKind::TurnBlocked, "ghost", 1)),
            Some(TurnWaitSettle::Blocked { .. })
        ));
    }

    #[test]
    fn exact_wait_working_only_settles_on_start() {
        let mut wait = TurnPromptWait::new(0, vec![AgentStatus::Working]);
        assert_eq!(
            wait.observe(&record(TurnEventKind::PromptAccepted, "t1", 1)),
            None
        );
        assert_eq!(
            wait.observe(&record(TurnEventKind::TurnStarted, "t1", 2)),
            Some(TurnWaitSettle::Working {
                turn_id: "t1".into()
            })
        );
    }
}
