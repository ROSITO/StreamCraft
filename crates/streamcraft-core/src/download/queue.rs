use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use tokio::sync::{Mutex, Notify};
use tracing::warn;
use uuid::Uuid;

use crate::media::models::{DownloadJob, DownloadState};
use crate::store::jobs::DownloadJobStore;

#[derive(Default)]
pub struct DownloadQueue {
    inner: Mutex<Inner>,
    notify: Notify,
    store: Option<std::sync::Mutex<DownloadJobStore>>,
}

#[derive(Default)]
struct Inner {
    jobs: HashMap<Uuid, DownloadJob>,
    order: Vec<Uuid>,
    meters: HashMap<Uuid, Meter>,
}

/// Per-run speed sampler (not persisted).
struct Meter {
    at: Instant,
    bytes: u64,
    ema: f64,
    start_progress: f64,
}

/// Download part of a job's progress bar tops out here (assembly takes the rest).
const DOWNLOAD_PROGRESS_MAX: f64 = 0.95;
/// Time constant of the speed moving average.
const SPEED_TAU_SECS: f64 = 2.0;

/// Exponential moving average step over `dt` seconds (time-constant `SPEED_TAU_SECS`).
pub fn ema_step(prev: f64, instant: f64, dt: f64) -> f64 {
    if prev <= 0.0 {
        return instant;
    }
    let alpha = 1.0 - (-dt / SPEED_TAU_SECS).exp();
    prev + alpha * (instant - prev)
}

/// Seconds left, extrapolating bytes-per-progress observed this run. `None` until
/// enough progress has been seen or while the speed is ~0.
pub fn eta_secs(session_bytes: u64, progress_gained: f64, progress_now: f64, speed_bps: f64) -> Option<u64> {
    if speed_bps < 1.0 || progress_gained < 0.005 {
        return None;
    }
    let bytes_per_progress = session_bytes as f64 / progress_gained;
    let remaining = (DOWNLOAD_PROGRESS_MAX - progress_now).max(0.0) * bytes_per_progress;
    Some((remaining / speed_bps).ceil() as u64)
}

impl DownloadQueue {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Queue backed by a persistent store: previously saved jobs are reloaded.
    /// Jobs that were running or waiting come back Paused so nothing hits the
    /// network until the user resumes; completed segments in `.parts` are reused.
    pub fn with_store(store: DownloadJobStore) -> Arc<Self> {
        let mut inner = Inner::default();
        match store.load_all() {
            Ok(jobs) => {
                for mut job in jobs {
                    if matches!(
                        job.state,
                        DownloadState::Queued | DownloadState::Downloading | DownloadState::Assembling
                    ) {
                        job.state = DownloadState::Paused;
                    }
                    job.speed_bps = 0.0;
                    job.eta_secs = None;
                    inner.order.push(job.id);
                    inner.jobs.insert(job.id, job);
                }
            }
            Err(e) => warn!(error = %e, "could not reload saved download jobs"),
        }
        Arc::new(Self {
            inner: Mutex::new(inner),
            notify: Notify::new(),
            store: Some(std::sync::Mutex::new(store)),
        })
    }

    /// Mirror the job into the store; finished (Completed/Cancelled) jobs are dropped from it.
    fn persist(&self, job: &DownloadJob) {
        let Some(store) = &self.store else { return };
        let Ok(store) = store.lock() else { return };
        let r = match job.state {
            DownloadState::Completed | DownloadState::Cancelled => store.delete(job.id),
            _ => store.save(job),
        };
        if let Err(e) = r {
            warn!(error = %e, job_id = %job.id, "could not persist download job");
        }
    }

    fn forget(&self, id: Uuid) {
        if let Some(Ok(store)) = self.store.as_ref().map(|s| s.lock())
            && let Err(e) = store.delete(id)
        {
            warn!(error = %e, job_id = %id, "could not delete stored job");
        }
    }

    pub async fn enqueue(&self, job: DownloadJob) -> Uuid {
        let id = job.id;
        let mut g = self.inner.lock().await;
        self.persist(&job);
        g.order.push(id);
        g.jobs.insert(id, job);
        self.notify.notify_waiters();
        id
    }

