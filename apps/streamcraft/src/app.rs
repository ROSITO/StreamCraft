use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use egui::{RichText, Sense};
use streamcraft_core::download::queue::DownloadQueue;
use streamcraft_core::store::jobs::DownloadJobStore;
use streamcraft_core::download::service::{DownloadService, JobCredentials};
use streamcraft_core::media::cdn_gate::{
    needs_player_unlock, pick_capture, same_stream_family,
};
use streamcraft_core::media::heuristics::MediaURLHeuristics;
use streamcraft_core::media::models::{DetectedMedia, DownloadJob, DownloadState};
use streamcraft_core::session::SessionCredentialSnapshot;
use streamcraft_core::store::bookmarks::BookmarkStore;
use streamcraft_core::store::prefs::AppPreferences;
use streamcraft_ffmpeg::FFmpegPaths;
use uuid::Uuid;

use crate::brand;
use crate::browser::{BrowserMessage, EmbeddedBrowser};
use crate::extras::{self, ViaCall};
use crate::detect::{self, IngestInput};
use crate::panels::{batch_sheet, bookmarks, detected, download_sheet, history, queue, settings, sync_sheet};
use streamcraft_core::store::history::DownloadHistoryStore;
use crate::panels::bookmarks::BookmarksUi;
use crate::panels::download_sheet::DownloadSheet;
use crate::roles;
use crate::sidebar::{self, NavTab};
use crate::theme::{self, ACCENT, BG, MUTED};

enum AppEvent {
    Detected(DetectedMedia),
    Status(String),
    Jobs(Vec<DownloadJob>),
    /// Queue state changed: start workers if slots are free.
    Pump,
    /// Probe result for the sync sheet's file.
    SyncTiming(std::path::PathBuf, Option<streamcraft_ffmpeg::MediaStreamTiming>),
    /// A sync operation finished (message for the sheet).
    SyncDone(std::path::PathBuf, String),
    /// FFmpeg install progress line.
    FfmpegProgress(String),
    /// FFmpeg install finished: resolved source, or the error.
    FfmpegInstalled(Result<String, String>),
}

pub struct StreamCraftApp {
    tab: NavTab,
    sidebar_expanded: bool,
    brand_icon: egui::TextureHandle,
    url_input: String,
    prefs: AppPreferences,
    detected: Vec<DetectedMedia>,
    /// When each Detected card first appeared (slide-in animation, Rescan count).
    detected_at: HashMap<String, Instant>,
    /// Rescan clicked at this instant; result shown once the page had time to answer.
    rescan_started: Option<Instant>,
    /// Result shown in the Rescan button for a moment: (until, label, color).
    rescan_flash: Option<(Instant, String, egui::Color32)>,
    seen_urls: HashSet<String>,
    auto_enqueued: HashSet<String>,
    queue: Arc<DownloadQueue>,
    active_workers: Arc<AtomicUsize>,
    jobs_cache: Vec<DownloadJob>,
    status_line: String,
    ffmpeg_ok: bool,
    ffmpeg_source: String,
    /// Some(progress line) while the on-demand FFmpeg install runs.
    ffmpeg_installing: Option<String>,
    browser: Option<EmbeddedBrowser>,
    browser_tx: Option<std::sync::mpsc::Sender<BrowserMessage>>,
    browser_rx: Option<std::sync::mpsc::Receiver<BrowserMessage>>,
    event_tx: std::sync::mpsc::Sender<AppEvent>,
    event_rx: std::sync::mpsc::Receiver<AppEvent>,
    rt: tokio::runtime::Runtime,
    roles_count: usize,
    last_browser_bounds: Option<egui::Rect>,
    /// Frames left during which bounds are resent after the browser reappears.
    rebound_frames: u8,
    page_url: Option<String>,
    page_title: Option<String>,
    cookie_snapshot: SessionCredentialSnapshot,
    sheet: Option<DownloadSheet>,
    sync: Option<sync_sheet::SyncSheet>,
    pending_navigate: Option<String>,
    bookmarks: BookmarkStore,
    bookmarks_ui: BookmarksUi,
    /// Previous nav tab — reload favorites from disk when entering Favorites.
    prev_tab: NavTab,
    // extras: via-app bridge, update banner, completion notifications
    via_rx: std::sync::mpsc::Receiver<ViaCall>,
    via_fetch: Option<(tokio::sync::oneshot::Sender<streamcraft_core::agent::via_app::ViaAppResponse>, Option<std::time::Instant>)>,
    update_rx: std::sync::mpsc::Receiver<(String, String)>,
    update: Option<(String, String)>,
    notify_queue: Vec<(String, bool)>,
    history: DownloadHistoryStore,
    history_ui: history::HistoryUi,
    batch: Option<batch_sheet::BatchSheet>,
}

