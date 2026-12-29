use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
#[cfg(any(test, feature = "screenshots"))]
use space_sniffer::i18n::{Language, Theme};
use space_sniffer::{
    export, format_bytes,
    i18n::Preferences,
    live::{self, Change, LiveEvent, LiveHandle},
    live_tree::{FilterJob, LiveTree},
    model::{EntryKind, Node, ScanStats, ScanTree},
    scanner::ScanProgress,
    treemap,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

pub(crate) fn capture_requested() -> bool {
    cfg!(feature = "screenshots")
        && (std::env::var_os("EFRAME_SCREENSHOT_TO").is_some()
            || std::env::var_os("SPACE_SNIFFER_CAPTURE_TO").is_some())
}

// eframe's legacy capture reads after buffer swap, which can be black on
// Wayland. The viewport screenshot event reads the rendered buffer before swap.
#[cfg(all(feature = "screenshots", not(target_os = "windows")))]
fn capture_gpu_frame(ctx: &egui::Context) {
    let Some(path) = std::env::var_os("SPACE_SNIFFER_CAPTURE_TO") else {
        return;
    };
    let captured = ctx.input(|input| {
        input.events.iter().find_map(|event| {
            if let egui::Event::Screenshot { image, .. } = event {
                Some(image.clone())
            } else {
                None
            }
        })
    });
    if let Some(captured) = captured {
        assert!(
            captured
                .pixels
                .iter()
                .any(|pixel| Some(pixel) != captured.pixels.first()),
            "GUI screenshot is blank"
        );
        let pixels: Vec<u8> = captured
            .pixels
            .iter()
            .flat_map(|pixel| pixel.to_array())
            .collect();
        image::save_buffer(
            PathBuf::from(path),
            &pixels,
            captured.width() as u32,
            captured.height() as u32,
            image::ColorType::Rgba8,
        )
        .expect("save GUI capture");
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    } else {
        if ctx.cumulative_pass_nr() >= 2 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        ctx.request_repaint();
    }
}

pub struct App {
    preferences: Preferences,
    #[cfg(not(target_os = "windows"))]
    mailbox: Option<crate::instance::Mailbox>,
    splash: Option<crate::splash::Splash>,
    settings_open: bool,
    updates_ui: crate::app_updates::Updates,
    ctx: egui::Context,
    model: LiveTree,
    live: Option<LiveHandle>,
    pending_live: Option<LiveEvent>,
    loaded: bool,
    loading: bool,
    partial: bool,
    watching: bool,
    watch_status: String,
    progress: Option<ScanProgress>,
    started: Instant,
    path: String,
    query: String,
    applied: String,
    query_changed: Option<Instant>,
    filter_error: Option<String>,
    error: Option<String>,
    notice: String,
    selected: usize,
    zoom: usize,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    depth: usize,
    classic: bool,
    color_by_volume: bool,
    volumes: crate::platform::volumes::Volumes,
    volume_refresh: Option<std::sync::mpsc::Receiver<VolumeSnapshot>>,
    help: bool,
    revision: u64,
    map_revision: u64,
    updates: u64,
    drives: Vec<PathBuf>,
    map_cache: Option<MapCache>,
    list_cache: Option<ChildList>,
    filter_job: Option<PendingFilter>,
    prepared_model: Option<PreparedModel>,
}

impl App {
    #[cfg(not(target_os = "windows"))]
    pub(crate) fn with_mailbox(mut self, mailbox: crate::instance::Mailbox) -> Self {
        self.mailbox = Some(mailbox);
        self
    }

    pub(crate) fn with_splash(mut self, motion: crate::platform::MotionPreference) -> Self {
        self.start_splash(&motion);
        self
    }

    pub(crate) fn start_splash(&mut self, motion: &crate::platform::MotionPreference) -> bool {
        if self.splash.is_none()
            && self.preferences.show_splash_on_launch
            && !capture_requested()
            && motion.allows_animation()
        {
            self.splash = Some(crate::splash::Splash::new());
            return true;
        }
        false
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn dismiss_splash(&mut self) {
        self.splash = None;
    }

    pub(crate) fn splash_presented(&mut self, now: Instant) {
        if let Some(splash) = &mut self.splash {
            splash.presented(now);
        }
    }

    #[cfg(all(target_os = "windows", feature = "diagnostics"))]
    pub(crate) fn has_splash(&self) -> bool {
        self.splash.is_some()
    }

    pub fn new(
        ctx: &egui::Context,
        storage: Option<&dyn eframe::Storage>,
        path: Option<PathBuf>,
    ) -> Self {
        let preferences = Preferences::load(storage);
        preferences.theme.apply(ctx);
        ctx.all_styles_mut(|style| {
            #[cfg(feature = "screenshots")]
            if capture_requested() {
                style.animation_time = 0.0;
            }
            style.spacing.item_spacing = Vec2::new(6.0, 5.0);
            style.spacing.button_padding = Vec2::new(8.0, 5.0);
            style.spacing.slider_width = 95.0;
            style
                .text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(13.0));
            style
                .text_styles
                .insert(egui::TextStyle::Button, FontId::proportional(13.0));
        });
        let mut app = Self::empty(ctx.clone());
        app.preferences = preferences;
        app.color_by_volume = storage
            .and_then(|storage| eframe::get_value(storage, "color-by-volume"))
            .unwrap_or(false);
        #[cfg(feature = "screenshots")]
        {
            if let Ok(code) = std::env::var("SPACE_SNIFFER_SCREENSHOT_LANGUAGE")
                && let Some(language) = Language::from_code(&code)
            {
                app.preferences.language = language;
            }
            if let Ok(theme) = std::env::var("SPACE_SNIFFER_SCREENSHOT_THEME") {
                app.preferences.theme = match theme.as_str() {
                    "light" => Theme::Light,
                    "dark" => Theme::Dark,
                    _ => app.preferences.theme,
                };
                app.preferences.theme.apply(ctx);
            }
        }
        app.updates_ui = crate::app_updates::Updates::load(storage);
        let isolated =
            cfg!(feature = "diagnostics") && std::env::var_os("SPACE_SNIFFER_TEST_DATA").is_some();
        let capture = capture_requested();
        if !isolated && !capture {
            app.updates_ui.startup(ctx);
        }
        match path {
            Some(path) => app.begin_scan(path),
            None => app.refresh_volumes(None),
        }
        // Development-only capture waits for real scan data before eframe's
        // settled-frame screenshot. Normal builds never block startup here.
        #[cfg(feature = "screenshots")]
        if capture_requested() {
            let deadline = Instant::now() + Duration::from_secs(30);
            while (app.loading || app.volume_refresh.is_some()) && Instant::now() < deadline {
                app.poll_volumes();
                app.poll_live();
                if app.loading || app.volume_refresh.is_some() {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
        #[cfg(feature = "screenshots")]
        match std::env::var("SPACE_SNIFFER_SCREENSHOT_VIEW").as_deref() {
            Ok("updates") => app.updates_ui.open = true,
            Ok("help") => app.help = true,
            Ok("settings") => app.settings_open = true,
            Ok("volumes") => app.color_by_volume = true,
            _ => {}
        }
        app
    }

    fn empty(ctx: egui::Context) -> Self {
        let tree = ScanTree {
            nodes: vec![Node {
                name: String::new(),
                path: PathBuf::new(),
                kind: EntryKind::Directory,
                size: 0,
                children: Vec::new(),
                parent: None,
                modified: None,
            }],
            root: 0,
            stats: ScanStats::default(),
        };
        Self {
            preferences: Preferences::default(),
            #[cfg(not(target_os = "windows"))]
            mailbox: None,
            splash: None,
            settings_open: false,
            updates_ui: crate::app_updates::Updates::default(),
            ctx,
            model: LiveTree::new(tree),
            live: None,
            pending_live: None,
            loaded: false,
            loading: false,
            partial: false,
            watching: false,
            watch_status: String::new(),
            progress: None,
            started: Instant::now(),
            path: String::new(),
            query: String::new(),
            applied: String::new(),
            query_changed: None,
            filter_error: None,
            error: None,
            notice: String::new(),
            selected: 0,
            zoom: 0,
            back: Vec::new(),
            forward: Vec::new(),
            depth: 4,
            classic: false,
            color_by_volume: false,
            volumes: crate::platform::volumes::Volumes::new(Vec::new()),
            volume_refresh: None,
            help: false,
            revision: 0,
            map_revision: 0,
            updates: 0,
            drives: Vec::new(),
            map_cache: None,
            list_cache: None,
            filter_job: None,
            prepared_model: None,
        }
    }

    pub(crate) fn begin_scan(&mut self, path: PathBuf) {
        self.stop();
        let same_root = self.loaded
            && std::path::absolute(&path).ok().as_deref()
                == Some(self.model.tree.nodes[self.model.tree.root].path.as_path());
        if !same_root {
            self.loaded = false;
            self.selected = self.model.tree.root;
            self.zoom = self.model.tree.root;
            self.back.clear();
            self.forward.clear();
        }
        self.path = path.to_string_lossy().into_owned();
        self.refresh_volumes(Some(&path));
        let ctx = self.ctx.clone();
        self.live = Some(live::start_live_with_wake(path, move || {
            // egui's zero-delay request adds a second settling frame. A queued
            // model/progress result only needs the next frame that consumes it.
            ctx.request_repaint_after(Duration::from_millis(1))
        }));
        self.loading = true;
        self.watching = false;
        self.watch_status = "Starting…".into();
        self.progress = None;
        self.error = None;
        self.notice.clear();
        self.updates = 0;
        self.started = Instant::now();
        self.ctx.request_repaint();
    }

    fn refresh_volumes(&mut self, root: Option<&Path>) {
        let root = root.map(Path::to_path_buf);
        let ctx = self.ctx.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        // Canonicalizing a selected root can touch a disconnected network
        // filesystem. Keep that work off the UI, just like the shared scanner.
        if std::thread::Builder::new()
            .name("refresh-volumes".into())
            .spawn(move || {
                let drives = crate::platform::roots();
                let mut volumes = crate::platform::volumes::discover();
                if let Some(root) = root {
                    volumes.set_root(&root);
                }
                if sender.send(VolumeSnapshot { drives, volumes }).is_ok() {
                    ctx.request_repaint_after(Duration::from_millis(1));
                }
            })
            .is_ok()
        {
            // Replacing the receiver discards stale results after a root change.
            self.volume_refresh = Some(receiver);
        }
        self.map_cache = None;
    }

    fn poll_volumes(&mut self) {
        let Some(receiver) = &self.volume_refresh else {
            return;
        };
        match receiver.try_recv() {
            Ok(snapshot) => {
                self.drives = snapshot.drives;
                self.volumes = snapshot.volumes;
                self.map_cache = None;
                self.volume_refresh = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.volume_refresh = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn stop(&mut self) {
        if let Some(event) = self.pending_live.take() {
            drop_in_background(event);
        }
        if self.filter_job.take().is_some() {
            // Stopping/restarting a scan must not lose a requested filter
            // whose sliced computation has not committed yet.
            self.query_changed = Some(Instant::now() - Duration::from_millis(150));
        }
        if let Some(prepared) = self.prepared_model.take() {
            drop_in_background(prepared);
        }
        if let Some(live) = self.live.take() {
            live.cancel.store(true, Ordering::Relaxed);
            // A queued Ready may own millions of paths. Releasing its receiver
            // must not destroy that model while handling a click or key press.
            drop_in_background(live);
        }
        self.loading = false;
        self.watching = false;
    }

    fn choose_folder(&mut self) {
        let language = self.preferences.language;
        if let Some(path) = rfd::FileDialog::new()
            .set_title(language.text("Choose any drive or folder to watch"))
            .pick_folder()
        {
            self.begin_scan(path);
        }
    }

    fn poll_live(&mut self) {
        if let Some(prepared) = &self.prepared_model {
            match prepared.receiver.try_recv() {
                Ok(Ok(model)) => {
                    let prepared = self.prepared_model.take().unwrap();
                    let target = if space_sniffer::filter::Filter::parse(&self.query).is_ok() {
                        self.query.clone()
                    } else {
                        self.applied.clone()
                    };
                    if target != prepared.query {
                        self.prepare_model(model, target);
                        return;
                    }
                    self.applied = prepared.query;
                    self.finish_install_model(model);
                }
                Ok(Err(error)) => {
                    self.prepared_model = None;
                    self.loading = false;
                    self.error = Some(error);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.prepared_model = None;
                    self.loading = false;
                    self.error = Some("Preparing the completed map stopped unexpectedly".into());
                }
            }
        }
        // Keep the source stable while a sliced filter is computed. The live
        // channel is bounded; scan previews never wait for space in that queue.
        if self.filter_job.is_some() {
            return;
        }
        let budget = Instant::now();
        while let Some(live) = &self.live {
            let result = self
                .pending_live
                .take()
                .map_or_else(|| live.receiver.try_recv(), Ok);
            let event = match result {
                Ok(event) => event,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.stop();
                    self.watch_status = "Monitoring stopped".into();
                    break;
                }
            };
            let changes_model = matches!(
                event,
                LiveEvent::Preview { .. } | LiveEvent::Ready(_) | LiveEvent::Changes(_)
            );
            match event {
                LiveEvent::Progress(progress) => self.progress = Some(progress),
                LiveEvent::Preview { start, nodes } => self.install_preview(start, nodes),
                LiveEvent::Ready(model) => self.install_model(*model),
                LiveEvent::Changes(changes) => self.receive_changes(changes),
                LiveEvent::Status { watching, message } => {
                    self.watching = watching;
                    self.watch_status = message;
                }
                LiveEvent::Failed(error) => {
                    self.loading = false;
                    self.error = Some(error);
                }
            }
            if changes_model {
                // Merge at most one tree-bearing event per frame, leaving
                // time for input and painting during a scan/event burst.
                // This frame already paints the changed model. Only request
                // another frame when there is actual queued work to consume.
                self.pending_live = self
                    .live
                    .as_ref()
                    .and_then(|live| live.receiver.try_recv().ok());
                if self.pending_live.is_some() {
                    self.ctx.request_repaint_after(Duration::from_millis(1));
                }
                break;
            }
            if budget.elapsed() > Duration::from_millis(4) {
                self.ctx.request_repaint();
                break;
            }
        }
    }

    fn install_model(&mut self, mut model: LiveTree) {
        if !self.applied.is_empty() {
            if model.tree.nodes.len() > 32_768 {
                self.prepare_model(model, self.applied.clone());
                return;
            }
            let _ = model.set_filter(&self.applied);
        }
        self.finish_install_model(model);
    }

    fn prepare_model(&mut self, model: LiveTree, query: String) {
        self.prepare_map(query, move || model);
    }

    fn prepare_map(&mut self, query: String, build: impl FnOnce() -> LiveTree + Send + 'static) {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        self.prepared_model = Some(PreparedModel {
            receiver,
            query: query.clone(),
        });
        let ctx = self.ctx.clone();
        let _ = std::thread::Builder::new()
            .name("prepare-map".into())
            .spawn(move || {
                let mut model = build();
                let result = model.set_filter(&query).map(|()| model);
                let _ = sender.send(result);
                ctx.request_repaint_after(Duration::from_millis(1));
            });
    }

    fn finish_install_model(&mut self, model: LiveTree) {
        self.filter_job = None;
        let (selected, zoom) = if self.loaded {
            (
                self.model.tree.nodes[self.selected].path.clone(),
                self.model.tree.nodes[self.zoom].path.clone(),
            )
        } else {
            (
                model.tree.nodes[model.tree.root].path.clone(),
                model.tree.nodes[model.tree.root].path.clone(),
            )
        };
        self.replace_model(model);
        self.loaded = true;
        self.loading = false;
        self.partial = false;
        self.error = None;
        self.restore_paths(&selected, &zoom);
        if self.query != self.applied {
            self.apply_filter();
        } else {
            self.query_changed = None;
            self.filter_error = None;
        }
        self.invalidate();
    }

    fn install_preview(&mut self, start: usize, mut nodes: Vec<Node>) {
        // Keep a complete existing map visible during an optional rescan.
        // Selecting a different root already clears loaded in begin_scan.
        if self.loaded && !self.partial {
            return;
        }
        if start == 0 {
            if nodes.len() != 1 || nodes[0].parent.is_some() {
                return;
            }
            let root = nodes.remove(0);
            let selected = self
                .loaded
                .then(|| self.model.tree.nodes[self.selected].path.clone());
            let zoom = self
                .loaded
                .then(|| self.model.tree.nodes[self.zoom].path.clone());
            let stats = ScanStats {
                files: u64::from(root.kind == EntryKind::File),
                directories: u64::from(root.is_dir()),
                symlinks: u64::from(root.kind == EntryKind::Symlink),
                ..Default::default()
            };
            self.replace_model(LiveTree::new(ScanTree {
                nodes: vec![root],
                root: 0,
                stats,
            }));
            if space_sniffer::filter::Filter::parse(&self.query).is_ok() {
                let _ = self.model.set_filter(&self.query);
                self.applied = self.query.clone();
                self.query_changed = None;
                self.filter_error = None;
            } else if !self.applied.is_empty() {
                let _ = self.model.set_filter(&self.applied);
            }
            self.loaded = true;
            self.loading = true;
            self.partial = true;
            if let (Some(selected), Some(zoom)) = (selected, zoom) {
                self.restore_paths(&selected, &zoom);
            } else {
                self.selected = 0;
                self.zoom = 0;
            }
            self.invalidate();
        } else if self.partial {
            match self.model.append_scan(start, nodes) {
                Ok(summary) if summary.changed > 0 => self.invalidate(),
                Ok(_) => {}
                Err(error) => self.error = Some(format!("Incomplete scan preview: {error}")),
            }
        }
    }

    fn receive_changes(&mut self, mut changes: Vec<Change>) {
        // Root reconciliation owns a complete fresh tree. Build its index and
        // filter in the background instead of cloning/replacing millions of
        // nodes synchronously in LiveTree::apply on the UI thread.
        if self.loaded
            && changes.len() == 1
            && matches!(&changes[0], Change::ReplaceSubtree { path, tree }
                if path == &self.model.tree.nodes[self.model.tree.root].path
                    && (tree.nodes.len() > 16_384 || self.model.tree.nodes.len() > 16_384))
        {
            if let Change::ReplaceSubtree { tree, .. } = changes.remove(0) {
                self.prepare_map(self.applied.clone(), move || LiveTree::new(tree));
            }
        } else {
            self.apply_changes(&changes);
        }
    }

    fn apply_changes(&mut self, changes: &[Change]) {
        if !self.loaded {
            return;
        }
        let selected = self.model.tree.nodes[self.selected].path.clone();
        let zoom = self.model.tree.nodes[self.zoom].path.clone();
        let visual_change = changes
            .iter()
            .any(|change| self.change_affects_appearance(change));
        let affects_view = changes.iter().any(|change| {
            if !self.change_affects_appearance(change) {
                return false;
            }
            let path = match change {
                Change::Upsert { path, .. }
                | Change::ReplaceSubtree { path, .. }
                | Change::Remove(path) => path,
            };
            path.ancestors()
                .find_map(|path| self.model.find(path))
                .is_none_or(|id| self.is_ancestor(id, self.zoom) || self.is_ancestor(self.zoom, id))
        });
        let update = self.model.apply(changes);
        self.restore_paths(&selected, &zoom);
        if update.changed > 0 {
            self.updates += update.changed as u64;
            if visual_change {
                self.revision = self.revision.wrapping_add(1);
            }
            if affects_view || self.model.tree.nodes[self.zoom].path != zoom {
                self.map_revision = self.map_revision.wrapping_add(1);
            }
        }
    }

    fn replace_model(&mut self, model: LiveTree) {
        let previous = std::mem::replace(&mut self.model, model);
        if previous.tree.nodes.len() > 16_384 {
            drop_in_background(previous);
        }
    }

    fn change_affects_appearance(&self, change: &Change) -> bool {
        if let Change::Upsert {
            path, kind, size, ..
        } = change
            && let Some(id) = self.model.find(path)
        {
            let node = &self.model.tree.nodes[id];
            let same_name = path
                .file_name()
                .is_none_or(|name| node.name == name.to_string_lossy());
            return node.kind != *kind
                || (node.kind == EntryKind::File && node.size != *size)
                || !same_name;
        }
        true
    }

    fn restore_paths(&mut self, selected: &Path, zoom: &Path) {
        self.zoom = zoom
            .ancestors()
            .find_map(|path| {
                self.model
                    .find(path)
                    .filter(|&id| self.model.tree.nodes[id].is_dir())
            })
            .unwrap_or(self.model.tree.root);
        self.selected = selected
            .ancestors()
            .find_map(|path| self.model.find(path))
            .unwrap_or(self.zoom);
    }

    fn is_ancestor(&self, ancestor: usize, mut id: usize) -> bool {
        loop {
            if ancestor == id {
                return true;
            }
            let Some(parent) = self.model.tree.nodes[id].parent else {
                return false;
            };
            id = parent;
        }
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.map_revision = self.map_revision.wrapping_add(1);
    }

    fn apply_filter(&mut self) {
        self.filter_job = None;
        if self.model.tree.nodes.len() > 32_768 {
            match self.model.begin_filter(&self.query) {
                Ok(job) => {
                    self.filter_job = Some(PendingFilter {
                        query: self.query.clone(),
                        job,
                    });
                    self.filter_error = None;
                    self.advance_filter();
                }
                Err(error) => self.filter_error = Some(error),
            }
            self.query_changed = None;
            return;
        }
        match self.model.set_filter(&self.query) {
            Ok(()) => {
                self.applied = self.query.clone();
                self.filter_error = None;
                self.invalidate();
            }
            Err(error) => self.filter_error = Some(error),
        }
        self.query_changed = None;
    }

    fn advance_filter(&mut self) {
        let Some(mut pending) = self.filter_job.take() else {
            return;
        };
        if pending.job.is_stale(&self.model) {
            self.query_changed = Some(Instant::now() - Duration::from_millis(150));
            self.ctx.request_repaint();
            return;
        }
        let started = Instant::now();
        loop {
            match pending.job.step(&self.model, 1024) {
                Ok(true) => {
                    match self.model.commit_filter(pending.job) {
                        Ok(()) => {
                            self.applied = pending.query;
                            self.filter_error = None;
                            self.invalidate();
                            // An event's original wake may have been consumed
                            // during filtering. Resume its queued delivery even
                            // when no further filesystem notification arrives.
                            self.ctx.request_repaint();
                        }
                        Err(error) => self.filter_error = Some(error),
                    }
                    return;
                }
                Ok(false) => {}
                Err(error) => {
                    self.filter_error = Some(error);
                    return;
                }
            }
            if started.elapsed() >= Duration::from_millis(2) {
                self.filter_job = Some(pending);
                self.ctx.request_repaint();
                return;
            }
        }
    }

    fn navigate(&mut self, id: usize) {
        if id != self.zoom && self.model.contains(id) && self.model.tree.nodes[id].is_dir() {
            self.back
                .push(self.model.tree.nodes[self.zoom].path.clone());
            self.forward.clear();
            self.zoom = id;
            self.selected = id;
        }
    }

    fn history(&mut self, forward: bool) {
        loop {
            let path = if forward {
                self.forward.pop()
            } else {
                self.back.pop()
            };
            let Some(path) = path else {
                break;
            };
            if let Some(id) = self
                .model
                .find(&path)
                .filter(|&id| self.model.tree.nodes[id].is_dir())
            {
                let current = self.model.tree.nodes[self.zoom].path.clone();
                if forward {
                    self.back.push(current);
                } else {
                    self.forward.push(current);
                }
                self.zoom = id;
                self.selected = id;
                break;
            }
        }
    }

    fn export(&mut self) {
        let language = self.preferences.language;
        if let Some(path) = rfd::FileDialog::new()
            .set_title(language.text("Export disk usage report"))
            .set_file_name("space-sniffer.csv")
            .add_filter(language.text("CSV report"), &["csv"])
            .save_file()
        {
            match export::write_csv(&path, &self.model.tree, self.zoom, &self.model.weights) {
                Ok(()) => self.notice = format!("Saved {}", path.display()),
                Err(error) => self.error = Some(format!("Could not save report: {error}")),
            }
        }
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        egui::SidePanel::left("sidebar")
            .default_width(224.0)
            .width_range(204.0..=320.0)
            .resizable(true)
            .frame(egui::Frame::new().fill(palette.panel).inner_margin(12))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("sidebar_scroll")
                    .show(ui, |ui| {
                        ui.label(RichText::new("SPACE / SNIFFER").size(17.0).strong());
                        self.updates_ui.button(ui, language);
                        if ui.small_button(language.text("Settings")).clicked() {
                            self.settings_open = true;
                        }
                        ui.separator();
                        ui.add_space(6.0);
                        if ui
                            .add_sized(
                                [ui.available_width(), 30.0],
                                egui::Button::new(
                                    RichText::new(language.text("Open folder…"))
                                        .strong()
                                        .color(palette.on_accent),
                                )
                                .fill(palette.accent),
                            )
                            .clicked()
                        {
                            self.choose_folder();
                        }
                        ui.horizontal_wrapped(|ui| {
                            for drive in self.drives.clone() {
                                let label = drive.to_string_lossy();
                                let selected = self.loaded
                                    && self.model.tree.nodes[self.model.tree.root].path == drive;
                                if ui
                                    .selectable_label(selected, label)
                                    .on_hover_text(drive.to_string_lossy())
                                    .clicked()
                                {
                                    self.begin_scan(drive);
                                }
                            }
                        });
                        if ui.small_button(language.text("Refresh drives")).clicked() {
                            let root = PathBuf::from(&self.path);
                            self.refresh_volumes(Some(&root));
                        }
                        ui.label(
                            RichText::new(language.text("ROOT PATH"))
                                .small()
                                .color(palette.muted),
                        );
                        let response = ui.add_sized(
                            [ui.available_width(), 27.0],
                            egui::TextEdit::singleline(&mut self.path)
                                .hint_text(language.text("Any drive, folder or network path")),
                        );
                        let enter =
                            response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.horizontal(|ui| {
                            if (ui
                                .add_enabled(
                                    !self.path.trim().is_empty(),
                                    egui::Button::new(language.text("Watch root")),
                                )
                                .clicked()
                                || enter)
                                && !self.path.trim().is_empty()
                            {
                                self.begin_scan(PathBuf::from(self.path.trim()));
                            }
                            if self.live.is_some() && ui.button(language.text("Stop")).clicked() {
                                self.stop();
                                self.watch_status = "Stopped".into();
                            }
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if self.loading {
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                ui.painter()
                                    .circle_filled(rect.center(), 3.0, palette.accent);
                                ui.label(
                                    RichText::new(language.text("Scanning…")).color(palette.accent),
                                );
                            } else if self.live.is_some() {
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                ui.painter()
                                    .circle_filled(rect.center(), 3.0, palette.accent);
                                ui.label(
                                    RichText::new(if self.watching {
                                        language.text("LIVE")
                                    } else {
                                        language.text("AUTO")
                                    })
                                    .strong()
                                    .color(palette.accent),
                                );
                            } else {
                                ui.label(
                                    RichText::new(if self.loaded {
                                        language.text("Stopped")
                                    } else {
                                        language.text("Choose a root")
                                    })
                                    .color(palette.muted),
                                );
                            }
                        });
                        if !self.watch_status.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(language.message(&self.watch_status))
                                        .small()
                                        .color(palette.muted),
                                )
                                .wrap(),
                            );
                        }
                        if self.loading {
                            if let Some(progress) = &self.progress {
                                ui.label(language.format(
                                    "Found {0} files · {1}",
                                    &[&progress.files, &format_bytes(progress.bytes)],
                                ));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(progress.current_path.to_string_lossy())
                                            .small()
                                            .color(palette.muted),
                                    )
                                    .truncate(),
                                );
                            }
                        } else if self.loaded {
                            if self.partial {
                                ui.label(
                                    RichText::new(language.text("Discovered so far"))
                                        .small()
                                        .color(palette.muted),
                                );
                            }
                            ui.label(
                                RichText::new(format_bytes(self.model.tree.total_size()))
                                    .size(25.0)
                                    .color(palette.accent),
                            );
                            ui.label(
                                RichText::new(language.format(
                                    "{0} files · {1} folders",
                                    &[
                                        &self.model.tree.stats.files,
                                        &self.model.tree.stats.directories,
                                    ],
                                ))
                                .small()
                                .color(palette.muted),
                            );
                        }
                        ui.separator();
                        ui.label(
                            RichText::new(language.text("FILTER"))
                                .small()
                                .color(palette.muted),
                        );
                        if ui
                            .add_sized(
                                [ui.available_width(), 27.0],
                                egui::TextEdit::singleline(&mut self.query)
                                    .hint_text("*.zip; >100mb; |backup*"),
                            )
                            .changed()
                        {
                            self.query_changed = Some(Instant::now());
                        }
                        if !self.query.is_empty()
                            && ui.small_button(language.text("Clear filter")).clicked()
                        {
                            self.query.clear();
                            self.apply_filter();
                        }
                        if let Some(error) = &self.filter_error {
                            ui.label(
                                RichText::new(language.message(error))
                                    .small()
                                    .color(palette.error),
                            );
                        }
                        ui.horizontal(|ui| {
                            ui.label(language.text("Depth"));
                            ui.add(egui::Slider::new(&mut self.depth, 1..=6));
                        });
                        ui.checkbox(&mut self.color_by_volume, language.text("Color by volume"));
                        ui.add_enabled_ui(!self.color_by_volume, |ui| {
                            ui.checkbox(&mut self.classic, language.text("Classic colors"));
                        });
                        if self.color_by_volume {
                            self.volume_legend(ui);
                        }
                        if self.loaded {
                            ui.separator();
                            self.selection(ui);
                            ui.add_space(5.0);
                            egui::CollapsingHeader::new(if self.partial {
                                language.text("Discovered entries")
                            } else {
                                language.text("Largest entries")
                            })
                            .id_salt("entries_section")
                            .show(ui, |ui| self.largest(ui));
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    self.loaded && !self.partial,
                                    egui::Button::new(language.text("Export CSV")),
                                )
                                .on_disabled_hover_text(
                                    language.text("Available after the scan completes"),
                                )
                                .clicked()
                            {
                                self.export();
                            }
                            if ui.button(language.text("Help")).clicked() {
                                self.help = true;
                            }
                        });
                    });
            });
    }

    fn selection(&mut self, ui: &mut egui::Ui) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        let node = &self.model.tree.nodes[self.selected];
        ui.label(
            RichText::new(language.text("SELECTED"))
                .small()
                .color(palette.muted),
        );
        ui.add(egui::Label::new(RichText::new(&node.name).strong()).truncate())
            .on_hover_text(node.path.to_string_lossy());
        ui.label(RichText::new(format_bytes(node.size)).size(20.0));
        if !self.applied.is_empty() {
            ui.label(
                RichText::new(language.format(
                    "Matching {0}",
                    &[&format_bytes(self.model.weights[self.selected])],
                ))
                .small()
                .color(palette.muted),
            );
        }
        self.volume_details(ui, node);
        let is_dir = node.is_dir();
        self.file_manager_button(ui, self.selected);
        ui.horizontal_wrapped(|ui| {
            if ui.button(language.text("Copy path")).clicked() {
                self.copy_path(ui, self.selected);
            }
            if ui
                .add_enabled(
                    is_dir && self.selected != self.zoom,
                    egui::Button::new(language.text("Zoom")),
                )
                .clicked()
            {
                self.navigate(self.selected);
            }
        });
    }

    fn file_manager_button(&mut self, ui: &mut egui::Ui, id: usize) -> bool {
        let node = &self.model.tree.nodes[id];
        let label = match (cfg!(target_os = "windows"), node.is_dir()) {
            (true, true) => "Open in Explorer",
            (true, false) => "Show in Explorer",
            (false, true) => "Open in file manager",
            (false, false) => "Show in folder",
        };
        if !ui.button(self.preferences.language.text(label)).clicked() {
            return false;
        }
        if let Err(error) = crate::platform::reveal(&node.path, node.is_dir()) {
            self.error = Some(error);
        }
        true
    }

    fn copy_path(&self, ui: &egui::Ui, id: usize) {
        ui.ctx().copy_text(
            self.model.tree.nodes[id]
                .path
                .to_string_lossy()
                .into_owned(),
        );
    }

    fn path_menu(&mut self, ui: &mut egui::Ui, id: usize) {
        if self.file_manager_button(ui, id) {
            ui.close();
        }
        if ui
            .button(self.preferences.language.text("Copy path"))
            .clicked()
        {
            self.copy_path(ui, id);
            ui.close();
        }
    }

    fn volume_details(&self, ui: &mut egui::Ui, node: &Node) {
        let language = self.preferences.language;
        if let Some(index) = self.volumes.find(&node.path) {
            ui.add(
                egui::Label::new(
                    language.format("Volume: {0}", &[&self.volumes.entries[index].description()]),
                )
                .wrap(),
            );
            if node.is_dir() && self.volumes.tile_volume(&node.path, true, 0).is_none() {
                ui.small(language.text("Folder totals may include other volumes."));
            }
        } else {
            ui.small(language.text("Volume information unavailable"));
        }
    }

    fn volume_legend(&self, ui: &mut egui::Ui) {
        let language = self.preferences.language;
        egui::CollapsingHeader::new(language.text("Volumes in view"))
            .default_open(true)
            .show(ui, |ui| {
                let Some(cache) = &self.map_cache else {
                    return;
                };
                let visible: std::collections::BTreeSet<_> =
                    cache.tiles.iter().map(|tile| tile.volume).collect();
                for index in visible {
                    let (color, label) = match index {
                        Some(index) => {
                            let volume = &self.volumes.entries[index];
                            (volume_color(volume.color), volume.description())
                        }
                        None => (
                            MIXED_VOLUME_COLOR,
                            language.text("Mixed / grouped / unknown").into(),
                        ),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("■").color(color));
                        ui.add(egui::Label::new(&label).truncate())
                            .on_hover_text(&label);
                    });
                }
            });
    }

    fn largest(&mut self, ui: &mut egui::Ui) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        let parent = if self.model.tree.nodes[self.selected].is_dir() {
            self.selected
        } else {
            self.model.tree.nodes[self.selected]
                .parent
                .unwrap_or(self.zoom)
        };
        let (ids, has_more, complete) = self.child_list(parent);
        egui::ScrollArea::vertical()
            .id_salt("largest")
            .max_height(210.0)
            .show(ui, |ui| {
                for &id in &ids {
                    let node = &self.model.tree.nodes[id];
                    let label = format!("{}  {}", if node.is_dir() { "+" } else { "·" }, node.name);
                    let response =
                        ui.add(egui::Button::selectable(id == self.selected, label).frame(false));
                    ui.label(
                        RichText::new(format_bytes(self.model.weights[id]))
                            .small()
                            .color(palette.muted),
                    );
                    if response.clicked() {
                        self.selected = id;
                    }
                    if response.double_clicked() {
                        self.navigate(id);
                    }
                    response.context_menu(|ui| self.path_menu(ui, id));
                }
                if !complete {
                    ui.small(language.text("Finding matching entries…"));
                } else if ids.is_empty() {
                    ui.small(language.text("No entries"));
                } else if has_more {
                    ui.small(if self.partial {
                        language.text("Showing the first 100 discovered entries")
                    } else {
                        language.text("Showing 100 largest entries")
                    });
                }
            });
    }

    fn child_list(&mut self, parent: usize) -> (Vec<usize>, bool, bool) {
        if self
            .list_cache
            .as_ref()
            .is_none_or(|cache| cache.parent != parent || cache.revision != self.revision)
        {
            self.list_cache = Some(ChildList {
                parent,
                revision: self.revision,
                ids: Vec::with_capacity(100),
                cursor: 0,
                has_more: false,
                complete: false,
            });
        }
        let cache = self.list_cache.as_mut().unwrap();
        let children = &self.model.tree.nodes[parent].children;
        // Only 100 rows are displayed. Unfiltered folders need no full child
        // walk; sparse filtered lists advance in bounded slices over frames.
        if !cache.complete && self.applied.is_empty() {
            cache.ids.extend(children.iter().take(100).copied());
            cache.has_more = children.len() > 100;
            cache.complete = true;
        } else if !cache.complete {
            let end = (cache.cursor + 4096).min(children.len());
            while cache.cursor < end {
                let id = children[cache.cursor];
                cache.cursor += 1;
                if self.model.weights[id] > 0 || self.model.tree.nodes[id].size == 0 {
                    if cache.ids.len() == 100 {
                        cache.has_more = true;
                        cache.complete = true;
                        break;
                    }
                    cache.ids.push(id);
                }
            }
            cache.complete |= cache.cursor == children.len();
            if !cache.complete {
                self.ctx.request_repaint();
            }
        }
        (cache.ids.clone(), cache.has_more, cache.complete)
    }

    fn status(&self, ctx: &egui::Context) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        egui::TopBottomPanel::bottom("status")
            .exact_height(25.0)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.loading {
                        ui.label(
                            RichText::new(language.format(
                                "Scanning · {0}s · {1} files on map",
                                &[
                                    &format!("{:.1}", self.started.elapsed().as_secs_f32()),
                                    &self.model.tree.stats.files,
                                ],
                            ))
                            .small()
                            .color(palette.muted),
                        );
                    } else if self.loaded && self.partial {
                        ui.label(
                            RichText::new(language.format(
                                "Partial map · {0} discovered files",
                                &[&self.model.tree.stats.files],
                            ))
                            .small()
                            .color(palette.muted),
                        );
                    } else if self.loaded {
                        ui.label(
                            RichText::new(language.format(
                                "{0} updates · {1} skipped · {2} links · initial scan {3}s",
                                &[
                                    &self.updates,
                                    &self.model.tree.stats.skipped,
                                    &self.model.tree.stats.symlinks,
                                    &format!("{:.2}", self.model.tree.stats.elapsed.as_secs_f64()),
                                ],
                            ))
                            .small()
                            .color(palette.muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(
                                language.text("Select a drive or folder to start watching."),
                            )
                            .small()
                            .color(palette.muted),
                        );
                    }
                    if !self.notice.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(language.message(&self.notice))
                                    .small()
                                    .color(palette.accent),
                            )
                            .truncate(),
                        );
                    }
                    if let Some(pending) = &self.filter_job {
                        let percent = pending.job.processed() as f64
                            / pending.job.total().max(1) as f64
                            * 100.0;
                        ui.label(
                            RichText::new(
                                language.format("Filtering · {0}%", &[&format!("{percent:.0}")]),
                            )
                            .small()
                            .color(palette.accent),
                        );
                    } else if self.prepared_model.is_some() {
                        ui.label(
                            RichText::new(language.text("Filtering…"))
                                .small()
                                .color(palette.accent),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(language.text("Logical bytes"))
                                .small()
                                .color(palette.muted),
                        );
                    });
                });
            });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.back.is_empty(), egui::Button::new("<"))
                .clicked()
            {
                self.history(false);
            }
            if ui
                .add_enabled(!self.forward.is_empty(), egui::Button::new(">"))
                .clicked()
            {
                self.history(true);
            }
            if ui
                .add_enabled(
                    self.model.tree.nodes[self.zoom].parent.is_some(),
                    egui::Button::new(language.text("Up")),
                )
                .clicked()
                && let Some(parent) = self.model.tree.nodes[self.zoom].parent
            {
                self.navigate(parent);
            }
            let mut crumbs = vec![self.zoom];
            let mut cursor = self.zoom;
            while let Some(parent) = self.model.tree.nodes[cursor].parent {
                crumbs.push(parent);
                cursor = parent;
            }
            let width = (ui.available_width() - 120.0).max(100.0);
            ui.allocate_ui_with_layout(
                Vec2::new(width, 25.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt("crumbs")
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for id in crumbs.into_iter().rev() {
                                    if ui
                                        .selectable_label(
                                            id == self.zoom,
                                            &self.model.tree.nodes[id].name,
                                        )
                                        .clicked()
                                    {
                                        self.navigate(id);
                                    }
                                    ui.label(RichText::new("/").color(palette.muted));
                                }
                            });
                        });
                },
            );
            ui.label(
                RichText::new(format_bytes(self.model.weights[self.zoom]))
                    .strong()
                    .color(palette.accent),
            );
        });
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.32).max(15.0));
            if self.loading {
                ui.heading(language.text("Scanning your files"));
                if let Some(progress) = &self.progress {
                    ui.label(language.format(
                        "{0} files · {1} found",
                        &[&progress.files, &format_bytes(progress.bytes)],
                    ));
                }
            } else {
                ui.heading(language.text("Choose a disk or folder"));
                ui.label(
                    RichText::new(language.text("The map will follow file changes automatically."))
                        .color(palette.muted),
                );
                if ui.button(language.text("Open folder…")).clicked() {
                    self.choose_folder();
                }
                ui.label(
                    RichText::new(language.text("Or select a drive in the sidebar."))
                        .small()
                        .color(palette.muted),
                );
            }
        });
    }

    fn file_legend(&self, ui: &mut egui::Ui) {
        let language = self.preferences.language;
        let colors = MAP_PALETTES[usize::from(self.classic)];
        let application_formats = APP_SUFFIXES.join(" · ");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for (color, label) in [
                (colors.folder, language.text("Folders")),
                (colors.application, application_formats.as_str()),
                (colors.file, language.text("Other files")),
            ] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                    ui.painter().rect(
                        rect,
                        2.0,
                        color,
                        Stroke::new(1.0_f32, ui.visuals().weak_text_color()),
                        StrokeKind::Inside,
                    );
                    ui.small(label);
                });
            }
        });
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 5.0, palette.background);
        if self.map_cache.as_ref().is_none_or(|cache| {
            cache.root != self.zoom
                || cache.depth != self.depth
                || cache.area != area
                || cache.revision != self.map_revision
        }) {
            let mut tiles = Vec::new();
            if self.model.weights[self.zoom] > 0 {
                collect_tiles(
                    &self.model.tree,
                    &self.model.weights,
                    self.zoom,
                    area.shrink(2.0),
                    self.depth,
                    &mut tiles,
                );
            }
            for tile in &mut tiles {
                let node = &self.model.tree.nodes[tile.id];
                tile.volume = self
                    .volumes
                    .tile_volume(&node.path, node.is_dir(), tile.collapsed);
            }
            self.map_cache = Some(MapCache {
                root: self.zoom,
                depth: self.depth,
                area,
                revision: self.map_revision,
                tiles,
            });
        }
        let tiles = &self.map_cache.as_ref().unwrap().tiles;
        let hovered = response
            .hover_pos()
            .and_then(|pos| tiles.iter().rposition(|tile| tile.rect.contains(pos)));
        for (index, tile) in tiles.iter().enumerate() {
            let node = &self.model.tree.nodes[tile.id];
            let rect = tile.rect.shrink(1.0);
            let mut color = if self.color_by_volume {
                tile.volume
                    .map(|index| volume_color(self.volumes.entries[index].color))
                    .unwrap_or(MIXED_VOLUME_COLOR)
            } else {
                tile.colors[usize::from(self.classic)]
            };
            if hovered == Some(index) {
                color = color.gamma_multiply(1.17);
            }
            // One combined shape avoids tessellating fill and border twice.
            // Tiny rectangles do not need rounded-corner geometry.
            painter.rect(
                rect,
                if rect.width().min(rect.height()) < 32.0 {
                    0.0
                } else {
                    2.0
                },
                color,
                Stroke::new(1.0_f32, color.gamma_multiply(1.3)),
                StrokeKind::Inside,
            );
            let text_rect = if tile.container {
                Rect::from_min_size(
                    rect.min + Vec2::new(7.0, 2.0),
                    Vec2::new((rect.width() - 14.0).max(0.0), 19.0),
                )
            } else {
                rect.shrink(7.0)
            };
            if text_rect.width() > 40.0 && text_rect.height() > 12.0 {
                let label = if tile.collapsed > 0 {
                    std::borrow::Cow::Owned(
                        language.format("{0} smaller entries", &[&tile.collapsed]),
                    )
                } else {
                    std::borrow::Cow::Borrowed(node.name.as_str())
                };
                let clipped = painter.with_clip_rect(text_rect);
                if tile.container {
                    clipped.text(
                        text_rect.left_top(),
                        Align2::LEFT_TOP,
                        format!("{}  ·  {}", label, format_bytes(tile.bytes)),
                        FontId::proportional(12.0),
                        Color32::from_rgb(227, 235, 246),
                    );
                } else if text_rect.height() > 36.0 {
                    clipped.text(
                        text_rect.center() - Vec2::new(0.0, 8.0),
                        Align2::CENTER_CENTER,
                        &label,
                        FontId::proportional(if rect.width() > 180.0 { 15.0 } else { 12.0 }),
                        Color32::WHITE,
                    );
                    clipped.text(
                        text_rect.center() + Vec2::new(0.0, 12.0),
                        Align2::CENTER_CENTER,
                        format_bytes(tile.bytes),
                        FontId::proportional(11.0),
                        Color32::from_white_alpha(190),
                    );
                } else {
                    clipped.text(
                        text_rect.left_top(),
                        Align2::LEFT_TOP,
                        &label,
                        FontId::proportional(11.0),
                        Color32::WHITE,
                    );
                }
            }
        }
        if let Some(tile) = tiles.iter().find(|tile| tile.id == self.selected) {
            painter.rect_stroke(
                tile.rect.shrink(1.0),
                2.0,
                Stroke::new(2.0_f32, Color32::WHITE),
                StrokeKind::Inside,
            );
        }
        if tiles.is_empty() {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                if self.loading {
                    language.text("Scanning…\nThe map fills as file sizes are discovered.")
                } else if self.applied.is_empty() {
                    language.text("No file bytes here yet.\nNew files will appear automatically.")
                } else {
                    language.text("No files match this filter.")
                },
                FontId::proportional(18.0),
                palette.muted,
            );
        }
        if let Some(index) = hovered {
            let tile = &tiles[index];
            let id = tile.id;
            let node = &self.model.tree.nodes[id];
            // The canvas fills the panel, so anchor to the pointer instead of its edges.
            response.clone().on_hover_ui_at_pointer(|ui| {
                // Tiles share one tooltip; let it grow after hovering a shorter entry.
                ui.set_max_width(ui.spacing().tooltip_width);
                if tile.collapsed > 0 {
                    ui.strong(language.format("{0} smaller entries", &[&tile.collapsed]));
                    ui.small(
                        language.text("Zoom into this folder or filter to inspect smaller files."),
                    );
                } else {
                    ui.strong(&node.name);
                }
                ui.label(format_bytes(tile.bytes));
                ui.label(node.path.to_string_lossy());
                if tile.collapsed == 0 {
                    self.volume_details(ui, node);
                } else if self.color_by_volume {
                    ui.small(language.text("Mixed / grouped / unknown"));
                }
                if node.is_dir() {
                    ui.small(language.text("Double-click to zoom in"));
                }
            });
            if response.clicked() || response.secondary_clicked() {
                self.selected = id;
            }
            if response.double_clicked() {
                self.navigate(id);
            }
        }
        response.context_menu(|ui| {
            self.path_menu(ui, self.selected);
            ui.separator();
            if ui
                .add_enabled(
                    self.model.tree.nodes[self.selected].is_dir(),
                    egui::Button::new(language.text("Zoom into selection")),
                )
                .clicked()
            {
                self.navigate(self.selected);
                ui.close();
            }
            if ui.button(language.text("Back to root")).clicked() {
                self.navigate(self.model.tree.root);
                ui.close();
            }
        });
    }
}

