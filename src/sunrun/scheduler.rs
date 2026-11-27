use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::core::client::MiniProgramClient;
use crate::storage::AppStorage;

use super::models::{
    JobState, PendingRunJob, RunCompletedResult, RunPlan, RunRoute, RunTask, TrackSummary,
};
use super::service::{complete_run, prepare_run};
use super::track::summarize_run_plan;
use super::window::assert_runnable_selection;

#[derive(Debug, Clone)]
pub enum SchedulerEvent {
    JobsUpdated(Vec<PendingRunJob>),
    Completed(RunCompletedResult),
    Failed { reason: String },
}

pub fn identity_fingerprint(school_code: &str, stu_number: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{school_code}\0{stu_number}").as_bytes());
    hex::encode(hasher.finalize())
}

mod hex {
    pub fn encode(bytes: impl AsRef<[u8]>) -> String {
        bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[derive(Clone)]
pub struct LocalRunScheduler {
    client: MiniProgramClient,
    storage: AppStorage,
    jobs: Arc<Mutex<Vec<PendingRunJob>>>,
    events_tx: mpsc::UnboundedSender<SchedulerEvent>,
}

impl LocalRunScheduler {
    pub fn new(
        client: MiniProgramClient,
        storage: AppStorage,
        events_tx: mpsc::UnboundedSender<SchedulerEvent>,
    ) -> Self {
        let initial = storage.load_pending_runs();
        Self {
            client,
            storage,
            jobs: Arc::new(Mutex::new(initial)),
            events_tx,
        }
    }

    pub fn current_jobs(&self, school_code: &str, stu_number: &str) -> Vec<PendingRunJob> {
        let fp = identity_fingerprint(school_code, stu_number);
        let guard = self.jobs.lock().unwrap();
        guard
            .iter()
            .filter(|j| j.identity_fingerprint == fp)
            .cloned()
            .collect()
    }

    pub fn restore_pending_jobs(&self) {
        let list = {
            let guard = self.jobs.lock().unwrap();
            guard.clone()
        };
        for job in list {
            self.spawn_job_timer(job);
        }
    }

    pub async fn start_and_schedule(
        &self,
        token: &str,
        stu_number: &str,
        school_code: &str,
        task: RunTask,
        route: Option<RunRoute>,
        plan: RunPlan,
    ) -> Result<PendingRunJob, String> {
        let now = Utc::now();
        assert_runnable_selection(&task, route.as_ref(), now, Some(plan.duration_seconds))
            .map_err(|e| e.0)?;

        let fp = identity_fingerprint(school_code, stu_number);
        {
            let guard = self.jobs.lock().unwrap();
            if guard.iter().any(|j| j.identity_fingerprint == fp) {
                return Err("当前账号已有进行中的跑步任务，请等待完成后再试".into());
            }
        }

        let summary: TrackSummary = summarize_run_plan(route.as_ref(), &plan)?;
        let (session, _) = prepare_run(
            &self.client,
            token,
            stu_number,
            school_code,
            &task,
            route.as_ref(),
            &plan,
        )
        .await?;

        let scheduled_at =
            session.run_started_at + chrono::Duration::seconds(plan.duration_seconds);
        let job = PendingRunJob {
            job_id: Uuid::new_v4().to_string(),
            identity_fingerprint: fp,
            state: JobState::Delayed,
            scheduled_at,
            track: summary,
            token: token.to_string(),
            stu_number: stu_number.to_string(),
            school_code: school_code.to_string(),
            task,
            route,
            plan,
            session,
        };

        {
            let mut guard = self.jobs.lock().unwrap();
            guard.push(job.clone());
            let _ = self.storage.save_pending_runs(&guard);
            let _ = self.events_tx.send(SchedulerEvent::JobsUpdated(guard.clone()));
        }

        self.spawn_job_timer(job.clone());
        Ok(job)
    }

    fn spawn_job_timer(&self, job: PendingRunJob) {
        let scheduler = self.clone();
        tokio::spawn(async move {
            let now = Utc::now();
            if job.scheduled_at > now {
                let wait = (job.scheduled_at - now)
                    .to_std()
                    .unwrap_or(Duration::from_secs(1));
                tokio::time::sleep(wait).await;
            }

            scheduler.set_job_state(&job.job_id, JobState::Active);

            let mut last_err = String::new();
            let mut completed_summary = None;
            for attempt in 0..3 {
                if attempt > 0 {
                    let backoff = Duration::from_secs(5 * (1 << (attempt - 1)));
                    tokio::time::sleep(backoff).await;
                }
                match complete_run(
                    &scheduler.client,
                    &job.token,
                    &job.stu_number,
                    &job.school_code,
                    &job.task,
                    job.route.as_ref(),
                    &job.plan,
                    &job.session,
                )
                .await
                {
                    Ok(summary) => {
                        completed_summary = Some(summary);
                        break;
                    }
                    Err(err) => {
                        last_err = err;
                    }
                }
            }

            scheduler.remove_job(&job.job_id);
            if let Some(track) = completed_summary {
                let _ = scheduler.events_tx.send(SchedulerEvent::Completed(
                    RunCompletedResult {
                        job_id: job.job_id,
                        scantron_id: job.session.scantron_id,
                        track,
                    },
                ));
            } else {
                let _ = scheduler.events_tx.send(SchedulerEvent::Failed {
                    reason: if last_err.is_empty() {
                        "延迟任务处理失败".into()
                    } else {
                        last_err
                    },
                });
            }
        });
    }

    fn set_job_state(&self, job_id: &str, state: JobState) {
        let mut guard = self.jobs.lock().unwrap();
        if let Some(job) = guard.iter_mut().find(|j| j.job_id == job_id) {
            job.state = state;
            let _ = self.storage.save_pending_runs(&guard);
            let _ = self.events_tx.send(SchedulerEvent::JobsUpdated(guard.clone()));
        }
    }

    fn remove_job(&self, job_id: &str) {
        let mut guard = self.jobs.lock().unwrap();
        guard.retain(|j| j.job_id != job_id);
        let _ = self.storage.save_pending_runs(&guard);
        let _ = self.events_tx.send(SchedulerEvent::JobsUpdated(guard.clone()));
    }
}

pub fn format_remaining_seconds(scheduled_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (scheduled_at - now).num_seconds().max(0);
    format!("{:02}:{:02}", secs / 60, secs % 60)
}