impl StreamCraftApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(target_os = "macos")]
        crate::macos_dock_icon::ensure_applied();

        let prefs = AppPreferences::load();
        let _ = std::fs::create_dir_all(&prefs.export_dir);
        let (ffmpeg_ok, ffmpeg_source) = match FFmpegPaths::resolve() {
            Ok(p) => (true, short_source(&p.source)),
            Err(_) => (false, "missing".into()),
        };
        let roles_count = roles::streamcraft_roles().len();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");

        let (btx, brx) = std::sync::mpsc::channel();
        let (etx, erx) = std::sync::mpsc::channel();
        // Agent / smoke: STREAMCRAFT_START_URL=https://… opens after webview create.
        let start_url = std::env::var("STREAMCRAFT_START_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let (vtx, via_rx) = std::sync::mpsc::channel();
        let (utx, update_rx) = std::sync::mpsc::channel();
        rt.spawn(extras::run_via_app_server(vtx, cc.egui_ctx.clone()));
        rt.spawn(async move {
            if let Some(u) = extras::check_update().await {
                let _ = utx.send(u);
            }
        });

        Self {
            tab: NavTab::Browse,
            sidebar_expanded: true,
            brand_icon: brand::load_sidebar_texture(&cc.egui_ctx),
            url_input: start_url.clone().unwrap_or_default(),
            prefs,
            detected: Vec::new(),
            detected_at: HashMap::new(),
            rescan_started: None,
            rescan_flash: None,
            seen_urls: HashSet::new(),
            auto_enqueued: HashSet::new(),
            // Jobs saved by a previous run come back Paused.
            queue: match DownloadJobStore::open_default() {
                Ok(store) => DownloadQueue::with_store(store),
                Err(e) => {
                    tracing::warn!(error = %e, "job store unavailable: queue won't survive restarts");
                    DownloadQueue::new()
                }
            },
            active_workers: Arc::new(AtomicUsize::new(0)),
            jobs_cache: Vec::new(),
            status_line: if ffmpeg_ok {
                format!("Ready | FFmpeg {ffmpeg_source}")
            } else {
                "FFmpeg missing — run ./scripts/fetch-ffmpeg.sh".into()
            },
            ffmpeg_ok,
            ffmpeg_source,
            ffmpeg_installing: None,
            browser: None,
            browser_tx: Some(btx),
            browser_rx: Some(brx),
            event_tx: etx,
            event_rx: erx,
            rt,
            roles_count,
            last_browser_bounds: None,
            rebound_frames: 0,
            page_url: None,
            page_title: None,
            cookie_snapshot: SessionCredentialSnapshot::empty(),
            sheet: None,
            sync: None,
            pending_navigate: start_url,
            bookmarks: BookmarkStore::load(),
            bookmarks_ui: BookmarksUi::default(),
            prev_tab: NavTab::Browse,
            via_rx,
            via_fetch: None,
            update_rx,
            update: None,
            notify_queue: Vec::new(),
            history: DownloadHistoryStore::load(),
            history_ui: history::HistoryUi::default(),
            batch: None,
        }
    }

    fn current_page_url(&self) -> String {
        self.page_url
            .clone()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| self.url_input.trim().to_string())
    }

    fn toggle_current_bookmark(&mut self) {
        let url = self.current_page_url();
        if url.is_empty() {
            self.status_line = "Open a page before starring".into();
            return;
        }
        let title = self.page_title.clone().unwrap_or_default();
        match self.bookmarks.toggle(title, url) {
            Ok(true) => self.status_line = "Added to favorites".into(),
            Ok(false) => self.status_line = "Removed from favorites".into(),
            Err(e) => self.status_line = format!("Favorite failed: {e}"),
        }
    }

    fn history_step(&mut self, back: bool) {
        if let Some(b) = &self.browser {
            if let Err(e) = b.history_step(back) {
                self.status_line = format!("Navigation failed: {e}");
            }
        }
    }

    fn open_bookmark_url(&mut self, url: String) {
        self.url_input = url;
        self.tab = NavTab::Browse;
        self.navigate();
    }

    fn ensure_browser(&mut self, frame: &eframe::Frame, bounds: egui::Rect) {
        if self.browser.is_some() {
            return;
        }
        let Some(tx) = self.browser_tx.clone() else {
            return;
        };
        match EmbeddedBrowser::create(frame, tx, bounds, self.prefs.block_redirects) {
            Ok(b) => {
                self.browser = Some(b);
                self.status_line = "In-app browser ready".into();
                if let Some(url) = self.pending_navigate.take() {
                    if let Some(browser) = &self.browser {
                        let _ = browser.navigate(&url);
                        self.status_line = format!("Loading {url}");
                    }
                }
            }
            Err(e) => {
                self.status_line = format!("Browser failed: {e}");
            }
        }
    }

    fn sync_browser_surface(&mut self, frame: &eframe::Frame, bounds: egui::Rect, show: bool) {
        if show {
            self.ensure_browser(frame, bounds);
        }
        let Some(browser) = &self.browser else {
            return;
        };
        let visible = show && self.sheet.is_none() && self.sync.is_none();
        let _ = browser.set_visible(visible);
        if !visible {
            // Re-showing a GTK child can reset its size (Linux, maybe a frame
            // later): resend bounds for a few frames once it is back.
            self.rebound_frames = 3;
        }
        if visible && (self.rebound_frames > 0 || self.last_browser_bounds != Some(bounds)) {
            let _ = browser.set_bounds(bounds);
            self.last_browser_bounds = Some(bounds);
            self.rebound_frames = self.rebound_frames.saturating_sub(1);
        }
    }

    fn navigate(&mut self) {
        let mut url = self.url_input.trim().to_string();
        if url.is_empty() {
            self.status_line = "Enter a URL first".into();
            return;
        }
        if !url.contains("://") {
            url = format!("https://{url}");
            self.url_input = url.clone();
        }
        if let Ok(parsed) = url::Url::parse(&url) {
            if MediaURLHeuristics::looks_like_media(&parsed, None) {
                self.enqueue_media_url();
                return;
            }
        }
        if let Some(browser) = &self.browser {
            match browser.navigate(&url) {
                Ok(()) => {
                    self.page_url = Some(url.clone());
                    self.status_line = format!("Loading {url}");
                }
                Err(e) => self.status_line = format!("Navigate failed: {e}"),
            }
        } else {
            self.pending_navigate = Some(url);
            self.status_line = "Starting browser…".into();
        }
    }

    fn enqueue_media_url(&mut self) {
        let raw = self.url_input.trim().to_string();
        if raw.is_empty() {
            self.status_line = "Paste a .m3u8 / .mpd / .mp4 URL".into();
            return;
        }
        let drm_gate = self.prefs.drm_gate;
        let tx = self.event_tx.clone();
        self.status_line = "Resolving media…".into();
        self.rt.spawn(async move {
            match detect::resolve_direct_url(&raw, drm_gate).await {
                Ok(media) => {
                    let _ = tx.send(AppEvent::Detected(media));
                    let _ = tx.send(AppEvent::Status("Media resolved — pick Download".into()));
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::Status(format!("Resolve failed: {e}")));
                }
            }
        });
    }

    fn open_download_sheet(&mut self, media: DetectedMedia) {
        self.sheet = Some(DownloadSheet::new(media, &self.prefs));
        if let Some(browser) = &self.browser {
            let _ = browser.set_visible(false);
        }
    }

    fn start_download_from_sheet(&mut self) {
        let Some(sheet) = self.sheet.take() else {
            return;
        };
        let media = sheet.media;
        let metadata = Some(sheet.metadata);
        let variant = sheet.variant_id;
        let audio = sheet.audio_id;
        let subtitle = sheet.subtitle_id;
        let prefs = self.prefs.clone();
        let q = self.queue.clone();
        let cookie = self
            .cookie_snapshot
            .cookie_header_for(&media.source_url);
        let referer = media
            .page_url
            .as_ref()
            .map(|u| u.to_string())
            .or_else(|| self.page_url.clone());
        let tx = self.event_tx.clone();
        self.status_line = format!("Downloading {}", media.source_url);
        self.tab = NavTab::Queue;
        self.rt.spawn(async move {
            let service = DownloadService::with_queue(prefs.clone(), q.clone());
            match service
                .enqueue_media(
                    media,
                    metadata,
                    variant,
                    audio,
                    subtitle,
                    JobCredentials {
                        cookie_header: cookie,
                        referer,
                    },
                )
                .await
            {
                Ok(_) => {
                    let _ = tx.send(AppEvent::Pump);
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::Status(format!("Enqueue failed: {e}")));
                }
            }
        });
    }

    fn spawn_ingest(&mut self, url: String, mime: Option<String>, source: Option<String>, page: Option<String>) {
        if !self.seen_urls.insert(url.clone()) {
            return;
        }
        tracing::debug!(%url, source = source.as_deref().unwrap_or("-"), "ingest candidate");
        let input = IngestInput {
            url,
            mime,
            source,
            page,
            page_title: self.page_title.clone(),
            fallback_page_url: self.page_url.clone(),
            drm_gate: self.prefs.drm_gate,
        };
        let tx = self.event_tx.clone();
        self.rt.spawn(async move {
            if let Some(media) = detect::ingest_candidate(input).await {
                tracing::info!(url = %media.source_url, "Detected");
                let _ = tx.send(AppEvent::Detected(media));
            }
        });
    }

    fn refresh_cookies(&mut self) {
        if let Some(browser) = &self.browser {
            self.cookie_snapshot = browser.cookie_snapshot(self.page_url.as_deref());
        }
    }

    fn drain_browser(&mut self) {
        // Native all-frames handler first (Swift/Tauri), then JS queue / ipc fallback.
        let mut msgs: Vec<_> = if let Some(browser) = &self.browser {
            let m = browser.take_pending_media();
            browser.drain_queue();
            m
        } else {
            Vec::new()
        };
        if let Some(rx) = &self.browser_rx {
            while let Ok(msg) = rx.try_recv() {
                msgs.push(msg);
            }
        }
        for msg in msgs {
            match msg {
                BrowserMessage::Title(t) => {
                    self.page_title = Some(t.clone());
                    self.status_line = t;
                }
                BrowserMessage::PageUrl(u) => {
                    // Keep the bar on the page actually shown (links, Back/Forward).
                    self.url_input = u.clone();
                    self.page_url = Some(u);
                    self.refresh_cookies();
                }
                BrowserMessage::Candidate {
                    url,
                    mime,
                    source,
                    page,
                } => {
                    self.spawn_ingest(url, mime, source, page);
                }
                BrowserMessage::Error(e) => self.status_line = e,
                BrowserMessage::Loaded => {
                    if let Some((_, loaded)) = &mut self.via_fetch {
                        loaded.get_or_insert_with(std::time::Instant::now);
                    }
                }
            }
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                AppEvent::Detected(mut media) => {
                    if self
                        .detected
                        .iter()
                        .any(|m| m.source_url == media.source_url)
                    {
                        continue;
                    }
                    // Same CDN stream seen twice: keep the best capture (never audio-only
                    // over video) carrying the player's `gk` unlock.
                    if let Some(idx) = self.detected.iter().position(|m| {
                        same_stream_family(&m.source_url, &media.source_url)
                    }) {
                        let old = self.detected.remove(idx);
                        let (keep, changed) = pick_capture(old, media);
                        if !changed {
                            self.detected.insert(idx, keep);
                            continue;
                        }
                        media = keep;
                    }
                    let locked = needs_player_unlock(&media.source_url);
                    let auto = self.prefs.should_auto_enqueue(media.kind) && !locked;
                    let empty_hls = media.kind == streamcraft_core::ManifestKind::Hls
                        && media.segment_count == Some(0);
                    let key = media.source_url.as_str().to_string();
                    self.detected.insert(0, media.clone());
                    self.detected_at.insert(key.clone(), Instant::now());
                    self.status_line = if locked {
                        format!(
                            "Detected HLS master (waiting player unlock) — {}",
                            media
                                .suggested_title
                                .clone()
                                .unwrap_or_else(|| media.source_url.to_string())
                        )
                    } else {
                        format!(
                            "Detected {} — {}",
                            detect::kind_label(media.kind),
                            media
                                .suggested_title
                                .clone()
                                .unwrap_or_else(|| media.source_url.to_string())
                        )
                    };
                    self.refresh_cookies();
                    if auto && !empty_hls && self.auto_enqueued.insert(key) {
                        if self.prefs.ask_quality || self.sheet.is_none() {
                            self.open_download_sheet(media);
                        }
                    }
                }
                AppEvent::Status(s) => self.status_line = s,
                AppEvent::Jobs(jobs) => {
                    for j in &jobs {
                        let done = matches!(j.state, DownloadState::Completed | DownloadState::Failed);
                        let was_running = self.jobs_cache.iter().any(|o| o.id == j.id && o.state != j.state);
                        if done && was_running {
                            self.notify_queue.push((j.title(), j.state == DownloadState::Completed));
                        }
                    }
                    self.jobs_cache = jobs;
                    // Self-heals a job enqueued while every worker was exiting.
                    if self.jobs_cache.iter().any(|j| j.state == DownloadState::Queued) {
                        self.pump();
                    }
                }
                AppEvent::Pump => self.pump(),
                AppEvent::FfmpegProgress(m) => self.ffmpeg_installing = Some(m),
                AppEvent::FfmpegInstalled(r) => {
                    self.ffmpeg_installing = None;
                    match r {
                        Ok(source) => {
                            self.ffmpeg_ok = true;
                            self.ffmpeg_source = short_source(&source);
                            self.status_line = "FFmpeg installé".into();
                        }
                        Err(e) => self.status_line = format!("Installation FFmpeg échouée : {e}"),
                    }
                }
                AppEvent::SyncTiming(path, timing) => {
                    if let Some(s) = self.sync.as_mut().filter(|s| s.path == path) {
                        s.timing = timing;
                    }
                }
                AppEvent::SyncDone(path, msg) => {
                    self.status_line = msg.clone();
                    if let Some(s) = self.sync.as_mut().filter(|s| s.path == path) {
                        s.busy = false;
                        s.status = Some(msg);
                        self.probe_sync(path);
                    }
                }
            }
        }
    }

    /// Scheduler: top up workers to `max_concurrent_jobs` (re-read each call). Each worker
    /// claims jobs atomically until none are queued, then exits.
    fn pump(&mut self) {
        let max = self.prefs.max_concurrent_jobs.max(1);
        while self.active_workers.load(Ordering::SeqCst) < max {
            self.active_workers.fetch_add(1, Ordering::SeqCst);
            let q = self.queue.clone();
            let prefs = self.prefs.clone();
            let tx = self.event_tx.clone();
            let active = self.active_workers.clone();
            self.rt.spawn(async move {
                let svc = DownloadService::with_queue(prefs, q.clone());
                while let Some(id) = q.claim_next().await {
                    let msg = match svc.run_job(id).await {
                        Ok(_) => "Download completed".to_string(),
                        Err(e) if e == "paused" => "Paused".to_string(),
                        Err(e) => {
                            tracing::error!(error = %e, job_id = %id, "download failed");
                            format!("Failed: {e}")
                        }
                    };
                    let _ = tx.send(AppEvent::Status(msg));
                }
                active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }

    /// User clicked "Installer FFmpeg": download + verify in the background.
    fn install_ffmpeg(&mut self) {
        self.ffmpeg_installing = Some("Préparation…".into());
        let tx = self.event_tx.clone();
        self.rt.spawn(async move {
            let ptx = tx.clone();
            let r = streamcraft_ffmpeg::install::install(move |m: &str| {
                let _ = ptx.send(AppEvent::FfmpegProgress(m.to_string()));
            })
            .await;
            let _ = tx.send(AppEvent::FfmpegInstalled(
                r.map(|p| p.source).map_err(|e| e.to_string()),
            ));
        });
    }

    fn probe_sync(&self, path: std::path::PathBuf) {
        let tx = self.event_tx.clone();
        self.rt.spawn(async move {
            let timing = match streamcraft_ffmpeg::FFmpegPaths::resolve() {
                Ok(ff) => ff.probe_stream_timing(&path).await.ok(),
                Err(_) => None,
            };
            let _ = tx.send(AppEvent::SyncTiming(path, timing));
        });
    }

    fn run_sync(&mut self, op: sync_sheet::SyncOp) {
        use streamcraft_core::assemble::av_sync;
        let Some(sheet) = self.sync.as_mut() else {
            return;
        };
        sheet.busy = true;
        sheet.status = Some("Traitement…".into());
        let path = sheet.path.clone();
        let tx = self.event_tx.clone();
        self.rt.spawn(async move {
            let msg = match streamcraft_ffmpeg::FFmpegPaths::resolve() {
                Err(e) => format!("FFmpeg introuvable : {e}"),
                Ok(ff) => {
                    let r = match op {
                        sync_sheet::SyncOp::PlayerAlign => av_sync::realign_like_player(&ff, &path).await,
                        sync_sheet::SyncOp::Drift(lead) => {
                            av_sync::correct_av_drift(&ff, &path, Some(lead)).await
                        }
                        sync_sheet::SyncOp::Shift(s) => {
                            av_sync::apply_manual_audio_shift(&ff, &path, s).await
                        }
                        sync_sheet::SyncOp::Auto => av_sync::repair_av_sync(&ff, &path).await,
                    };
                    match r {
                        Ok(res) => res.user_message(),
                        Err(e) => format!("Échec : {e}"),
                    }
                }
            };
            let _ = tx.send(AppEvent::SyncDone(path, msg));
        });
    }

    fn drain_extras(&mut self, ctx: &egui::Context) {
        use streamcraft_core::agent::via_app::{ViaAppRequest, ViaAppResponse};
        for (title, ok) in self.notify_queue.drain(..) {
            if ok {
                extras::notify("Download finished", &title);
            } else {
                extras::notify("Download failed", &title);
            }
            if !ctx.input(|i| i.focused) {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Informational,
                ));
            }
        }
        if let Ok(u) = self.update_rx.try_recv() {
            self.update = Some(u);
        }
        while let Ok((req, reply)) = self.via_rx.try_recv() {
            let is_open = matches!(req, ViaAppRequest::Open { .. });
            match req {
                ViaAppRequest::Open { url } | ViaAppRequest::Fetch { url } if url.starts_with("http") => {
                    self.tab = NavTab::Browse;
                    self.url_input = url.clone();
                    self.navigate();
                    if is_open {
                        let _ = reply.send(ViaAppResponse::Opened { url });
                    } else {
                        self.via_fetch = Some((reply, None));
                    }
                }
                _ => {
                    let _ = reply.send(ViaAppResponse::Pong);
                }
            }
        }
        // Fetch: 1.5 s after the load finished (let scripts settle), grab the HTML.
        let ready = matches!(&self.via_fetch, Some((tx, Some(t))) if !tx.is_closed()
            && t.elapsed() >= std::time::Duration::from_millis(1500));
        if matches!(&self.via_fetch, Some((tx, _)) if tx.is_closed()) {
            self.via_fetch = None;
        }
        if ready {
            let (reply, _) = self.via_fetch.take().expect("checked");
            let reply = std::sync::Mutex::new(Some(reply));
            let fallback = self.current_page_url();
            let js = "({html: document.documentElement.outerHTML, title: document.title, url: location.href})";
            let sent = self.browser.as_ref().map(|b| {
                b.eval_json(js, move |json| {
                    let resp = match serde_json::from_str::<serde_json::Value>(&json) {
                        Ok(v) => ViaAppResponse::Html {
                            url: v["url"].as_str().unwrap_or(&fallback).to_string(),
                            html: v["html"].as_str().unwrap_or("").to_string(),
                            title: v["title"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
                        },
                        Err(e) => ViaAppResponse::Error { message: format!("page capture: {e}") },
                    };
                    if let Some(tx) = reply.lock().ok().and_then(|mut g| g.take()) {
                        let _ = tx.send(resp);
                    }
                })
            });
            if !matches!(sent, Some(Ok(()))) {
                tracing::warn!("via-app fetch: webview eval failed");
            }
        }
    }

    fn poll_jobs(&mut self) {
        let q = self.queue.clone();
        let tx = self.event_tx.clone();
        self.rt.spawn(async move {
            let jobs = q.list().await;
            let _ = tx.send(AppEvent::Jobs(jobs));
        });
    }

    fn run_batch(&mut self) {
        let Some(sheet) = self.batch.as_mut() else { return };
        let urls = streamcraft_core::agent::batch::parse(&sheet.text);
        let part = streamcraft_core::agent::batch::partition(&urls);
        let mut rows: Vec<(String, batch_sheet::LineStatus)> = part
            .pages
            .iter()
            .map(|u| {
                (
                    u.to_string(),
                    batch_sheet::LineStatus::Failed("page URL: open it in Browse".into()),
                )
            })
            .collect();
        rows.extend(
            part.media
                .iter()
                .map(|u| (u.to_string(), batch_sheet::LineStatus::Pending)),
        );
        let n_pages = part.pages.len();
        *sheet.lines.lock().unwrap() = rows;
        for (i, url) in part.media.iter().enumerate() {
            let idx = n_pages + i;
            let (lines, raw) = (sheet.lines.clone(), url.to_string());
            let (prefs, q, tx) = (self.prefs.clone(), self.queue.clone(), self.event_tx.clone());
            let cookie = self.cookie_snapshot.cookie_header_for(url);
            self.rt.spawn(async move {
                let res = match detect::resolve_direct_url(&raw, prefs.drm_gate).await {
                    Ok(media) => {
                        let svc = DownloadService::with_queue(prefs, q);
                        svc.enqueue_media(
                            media,
                            None,
                            None,
                            None,
                            None,
                            JobCredentials { cookie_header: cookie, referer: None },
                        )
                        .await
                        .map(|_| ())
                    }
                    Err(e) => Err(e),
                };
                lines.lock().unwrap()[idx].1 = match res {
                    Ok(()) => batch_sheet::LineStatus::Queued,
                    Err(e) => batch_sheet::LineStatus::Failed(e),
                };
                let _ = tx.send(AppEvent::Pump);
            });
        }
    }

    fn handle_history_action(&mut self, action: history::HistoryAction) {
        match action {
            history::HistoryAction::None => {}
            history::HistoryAction::Open(p) => {
                let _ = open::that(&p);
            }
            history::HistoryAction::ShowInFolder(p) => {
                if let Some(dir) = std::path::Path::new(&p).parent() {
                    let _ = open::that(dir);
                }
            }
            history::HistoryAction::Redownload(url) => {
                // Same path as a URL typed in the bar: stream -> resolve, page -> browse.
                self.url_input = url;
                self.tab = NavTab::Browse;
                self.navigate();
            }
        }
    }

    fn handle_queue_action(&mut self, action: queue::QueueAction) {
        match action {
            queue::QueueAction::None => {}
            queue::QueueAction::Cancel(id) => {
                let q = self.queue.clone();
                self.rt.spawn(async move {
                    let _ = q.cancel(id).await;
                });
                self.status_line = format!("Cancelled {id}");
            }
            queue::QueueAction::Pause(id) => {
                let q = self.queue.clone();
                self.rt.spawn(async move {
                    let _ = q.pause(id).await;
                });
                self.status_line = "Paused".into();
            }
            queue::QueueAction::Resume(id) => {
                let q = self.queue.clone();
                let tx = self.event_tx.clone();
                self.rt.spawn(async move {
                    if q.resume(id).await {
                        let _ = tx.send(AppEvent::Pump);
                    }
                });
                self.status_line = "Resumed".into();
            }
            queue::QueueAction::Assemble(id) => {
                let q = self.queue.clone();
                let tx = self.event_tx.clone();
                self.rt.spawn(async move {
                    if q.request_assemble(id).await {
                        let _ = tx.send(AppEvent::Pump);
                    }
                });
            }
            queue::QueueAction::Remove(id) => {
                let q = self.queue.clone();
                self.rt.spawn(async move {
                    let _ = q.remove(id).await;
                });
            }
            queue::QueueAction::Sync(path, title) => {
                self.sync = Some(sync_sheet::SyncSheet::new(path.clone(), title));
                self.probe_sync(path);
            }
            queue::QueueAction::Open(path) => {
                let _ = open::that(&path);
            }
        }
    }
}

impl eframe::App for StreamCraftApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        crate::macos_dock_icon::ensure_applied();
        // Linux: pump GTK for wry WebKitGTK (see linux_webview.rs). CachyOS Wayland report.
        #[cfg(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ))]
        crate::linux_webview::pump_gtk();
        self.drain_browser();
        self.drain_events();
        self.poll_jobs();
        self.drain_extras(ctx);
        // Linux: WebKitGTK only runs when pump_gtk does, i.e. once per egui frame.
        // At the 200 ms idle cadence pages loaded and scrolled at 5 fps.
        let gtk_live = cfg!(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        )) && self.tab == NavTab::Browse
            && self.browser.is_some();
        ctx.request_repaint_after(std::time::Duration::from_millis(if gtk_live { 16 } else { 200 }));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Alt+←/→: page history, unless a text field is using the keys.
        if self.tab == NavTab::Browse && !ui.ctx().egui_wants_keyboard_input() {
            let (back, fwd) = ui.input(|i| {
                (
                    i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft),
                    i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight),
                )
            });
            if back || fwd {
                self.history_step(back);
            }
        }
        // Clipboard paste into URL field (Cmd/Ctrl+V when Browse)
        if self.tab == NavTab::Browse {
            let paste = ui.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Paste(_)
                            if true
                    )
                })
            });
            if let Some(text) = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(t) => Some(t.clone()),
                    _ => None,
                })
            }) {
                let t = text.trim().to_string();
                if !t.is_empty() && (t.starts_with("http") || t.contains("://") || t.contains('.'))
                {
                    // Only auto-fill if focus isn't elsewhere with selection — bar is primary
                    if self.url_input.is_empty() || paste {
                        self.url_input = t;
                    }
                }
            }
        }

        sidebar::show(
            ui,
            &mut self.tab,
            &mut self.sidebar_expanded,
            &self.brand_icon,
            self.ffmpeg_ok,
        );

        if self.tab == NavTab::Browse {
            egui::Panel::right("detected")
                .default_size(320.0)
                .size_range(260.0..=420.0)
                .show(ui, |ui| {
                    match detected::show(ui, &self.detected, &self.detected_at) {
                        detected::DetectedAction::Clear => {
                            self.detected.clear();
                            self.detected_at.clear();
                            self.seen_urls.clear();
                        }
                        detected::DetectedAction::OpenDownload(i) => {
                            if let Some(m) = self.detected.get(i).cloned() {
                                self.open_download_sheet(m);
                            }
                        }
                        detected::DetectedAction::None => {}
                    }
                });
        }

        egui::Panel::bottom("status").exact_size(32.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.status_line).color(MUTED).size(12.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("{} roles", self.roles_count))
                            .color(MUTED)
                            .size(11.0),
                    );
                });
            });
        });

        let show_browser = self.tab == NavTab::Browse;
        let mut browser_rect = None;
        let mut queue_action = queue::QueueAction::None;
        let mut history_action = history::HistoryAction::None;
        let mut bookmarks_action = bookmarks::BookmarksAction::None;

        if let Some((ver, url)) = self.update.clone() {
            let mut dismiss = false;
            egui::Panel::top("update_banner")
                .frame(egui::Frame::new().fill(theme::ACCENT_DIM).inner_margin(egui::Margin::symmetric(16, 8)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("StreamCraft {ver} is available")).color(theme::TEXT));
                        if theme::primary_button(ui, "View release").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
                        }
                        if ui.button("Dismiss").clicked() {
                            dismiss = true;
                        }
                    });
                });
            if dismiss {
                self.update = None;
            }
        }

        if !self.ffmpeg_ok {
            let mut install = false;
            egui::Panel::top("ffmpeg_banner")
                .frame(egui::Frame::new().fill(theme::ACCENT_DIM).inner_margin(egui::Margin::symmetric(16, 10)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("FFmpeg est introuvable : il sert à assembler les vidéos téléchargées.")
                                .color(theme::TEXT),
                        );
                        match &self.ffmpeg_installing {
                            Some(step) => {
                                ui.spinner();
                                ui.label(RichText::new(step).color(theme::MUTED));
                            }
                            None => {
                                if theme::primary_button(ui, "Installer FFmpeg").clicked() {
                                    install = true;
                                }
                            }
                        }
                    });
                });
            if install {
                self.install_ffmpeg();
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(0)))
            .show(ui, |ui| match self.tab {
                NavTab::Browse => {
                    browser_rect = Some(browse_with_webview(ui, self));
                }
                NavTab::Favorites => {
                    if self.prev_tab != NavTab::Favorites {
                        self.bookmarks = BookmarkStore::load();
                    }
                    let current = self.current_page_url();
                    let title = self.page_title.clone().unwrap_or_default();
                    bookmarks_action = bookmarks::show(
                        ui,
                        &mut self.bookmarks,
                        &mut self.bookmarks_ui,
                        &current,
                        &title,
                    );
                }
                NavTab::Queue => {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        if theme::ghost_button(ui, "Batch…").clicked() {
                            self.batch = Some(batch_sheet::BatchSheet::default());
                        }
                    });
                    queue_action = queue::show(ui, &self.jobs_cache);
                }
                NavTab::History => {
                    if self.prev_tab != NavTab::History {
                        self.history = DownloadHistoryStore::load();
                    }
                    history_action = history::show(ui, &mut self.history, &mut self.history_ui);
                }
                NavTab::Settings => {
                    settings::show(
                        ui,
                        &mut self.prefs,
                        self.ffmpeg_ok,
                        &self.ffmpeg_source,
                        &mut self.status_line,
                    );
                }
            });

        if let bookmarks::BookmarksAction::Open { url } = bookmarks_action {
            self.open_bookmark_url(url);
        }
        self.handle_queue_action(queue_action);
        self.handle_history_action(history_action);
        self.prev_tab = self.tab;

        if let Some(rect) = browser_rect {
            if rect.width() > 32.0 && rect.height() > 32.0 {
                // wry gets physical pixels: X11 child webviews apply logical sizes
                // as pixels (only GTK's integer scale is divided out), so a 1.33
                // desktop scale left the webview at 75 % size and offset.
                let ppp = ui.ctx().pixels_per_point();
                self.sync_browser_surface(frame, rect * ppp, show_browser);
            }
        } else {
            self.sync_browser_surface(
                frame,
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1.0, 1.0)),
                false,
            );
        }

        // Download sheet overlay
        if self.sheet.is_some() {
            let action = {
                let sheet = self.sheet.as_mut().unwrap();
                download_sheet::show(ui, sheet, &self.prefs)
            };
            match action {
                download_sheet::SheetAction::Cancel => {
                    self.sheet = None;
                }
                download_sheet::SheetAction::Confirm => {
                    self.start_download_from_sheet();
                }
                download_sheet::SheetAction::None => {}
            }
        }

        if let Some(sheet) = self.batch.as_mut() {
            match batch_sheet::show(ui, sheet) {
                batch_sheet::BatchAction::Close => self.batch = None,
                batch_sheet::BatchAction::Run => self.run_batch(),
                batch_sheet::BatchAction::None => {}
            }
        }

        // Sync sheet overlay
        if let Some(sheet) = self.sync.as_mut() {
            match sync_sheet::show(ui, sheet) {
                sync_sheet::SyncAction::Close => self.sync = None,
                sync_sheet::SyncAction::Run(op) => self.run_sync(op),
                sync_sheet::SyncAction::None => {}
            }
        }
    }
}