impl App {
    pub fn save(&self, storage: &mut dyn eframe::Storage) {
        self.preferences.save(storage);
        eframe::set_value(storage, "color-by-volume", &self.color_by_volume);
        self.updates_ui.save(storage);
    }

    /// Apply bounded background work even when the native window is minimized.
    pub fn tick(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_os = "windows"))]
        if !ctx.input(|input| input.viewport().close_requested())
            && let Some(mailbox) = &self.mailbox
        {
            for (request, root) in mailbox.receive() {
                if let Some(root) = root {
                    self.begin_scan(root);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                let _ = std::fs::remove_file(request);
            }
        }
        self.poll_volumes();
        self.updates_ui.poll(ctx);
        self.poll_live();
        self.advance_filter();
        if let Some(changed) = self.query_changed {
            let elapsed = changed.elapsed();
            if elapsed >= Duration::from_millis(150) {
                self.apply_filter();
            } else {
                ctx.request_repaint_after(Duration::from_millis(150) - elapsed);
            }
        }
        self.updates_ui.guard_close(ctx);
    }

    pub fn draw(&mut self, ctx: &egui::Context) {
        self.tick(ctx);
        // eframe owns presentation on these platforms. Windows starts the clock
        // after the native host's first successful visible present.
        #[cfg(not(target_os = "windows"))]
        self.splash_presented(Instant::now());
        if let Some(mut splash) = self.splash.take() {
            // A click or key press runs the ending of the scene at once.
            if crate::splash::Splash::skip_requested(ctx) {
                splash.dismiss(Instant::now());
            }
            if let Some(frame) = splash.frame(ctx) {
                let scene = splash.scene(ctx, frame, self.preferences.theme);
                // The workspace is drawn under the scene for the wipe that reveals it, and while
                // the clock waits for steady frames, which prepares its text.
                if scene.shows_workspace() || frame.settling() {
                    self.draw_workspace(ctx);
                }
                scene.paint(ctx, self.preferences);
                self.splash = Some(splash);
                return;
            }
        }
        self.draw_workspace(ctx);
    }

    fn draw_workspace(&mut self, ctx: &egui::Context) {
        let language = self.preferences.language;
        let palette = self.preferences.theme.palette();
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            self.choose_folder();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F5))
            && !self.path.trim().is_empty()
        {
            self.begin_scan(PathBuf::from(self.path.trim()));
        }
        if self.loaded
            && !ctx.wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))
            && let Some(parent) = self.model.tree.nodes[self.zoom].parent
        {
            self.navigate(parent);
        }
        self.sidebar(ctx);
        self.status(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.background).inner_margin(6))
            .show(ctx, |ui| {
                if let Some(error) = self.error.clone() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(language.message(&error))
                                .small()
                                .color(palette.error),
                        );
                        if ui.small_button(language.text("Dismiss")).clicked() {
                            self.error = None;
                        }
                    });
                }
                if self.loaded {
                    self.toolbar(ui);
                    if !self.color_by_volume {
                        self.file_legend(ui);
                    }
                    self.canvas(ui);
                } else {
                    self.welcome(ui);
                }
            });
        egui::Window::new("Space Sniffer")
            .open(&mut self.help)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(
                    language
                        .text("Choose any drive or folder. Changes update the map automatically."),
                );
                ui.label(language.text(
                    "The first scan fills the map progressively; sizes show discovered data.",
                ));
                ui.label(language.text("Click: inspect. Double-click: zoom. Backspace: parent."));
                ui.label(language.format(
                    "{0}: choose root. F5: optional full rescan.",
                    &[&crate::platform::OPEN_SHORTCUT_LABEL],
                ));
                ui.separator();
                ui.monospace("*.zip; >100mb; |backup*");
                ui.label(language.text("Combine filename and size filters with semicolons."));
                ui.label(language.text("MB uses decimal bytes; MiB uses binary bytes."));
                ui.separator();
                ui.label(language.text("Logical file sizes; hard links count per path."));
                ui.label(language.text("Links and reparse points are not traversed."));
                ui.label(language.text("Watcher errors trigger automatic recovery."));
                ui.label(language.text("GPLv3 licensed · No telemetry · No deletion actions"));
            });
        if self.updates_ui.window(ctx, language) {
            let root = self
                .loaded
                .then(|| self.model.tree.nodes[self.model.tree.root].path.clone());
            self.updates_ui.restart(ctx, root.as_deref());
        }
        crate::settings::show(ctx, &mut self.settings_open, &mut self.preferences);
    }
}

