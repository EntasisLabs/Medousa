//! Durable, per-parent report windows. Only IDs and outcomes live here. The
//! transcript already owns the worker text. A NULL arrival is a replay fence.
use super::*;
use crate::agent_messaging::{terminal_event_body, terminal_message};
use medousa_types::wake::WakeSource;
use serde_json::{Value, json};

const REPORT_SIZE: usize = 5;
const REPORT_DELAY_MS: i64 = 60_000;

pub(crate) struct WorkerReport {
    pub profile: String,
    pub session: String,
    pub parent: String,
    pub work_id: String,
    pub outcome: &'static str,
    /// Only the last worker supplies the whole-cohort receipt and counts.
    pub terminal: Option<(String, Value)>,
}

impl Message {
    pub(in crate::agent_messaging) fn accepts_in_turn(
        &self,
        execution: &str,
        owner_turn: &str,
        ordinary_only: bool,
    ) -> bool {
        if self.worker_progress() {
            return self
                .origin_turn
                .as_deref()
                .is_some_and(|id| id == execution || id == owner_turn);
        }
        // A quiet recovery reading its inbox must not consume the final
        // visible handoff. Leave that receipt queued for a foreground callback.
        if self.wake_source.as_deref() == Some("worker_result")
            && let Some(origin) = &self.origin_turn
        {
            return !ordinary_only && origin == execution && execution == owner_turn;
        }
        !ordinary_only || self.wake_source.is_none()
    }

    pub(in crate::agent_messaging) fn worker_progress(&self) -> bool {
        self.wake_source.as_deref() == Some("worker_result")
            && self.source_turn.starts_with("worker-progress:")
            && self.origin_turn.is_some()
            && !self.remote_inbound
    }
}