    pub async fn update_state(&self, id: Uuid, state: DownloadState, progress: Option<f64>, err: Option<String>) {
        let mut g = self.inner.lock().await;
        if let Some(job) = g.jobs.get_mut(&id) {
            // Cancelled/Paused are sticky: only resume() / request_assemble() leave
            // them, so a late progress update can't revive a stopped job.
            if matches!(job.state, DownloadState::Cancelled | DownloadState::Paused) {
                return;
            }
            let changed = job.state != state;
            job.state = state;
            if let Some(p) = progress {
                job.progress = p;
            }
            if err.is_some() {
                job.error_message = err;
            }
            if state != DownloadState::Downloading {
                job.speed_bps = 0.0;
                job.eta_secs = None;
            }
            job.updated_at = Utc::now();
            if changed {
                self.persist(job);
            }
        }
    }

    pub async fn set_destination(&self, id: Uuid, path: std::path::PathBuf) {
        let mut g = self.inner.lock().await;
        if let Some(job) = g.jobs.get_mut(&id) {
            job.destination = Some(path);
            job.updated_at = Utc::now();
        }
    }

    /// Feed the total bytes fetched so far in this run; updates speed (EMA) and ETA.
    pub async fn record_bytes(&self, id: Uuid, total: u64) {
        self.record_bytes_at(id, total, Instant::now()).await;
    }

    pub async fn record_bytes_at(&self, id: Uuid, total: u64, now: Instant) {
        let mut g = self.inner.lock().await;
        let Inner { jobs, meters, .. } = &mut *g;
        let Some(job) = jobs.get_mut(&id) else { return };
        if job.state != DownloadState::Downloading {
            return;
        }
        let m = meters.entry(id).or_insert(Meter {
            at: now,
            bytes: 0,
            ema: 0.0,
            start_progress: job.progress,
        });
        let dt = now.saturating_duration_since(m.at).as_secs_f64();
        if dt > 0.0 {
            let instant = total.saturating_sub(m.bytes) as f64 / dt;
            m.ema = ema_step(m.ema, instant, dt);
            m.at = now;
            m.bytes = total;
        }
        job.bytes_done = total;
        job.speed_bps = m.ema;
        job.eta_secs = eta_secs(total, job.progress - m.start_progress, job.progress, m.ema);
    }

    pub async fn is_cancelled(&self, id: Uuid) -> bool {
        self.inner
            .lock()
            .await
            .jobs
            .get(&id)
            .is_some_and(|j| j.state == DownloadState::Cancelled)
    }

    /// True when the user cancelled or paused the job (the worker must stop).
    pub async fn is_stopped(&self, id: Uuid) -> bool {
        self.inner
            .lock()
            .await
            .jobs
            .get(&id)
            .is_some_and(|j| matches!(j.state, DownloadState::Cancelled | DownloadState::Paused))
    }