/// Five-point star: filled accent when `filled`, muted outline otherwise.
fn paint_star(painter: &egui::Painter, c: egui::Pos2, r: f32, filled: bool) {
    let pts: Vec<egui::Pos2> = (0..10)
        .map(|i| {
            let a = std::f32::consts::PI * (i as f32 / 5.0) - std::f32::consts::FRAC_PI_2;
            let rr = if i % 2 == 0 { r } else { r * 0.45 };
            c + egui::vec2(a.cos() * rr, a.sin() * rr)
        })
        .collect();
    if filled {
        // Concave: fill as triangles from the centre.
        for i in 0..10 {
            painter.add(egui::Shape::convex_polygon(
                vec![c, pts[i], pts[(i + 1) % 10]],
                ACCENT,
                egui::Stroke::NONE,
            ));
        }
    } else {
        painter.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.5, MUTED)));
    }
}

fn browse_with_webview(ui: &mut egui::Ui, app: &mut StreamCraftApp) -> egui::Rect {
    egui::Panel::top("browse_chrome")
        .exact_size(56.0)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(12.0);
                // Chevrons drawn too: no arrow glyphs in the bundled fonts either.
                for (tip, back) in [("Back (Alt+←)", true), ("Forward (Alt+→)", false)] {
                    let enabled = app.browser.is_some();
                    let b = ui
                        .add_enabled_ui(enabled, |ui| theme::icon_button(ui, egui::vec2(32.0, 36.0)))
                        .inner;
                    let c = b.rect.center();
                    let dx = if back { 3.0 } else { -3.0 };
                    ui.painter().add(egui::Shape::line(
                        vec![c + egui::vec2(dx, -6.0), c + egui::vec2(-dx, 0.0), c + egui::vec2(dx, 6.0)],
                        egui::Stroke::new(2.0, if enabled { theme::TEXT } else { MUTED }),
                    ));
                    if b.on_hover_text(tip).clicked() {
                        app.history_step(back);
                    }
                }
                // Right to left: the buttons keep a fixed gap to the Detected panel and the
                // URL field takes what is left (it used to overflow under the panel).
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(16.0);
                    rescan_button(ui, app);
                    let go = theme::primary_button(ui, "Go")
                        .on_hover_text("Open the page, or detect a .m3u8 / .mpd / .mp4 stream URL");
                    let page = app.current_page_url();
                    let starred = !page.is_empty() && app.bookmarks.is_bookmarked(&page);
                    // Drawn, not a glyph: the bundled fonts have no ★/☆ (showed as ▯).
                    let star = theme::icon_button(ui, egui::vec2(36.0, 36.0));
                    paint_star(ui.painter(), star.rect.center(), 8.0, starred);
                    let star = star.on_hover_text(if starred {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    });
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut app.url_input)
                            .desired_width(ui.available_width().max(160.0))
                            .hint_text("https://… page or stream URL")
                            .margin(egui::Margin::symmetric(12, 8)),
                    );
                    if star.clicked() {
                        app.toggle_current_bookmark();
                    }
                    if go.clicked()
                        || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        app.navigate();
                    }
                });
            });
        });

    let (rect, _resp) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, COLOR32_HOLE);
    if app.browser.is_none() {
        let galley = ui.painter().layout_no_wrap(
            "Starting in-app browser…".into(),
            egui::FontId::proportional(14.0),
            MUTED,
        );
        let pos = egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, MUTED);
    }
    rect
}