#[cfg(not(target_os = "windows"))]
impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        App::save(self, storage);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
        #[cfg(feature = "screenshots")]
        capture_gpu_frame(ctx);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop();
    }
}

struct DrawTile {
    id: usize,
    rect: Rect,
    container: bool,
    bytes: u64,
    collapsed: usize,
    colors: [Color32; 2],
    volume: Option<usize>,
}

struct VolumeSnapshot {
    drives: Vec<PathBuf>,
    volumes: crate::platform::volumes::Volumes,
}

struct MapCache {
    root: usize,
    depth: usize,
    area: Rect,
    revision: u64,
    tiles: Vec<DrawTile>,
}

struct ChildList {
    parent: usize,
    revision: u64,
    ids: Vec<usize>,
    cursor: usize,
    has_more: bool,
    complete: bool,
}

struct PendingFilter {
    query: String,
    job: FilterJob,
}

struct PreparedModel {
    receiver: std::sync::mpsc::Receiver<Result<LiveTree, String>>,
    query: String,
}

fn drop_in_background(value: impl Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("retire-map".into())
        .spawn(move || drop(value));
}

fn collect_tiles(
    tree: &ScanTree,
    weights: &[u64],
    id: usize,
    rect: Rect,
    remaining: usize,
    out: &mut Vec<DrawTile>,
) {
    collect_tiles_with_limit(tree, weights, id, rect, remaining, out, 8000);
}