impl MessageStore {
    pub(in crate::agent_messaging) fn record_report(
        &self,
        report: WorkerReport,
        now: i64,
    ) -> Result<Option<Message>> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let WorkerReport {
            profile,
            session,
            parent,
            work_id,
            outcome,
            terminal,
        } = report;
        let added = tx.execute(
            "INSERT INTO worker_reports(profile, session, parent, work_id, outcome, arrived)
             VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT DO NOTHING",
            params![profile, session, parent, work_id, outcome, now],
        )?;
        if added == 0 {
            // A crash between inbox commit and worker acknowledgement can
            // change which worker settles last on recovery. Only the final
            // receipt itself proves we have already sent that final wake.
            let Some((revision, _)) = &terminal else {
                return Ok(None);
            };
            let sent: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_messages WHERE profile_id=?1 AND source_session=?2
                 AND source_turn=?3 AND json_extract(payload,'$.origin_turn')=?4
                 AND json_extract(payload,'$.wake_source')='worker_result')",
                params![profile,session,revision,parent], |row| row.get(0),
            )?;
            if sent {
                return Ok(None);
            }
        }
        let count: usize = tx.query_row(
            "SELECT count(*) FROM worker_reports WHERE profile=?1 AND session=?2 AND parent=?3 AND arrived IS NOT NULL",
            params![profile, session, parent], |row| row.get(0),
        )?;
        let message = if terminal.is_some() || count >= REPORT_SIZE {
            Some(Self::flush_reports(
                &tx, &profile, &session, &parent, terminal,
            )?)
        } else {
            None
        };
        tx.commit()?;
        Ok(message)
    }

    /// Resolve the oldest deadline from durable state, including after restart.
    /// Return the next deadline so the inbox can wake between polling ticks.
    pub(in crate::agent_messaging) fn flush_due_reports(&self, now: i64) -> Result<Option<i64>> {
        let mut db = self.connection()?;
        loop {
            let next = db
                .query_row(
                    "SELECT profile,session,parent,arrived FROM worker_reports
                 WHERE arrived IS NOT NULL ORDER BY arrived LIMIT 1",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    },
                )
                .optional()?;
            let Some((profile, session, parent, oldest)) = next else {
                return Ok(None);
            };
            let deadline = oldest + REPORT_DELAY_MS;
            if deadline > now {
                return Ok(Some(deadline));
            }
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            // The fifth worker or the final receipt may have won the race.
            let still_due: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM worker_reports WHERE profile=?1 AND session=?2 AND parent=?3 AND arrived<=?4)",
                params![profile,session,parent,now-REPORT_DELAY_MS], |row| row.get(0),
            )?;
            if still_due {
                Self::flush_reports(&tx, &profile, &session, &parent, None)?;
            }
            tx.commit()?;
        }
    }

    fn flush_reports(
        tx: &Transaction<'_>,
        profile: &str,
        session: &str,
        parent: &str,
        terminal: Option<(String, Value)>,
    ) -> Result<Message> {
        let mut query = tx.prepare(
            "SELECT work_id,outcome FROM worker_reports WHERE profile=?1 AND session=?2 AND parent=?3
             AND arrived IS NOT NULL ORDER BY rowid",
        )?;
        let reports = query
            .query_map(params![profile, session, parent], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let (receipt, mut summary) = if let Some(value) = terminal {
            value
        } else {
            let key = Sha256::digest(serde_json::to_vec(&(parent, &reports))?);
            (format!("worker-progress:{key:x}"), json!({"final":false}))
        };
        summary["reports"] = Value::Array(
            reports
                .iter()
                .map(|(id, status)| json!({"work_id":id,"status":status}))
                .collect(),
        );
        let preview = summary.to_string();
        let body = terminal_event_body(&receipt, &preview, preview.len());
        let mut message = terminal_message(
            profile,
            session,
            session,
            &receipt,
            body,
            WakeSource::WorkerResult,
        );
        message.origin_turn = Some(parent.to_owned());
        // Inbox admission and clearing the window must commit together.
        let message = Self::enqueue_in(tx, message, "terminal_worker_result", None)?;
        tx.execute("UPDATE worker_reports SET arrived=NULL WHERE profile=?1 AND session=?2 AND parent=?3 AND arrived IS NOT NULL",
            params![profile,session,parent])?;
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_messaging::message_prompt;

    fn report(index: usize, last: bool) -> WorkerReport {
        WorkerReport {
            profile: "user:alice".into(),
            session: "chat".into(),
            parent: "turn".into(),
            work_id: format!("work-{index}"),
            outcome: match index {
                2 => "failed",
                4 => "cancelled",
                _ => "completed",
            },
            terminal: last.then(|| {
                (
                    "worker-batch:final".into(),
                    json!({"final": true, "batch": {"total": index}}),
                )
            }),
        }
    }

    fn summary(message: &Message) -> Value {
        let body: Value = serde_json::from_str(&message.body).unwrap();
        assert_eq!(body["truncated"], false);
        serde_json::from_str(body["result_preview"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn fifty_completions_send_nine_quiet_batches_and_one_final_without_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let store = MessageStore::new(dir.path().join("inbox.sqlite3"));
        let mut reported = Vec::new();
        for index in 1..=50 {
            let message = store
                .record_report(report(index, index == 50), 100)
                .unwrap();
            assert!(
                store
                    .record_report(report(index, index == 50), 101)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(message.is_some(), index % 5 == 0);
            let Some(message) = message else { continue };
            let batch = summary(&message);
            assert_eq!(batch["final"], index == 50);
            assert_eq!(message.worker_progress(), index != 50);
            assert_eq!(message.accepts_in_turn("turn", "turn", true), index != 50);
            assert!(!message.accepts_in_turn("other", "other", true));
            if index < 50 {
                assert!(message_prompt(&message).contains("Finish silently"));
                assert!(!message.accepts_in_turn("other", "other", false));
                assert!(message.accepts_in_turn("callback", "turn", true));
            } else {
                assert!(!message.accepts_in_turn("callback", "turn", false));
                assert!(message.accepts_in_turn("turn", "turn", false));
                assert_eq!(batch["batch"]["total"], 50);
                assert!(message_prompt(&message).contains("worker_evidence"));
            }
            if index == 5 {
                assert_eq!(batch["reports"][1]["status"], "failed");
                assert_eq!(batch["reports"][3]["status"], "cancelled");
            }
            for worker in batch["reports"].as_array().unwrap() {
                reported.push(worker["work_id"].as_str().unwrap().to_owned());
            }
        }
        assert_eq!(
            reported,
            (1..=50).map(|i| format!("work-{i}")).collect::<Vec<_>>()
        );
        assert_eq!(store.pending().unwrap().len(), 10);
        assert_eq!(store.flush_due_reports(99_999).unwrap(), None);
    }

    #[test]
    fn oldest_deadline_survives_restart_and_final_flushes_tail_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox.sqlite3");
        let store = MessageStore::new(path.clone());
        store.record_report(report(1, false), 1000).unwrap();
        store.record_report(report(2, false), 59000).unwrap();
        let store = MessageStore::new(path);
        assert_eq!(store.flush_due_reports(60999).unwrap(), Some(61000));
        assert!(store.pending().unwrap().is_empty());
        assert_eq!(store.flush_due_reports(61000).unwrap(), None);
        let due = store.inbox("user:alice", "chat", "turn").unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(summary(&due[0])["reports"].as_array().unwrap().len(), 2);
        assert_eq!(store.flush_due_reports(70000).unwrap(), None);
        assert!(store.pending().unwrap().is_empty());
        store.record_report(report(3, false), 72000).unwrap();
        assert_eq!(store.flush_due_reports(72000).unwrap(), Some(132000));
        let last = store
            .record_report(report(4, true), 73000)
            .unwrap()
            .unwrap();
        let tail = summary(&last);
        assert_eq!(tail["reports"].as_array().unwrap().len(), 2);
        assert_eq!(tail["reports"][0]["work_id"], "work-3");
        assert_eq!(tail["reports"][1]["work_id"], "work-4");
        assert_eq!(store.flush_due_reports(150000).unwrap(), None);
    }

    #[test]
    fn same_worker_id_never_crosses_owner_session_or_turn() {
        let dir = tempfile::tempdir().unwrap();
        let store = MessageStore::new(dir.path().join("inbox.sqlite3"));
        for idx in 0..4 {
            let mut r = report(1, false);
            match idx {
                1 => r.session = "another".into(),
                2 => r.profile = "user:bob".into(),
                3 => r.parent = "another".into(),
                _ => (),
            }
            store.record_report(r, 0).unwrap();
        }
        assert_eq!(store.flush_due_reports(60000).unwrap(), None);
        let due = store.pending().unwrap();
        assert_eq!(due.len(), 4);
        for item in due {
            let msg = store.get(&item.id).unwrap().unwrap();
            assert_eq!(summary(&msg)["reports"].as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn failed_admission_keeps_window_and_reordered_recovery_preserves_final() {
        let dir = tempfile::tempdir().unwrap();
        let store = MessageStore::new(dir.path().join("inbox.sqlite3"));
        for i in 1..=4 {
            store.record_report(report(i, false), 0).unwrap();
        }
        let db = store.connection().unwrap();
        db.execute_batch("CREATE TRIGGER fail_queue BEFORE INSERT ON agent_messages BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
        assert!(store.record_report(report(5, false), 1).is_err());
        assert!(store.flush_due_reports(60000).is_err());
        db.execute_batch("DROP TRIGGER fail_queue").unwrap();
        let batch = store.record_report(report(5, false), 2).unwrap().unwrap();
        assert_eq!(summary(&batch)["reports"].as_array().unwrap().len(), 5);
        let last = store.record_report(report(5, true), 3).unwrap().unwrap();
        assert_eq!(summary(&last)["reports"], json!([]));
        assert!(store.record_report(report(5, true), 4).unwrap().is_none());
        assert_eq!(store.pending().unwrap().len(), 2);
    }

    #[test]
    fn timer_racing_fifth_completion_reports_each_id_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = MessageStore::new(dir.path().join("inbox.sqlite3"));
        for i in 1..=4 {
            store.record_report(report(i, false), 0).unwrap();
        }
        std::thread::scope(|scope| {
            scope.spawn(|| store.flush_due_reports(60000).unwrap());
            scope.spawn(|| store.record_report(report(5, false), 60000).unwrap());
        });
        store.record_report(report(6, true), 60001).unwrap();
        let inbox = store.inbox("user:alice", "chat", "turn").unwrap();
        assert_eq!(inbox.len(), 2);
        let mut ids = Vec::new();
        for msg in inbox {
            for worker in summary(&msg)["reports"].as_array().unwrap() {
                ids.push(worker["work_id"].as_str().unwrap().to_owned());
            }
        }
        assert_eq!(
            ids,
            (1..=6).map(|i| format!("work-{i}")).collect::<Vec<_>>()
        );
    }
}
