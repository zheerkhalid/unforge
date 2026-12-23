//! Application state, background work plumbing and the window frame
//! (header, navigation rail, dialogs, toasts).

use super::theme::{self, pal, pal_ctx, regular, semibold, Icon};
use super::widgets;
use super::wizard::{Step, WizMsg, Wizard};
use crate::backup::{self, HistoryEntry};
use crate::env::{self, Env};
use crate::extensions::{self, Extension};
use crate::icons::IconImage;
use crate::model::Program;
use crate::programs::Broken;
use crate::settings::Settings;
use crate::snapshot::{self, ChangeSet};
use crate::startup::StartupEntry;
use crate::{appx, demo, icons, programs, startup, sys};
use eframe::egui::{
    self, vec2, Align, Align2, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, RichText,
    Sense, Stroke, TextureHandle, Ui,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

/// How the app was started.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Show invented data and never change the system.
    pub demo: bool,
    /// Render one frame of the chosen view to this PNG, then exit.
    pub screenshot: Option<PathBuf>,
    /// Which tab / panel to open first (`programs`, `store`, `startup`, `broken`,
    /// `history`, `settings`, `details`, `wizard`, `wizard-prepare`, `wizard-done`, `about`,
    /// `extensions`, `changes`, `confirm`, `wizard-running`).
    pub view: Option<String>,
    /// Force the light theme (for screenshots).
    pub light: bool,
    /// Self-test: use this sandbox instead of the real machine.
    pub sandbox: Option<Env>,
    /// Self-test: uninstall the program with this name without any clicks and
    /// write what happened to the shared log.
    pub autopilot: Option<(String, Arc<std::sync::Mutex<Vec<String>>>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Programs,
    Store,
    Startup,
    Extensions,
    Broken,
    Changes,
    History,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    Large,
    Recent,
    Old,
    Store,
    System,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortCol {
    Name,
    Publisher,
    Version,
    Size,
    Date,
}

pub enum Msg {
    Programs(u64, Vec<Program>),
    Store(u64, Result<Vec<Program>, String>),
    Broken(u64, Vec<Broken>),
    Icon(u64, String, IconImage),
    Size(u64, String, u64),
    Startup(Vec<StartupEntry>),
    Extensions(Vec<Extension>),
    Wizard(WizMsg),
    Toast(String, bool),
    /// A background job changed the registry / history: reload what is shown.
    Reload,
}

pub enum ConfirmAction {
    DeleteLeftovers,
    DeleteStartup(String),
    RemoveBroken(String),
    RestoreBackup(String),
    ClearChanges,
}

pub struct Confirm {
    pub title: String,
    pub intro: String,
    pub lines: Vec<String>,
    pub button: String,
    pub action: ConfirmAction,
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub born: Instant,
}

struct Shot {
    path: PathBuf,
    frames: u32,
    requested: bool,
}

pub struct App {
    pub(super) env: Arc<Env>,
    pub(super) demo: bool,
    pub(super) elevated: bool,
    pub(super) settings: Settings,
    pub(super) tab: Tab,

    pub(super) programs: Vec<Program>,
    pub(super) store: Vec<Program>,
    pub(super) programs_loading: bool,
    pub(super) store_loading: bool,
    pub(super) store_error: Option<String>,
    pub(super) broken: Vec<Broken>,
    pub(super) generation: u64,
    pub(super) bg_cancel: Arc<AtomicBool>,
    pub(super) icons: HashMap<String, TextureHandle>,

    pub(super) search: String,
    pub(super) focus_search: bool,
    pub(super) filter: Filter,
    pub(super) sort: (SortCol, bool),
    pub(super) checked: HashSet<String>,
    pub(super) selected: Option<String>,

    pub(super) startup: Vec<StartupEntry>,
    pub(super) startup_loaded: bool,
    pub(super) startup_loading: bool,
    pub(super) history: Vec<HistoryEntry>,
    pub(super) history_open: Option<usize>,
    pub(super) extensions: Vec<Extension>,
    pub(super) extensions_loaded: bool,
    pub(super) extensions_loading: bool,
    pub(super) ext_filter: Option<extensions::Browser>,
    pub(super) ext_cancel: Arc<AtomicBool>,
    /// What changed between the times UnForge was opened, newest first.
    pub(super) changes: Vec<ChangeSet>,
    /// The list generation that was last written to the snapshot file.
    snapshot_generation: u64,
    /// Scroll offset and visible height of the program list (for the arrow keys).
    pub(super) list_scroll: (f32, f32),
    pub(super) scroll_to: Option<f32>,

    pub(super) wizard: Option<Wizard>,
    /// The window was closed while something was being removed: close as soon
    /// as that has stopped and is in the history.
    closing: Option<Instant>,
    pub(super) confirm: Option<Confirm>,
    pub(super) about_open: bool,
    pub(super) toasts: Vec<Toast>,

    pub(super) tx: Sender<Msg>,
    rx: Receiver<Msg>,
    logo: Option<TextureHandle>,
    shot: Option<Shot>,
    pub(super) auto: Option<super::wizard::Autopilot>,
}

/// Starts the window.
pub fn run(options: Options, icon: egui::IconData) -> eframe::Result<()> {
    env::set_demo(options.demo);
    let viewport = egui::ViewportBuilder::default()
        .with_title(if options.demo {
            "UnForge (demo)"
        } else {
            "UnForge"
        })
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([980.0, 620.0])
        .with_icon(icon.clone());
    let native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "UnForge",
        native,
        Box::new(move |cc| Ok(Box::new(App::new(cc, options, icon)))),
    )
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, options: Options, icon: egui::IconData) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        let mut env = options.sandbox.clone().unwrap_or_else(Env::real);
        if options.demo {
            // Nothing is read from or written to this folder in demo mode; an
            // invented path keeps the real user name out of screenshots.
            env.app_dir = PathBuf::from("C:\\Users\\Alex\\AppData\\Local\\UnForge");
        }
        let env = Arc::new(env);
        let mut settings = if options.demo {
            Settings::default()
        } else {
            Settings::load(&env)
        };
        if options.light {
            settings.theme = crate::settings::ThemeChoice::Light;
        }
        theme::apply_choice(ctx, settings.theme);

        let logo = (icon.width > 0).then(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            ctx.load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        let (tx, rx) = channel();
        let mut app = App {
            history: if options.demo {
                demo::history(sys::today())
            } else {
                backup::load_history(&env)
            },
            env,
            demo: options.demo,
            elevated: if options.demo {
                true
            } else {
                sys::is_elevated()
            },
            settings,
            tab: Tab::Programs,
            programs: Vec::new(),
            store: Vec::new(),
            programs_loading: false,
            store_loading: false,
            store_error: None,
            broken: Vec::new(),
            generation: 0,
            bg_cancel: Arc::new(AtomicBool::new(false)),
            icons: HashMap::new(),
            search: String::new(),
            focus_search: false,
            filter: Filter::All,
            sort: (SortCol::Name, true),
            checked: HashSet::new(),
            selected: None,
            startup: Vec::new(),
            startup_loaded: false,
            startup_loading: false,
            history_open: None,
            extensions: Vec::new(),
            extensions_loaded: false,
            extensions_loading: false,
            ext_filter: None,
            ext_cancel: Arc::new(AtomicBool::new(false)),
            changes: Vec::new(),
            snapshot_generation: 0,
            list_scroll: (0.0, 0.0),
            scroll_to: None,
            wizard: None,
            closing: None,
            confirm: None,
            about_open: false,
            toasts: Vec::new(),
            tx,
            rx,
            logo,
            shot: options.screenshot.clone().map(|path| Shot {
                path,
                frames: 0,
                requested: false,
            }),
            auto: options
                .autopilot
                .clone()
                .map(|(program, log)| super::wizard::Autopilot::new(program, log)),
        };
        app.changes = if app.demo {
            snapshot::demo(sys::today())
        } else {
            snapshot::timeline(&snapshot::load(&app.env.app_dir))
        };
        app.reload_programs(ctx);
        app.apply_view(options.view.as_deref().unwrap_or("programs"));
        app
    }

    /// Opens the tab / panel named on the command line.
    fn apply_view(&mut self, view: &str) {
        match view {
            "store" => self.tab = Tab::Store,
            "startup" => self.tab = Tab::Startup,
            "broken" => self.tab = Tab::Broken,
            "history" => {
                self.tab = Tab::History;
                self.history_open = Some(0);
            }
            "settings" => self.tab = Tab::Settings,
            "extensions" => self.tab = Tab::Extensions,
            "changes" => self.tab = Tab::Changes,
            "about" => self.about_open = true,
            "details" => self.selected = self.programs.first().map(|p| p.id.clone()),
            // A Kurdish name and path, to check right-to-left text.
            "rtl" if self.demo => {
                if let Some(mut p) = self.programs.first().cloned() {
                    p.id = "demo-rtl".into();
                    p.name = "دەستنووسی کوردی Pro".into();
                    p.publisher = "کۆمپانیای نموونە".into();
                    p.install_location = "C:/Program Files/دەستنووس".replace('/', "\\");
                    self.programs.insert(0, p);
                    self.sort = (SortCol::Name, false);
                    self.selected = Some("demo-rtl".into());
                }
            }
            "selection" => {
                for p in self.programs.iter().take(6).skip(1).step_by(2) {
                    self.checked.insert(p.id.clone());
                }
            }
            "wizard" | "wizard-prepare" | "wizard-done" | "wizard-running" | "wizard-failed"
            | "confirm"
                if self.demo =>
            {
                if let Some(p) = self
                    .programs
                    .iter()
                    .find(|p| p.name == "Photo Studio")
                    .cloned()
                {
                    let mut w = Wizard::new(vec![p], false, &self.settings, self.elevated);
                    match view {
                        "wizard" | "confirm" => w.demo_review(),
                        "wizard-done" => {
                            w.demo_review();
                            w.demo_finish();
                        }
                        "wizard-running" => w.demo_running(),
                        "wizard-failed" => {
                            w.demo_review();
                            w.demo_failed();
                        }
                        _ => {}
                    }
                    self.wizard = Some(w);
                    if view == "confirm" {
                        self.wizard_ask_delete();
                    }
                }
            }
            _ => {}
        }
    }

    // ----------------------------------------------------------------------------------
    // Loading
    // ----------------------------------------------------------------------------------

    /// (Re)loads the program lists in the background.
    pub(super) fn reload_programs(&mut self, ctx: &egui::Context) {
        self.generation += 1;
        self.bg_cancel.store(true, Ordering::SeqCst);
        self.bg_cancel = Arc::new(AtomicBool::new(false));
        let generation = self.generation;

        if self.demo {
            self.programs = demo::programs(sys::today());
            self.store = demo::store_apps();
            self.broken = demo::broken(&self.programs);
            return;
        }
        self.programs_loading = true;
        self.store_loading = true;
        self.store_error = None;

        // Desktop programs, then their icons and sizes.
        let (tx, env, cancel, c) = (
            self.tx.clone(),
            self.env.clone(),
            self.bg_cancel.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let list = programs::load(&env);
            let send = |m: Msg| {
                let ok = tx.send(m).is_ok();
                c.request_repaint();
                ok
            };
            if !send(Msg::Programs(generation, list.clone())) {
                return;
            }
            send(Msg::Broken(generation, programs::find_broken(&list)));
            for p in &list {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let fallback = programs::uninstaller_path(p).unwrap_or_default();
                let main_exe = largest_exe(&sys::expand_env(&p.install_location));
                let img = icons::extract(&p.display_icon, main_exe.as_deref().unwrap_or(""))
                    .or_else(|| icons::extract(&fallback, ""));
                if let Some(img) = img {
                    send(Msg::Icon(generation, p.id.clone(), img));
                }
            }
            for p in &list {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let location = sys::expand_env(&p.install_location);
                if p.size_bytes.is_none()
                    && !location.is_empty()
                    && !env.rules.is_protected(&location)
                {
                    if let Some(size) =
                        programs::folder_size(std::path::Path::new(&location), &cancel)
                    {
                        if size > 0 {
                            send(Msg::Size(generation, p.id.clone(), size));
                        }
                    }
                }
            }
        });

        if self.env.sandbox {
            // The self-test sandbox has no Store apps.
            self.store_loading = false;
            return;
        }

        // Store apps (PowerShell is slow, so it gets its own thread).
        let (tx, cancel, c) = (self.tx.clone(), self.bg_cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = appx::list();
            let list = result.clone().unwrap_or_default();
            let send = |m: Msg| {
                let ok = tx.send(m).is_ok();
                c.request_repaint();
                ok
            };
            if !send(Msg::Store(generation, result)) {
                return;
            }
            for p in &list {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if !p.display_icon.is_empty() {
                    if let Some(img) = icons::load_png(std::path::Path::new(&p.display_icon)) {
                        send(Msg::Icon(generation, p.id.clone(), img));
                    }
                }
            }
            for p in &list {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(size) =
                    programs::folder_size(std::path::Path::new(&p.install_location), &cancel)
                {
                    if size > 0 {
                        send(Msg::Size(generation, p.id.clone(), size));
                    }
                }
            }
        });
    }

    pub(super) fn reload_startup(&mut self, ctx: &egui::Context) {
        self.startup_loaded = true;
        if self.demo {
            if self.startup.is_empty() {
                self.startup = demo::startup_entries();
            }
            return;
        }
        self.startup_loading = true;
        let (tx, env, c) = (self.tx.clone(), self.env.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Startup(startup::list(&env)));
            c.request_repaint();
        });
    }

    pub(super) fn reload_extensions(&mut self, ctx: &egui::Context) {
        self.extensions_loaded = true;
        if self.demo {
            self.extensions = extensions::demo();
            return;
        }
        if self.env.sandbox {
            return; // the self-test never looks at the real browsers
        }
        let Some(roots) = extensions::Roots::real() else {
            return;
        };
        self.ext_cancel.store(true, Ordering::SeqCst);
        self.ext_cancel = Arc::new(AtomicBool::new(false));
        self.extensions_loading = true;
        let (tx, cancel, c) = (self.tx.clone(), self.ext_cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let list = extensions::list(&roots, &cancel);
            if !cancel.load(Ordering::SeqCst) {
                let _ = tx.send(Msg::Extensions(list));
                c.request_repaint();
            }
        });
    }

    /// Remembers what the program list looks like now, so that the Changes tab
    /// can show what was installed, removed or updated since last time.
    fn record_snapshot(&mut self) {
        if self.demo
            || self.env.sandbox
            || self.programs_loading
            || self.store_loading
            || self.snapshot_generation == self.generation
        {
            return;
        }
        self.snapshot_generation = self.generation;
        let store = self.store_error.is_none().then_some(self.store.as_slice());
        let snap = snapshot::take(&self.programs, store, &sys::timestamp());
        if let Ok(true) = snapshot::record(&self.env.app_dir, snap) {
            self.changes = snapshot::timeline(&snapshot::load(&self.env.app_dir));
        }
    }

    pub(super) fn clear_changes(&mut self) {
        if self.demo {
            self.changes.clear();
            return;
        }
        match snapshot::clear(&self.env.app_dir) {
            Ok(()) => {
                self.changes.clear();
                // Start again from the list as it is now.
                self.snapshot_generation = 0;
                self.record_snapshot();
                self.toast("The list of changes was cleared.", false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub(super) fn refresh_all(&mut self, ctx: &egui::Context) {
        self.reload_programs(ctx);
        if self.startup_loaded {
            self.reload_startup(ctx);
        }
        if self.extensions_loaded {
            self.reload_extensions(ctx);
        }
        if !self.demo {
            self.history = backup::load_history(&self.env);
        }
    }

    pub(super) fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            error,
            born: Instant::now(),
        });
    }

    pub(super) fn find_program(&self, id: &str) -> Option<&Program> {
        self.programs
            .iter()
            .chain(self.store.iter())
            .find(|p| p.id == id)
    }

    fn drain_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Programs(g, list) if g == self.generation => {
                    self.programs = list;
                    self.programs_loading = false;
                    self.prune_selection();
                    self.record_snapshot();
                }
                Msg::Store(g, result) if g == self.generation => {
                    self.store_loading = false;
                    match result {
                        Ok(list) => self.store = list,
                        Err(e) => {
                            self.store.clear();
                            self.store_error = Some(e);
                        }
                    }
                    self.prune_selection();
                    self.record_snapshot();
                }
                Msg::Broken(g, list) if g == self.generation => self.broken = list,
                Msg::Icon(g, id, img) if g == self.generation => {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [img.width as usize, img.height as usize],
                        &img.rgba,
                    );
                    let tex =
                        ctx.load_texture(format!("icon:{id}"), image, egui::TextureOptions::LINEAR);
                    self.icons.insert(id, tex);
                }
                Msg::Size(g, id, size) if g == self.generation => {
                    if let Some(p) = self
                        .programs
                        .iter_mut()
                        .chain(self.store.iter_mut())
                        .find(|p| p.id == id)
                    {
                        p.size_bytes = Some(size);
                        p.size_measured = true;
                    }
                }
                Msg::Startup(list) => {
                    self.startup = list;
                    self.startup_loading = false;
                }
                Msg::Extensions(list) => {
                    self.extensions = list;
                    self.extensions_loading = false;
                }
                Msg::Wizard(m) => self.wizard_message(ctx, m),
                Msg::Toast(text, error) => self.toast(text, error),
                Msg::Reload => self.refresh_all(ctx),
                // Results of an older load: ignore.
                Msg::Programs(..)
                | Msg::Store(..)
                | Msg::Broken(..)
                | Msg::Icon(..)
                | Msg::Size(..) => {}
            }
        }
    }

    fn prune_selection(&mut self) {
        let ids: HashSet<&str> = self
            .programs
            .iter()
            .chain(self.store.iter())
            .map(|p| p.id.as_str())
            .collect();
        self.checked.retain(|id| ids.contains(id.as_str()));
        if let Some(sel) = &self.selected {
            if !ids.contains(sel.as_str()) {
                self.selected = None;
            }
        }
        self.icons.retain(|id, _| ids.contains(id.as_str()));
    }

    // ----------------------------------------------------------------------------------
    // Keyboard and screenshots
    // ----------------------------------------------------------------------------------

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let (find, refresh, escape, delete) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(Key::F),
                i.key_pressed(Key::F5),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Delete),
            )
        });
        if find && self.wizard.is_none() {
            self.focus_search = true;
        }
        if refresh && self.wizard.is_none() {
            self.refresh_all(ctx);
            self.toast("Refreshing…", false);
        }
        if escape {
            if self.confirm.is_some() {
                self.confirm = None;
            } else if self.about_open {
                self.about_open = false;
            } else if self
                .wizard
                .as_ref()
                .map(|w| w.esc_closes())
                .unwrap_or(false)
            {
                self.close_wizard(ctx);
            } else if self.wizard.is_some() {
                // a job is running or a review is open: Esc must not throw it away
            } else if self.selected.is_some() {
                self.selected = None;
            } else if !self.search.is_empty() {
                self.search.clear();
            } else {
                self.checked.clear();
            }
        }
        if delete
            && !ctx.wants_keyboard_input()
            && self.wizard.is_none()
            && self.confirm.is_none()
            && matches!(self.tab, Tab::Programs | Tab::Store)
        {
            self.uninstall_current_selection();
        }
        if self.wizard.is_none()
            && self.confirm.is_none()
            && !self.about_open
            && matches!(self.tab, Tab::Programs | Tab::Store)
            && !ctx.wants_keyboard_input()
            && ctx.memory(|m| m.focused().is_none())
        {
            self.list_keys(ctx);
        }
    }

    /// Closing the window in the middle of an uninstall: stop at the next safe
    /// point first, so that what was done ends up in the history.
    fn handle_close(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        let busy = self
            .wizard
            .as_ref()
            .is_some_and(|w| matches!(w.step, Step::Running | Step::Removing));
        if ctx.input(|i| i.viewport().close_requested()) {
            if let Some(w) = &self.wizard {
                w.cancel.store(true, Ordering::SeqCst);
                w.stop_wait.store(true, Ordering::SeqCst);
            }
            // Asked again after a while: something is stuck, let go.
            let stuck = self.closing.is_some_and(|t| t.elapsed().as_secs() > 15);
            if busy && !stuck {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.closing.is_none() {
                    self.closing = Some(Instant::now());
                    self.toast("Stopping, then UnForge closes…", false);
                }
                return;
            }
            self.record_unfinished();
        } else if self.closing.is_some() {
            if busy {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            } else {
                self.record_unfinished();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint();
        shot.frames += 1;
        if shot.frames == 1 {
            ctx.set_pixels_per_point(1.0);
        }
        if shot.frames == 3 {
            // Now that one point is one pixel, this gives an exact 1280 x 800 image.
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(1280.0, 800.0)));
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let [w, h] = image.size;
            if let Some(parent) = shot.path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let result = image::save_buffer(
                &shot.path,
                image.as_raw(),
                w as u32,
                h as u32,
                image::ColorType::Rgba8,
            );
            if let Err(e) = result {
                eprintln!("screenshot failed: {e}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.shot = None;
            return;
        }
        let busy = self.programs_loading
            || self.store_loading
            || self.startup_loading
            || self.extensions_loading;
        if !shot.requested && shot.frames > 40 && (!busy || shot.frames > 1500) {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
    }

    // ----------------------------------------------------------------------------------
    // Frame: header and navigation
    // ----------------------------------------------------------------------------------

    fn header(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        egui::TopBottomPanel::top("header")
            .exact_height(64.0)
            .frame(Frame::new().fill(p.rail).inner_margin(Margin::symmetric(18, 0)))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().hline(full.x_range().expand(18.0), full.bottom(), Stroke::new(1.0_f32, p.border));
                ui.horizontal_centered(|ui| {
                    // Brand
                    let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(
                            logo.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(2.0);
                    ui.label(RichText::new("UnForge").font(semibold(19.0)));
                    if self.demo {
                        widgets::badge(ui, "DEMO", p.info).on_hover_text("Invented data. Nothing on this PC is changed.");
                    }
                    ui.add_space(190.0 - ui.min_rect().width().min(190.0));

                    // Search
                    let search_width = (ui.available_width() - 380.0).clamp(220.0, 460.0);
                    let enabled = self.wizard.is_none() && self.tab != Tab::Settings;
                    Frame::new()
                        .fill(if p.dark { p.card } else { p.bg })
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.set_width(search_width);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(Icon::SEARCH.glyph()).size(14.0).color(p.faint));
                                let hint = match self.tab {
                                    Tab::Startup => "Search startup entries",
                                    Tab::History => "Search past uninstalls",
                                    Tab::Broken => "Search broken entries",
                                    Tab::Extensions => "Search browser extensions",
                                    Tab::Changes => "Search changes",
                                    Tab::Store => "Search Store apps",
                                    _ => "Search programs and publishers",
                                };
                                let edit = egui::TextEdit::singleline(&mut self.search)
                                    .hint_text(RichText::new(hint).color(p.faint))
                                    .frame(false)
                                    .desired_width(ui.available_width() - 30.0)
                                    .font(regular(15.0));
                                let resp = ui.add_enabled(enabled, edit);
                                if self.focus_search {
                                    resp.request_focus();
                                    self.focus_search = false;
                                }
                                if !self.search.is_empty() {
                                    if widgets::icon_button(ui, Icon::CLOSE, "Clear search (Esc)").clicked() {
                                        self.search.clear();
                                    }
                                } else {
                                    ui.label(RichText::new("Ctrl+F").size(11.5).color(p.faint));
                                }
                            });
                        });

                    // Right side: elevation and About
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(ui, Icon::INFO, "About UnForge").clicked() {
                            self.about_open = true;
                        }
                        if widgets::icon_button(ui, Icon::REFRESH, "Refresh (F5)").clicked() && self.wizard.is_none() {
                            self.refresh_all(ctx);
                        }
                        ui.add_space(6.0);
                        if self.elevated {
                            widgets::badge(ui, &Icon::SHIELD.with("Administrator"), p.accent)
                                .on_hover_text("UnForge runs with administrator rights and can remove programs installed for all users.");
                        } else {
                            let busy = self.wizard.as_ref().is_some_and(|w| !w.can_close());
                            if widgets::ghost_button_enabled(ui, "Restart as administrator", !busy).clicked() {
                                match sys::restart_as_admin() {
                                    Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                                    Err(e) => self.toast(e, true),
                                }
                            }
                            widgets::badge(ui, &Icon::WARNING.with("Standard rights"), p.warn).on_hover_text(
                                "UnForge runs without administrator rights. Programs installed for all users, services and restore points need them.",
                            );
                        }
                    });
                });
            });
    }

    fn rail(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let locked = self
            .wizard
            .as_ref()
            .map(|w| !w.can_close())
            .unwrap_or(false);
        egui::SidePanel::left("rail")
            .exact_width(208.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(10, 14)),
            )
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().vline(
                    full.right() + 10.0,
                    full.y_range().expand(14.0),
                    Stroke::new(1.0_f32, p.border),
                );
                ui.spacing_mut().item_spacing.y = 4.0;
                let desktop_count = self
                    .programs
                    .iter()
                    .filter(|x| !x.is_system || self.settings.show_system)
                    .count();
                let store_count = self
                    .store
                    .iter()
                    .filter(|x| !x.is_system || self.settings.show_system)
                    .count();
                let items: [(Tab, Icon, &str, Option<usize>); 8] = [
                    (Tab::Programs, Icon::APPS, "Programs", Some(desktop_count)),
                    (Tab::Store, Icon::SHOP, "Store apps", Some(store_count)),
                    (
                        Tab::Startup,
                        Icon::POWER,
                        "Startup",
                        self.startup_loaded.then_some(self.startup.len()),
                    ),
                    (
                        Tab::Extensions,
                        Icon::PUZZLE,
                        "Extensions",
                        self.extensions_loaded.then_some(self.extensions.len()),
                    ),
                    (
                        Tab::Broken,
                        Icon::REPAIR,
                        "Broken entries",
                        Some(self.broken.len()),
                    ),
                    (
                        Tab::Changes,
                        Icon::CHANGES,
                        "Changes",
                        Some(self.changes.iter().map(|c| c.changes.len()).sum()),
                    ),
                    (
                        Tab::History,
                        Icon::HISTORY,
                        "History",
                        Some(self.history.len()),
                    ),
                    (Tab::Settings, Icon::SETTINGS, "Settings", None),
                ];
                for (tab, icon, label, count) in items {
                    if tab == Tab::Settings {
                        ui.add_space(8.0);
                        widgets::divider(ui);
                        ui.add_space(8.0);
                    }
                    let active = self.tab == tab && self.wizard.is_none();
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                    if active {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(9), p.selected);
                        let bar = Rect::from_min_size(
                            rect.left_center() - vec2(0.0, 9.0),
                            vec2(3.0, 18.0),
                        );
                        ui.painter()
                            .rect_filled(bar, CornerRadius::same(2), p.accent);
                    } else if resp.hovered() && !locked {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(9), p.hover);
                    }
                    let fg = if locked {
                        p.faint
                    } else if active {
                        p.text
                    } else {
                        p.muted
                    };
                    ui.painter().text(
                        rect.left_center() + vec2(24.0, 0.0),
                        Align2::CENTER_CENTER,
                        icon.glyph(),
                        regular(16.0),
                        if active { p.accent } else { fg },
                    );
                    ui.painter().text(
                        rect.left_center() + vec2(46.0, -1.0),
                        Align2::LEFT_CENTER,
                        label,
                        if active {
                            semibold(14.5)
                        } else {
                            regular(14.5)
                        },
                        fg,
                    );
                    if let Some(n) = count {
                        let warn = tab == Tab::Broken && n > 0;
                        ui.painter().text(
                            rect.right_center() - vec2(12.0, 1.0),
                            Align2::RIGHT_CENTER,
                            n.to_string(),
                            regular(12.5),
                            if warn { p.warn } else { p.faint },
                        );
                    }
                    if resp.clicked() && !locked {
                        if self.wizard.is_some() {
                            self.close_wizard(ctx);
                        }
                        self.tab = tab;
                        self.search.clear();
                        self.selected = None;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                                .size(12.0)
                                .color(p.faint),
                        );
                    });
                });
            });
    }

    // ----------------------------------------------------------------------------------
    // Dialogs and toasts
    // ----------------------------------------------------------------------------------

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(confirm) = &self.confirm else { return };
        let p = pal_ctx(ctx);
        let mut decision: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::new("confirm"))
            .frame(
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.set_width(500.0);
                ui.label(RichText::new(&confirm.title).font(semibold(19.0)));
                ui.add_space(2.0);
                ui.label(RichText::new(&confirm.intro).color(p.muted));
                if !confirm.lines.is_empty() {
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(p.bg)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    for line in &confirm.lines {
                                        ui.horizontal_top(|ui| {
                                            ui.label(RichText::new("•").color(p.danger));
                                            ui.add(egui::Label::new(line.as_str()).wrap());
                                        });
                                    }
                                });
                        });
                }
                ui.add_space(12.0);
                // A fixed-height row: a bare right-to-left layout inside a modal
                // takes all the height it can get.
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 36.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if widgets::danger_button(ui, &confirm.button, true).clicked() {
                            decision = Some(true);
                        }
                        if widgets::ghost_button(ui, "Cancel").clicked() {
                            decision = Some(false);
                        }
                    },
                );
            });
        if modal.should_close() && decision.is_none() {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                if let Some(c) = self.confirm.take() {
                    self.run_confirmed(ctx, c.action);
                }
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn run_confirmed(&mut self, ctx: &egui::Context, action: ConfirmAction) {
        match action {
            ConfirmAction::DeleteLeftovers => self.wizard_delete_selected(ctx),
            ConfirmAction::DeleteStartup(id) => self.startup_delete(ctx, &id),
            ConfirmAction::RemoveBroken(id) => self.broken_remove(ctx, &id),
            ConfirmAction::RestoreBackup(dir) => self.history_restore(ctx, dir),
            ConfirmAction::ClearChanges => self.clear_changes(),
        }
    }

    fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("about"))
            .frame(
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(28)),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(
                            logo.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("UnForge").font(semibold(26.0)));
                    ui.label(
                        RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .color(p.muted),
                    );
                    ui.add_space(10.0);
                    ui.label("Removes programs and everything they leave behind.");
                    ui.add_space(10.0);
                    ui.label(RichText::new("Developed by Zheer Khalid").font(semibold(15.0)));
                    ui.add_space(2.0);
                    ui.hyperlink_to(
                        RichText::new("zheer.dev").color(p.accent),
                        "https://zheer.dev",
                    );
                    ui.hyperlink_to(
                        RichText::new("github.com/zheerkhalid/unforge").color(p.accent),
                        "https://github.com/zheerkhalid/unforge",
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Free and open source under the MIT License.")
                            .size(12.0)
                            .color(p.faint),
                    );
                    ui.add_space(14.0);
                    if widgets::primary_button(ui, "Close", true).clicked() {
                        close = true;
                    }
                });
            });
        if close || modal.should_close() {
            self.about_open = false;
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts
            .retain(|t| t.born.elapsed().as_secs_f32() < if t.error { 8.0 } else { 3.5 });
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let p = pal_ctx(ctx);
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-18.0, -18.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                    for t in self.toasts.iter().rev().take(4) {
                        let color = if t.error { p.danger } else { p.accent };
                        Frame::new()
                            .fill(p.card)
                            .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.7)))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(420.0);
                                ui.horizontal(|ui| {
                                    let icon = if t.error { Icon::ERROR } else { Icon::DONE };
                                    ui.label(RichText::new(icon.glyph()).color(color));
                                    ui.add(egui::Label::new(t.text.as_str()).wrap());
                                });
                            });
                    }
                });
            });
    }

    /// The standard page header: title, subtitle and right-aligned actions.
    pub(super) fn page_header(
        ui: &mut Ui,
        title: &str,
        subtitle: &str,
        actions: impl FnOnce(&mut Ui),
    ) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(title).font(semibold(24.0)));
                ui.label(RichText::new(subtitle).color(p.muted));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), actions);
        });
        ui.add_space(6.0);
    }
}