    /// Resolves once the job is cancelled or paused.
    // ponytail: 250 ms poll, switch to a per-job CancellationToken if latency matters.
    pub async fn stopped(&self, id: Uuid) {
        while !self.is_stopped(id).await {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }

    pub async fn get(&self, id: Uuid) -> Option<DownloadJob> {
        self.inner.lock().await.jobs.get(&id).cloned()
    }

    pub async fn list(&self) -> Vec<DownloadJob> {
        let g = self.inner.lock().await;
        g.order
            .iter()
            .filter_map(|id| g.jobs.get(id).cloned())
            .collect()
    }

    pub async fn remove(&self, id: Uuid) -> bool {
        let mut g = self.inner.lock().await;
        let Some(job) = g.jobs.get(&id) else {
            return false;
        };
        match job.state {
            DownloadState::Queued | DownloadState::Downloading | DownloadState::Assembling => return false,
            _ => {}
        }
        g.jobs.remove(&id);
        g.order.retain(|x| *x != id);
        g.meters.remove(&id);
        self.forget(id);
        true
    }

    pub async fn cancel(&self, id: Uuid) -> bool {
        let mut g = self.inner.lock().await;
        if let Some(job) = g.jobs.get_mut(&id) {
            if matches!(
                job.state,
                DownloadState::Queued | DownloadState::Downloading | DownloadState::Assembling | DownloadState::Paused
            ) {
                job.state = DownloadState::Cancelled;
                job.speed_bps = 0.0;
                job.eta_secs = None;
                job.updated_at = Utc::now();
                self.persist(job);
                return true;
            }
        }
        false
    }

    /// Stop in-flight requests but keep the parts; `resume()` continues it.
    pub async fn pause(&self, id: Uuid) -> bool {
        let mut g = self.inner.lock().await;
        let Inner { jobs, meters, .. } = &mut *g;
        if let Some(job) = jobs.get_mut(&id) {
            if matches!(job.state, DownloadState::Queued | DownloadState::Downloading) {
                job.state = DownloadState::Paused;
                job.speed_bps = 0.0;
                job.eta_secs = None;
                job.updated_at = Utc::now();
                meters.remove(&id);
                self.persist(job);
                return true;
            }
        }
        false
    }

    /// Reprendre un job paused/cancelled/failed → Queued (segments déjà présents sont sautés).
    pub async fn resume(&self, id: Uuid) -> bool {
        let mut g = self.inner.lock().await;
        if let Some(job) = g.jobs.get_mut(&id) {
            if matches!(
                job.state,
                DownloadState::Paused | DownloadState::Cancelled | DownloadState::Failed | DownloadState::Queued
            ) {
                job.state = DownloadState::Queued;
                job.assemble_only = false;
                job.error_message = None;
                job.updated_at = Utc::now();
                self.persist(job);
                drop(g);
                self.notify.notify_waiters();
                return true;
            }
        }
        false
    }

    /// Assembler les segments déjà téléchargés sans re-download.
    pub async fn request_assemble(&self, id: Uuid) -> bool {
        let mut g = self.inner.lock().await;
        if let Some(job) = g.jobs.get_mut(&id) {
            if matches!(
                job.state,
                DownloadState::Paused | DownloadState::Cancelled | DownloadState::Failed | DownloadState::Queued
            ) {
                job.assemble_only = true;
                job.state = DownloadState::Queued;
                job.error_message = None;
                job.updated_at = Utc::now();
                self.persist(job);
                drop(g);
                self.notify.notify_waiters();
                return true;
            }
        }
        false
    }

    /// Atomically take the first Queued job (flipped to Downloading under the lock),
    /// so concurrent workers can never run the same job twice.
    pub async fn claim_next(&self) -> Option<Uuid> {
        let mut g = self.inner.lock().await;
        let id = g
            .order
            .iter()
            .copied()
            .find(|id| g.jobs.get(id).is_some_and(|j| j.state == DownloadState::Queued))?;
        g.meters.remove(&id);
        let job = g.jobs.get_mut(&id)?;
        job.state = DownloadState::Downloading;
        job.updated_at = Utc::now();
        self.persist(job);
        Some(id)
    }

    pub async fn next_queued(&self) -> Option<DownloadJob> {
        let g = self.inner.lock().await;
        g.order
            .iter()
            .filter_map(|id| g.jobs.get(id))
            .find(|j| j.state == DownloadState::Queued)
            .cloned()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::media::models::{DetectedMedia, ManifestKind, MediaProtection, MediaVariant};
    use crate::store::jobs::DownloadJobStore;
    use url::Url;

    pub(crate) fn job() -> DownloadJob {
        let url = Url::parse("https://example.com/a.m3u8").unwrap();
        let variant = MediaVariant::new(url.clone());
        let now = Utc::now();
        DownloadJob {
            id: Uuid::new_v4(),
            media: DetectedMedia {
                id: Uuid::new_v4(),
                source_url: url,
                kind: ManifestKind::Hls,
                protection: MediaProtection::None,
                suggested_title: None,
                page_url: None,
                variants: vec![variant.clone()],
                preferred_variant_id: None,
                audio_tracks: vec![],
                subtitle_tracks: vec![],
                is_vod: true,
                segment_count: None,
                duration_seconds: None,
                content_length: None,
                observed_at: now,
            },
            selected_variant: variant,
            selected_audio: None,
            selected_subtitle: None,
            state: DownloadState::Queued,
            destination: None,
            progress: 0.0,
            error_message: None,
            export_metadata: None,
            cookie_header: None,
            referer: None,
            assemble_only: false,
            bytes_done: 0,
            speed_bps: 0.0,
            eta_secs: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn concurrent_claims_take_a_job_once() {
        let q = DownloadQueue::new();
        let id = q.enqueue(job()).await;
        let (a, b) = tokio::join!(q.claim_next(), q.claim_next());
        assert_eq!([a, b].iter().filter(|c| **c == Some(id)).count(), 1);
        assert!(a.is_none() || b.is_none());
        assert_eq!(q.get(id).await.unwrap().state, DownloadState::Downloading);
    }

    #[tokio::test]
    async fn pause_then_resume() {
        let q = DownloadQueue::new();
        let id = q.enqueue(job()).await;
        assert_eq!(q.claim_next().await, Some(id));
        assert!(q.pause(id).await);
        assert!(q.is_stopped(id).await && !q.is_cancelled(id).await);
        // a late progress update must not revive it
        q.update_state(id, DownloadState::Downloading, Some(0.5), None).await;
        assert_eq!(q.get(id).await.unwrap().state, DownloadState::Paused);
        assert!(q.claim_next().await.is_none());
        assert!(q.resume(id).await);
        assert_eq!(q.claim_next().await, Some(id));
        let other = q.enqueue(job()).await;
        assert!(q.pause(other).await, "queued job can be paused");
    }

    #[tokio::test]
    async fn reload_restores_jobs_as_paused() {
        let dir = std::env::temp_dir().join(format!("sc-q-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("jobs.sqlite");
        let (running, done, failed);
        {
            let q = DownloadQueue::with_store(DownloadJobStore::open(path.clone()).unwrap());
            running = q.enqueue(job()).await;
            done = q.enqueue(job()).await;
            failed = q.enqueue(job()).await;
            q.update_state(running, DownloadState::Downloading, Some(0.3), None).await;
            q.update_state(done, DownloadState::Completed, Some(1.0), None).await;
            q.update_state(failed, DownloadState::Failed, None, Some("boom".into())).await;
        }
        let q = DownloadQueue::with_store(DownloadJobStore::open(path).unwrap());
        let jobs = q.list().await;
        assert_eq!(jobs.len(), 2, "completed job is not persisted");
        let r = q.get(running).await.unwrap();
        assert_eq!(r.state, DownloadState::Paused);
        assert!((r.progress - 0.3).abs() < 1e-9 || r.progress == 0.0);
        assert_eq!(q.get(failed).await.unwrap().state, DownloadState::Failed);
        assert!(q.get(done).await.is_none());
        assert!(q.resume(running).await);
        assert_eq!(q.claim_next().await, Some(running));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ema_and_eta_math() {
        assert_eq!(ema_step(0.0, 100.0, 1.0), 100.0);
        // a long gap converges to the instant value, a short one barely moves
        assert!((ema_step(100.0, 200.0, 20.0) - 200.0).abs() < 1.0);
        let small = ema_step(100.0, 200.0, 0.1);
        assert!(small > 100.0 && small < 110.0);
        // 10 MB for 25% progress at 1 MB/s: 70% left = 28 MB -> 28 s
        assert_eq!(eta_secs(10_000_000, 0.25, 0.25, 1_000_000.0), Some(28));
        assert_eq!(eta_secs(10_000_000, 0.001, 0.001, 1_000_000.0), None);
        assert_eq!(eta_secs(10_000_000, 0.25, 0.25, 0.0), None);
    }

    #[tokio::test]
    async fn record_bytes_sets_speed() {
        let q = DownloadQueue::new();
        let id = q.enqueue(job()).await;
        q.claim_next().await;
        let t0 = Instant::now();
        q.record_bytes_at(id, 0, t0).await;
        q.update_state(id, DownloadState::Downloading, Some(0.1), None).await;
        q.record_bytes_at(id, 2_000_000, t0 + std::time::Duration::from_secs(2)).await;
        let j = q.get(id).await.unwrap();
        assert!((j.speed_bps - 1_000_000.0).abs() < 1.0);
        assert_eq!(j.bytes_done, 2_000_000);
        assert!(j.eta_secs.is_some());
    }
}