fn collect_tiles_with_limit(
    tree: &ScanTree,
    weights: &[u64],
    id: usize,
    rect: Rect,
    remaining: usize,
    out: &mut Vec<DrawTile>,
    ceiling: usize,
) {
    if out.len() >= ceiling || rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let node = &tree.nodes[id];
    let container = node.is_dir()
        && remaining > 0
        && rect.width() > 60.0
        && rect.height() > 44.0
        && !node.children.is_empty();
    out.push(DrawTile {
        id,
        rect,
        container,
        bytes: weights[id],
        collapsed: 0,
        colors: tile_colors(node),
        volume: None,
    });
    if !container || out.len() >= ceiling {
        return;
    }
    let inner = Rect::from_min_max(rect.min + Vec2::new(3.0, 20.0), rect.max - Vec2::splat(4.0));
    let items = space_sniffer::map_items::visible_items_with_total(
        &node.children,
        weights,
        weights[id],
        inner.area(),
        1024.min(ceiling - out.len()),
    );
    let layout = treemap::layout(
        &items.items,
        treemap::Rect {
            x: inner.min.x,
            y: inner.min.y,
            width: inner.width(),
            height: inner.height(),
        },
    );
    let siblings = layout.len();
    for (index, tile) in layout.into_iter().enumerate() {
        let bounds = Rect::from_min_size(
            Pos2::new(tile.rect.x, tile.rect.y),
            Vec2::new(tile.rect.width, tile.rect.height),
        );
        if tile.id == space_sniffer::map_items::COLLAPSED_ID {
            out.push(DrawTile {
                id,
                rect: bounds,
                container: false,
                bytes: items.collapsed_bytes,
                collapsed: items.collapsed_count,
                colors: MAP_PALETTES.map(|palette| palette.file),
                volume: None,
            });
            continue;
        }
        // Reserve one rectangle for each remaining sibling. A deep branch
        // cannot exhaust the global cap and hide whole later folders.
        collect_tiles_with_limit(
            tree,
            weights,
            tile.id,
            bounds,
            remaining - 1,
            out,
            ceiling - (siblings - index - 1),
        );
    }
}