/// The biggest .exe directly inside a folder: usually the program itself, and
/// a better icon source than the uninstaller.
fn largest_exe(dir: &str) -> Option<String> {
    if dir.is_empty() {
        return None;
    }
    let mut best: Option<(u64, PathBuf)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten().take(400) {
        let path = e.path();
        let is_exe = path
            .extension()
            .map(|x| x.eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        let name = e.file_name().to_string_lossy().to_lowercase();
        if !is_exe || name.starts_with("unins") || name.contains("setup") || name.contains("update")
        {
            continue;
        }
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        if best.as_ref().map(|(s, _)| size > *s).unwrap_or(true) {
            best = Some((size, path));
        }
    }
    best.map(|(_, p)| p.to_string_lossy().into_owned())
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_messages(ctx);
        self.handle_keys(ctx);
        self.handle_screenshot(ctx);
        self.autopilot(ctx);
        self.handle_close(ctx);
        if self.tab == Tab::Startup && !self.startup_loaded {
            self.reload_startup(ctx);
        }
        if self.tab == Tab::Extensions && !self.extensions_loaded {
            self.reload_extensions(ctx);
        }

        self.header(ctx);
        self.rail(ctx);

        let p = pal_ctx(ctx);
        if self.wizard.is_some() {
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(p.bg)
                        .inner_margin(Margin::symmetric(24, 18)),
                )
                .show(ctx, |ui| self.wizard_ui(ui));
        } else {
            if matches!(self.tab, Tab::Programs | Tab::Store) && self.selected.is_some() {
                egui::SidePanel::right("details")
                    .exact_width(340.0)
                    .resizable(false)
                    .frame(Frame::new().fill(p.rail).inner_margin(Margin::same(18)))
                    .show(ctx, |ui| self.details_ui(ui));
            }
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(p.bg)
                        .inner_margin(Margin::symmetric(24, 18)),
                )
                .show(ctx, |ui| match self.tab {
                    Tab::Programs | Tab::Store => self.programs_ui(ui),
                    Tab::Startup => self.startup_ui(ui),
                    Tab::Extensions => self.extensions_ui(ui),
                    Tab::Changes => self.changes_ui(ui),
                    Tab::Broken => self.broken_ui(ui),
                    Tab::History => self.history_ui(ui),
                    Tab::Settings => self.settings_ui(ui),
                });
        }

        self.confirm_dialog(ctx);
        self.about_dialog(ctx);
        self.toasts_ui(ctx);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Screenshots must not depend on where the mouse happens to be:
        // no hover highlights, no tooltips.
        if self.shot.is_some() {
            raw_input.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                )
            });
            raw_input.events.push(egui::Event::PointerGone);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.bg_cancel.store(true, Ordering::SeqCst);
        self.ext_cancel.store(true, Ordering::SeqCst);
        if let Some(w) = &self.wizard {
            w.cancel.store(true, Ordering::SeqCst);
        }
    }
}