/// Rescan with visible feedback: a spinner while the page re-reports its media, then
/// the result ("2 new" / "Nothing new") in the button itself for a moment.
fn rescan_button(ui: &mut egui::Ui, app: &mut StreamCraftApp) {
    const SCAN: Duration = Duration::from_millis(1500);
    const SHOW: Duration = Duration::from_millis(2500);
    let now = Instant::now();
    let scanning = app.rescan_started.is_some_and(|t0| now - t0 < SCAN);
    if let Some(t0) = app.rescan_started.filter(|_| !scanning) {
        let n = app.detected_at.values().filter(|t| **t >= t0).count();
        let (label, color, status) = if n > 0 {
            (
                format!("{n} new"),
                theme::OK,
                format!("Rescan found {n} new stream(s) — see Detected"),
            )
        } else {
            (
                "Nothing new".to_string(),
                MUTED,
                "Rescan: no new stream. Start the video, then Rescan again.".to_string(),
            )
        };
        app.rescan_flash = Some((now + SHOW, label, color));
        app.status_line = status;
        app.rescan_started = None;
    }
    if app
        .rescan_flash
        .as_ref()
        .is_some_and(|(until, ..)| now >= *until)
    {
        app.rescan_flash = None;
    }
    let (label, color) = match (&app.rescan_flash, scanning) {
        (_, true) => ("Scanning…".to_string(), theme::TEXT),
        (Some((_, l, c)), false) => (l.clone(), *c),
        (None, false) => ("Rescan".to_string(), MUTED),
    };
    // Fixed width: the label changes, the toolbar must not jump.
    let resp = ui.add_enabled(
        app.browser.is_some(),
        egui::Button::new(RichText::new(&label).color(color)).min_size(egui::vec2(124.0, 36.0)),
    );
    let resp = theme::feedback(resp);
    if scanning {
        let r = egui::Rect::from_center_size(
            resp.rect.left_center() + egui::vec2(18.0, 0.0),
            egui::vec2(14.0, 14.0),
        );
        egui::Spinner::new()
            .size(14.0)
            .color(theme::ACCENT)
            .paint_at(ui, r);
        ui.ctx().request_repaint();
    } else if let Some((until, ..)) = &app.rescan_flash {
        ui.ctx()
            .request_repaint_after(until.saturating_duration_since(now));
    }
    if resp
        .on_hover_text("Ask the page to report its video streams again")
        .clicked()
        && !scanning
    {
        if let Some(b) = &app.browser {
            match b.rescan() {
                Ok(()) => {
                    app.rescan_started = Some(now);
                    app.rescan_flash = None;
                    app.status_line = "Rescanning page…".into();
                }
                Err(e) => {
                    app.rescan_flash = Some((now + SHOW, "Failed".into(), theme::BAD));
                    app.status_line = format!("Rescan failed: {e}");
                }
            }
        }
    }
}

const COLOR32_HOLE: egui::Color32 = egui::Color32::from_rgb(0x0a, 0x0a, 0x0c);

fn short_source(source: &str) -> String {
    if source.starts_with("bundled") {
        "bundled".into()
    } else if source.starts_with("installed") {
        "installed".into()
    } else if source == "path" {
        "PATH".into()
    } else if source == "env" {
        "env".into()
    } else {
        source.chars().take(24).collect()
    }
}

#[allow(dead_code)]
fn _uuid_unused(_: Uuid) {}