const MIXED_VOLUME_COLOR: Color32 = Color32::from_rgb(76, 84, 98);

fn volume_color(index: usize) -> Color32 {
    const COLORS: [[u8; 3]; 12] = [
        [44, 110, 155],
        [146, 82, 51],
        [47, 122, 94],
        [131, 79, 151],
        [156, 57, 89],
        [121, 109, 40],
        [44, 121, 133],
        [95, 90, 166],
        [160, 86, 109],
        [83, 123, 49],
        [144, 93, 128],
        [83, 103, 137],
    ];
    let [r, g, b] = COLORS[index % COLORS.len()];
    Color32::from_rgb(r, g, b)
}

#[derive(Clone, Copy)]
struct MapPalette {
    folder: Color32,
    application: Color32,
    file: Color32,
}

const APP_SUFFIXES: &[&str] = if cfg!(target_os = "linux") {
    &[".deb", ".AppImage", ".snap", ".flatpak"]
} else {
    &[".exe"]
};

const MAP_PALETTES: [MapPalette; 2] = [
    MapPalette {
        folder: Color32::from_rgb(42, 55, 75),
        application: Color32::from_rgb(113, 94, 157),
        file: Color32::from_rgb(76, 99, 128),
    },
    MapPalette {
        folder: Color32::from_rgb(145, 108, 70),
        application: Color32::from_rgb(81, 128, 169),
        file: Color32::from_rgb(174, 133, 88),
    },
];

fn tile_colors(node: &Node) -> [Color32; 2] {
    let is_application = node.kind == EntryKind::File
        && node.path.extension().is_some_and(|extension| {
            APP_SUFFIXES
                .iter()
                .any(|suffix| extension.eq_ignore_ascii_case(&suffix[1..]))
        });
    MAP_PALETTES.map(|palette| {
        if node.is_dir() {
            palette.folder
        } else if is_application {
            palette.application
        } else {
            palette.file
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_palette_uses_application_formats_for_the_current_platform() {
        let tree = tree(0);
        let mut folder = tree.nodes[1].clone();
        folder
            .path
            .set_file_name(format!("folder{}", APP_SUFFIXES[0]));
        assert_eq!(
            tile_colors(&folder),
            MAP_PALETTES.map(|palette| palette.folder)
        );

        let mut file = tree.nodes[2].clone();
        let (application_files, foreign_format): (&[&str], &str) = if cfg!(target_os = "linux") {
            (
                &[
                    "setup.DEB",
                    "viewer.AppImage",
                    "browser.snap",
                    "editor.flatpak",
                ],
                "setup.exe",
            )
        } else {
            (&["setup.EXE"], "package.deb")
        };
        for name in ["archive.zip", "library.so", "no-extension", foreign_format] {
            file.path.set_file_name(name);
            assert_eq!(tile_colors(&file), MAP_PALETTES.map(|palette| palette.file));
        }
        for name in application_files {
            file.path.set_file_name(name);
            assert_eq!(
                tile_colors(&file),
                MAP_PALETTES.map(|palette| palette.application)
            );
        }
    }

    #[test]
    fn volume_colors_reuse_geometry_and_settings_survive_restart() {
        #[derive(Default)]
        struct Storage(std::collections::HashMap<String, String>);
        impl eframe::Storage for Storage {
            fn get_string(&self, key: &str) -> Option<String> {
                self.0.get(key).cloned()
            }
            fn set_string(&mut self, key: &str, value: String) {
                self.0.insert(key.into(), value);
            }
            fn flush(&mut self) {}
        }
        let ctx = egui::Context::default();
        let mut storage = Storage::default();
        eframe::set_value(&mut storage, "check-for-updates-on-startup", &false);
        let mut app = App::new(&ctx, Some(&storage), None);
        assert!(!app.color_by_volume);
        app.install_model(LiveTree::new(tree(0)));
        let input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            ..Default::default()
        };
        let _ = ctx.run(input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.canvas(ui));
        });
        let before: Vec<_> = app
            .map_cache
            .as_ref()
            .unwrap()
            .tiles
            .iter()
            .map(|tile| (tile.id, tile.rect, tile.bytes))
            .collect();
        let allocation = app.map_cache.as_ref().unwrap().tiles.as_ptr();
        app.color_by_volume = true;
        let _ = ctx.run(input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.canvas(ui));
        });
        assert_eq!(allocation, app.map_cache.as_ref().unwrap().tiles.as_ptr());
        assert_eq!(
            before,
            app.map_cache
                .as_ref()
                .unwrap()
                .tiles
                .iter()
                .map(|tile| (tile.id, tile.rect, tile.bytes))
                .collect::<Vec<_>>()
        );
        app.save(&mut storage);
        let restored = App::new(&ctx, Some(&storage), None);
        assert!(restored.color_by_volume);
        assert_eq!(
            eframe::get_value::<bool>(&storage, "check-for-updates-on-startup"),
            Some(false)
        );
        app.refresh_volumes(Some(Path::new(&app.path.clone())));
        assert!(app.map_cache.is_none());
    }

    #[test]
    fn every_language_and_theme_settles_without_animating_the_idle_window() {
        for language in Language::ALL {
            for theme in [Theme::Light, Theme::Dark] {
                let ctx = egui::Context::default();
                let mut app = App::empty(ctx.clone());
                app.preferences = Preferences {
                    language,
                    theme,
                    ..Preferences::default()
                };
                theme.apply(&ctx);
                let mut delay = Duration::ZERO;
                for frame in 0..12 {
                    let output = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                Pos2::ZERO,
                                Vec2::new(800.0, 520.0),
                            )),
                            time: Some(frame as f64),
                            ..Default::default()
                        },
                        |ctx| app.draw(ctx),
                    );
                    delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                    assert!(!output.shapes.is_empty());
                }
                assert_eq!(delay, Duration::MAX, "{language:?} {theme:?} stayed active");
                assert!(
                    app.live.is_none(),
                    "appearance choices must not start scanning"
                );
            }
        }
    }

    #[test]
    fn waiting_for_scan_progress_does_not_continuously_request_frames() {
        let ctx = egui::Context::default();
        let mut app = App::empty(ctx.clone());
        app.install_model(LiveTree::new(tree(0)));
        app.loading = true;
        app.partial = true;
        let mut delay = Duration::ZERO;
        for frame in 0..10 {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 760.0))),
                    time: Some(frame as f64),
                    ..Default::default()
                },
                |ctx| app.draw(ctx),
            );
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        assert_eq!(
            delay,
            Duration::MAX,
            "Waiting for metadata must not animate the entire map"
        );
    }

    #[test]
    fn preview_queue_is_drained_without_requesting_an_empty_followup_frame() {
        let ctx = egui::Context::default();
        let mut app = App::empty(ctx.clone());
        let (sender, receiver) = std::sync::mpsc::sync_channel(4);
        app.live = Some(LiveHandle {
            receiver,
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        });
        for _ in 0..5 {
            let _ = ctx.run(Default::default(), |_| {});
        }
        let root = tree(0).nodes.remove(0);
        sender
            .send(LiveEvent::Preview {
                start: 0,
                nodes: vec![root],
            })
            .unwrap();
        let output = ctx.run(Default::default(), |_| app.poll_live());
        assert!(app.loaded);
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            Duration::MAX
        );
        sender.send(LiveEvent::Changes(Vec::new())).unwrap();
        sender
            .send(LiveEvent::Progress(ScanProgress {
                files: 123,
                ..Default::default()
            }))
            .unwrap();
        let _ = ctx.run(Default::default(), |_| app.poll_live());
        let _ = ctx.run(Default::default(), |_| app.poll_live());
        assert_eq!(app.progress.as_ref().unwrap().files, 123);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "manual CPU rasterization benchmark"]
    fn profile_dense_software_frames() {
        use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
        let ctx = egui::Context::default();
        let mut app = App::empty(ctx.clone());
        app.install_model(LiveTree::new(tiled_tree()));
        let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let mut pixels = vec![[0_u8; 4]; 1920 * 1080];
        let mut timings = Vec::new();
        for frame in 0..30 {
            app.invalidate();
            let started = Instant::now();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0))),
                    events: vec![egui::Event::PointerMoved(Pos2::new(
                        600.0 + frame as f32 * 13.0,
                        400.0,
                    ))],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.canvas(ui));
                },
            );
            let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
            renderer.render(
                &mut BufferMutRef::new(&mut pixels, 1920, 1080),
                &primitives,
                &output.textures_delta,
                output.pixels_per_point,
            );
            if frame >= 5 {
                timings.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        timings.sort_by(f64::total_cmp);
        println!(
            "CPU rasterization, {} tiles, 1920x1080: median {:.3}ms p95 {:.3}ms max {:.3}ms (no GDI presentation)",
            app.map_cache.as_ref().unwrap().tiles.len(),
            timings[12],
            timings[23],
            timings[24]
        );
    }

    #[test]
    fn right_click_targets_the_folder_or_file_without_zooming() {
        use egui::{Event, PointerButton, epaint::Shape};
        for id in [1, 2] {
            let ctx = egui::Context::default();
            ctx.style_mut(|style| style.animation_time = 0.);
            let mut app = App::empty(ctx.clone());
            app.install_model(LiveTree::new(tree(0)));
            let draw = |app: &mut App, events| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 520.))),
                    events,
                    ..Default::default()
                };
                ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.canvas(ui));
                })
            };
            draw(&mut app, vec![]);
            let tile = app
                .map_cache
                .as_ref()
                .unwrap()
                .tiles
                .iter()
                .find(|tile| tile.id == id)
                .unwrap();
            let pos = tile.rect.center_top() + Vec2::new(0., 10.);
            for pressed in [true, false] {
                draw(
                    &mut app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Secondary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            let output = draw(&mut app, vec![]);
            assert_eq!((app.selected, app.zoom), (id, 0));
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            let actions = if cfg!(target_os = "windows") {
                ["Open in Explorer", "Show in Explorer"]
            } else {
                ["Open in file manager", "Show in folder"]
            };
            assert!(labels.contains(&actions[id - 1]), "{labels:?}");
            assert!(labels.contains(&"Copy path"));
        }
    }

    #[test]
    fn map_tooltip_stays_readable_and_inside_the_window() {
        for size in [Vec2::new(800.0, 520.0), Vec2::new(1280.0, 760.0)] {
            for corner in [
                Align2::CENTER_CENTER,
                Align2::LEFT_TOP,
                Align2::RIGHT_BOTTOM,
            ] {
                let ctx = egui::Context::default();
                ctx.style_mut(|style| {
                    style.animation_time = 0.0;
                    style.interaction.tooltip_delay = 0.0;
                    style.interaction.show_tooltips_only_when_still = false;
                });
                let mut app = App::empty(ctx.clone());
                let mut source = tree(0);
                source.nodes.truncate(1);
                let node = &mut source.nodes[0];
                node.name = "a".into();
                node.path = PathBuf::from("a");
                node.kind = EntryKind::File;
                node.children.clear();
                app.install_model(LiveTree::new(source));
                let screen = Rect::from_min_size(Pos2::ZERO, size);
                let mut pointer = None;
                for frame in 0..10 {
                    if frame == 5 {
                        // Simulate moving from a short entry to a long one on the same canvas.
                        let node = &mut app.model.tree.nodes[0];
                        node.name =
                            "a_long_filename_with_underscores_and_no_spaces_latest.tsv.gz".into();
                        node.path = PathBuf::from("downloads").join(&node.name);
                    }
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(frame as f64 * 0.1),
                        events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                        ..Default::default()
                    };
                    let _ = ctx.run(input, |ctx| {
                        app.sidebar(ctx);
                        app.status(ctx);
                        egui::CentralPanel::default().show(ctx, |ui| app.canvas(ui));
                    });
                    pointer = Some(
                        corner.pos_in_rect(&app.map_cache.as_ref().unwrap().area.shrink(20.0)),
                    );
                }
                let tooltips = ctx.memory(|mem| {
                    mem.areas()
                        .visible_layer_ids()
                        .into_iter()
                        .filter(|layer| layer.order == egui::Order::Tooltip)
                        .collect::<Vec<_>>()
                });
                assert_eq!(tooltips.len(), 1, "window {size:?}, pointer {pointer:?}");
                let tooltip = egui::AreaState::load(&ctx, tooltips[0].id).unwrap().rect();
                assert!(
                    tooltip.width() >= 250.0 && tooltip.height() < 200.0,
                    "tooltip squeezed into a narrow column: {tooltip:?}"
                );
                assert!(
                    screen.contains_rect(tooltip),
                    "tooltip {tooltip:?} outside window {screen:?}"
                );
            }
        }
    }

    /// In-memory UI work only: no filesystem I/O, window, GPU, or OS paint.
    /// Run with `cargo test --release --bin space-sniffer profile_million -- --ignored --nocapture`.
    #[test]
    #[ignore = "manual million-entry UI benchmark"]
    fn profile_million_entry_frames() {
        let ctx = egui::Context::default();
        let mut app = App::empty(ctx.clone());
        let source = tree(1_000_000);
        let started = Instant::now();
        let model = LiveTree::new(source);
        println!(
            "million-node model: {:.3} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        app.install_model(model);
        let render = |app: &mut App| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 760.0))),
                ..Default::default()
            };
            let started = Instant::now();
            let _ = ctx.run(input, |ctx| {
                app.sidebar(ctx);
                app.status(ctx);
                egui::CentralPanel::default().show(ctx, |ui| app.canvas(ui));
            });
            started.elapsed().as_secs_f64() * 1000.0
        };
        let mut rebuilt = Vec::new();
        let mut cached = Vec::new();
        for _ in 0..21 {
            app.invalidate();
            rebuilt.push(render(&mut app));
            cached.push(render(&mut app));
        }
        rebuilt.sort_by(f64::total_cmp);
        cached.sort_by(f64::total_cmp);
        println!(
            "million-node egui frame rebuilt: median {:.3} ms, p95 {:.3} ms; cached: median {:.3} ms, p95 {:.3} ms",
            rebuilt[10], rebuilt[19], cached[10], cached[19]
        );
        app.query = "*.zip; >0B".into();
        let mut slices = Vec::new();
        let started = Instant::now();
        app.apply_filter();
        slices.push(started.elapsed().as_secs_f64() * 1000.0);
        while app.filter_job.is_some() {
            let started = Instant::now();
            app.advance_filter();
            slices.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        println!(
            "million-node filter: {} slices, longest UI call {:.3}ms, total CPU {:.3}ms",
            slices.len(),
            slices.iter().copied().fold(0.0_f64, f64::max),
            slices.iter().sum::<f64>()
        );
        let started = Instant::now();
        app.install_model(LiveTree::new(tree(0)));
        println!(
            "replace million-node model on UI: {:.3} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    fn tiled_tree() -> ScanTree {
        let mut source = tree(0);
        source.nodes.truncate(1);
        source.nodes[0].children.clear();
        source.nodes[0].size = 64 * 128 * 1024;
        for directory in 0..64 {
            let id = source.nodes.len();
            let path = source.nodes[0].path.join(format!("folder{directory}"));
            source.nodes[0].children.push(id);
            source.nodes.push(Node {
                name: format!("folder{directory}"),
                path: path.clone(),
                kind: EntryKind::Directory,
                size: 128 * 1024,
                children: (id + 1..id + 129).collect(),
                parent: Some(0),
                modified: None,
            });
            for file in 0..128 {
                source.nodes.push(Node {
                    name: format!("file{file}.bin"),
                    path: path.join(format!("file{file}.bin")),
                    kind: EntryKind::File,
                    size: 1024,
                    children: Vec::new(),
                    parent: Some(id),
                    modified: None,
                });
            }
        }
        source.stats.files = 8192;
        source.stats.directories = 65;
        source
    }

    #[test]
    fn dense_map_keeps_every_top_level_folder_when_the_tile_budget_is_full() {
        let source = tiled_tree();
        let weights = source
            .nodes
            .iter()
            .map(|node| node.size)
            .collect::<Vec<_>>();
        let mut tiles = Vec::new();
        collect_tiles(
            &source,
            &weights,
            0,
            Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0)),
            4,
            &mut tiles,
        );
        assert!(tiles.len() <= 8000);
        for &directory in &source.nodes[0].children {
            assert!(tiles.iter().any(|tile| tile.id == directory));
        }
    }

    /// Exercises the global drawing cap, text, colors, and shape submission.
    #[test]
    #[ignore = "manual dense-map UI benchmark"]
    fn profile_dense_map_frames() {
        let ctx = egui::Context::default();
        let mut app = App::empty(ctx.clone());
        app.install_model(LiveTree::new(tiled_tree()));
        let mut rebuilt = Vec::new();
        let mut cached = Vec::new();
        for pass in 0..42 {
            if pass % 2 == 0 {
                app.invalidate();
            }
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0))),
                ..Default::default()
            };
            let started = Instant::now();
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.canvas(ui));
            });
            let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            if pass % 2 == 0 {
                rebuilt.push(ms);
            } else {
                cached.push(ms);
            }
        }
        rebuilt.sort_by(f64::total_cmp);
        cached.sort_by(f64::total_cmp);
        println!(
            "dense map {} tiles, rebuild+tessellate median {:.3}ms p95 {:.3}ms; cached+tessellate median {:.3}ms p95 {:.3}ms",
            app.map_cache.as_ref().unwrap().tiles.len(),
            rebuilt[10],
            rebuilt[19],
            cached[10],
            cached[19]
        );
    }

    fn tree(extra: usize) -> ScanTree {
        let root = std::path::absolute("test-root").unwrap();
        let nodes = vec![
            Node {
                name: "test-root".into(),
                path: root.clone(),
                kind: EntryKind::Directory,
                size: 30,
                children: vec![1],
                parent: None,
                modified: None,
            },
            Node {
                name: "nested".into(),
                path: root.join("nested"),
                kind: EntryKind::Directory,
                size: 30,
                children: vec![2, 3],
                parent: Some(0),
                modified: None,
            },
            Node {
                name: "one.zip".into(),
                path: root.join("nested/one.zip"),
                kind: EntryKind::File,
                size: 10,
                children: vec![],
                parent: Some(1),
                modified: None,
            },
            Node {
                name: "two.bin".into(),
                path: root.join("nested/two.bin"),
                kind: EntryKind::File,
                size: 20,
                children: vec![],
                parent: Some(1),
                modified: None,
            },
        ];
        let mut tree = ScanTree {
            nodes,
            root: 0,
            stats: ScanStats {
                files: 2,
                directories: 2,
                ..Default::default()
            },
        };
        for i in 0..extra {
            let id = tree.nodes.len();
            tree.nodes.push(Node {
                name: format!("extra{i}.zip"),
                path: root.join(format!("extra{i}.zip")),
                kind: EntryKind::File,
                size: 1,
                children: vec![],
                parent: Some(0),
                modified: None,
            });
            tree.nodes[0].children.push(id);
            tree.nodes[0].size += 1;
            tree.stats.files += 1;
        }
        tree
    }

    #[test]
    fn startup_has_no_demo_and_does_not_scan_without_a_root() {
        let app = App::empty(egui::Context::default());
        assert!(!app.loaded);
        assert!(!app.loading);
        assert!(app.live.is_none());
        assert!(app.path.is_empty());
        assert_eq!(app.model.tree.total_size(), 0);
    }

    #[test]
    fn child_list_stops_after_displayed_rows_and_slices_sparse_filters() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(20_000)));
        let (ids, more, complete) = app.child_list(0);
        assert_eq!(ids.len(), 100);
        assert!(more && complete);
        assert_eq!(app.list_cache.as_ref().unwrap().cursor, 0);

        app.query = "absent-pattern".into();
        app.apply_filter();
        let (ids, more, complete) = app.child_list(0);
        assert!(ids.is_empty());
        assert!(!more && !complete);
        assert_eq!(app.list_cache.as_ref().unwrap().cursor, 4096);
        for _ in 0..5 {
            app.child_list(0);
        }
        assert!(app.list_cache.as_ref().unwrap().complete);
        assert!(app.list_cache.as_ref().unwrap().ids.is_empty());
    }

    #[test]
    fn sliced_filter_defers_live_changes_until_its_atomic_commit() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(40_000)));
        let path = app.model.tree.nodes[2].path.clone();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        sender
            .send(LiveEvent::Changes(vec![Change::Upsert {
                path,
                kind: EntryKind::File,
                size: 100,
                modified: None,
            }]))
            .unwrap();
        app.live = Some(LiveHandle {
            receiver,
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        });
        app.query = "*.zip".into();
        app.filter_job = Some(PendingFilter {
            query: app.query.clone(),
            job: app.model.begin_filter(&app.query).unwrap(),
        });
        app.poll_live();
        assert_eq!(app.model.tree.nodes[2].size, 10);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.filter_job.is_some() && Instant::now() < deadline {
            app.advance_filter();
        }
        assert!(app.filter_job.is_none());
        assert_eq!(app.model.weights[0], 40_010);
        app.poll_live();
        assert_eq!(app.model.tree.nodes[2].size, 100);
        assert_eq!(app.model.weights[0], 40_100);
    }

    #[test]
    fn completed_large_map_keeps_the_old_filtered_view_while_preparing() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(0)));
        app.navigate(1);
        app.selected = 2;
        app.query = "*.zip".into();
        app.apply_filter();
        app.install_model(LiveTree::new(tree(40_000)));
        assert!(app.prepared_model.is_some());
        assert_eq!(app.model.tree.nodes.len(), 4);
        assert_eq!(app.model.weights[0], 10);
        // An invalid newer query must retain the last valid filter on Ready.
        app.query = ">oops".into();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.prepared_model.is_some() && Instant::now() < deadline {
            app.poll_live();
            std::thread::yield_now();
        }
        assert!(app.prepared_model.is_none());
        assert_eq!(app.model.tree.nodes.len(), 40_004);
        assert_eq!(app.model.weights[0], 40_010);
        assert_eq!(app.applied, "*.zip");
        assert_eq!((app.zoom, app.selected), (1, 2));
        assert!(app.filter_error.is_some());
    }

    #[test]
    fn root_resync_prepares_index_off_ui_and_preserves_navigation_and_filter() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(0)));
        app.navigate(1);
        app.selected = 2;
        app.query = "*.zip".into();
        app.apply_filter();
        let snapshot = tree(40_000);
        app.receive_changes(vec![Change::ReplaceSubtree {
            path: snapshot.nodes[snapshot.root].path.clone(),
            tree: snapshot,
        }]);
        assert!(app.prepared_model.is_some());
        assert_eq!(app.model.tree.nodes.len(), 4);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.prepared_model.is_some() && Instant::now() < deadline {
            app.poll_live();
            std::thread::yield_now();
        }
        assert!(app.prepared_model.is_none());
        assert_eq!(app.model.weights[0], 40_010);
        assert_eq!((app.zoom, app.selected), (1, 2));
        assert_eq!(app.applied, "*.zip");
    }

    #[test]
    fn restarting_a_scan_keeps_a_filter_requested_before_its_job_finished() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(40_000)));
        app.query = "*.bin".into();
        app.filter_job = Some(PendingFilter {
            query: app.query.clone(),
            job: app.model.begin_filter(&app.query).unwrap(),
        });
        app.stop();
        assert!(app.query_changed.is_some());
        // A new-root seed is cheap enough to establish the requested filter
        // immediately, before its first files arrive.
        app.loaded = false;
        let source = tree(0);
        app.install_preview(0, preview_nodes(&source, 0..1));
        app.install_preview(1, preview_nodes(&source, 1..source.nodes.len()));
        assert_eq!(app.applied, "*.bin");
        assert_eq!(app.model.weights[0], 20);
        assert!(app.filter_job.is_none());
    }

    #[test]
    fn updates_preserve_zoom_selection_and_valid_filter() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(0)));
        app.navigate(1);
        app.selected = 2;
        app.query = "*.zip".into();
        app.apply_filter();
        let path = app.model.tree.nodes[2].path.clone();
        app.apply_changes(&[Change::Upsert {
            path: path.clone(),
            kind: EntryKind::File,
            size: 50,
            modified: None,
        }]);
        assert_eq!(app.model.tree.nodes[app.zoom].name, "nested");
        assert_eq!(app.model.tree.nodes[app.selected].path, path);
        assert_eq!(app.model.weights[app.zoom], 50);
        assert_eq!(app.model.tree.total_size(), 70);
        app.apply_changes(&[Change::Remove(path)]);
        assert_eq!(app.model.tree.nodes[app.selected].name, "nested");
        assert_eq!(app.model.weights[app.zoom], 0);
    }

    #[test]
    fn resync_with_invalid_query_retains_last_valid_filter_and_navigation() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(0)));
        app.navigate(1);
        app.selected = 2;
        app.query = "*.zip".into();
        app.apply_filter();
        app.query = ">oops".into();
        app.apply_filter();
        app.install_model(LiveTree::new(tree(100)));
        assert_eq!(app.model.weights.len(), app.model.tree.nodes.len());
        assert_eq!(app.model.weights[app.model.tree.root], 110);
        assert!(app.filter_error.is_some());
        assert_eq!(app.applied, "*.zip");
        assert_eq!(app.model.tree.nodes[app.zoom].name, "nested");
    }

    #[test]
    fn deleting_current_folder_returns_to_a_live_ancestor() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(0)));
        app.navigate(1);
        let path = app.model.tree.nodes[1].path.clone();
        app.apply_changes(&[Change::Remove(path)]);
        assert_eq!(app.zoom, app.model.tree.root);
        assert_eq!(app.selected, app.model.tree.root);
        assert_eq!(app.model.tree.total_size(), 0);
    }

    #[test]
    fn content_writes_without_size_changes_keep_geometry_and_list_caches() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(0)));
        let revision = app.revision;
        let geometry = app.map_revision;
        let path = app.model.tree.nodes[2].path.clone();
        app.apply_changes(&[Change::Upsert {
            path,
            kind: EntryKind::File,
            size: 10,
            modified: Some(std::time::SystemTime::now()),
        }]);
        assert_eq!(app.map_revision, geometry);
        assert_eq!(app.revision, revision);
        assert!(app.updates > 0);
    }

    #[test]
    fn changes_outside_the_zoomed_folder_leave_geometry_cached() {
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(1)));
        app.navigate(1);
        let geometry = app.map_revision;
        let path = app.model.tree.nodes[4].path.clone();
        app.apply_changes(&[Change::Upsert {
            path,
            kind: EntryKind::File,
            size: 20,
            modified: None,
        }]);
        assert_eq!(app.map_revision, geometry);
        assert_eq!(app.model.tree.nodes[app.zoom].size, 30);
        assert_eq!(app.model.tree.total_size(), 50);
    }

    fn preview_nodes(tree: &ScanTree, range: std::ops::Range<usize>) -> Vec<Node> {
        tree.nodes[range]
            .iter()
            .map(|node| {
                let mut node = node.clone();
                node.children.clear();
                if node.is_dir() {
                    node.size = 0;
                }
                node
            })
            .collect()
    }

    #[test]
    fn map_is_drawable_and_navigable_before_ready_then_preserves_the_view() {
        let source = tree(100);
        let mut app = App::empty(egui::Context::default());
        app.install_preview(0, preview_nodes(&source, 0..1));
        app.install_preview(1, preview_nodes(&source, 1..3));
        assert!(app.loaded && app.loading && app.partial);
        assert_eq!(app.model.tree.total_size(), 10);
        let mut tiles = Vec::new();
        collect_tiles(
            &app.model.tree,
            &app.model.weights,
            0,
            Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0)),
            4,
            &mut tiles,
        );
        assert!(tiles.iter().any(|tile| tile.bytes > 0 && !tile.container));
        app.navigate(1);
        app.selected = 2;
        app.query = "*.zip".into();
        app.apply_filter();
        app.install_preview(3, preview_nodes(&source, 3..source.nodes.len()));
        assert_eq!(app.model.weights[0], 110);
        assert_eq!(app.zoom, 1);
        assert_eq!(app.selected, 2);
        app.install_model(LiveTree::new(source));
        assert!(!app.loading && !app.partial);
        assert_eq!(app.model.weights[0], 110);
        assert_eq!(app.zoom, 1);
        assert_eq!(app.selected, 2);
    }

    #[test]
    fn stopping_the_initial_scan_keeps_a_marked_partial_map() {
        let source = tree(0);
        let mut app = App::empty(egui::Context::default());
        app.install_preview(0, preview_nodes(&source, 0..1));
        app.install_preview(1, preview_nodes(&source, 1..source.nodes.len()));
        app.stop();
        assert!(app.loaded && app.partial);
        assert!(!app.loading);
        assert_eq!(app.model.tree.total_size(), 30);
    }

    #[test]
    fn invalid_preview_chunk_keeps_the_map_until_authoritative_ready() {
        let source = tree(0);
        let mut app = App::empty(egui::Context::default());
        app.install_preview(0, preview_nodes(&source, 0..1));
        app.install_preview(99, preview_nodes(&source, 1..3));
        assert!(app.error.is_some());
        assert_eq!(app.model.tree.nodes.len(), 1);
        app.install_model(LiveTree::new(source));
        assert!(app.error.is_none());
        assert!(!app.partial);
        assert_eq!(app.model.tree.total_size(), 30);
    }

    #[test]
    fn optional_rescan_preserves_the_complete_map_and_navigation_until_ready() {
        let source = tree(0);
        let mut app = App::empty(egui::Context::default());
        app.install_model(LiveTree::new(tree(0)));
        app.navigate(1);
        app.selected = 2;
        app.loading = true;
        app.install_preview(0, preview_nodes(&source, 0..1));
        app.install_preview(1, preview_nodes(&source, 1..source.nodes.len()));
        assert!(!app.partial);
        assert_eq!(app.model.tree.total_size(), 30);
        assert_eq!(app.zoom, 1);
        assert_eq!(app.selected, 2);
        app.install_model(LiveTree::new(tree(10)));
        assert_eq!(app.model.tree.total_size(), 40);
        assert_eq!(app.zoom, 1);
        assert_eq!(app.selected, 2);
        assert!(!app.loading);
    }
}
