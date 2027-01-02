//! Always-on-top floating pill widget for Ucap using `eframe` / `egui`.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Vec2, ViewportCommand};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::borrow::Cow;
use std::collections::HashMap;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use ucap::InjectMode;
use ucap::asr::AsrEngine;
use ucap::controller::{Controller, DictationState, EngineEvent};

const WINDOW_TITLE: &str = "Ucap";
// Spacing & shape tokens from DESIGN.md (8px base scale, concentric pill geometry: 28 - 20 = 8).
const SPACING_XXS: f32 = 8.0;
const PILL_WIDTH: f32 = 368.0; // 8 + 100 + 8 + 116 + 8 + 72 + 8 + 40 + 8
const PILL_HEIGHT: f32 = 56.0; // search-pill height
const PILL_RADIUS: u8 = 28; // {rounded.full} for 56px pill
const CONTROL_HEIGHT: f32 = 40.0; // button-secondary & button-icon-circle height
const CONTROL_RADIUS: u8 = 20; // {rounded.full} for 40px controls
const DROPDOWN_GAP: f32 = SPACING_XXS; // 8px gap between pill and dropdown card
const MENU_RADIUS: u8 = 6; // {rounded.sm} for content cards
const ROW_RADIUS: u8 = 4; // {rounded.xs} for row highlight
const DROPDOWN_ROW_HEIGHT: f32 = 36.0; // category-chip row height
const DROPDOWN_ROW_GAP: f32 = 4.0;
const LABEL_FONT_SIZE: f32 = 14.0; // {typography.label}

// Color tokens from DESIGN.md (near-monochrome Ink / Paper / Soft Cloud / Hairline).
const COLOR_INK: Color32 = Color32::from_rgb(0, 0, 0); // #000000
const COLOR_CANVAS: Color32 = Color32::from_rgb(255, 255, 255); // #ffffff
const COLOR_SOFT_CLOUD: Color32 = Color32::from_rgb(241, 241, 241); // #f1f1f1
const COLOR_SOFT_CLOUD_HOVER: Color32 = Color32::from_rgb(232, 232, 234);
const COLOR_HAIRLINE: Color32 = Color32::from_rgb(229, 231, 235); // #e5e7eb
const COLOR_CHARCOAL: Color32 = Color32::from_rgb(51, 51, 51); // #333333
const COLOR_ASH: Color32 = Color32::from_rgb(112, 112, 112); // #707070

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageOption {
    pub lang: String,
    pub model_path: PathBuf,
}

pub fn run_widget(
    controller: Controller,
    lang_options: Vec<LanguageOption>,
    initial_model_path: PathBuf,
    initial_engine: Arc<AsrEngine>,
    vad_path: PathBuf,
    hotkey_id: u32,
) -> Result<(), Box<dyn Error>> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([PILL_WIDTH, PILL_HEIGHT])
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_active(false)
            .with_taskbar(false)
            .with_always_on_top(),
        ..Default::default()
    };

    eframe::run_native(
        WINDOW_TITLE,
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Light);
            cc.egui_ctx
                .set_visuals_of(egui::Theme::Light, design_visuals());
            Ok(Box::new(UcapApp::new(
                controller,
                lang_options,
                initial_model_path,
                initial_engine,
                vad_path,
                hotkey_id,
            )))
        }),
    )
    .map_err(|err| -> Box<dyn Error> { format!("failed to launch widget: {err}").into() })
}

fn design_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = COLOR_CANVAS;
    visuals.window_stroke = Stroke::new(1.0, COLOR_HAIRLINE);
    visuals.override_text_color = Some(COLOR_INK);
    visuals.selection.bg_fill = COLOR_SOFT_CLOUD;
    visuals.selection.stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, COLOR_CHARCOAL);
    visuals.widgets.inactive.bg_fill = COLOR_SOFT_CLOUD;
    visuals.widgets.inactive.weak_bg_fill = COLOR_SOFT_CLOUD;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.bg_fill = COLOR_SOFT_CLOUD_HOVER;
    visuals.widgets.hovered.weak_bg_fill = COLOR_SOFT_CLOUD_HOVER;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.active.bg_fill = COLOR_HAIRLINE;
    visuals.widgets.active.weak_bg_fill = COLOR_HAIRLINE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals
}

struct UcapApp {
    controller: Controller,
    lang_options: Vec<LanguageOption>,
    engines: HashMap<PathBuf, Arc<AsrEngine>>,
    vad_path: PathBuf,
    hotkey_id: u32,
    status_note: Option<String>,
    lang_menu_open: bool,
    last_height: f32,
    win_focus: win_focus::FocusGuard,
}

impl UcapApp {
    fn new(
        controller: Controller,
        lang_options: Vec<LanguageOption>,
        initial_model_path: PathBuf,
        initial_engine: Arc<AsrEngine>,
        vad_path: PathBuf,
        hotkey_id: u32,
    ) -> Self {
        let mut engines = HashMap::new();
        engines.insert(initial_model_path, initial_engine);
        Self {
            controller,
            lang_options,
            engines,
            vad_path,
            hotkey_id,
            status_note: None,
            lang_menu_open: false,
            last_height: PILL_HEIGHT,
            win_focus: win_focus::FocusGuard::default(),
        }
    }

    fn select_language_option(&mut self, opt: &LanguageOption) {
        if let Some(engine) = self.engines.get(&opt.model_path) {
            self.controller
                .set_engine_and_lang(Arc::clone(engine), opt.lang.clone());
            self.status_note = None;
            println!("[Model] Switched language to {}", opt.lang);
            return;
        }
        match AsrEngine::load(&opt.model_path, &self.vad_path) {
            Ok(loaded) => {
                let engine = Arc::new(loaded);
                self.engines
                    .insert(opt.model_path.clone(), Arc::clone(&engine));
                self.controller
                    .set_engine_and_lang(engine, opt.lang.clone());
                self.status_note = None;
                println!(
                    "[Model] Loaded {} (lang={})",
                    opt.model_path.display(),
                    opt.lang
                );
            }
            Err(err) => {
                eprintln!("Failed to load model {}: {err}", opt.model_path.display());
                self.status_note = Some("Load err".into());
            }
        }
    }

    fn draw_language_dropdown(&mut self, ui: &mut egui::Ui, menu_height: f32) {
        let (menu_rect, _) =
            ui.allocate_exact_size(Vec2::new(PILL_WIDTH, menu_height), egui::Sense::hover());
        ui.painter().rect(
            menu_rect.shrink(0.5),
            CornerRadius::same(MENU_RADIUS),
            COLOR_CANVAS,
            Stroke::new(1.0, COLOR_HAIRLINE),
            egui::StrokeKind::Inside,
        );

        let current_lang = self.controller.config().lang.clone();
        let mut picked: Option<LanguageOption> = None;

        let inner_rect = menu_rect.shrink(SPACING_XXS);
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner_rect), |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, DROPDOWN_ROW_GAP);
            ui.spacing_mut().button_padding = Vec2::new(12.0, 8.0);
            egui::ScrollArea::vertical()
                .max_height((menu_height - SPACING_XXS * 2.0).max(0.0))
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                        for opt in &self.lang_options {
                            let selected = opt.lang.eq_ignore_ascii_case(&current_lang);
                            let mut text = egui::RichText::new(language_display_name(&opt.lang))
                                .size(LABEL_FONT_SIZE)
                                .color(if selected { COLOR_INK } else { COLOR_CHARCOAL });
                            if selected {
                                text = text.strong();
                            }
                            let row = egui::Button::new(text)
                                .fill(if selected {
                                    COLOR_SOFT_CLOUD
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(ROW_RADIUS))
                                .min_size(Vec2::new(
                                    PILL_WIDTH - SPACING_XXS * 2.0,
                                    DROPDOWN_ROW_HEIGHT,
                                ));
                            if ui.add(row).clicked() {
                                picked = Some(opt.clone());
                            }
                        }
                    });
                });
        });

        if let Some(opt) = picked {
            self.select_language_option(&opt);
            self.lang_menu_open = false;
        }
    }

    fn poll_events(&mut self) {
        let receiver = GlobalHotKeyEvent::receiver();
        while let Ok(event) = receiver.try_recv() {
            if event.id == self.hotkey_id && event.state == HotKeyState::Pressed {
                self.controller.toggle();
            }
        }

        for ev in self.controller.drain_events() {
            match ev {
                EngineEvent::StateChanged(_) => {
                    self.status_note = None;
                }
                EngineEvent::Transcribed(text) => {
                    if text.is_empty() {
                        println!("[No speech detected]");
                        self.status_note = Some("No speech".into());
                    } else {
                        println!("[Transcript] {text}");
                    }
                }
                EngineEvent::Error(err) => {
                    eprintln!("{err}");
                    self.status_note = Some(err);
                }
            }
        }
    }
}

impl eframe::App for UcapApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.win_focus.ensure_attached(WINDOW_TITLE);
        self.win_focus.track_external_foreground();

        self.poll_events();
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_millis(40));

        let state = self.controller.state();
        let can_edit_cfg = state == DictationState::Idle;
        if !can_edit_cfg {
            self.lang_menu_open = false;
        }

        let target_height = dropdown_window_height(self.lang_menu_open, self.lang_options.len());
        if (target_height - self.last_height).abs() > 0.5 {
            self.last_height = target_height;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                PILL_WIDTH,
                target_height,
            )));
        }

        let dropdown_visible = self.lang_menu_open && can_edit_cfg && self.lang_options.len() > 1;
        self.win_focus
            .sync_window_region(dropdown_visible, ctx.pixels_per_point());

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(0.0, DROPDOWN_GAP);
                    self.draw_pill(ui, state, can_edit_cfg);
                    if dropdown_visible {
                        self.draw_language_dropdown(ui, target_height - PILL_HEIGHT - DROPDOWN_GAP);
                    }
                });
            });
    }
}

impl UcapApp {
    fn draw_pill(&mut self, ui: &mut egui::Ui, state: DictationState, can_edit_cfg: bool) {
        let ctx = ui.ctx().clone();
        let action_label = state_label(state);
        let (pill_rect, _) =
            ui.allocate_exact_size(Vec2::new(PILL_WIDTH, PILL_HEIGHT), egui::Sense::hover());
        ui.painter().rect(
            pill_rect.shrink(0.5),
            CornerRadius::same(PILL_RADIUS),
            COLOR_CANVAS,
            Stroke::new(1.0, COLOR_HAIRLINE),
            egui::StrokeKind::Inside,
        );
        // Drag anywhere on the pill background to reposition it.
        let bg = ui.interact(
            pill_rect,
            ui.scope_id().with("ucap_pill_drag"),
            egui::Sense::drag(),
        );
        if bg.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let inner_rect = pill_rect.shrink(SPACING_XXS);
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner_rect), |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(SPACING_XXS, 0.0);

                let (toggle_fill, toggle_stroke, toggle_fg) = toggle_button_style(state);
                let toggle_btn = egui::Button::new(
                    egui::RichText::new(action_label)
                        .size(LABEL_FONT_SIZE)
                        .color(toggle_fg)
                        .strong(),
                )
                .fill(toggle_fill)
                .stroke(toggle_stroke)
                .min_size(Vec2::new(100.0, CONTROL_HEIGHT))
                .corner_radius(CornerRadius::same(CONTROL_RADIUS));

                let mut toggle_resp =
                    ui.add_enabled(state != DictationState::Transcribing, toggle_btn);
                if let Some(note) = &self.status_note {
                    toggle_resp = toggle_resp.on_hover_text(note);
                }
                if toggle_resp.clicked() {
                    if state == DictationState::Listening {
                        self.win_focus.restore_external_foreground();
                    }
                    self.controller.toggle();
                }

                let current_lang = self.controller.config().lang.clone();
                let lang_name = language_display_name(&current_lang);
                let arrow = if self.lang_menu_open { "▲" } else { "▼" };
                let lang_label = if self.lang_options.len() > 1 {
                    format!("{lang_name} {arrow}")
                } else {
                    lang_name.into_owned()
                };
                let lang_enabled = can_edit_cfg && self.lang_options.len() > 1;
                let lang_btn = egui::Button::new(
                    egui::RichText::new(lang_label)
                        .size(LABEL_FONT_SIZE)
                        .color(if lang_enabled { COLOR_INK } else { COLOR_ASH }),
                )
                .fill(COLOR_SOFT_CLOUD)
                .stroke(Stroke::NONE)
                .min_size(Vec2::new(116.0, CONTROL_HEIGHT))
                .corner_radius(CornerRadius::same(CONTROL_RADIUS));
                if ui.add_enabled(lang_enabled, lang_btn).clicked() {
                    self.lang_menu_open = !self.lang_menu_open;
                }

                let mode = self.controller.config().inject_mode;
                let mode_label = match mode {
                    InjectMode::ClipboardPaste => "Paste",
                    InjectMode::SimulatedTyping => "Type",
                };
                let mode_btn = egui::Button::new(
                    egui::RichText::new(mode_label)
                        .size(LABEL_FONT_SIZE)
                        .color(if can_edit_cfg { COLOR_INK } else { COLOR_ASH }),
                )
                .fill(COLOR_SOFT_CLOUD)
                .stroke(Stroke::NONE)
                .min_size(Vec2::new(72.0, CONTROL_HEIGHT))
                .corner_radius(CornerRadius::same(CONTROL_RADIUS));
                if ui.add_enabled(can_edit_cfg, mode_btn).clicked() {
                    self.controller.set_inject_mode(next_inject_mode(mode));
                }

                let close_btn =
                    egui::Button::new(egui::RichText::new("×").size(16.0).color(COLOR_INK))
                        .fill(COLOR_SOFT_CLOUD)
                        .stroke(Stroke::NONE)
                        .min_size(Vec2::splat(CONTROL_HEIGHT))
                        .corner_radius(CornerRadius::same(CONTROL_RADIUS));
                if ui.add(close_btn).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            });
        });
    }
}

fn language_display_name(code: &str) -> Cow<'static, str> {
    let name = match code.to_ascii_lowercase().as_str() {
        "en" => "English",
        "id" => "Indonesian",
        "ms" => "Malay",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "tr" => "Turkish",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "vi" => "Vietnamese",
        "th" => "Thai",
        "fa" => "Persian",
        "he" => "Hebrew",
        "cs" => "Czech",
        "sv" => "Swedish",
        "ro" => "Romanian",
        "hu" => "Hungarian",
        "el" => "Greek",
        "bg" => "Bulgarian",
        "be" => "Belarusian",
        "kk" => "Kazakh",
        "uz" => "Uzbek",
        "az" => "Azerbaijani",
        "ka" => "Georgian",
        "hy" => "Armenian",
        "tl" | "fil" => "Filipino",
        _ => return Cow::Owned(code.to_uppercase()),
    };
    Cow::Borrowed(name)
}

fn toggle_button_style(state: DictationState) -> (Color32, Stroke, Color32) {
    match state {
        DictationState::Idle => (COLOR_INK, Stroke::NONE, COLOR_CANVAS),
        DictationState::Listening => (COLOR_CANVAS, Stroke::new(1.5, COLOR_INK), COLOR_INK),
        DictationState::Transcribing => (COLOR_ASH, Stroke::NONE, COLOR_CANVAS),
    }
}

const fn state_label(state: DictationState) -> &'static str {
    match state {
        DictationState::Idle => "Dictate",
        DictationState::Listening => "Stop",
        DictationState::Transcribing => "Working...",
    }
}

#[allow(clippy::cast_precision_loss)]
fn dropdown_window_height(open: bool, option_count: usize) -> f32 {
    if !open || option_count <= 1 {
        return PILL_HEIGHT;
    }
    let rows = option_count.min(6) as f32;
    PILL_HEIGHT
        + DROPDOWN_GAP
        + SPACING_XXS * 2.0
        + rows * DROPDOWN_ROW_HEIGHT
        + (rows - 1.0) * DROPDOWN_ROW_GAP
}

const fn next_inject_mode(mode: InjectMode) -> InjectMode {
    match mode {
        InjectMode::ClipboardPaste => InjectMode::SimulatedTyping,
        InjectMode::SimulatedTyping => InjectMode::ClipboardPaste,
    }
}

#[cfg(target_os = "windows")]
mod win_focus {
    use super::{DROPDOWN_GAP, MENU_RADIUS, PILL_HEIGHT};
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CombineRgn, CreateRoundRectRgn, DeleteObject, RGN_OR, SetWindowRgn,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, EnumWindows, GWL_EXSTYLE, GWL_STYLE, GWLP_WNDPROC, GetClientRect,
        GetForegroundWindow, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
        MA_NOACTIVATE, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, WM_MOUSEACTIVATE, WM_NCCALCSIZE, WNDPROC, WS_BORDER,
        WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME,
    };

    static PREV_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    #[derive(Default)]
    pub struct FocusGuard {
        own_hwnd: Option<HWND>,
        last_target: Option<HWND>,
        last_region: Option<(i32, i32, bool)>,
    }

    impl FocusGuard {
        pub fn ensure_attached(&mut self, title: &str) {
            if self.own_hwnd.is_some() {
                return;
            }
            if let Some(hwnd) = find_own_window(title) {
                install_no_activate(hwnd);
                self.own_hwnd = Some(hwnd);
            }
        }

        pub fn sync_window_region(&mut self, dropdown_open: bool, pixels_per_point: f32) {
            let Some(hwnd) = self.own_hwnd else {
                return;
            };
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: `rect` is a valid writable `RECT` on the stack.
            if unsafe { GetClientRect(hwnd, &raw mut rect) } == 0 {
                return;
            }
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w <= 0 || h <= 0 {
                return;
            }
            let key = (w, h, dropdown_open);
            if self.last_region == Some(key) {
                return;
            }

            let pill_h = scale_px(PILL_HEIGHT, pixels_per_point).clamp(1, h);
            let gap = scale_px(DROPDOWN_GAP, pixels_per_point);
            // SAFETY: GDI region calls only pass handles created in this scope.
            unsafe {
                let pill_rgn = CreateRoundRectRgn(0, 0, w + 1, pill_h + 1, pill_h, pill_h);
                if pill_rgn.is_null() {
                    return;
                }
                if dropdown_open && h > pill_h + gap {
                    let menu_d = scale_px(f32::from(MENU_RADIUS) * 2.0, pixels_per_point).max(1);
                    let menu_rgn =
                        CreateRoundRectRgn(0, pill_h + gap, w + 1, h + 1, menu_d, menu_d);
                    if !menu_rgn.is_null() {
                        CombineRgn(pill_rgn, pill_rgn, menu_rgn, RGN_OR);
                        DeleteObject(menu_rgn);
                    }
                }
                let applied = SetWindowRgn(hwnd, pill_rgn, 1);
                if applied == 0 {
                    // OS only takes ownership of `pill_rgn` when `SetWindowRgn` succeeds.
                    DeleteObject(pill_rgn);
                } else {
                    self.last_region = Some(key);
                }
            }
        }

        pub fn track_external_foreground(&mut self) {
            let Some(own) = self.own_hwnd else {
                return;
            };
            // SAFETY: `GetForegroundWindow` has no preconditions and returns null or a valid `HWND`.
            let fg = unsafe { GetForegroundWindow() };
            if !fg.is_null() && fg != own {
                self.last_target = Some(fg);
            }
        }

        pub fn restore_external_foreground(&self) {
            let (Some(own), Some(target)) = (self.own_hwnd, self.last_target) else {
                return;
            };
            // SAFETY: `GetForegroundWindow` and `SetForegroundWindow` are safe to call with `HWND`s.
            unsafe {
                if GetForegroundWindow() == own {
                    SetForegroundWindow(target);
                }
            }
        }
    }

    struct EnumQuery {
        target_pid: u32,
        target_title: Vec<u16>,
        found: HWND,
    }

    fn find_own_window(title: &str) -> Option<HWND> {
        let mut query = EnumQuery {
            // SAFETY: `GetCurrentProcessId` has no preconditions.
            target_pid: unsafe { GetCurrentProcessId() },
            target_title: title.encode_utf16().collect(),
            found: std::ptr::null_mut(),
        };
        let ptr = (&raw mut query) as LPARAM;
        // SAFETY: `enum_cb` only reads/writes `EnumQuery` for the synchronous duration of `EnumWindows`.
        unsafe {
            EnumWindows(Some(enum_cb), ptr);
        }
        (!query.found.is_null()).then_some(query.found)
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let query_ptr = lparam as *mut EnumQuery;
        // SAFETY: `lparam` points to the live `EnumQuery` on `find_own_window`'s stack.
        let query = unsafe { &mut *query_ptr };
        let mut pid = 0_u32;
        // SAFETY: `pid` is a valid stack `u32`.
        unsafe {
            GetWindowThreadProcessId(hwnd, &raw mut pid);
        }
        if pid != query.target_pid {
            return 1;
        }
        let mut buf = [0_u16; 64];
        // SAFETY: `buf` is a valid writable UTF-16 buffer of length 64.
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 64) };
        if usize::try_from(len).is_ok_and(|n| n > 0 && buf[..n] == query.target_title[..]) {
            query.found = hwnd;
            return 0;
        }
        1
    }

    #[allow(clippy::cast_possible_truncation)]
    fn scale_px(logical: f32, ppp: f32) -> i32 {
        (logical * ppp).max(0.0).round() as i32
    }

    #[allow(clippy::cast_possible_wrap)]
    fn install_no_activate(hwnd: HWND) {
        // SAFETY: `hwnd` belongs to the current process's UI thread.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let stripped = (WS_CAPTION | WS_BORDER | WS_THICKFRAME | WS_SYSMENU) as isize;
            SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !stripped) | (WS_POPUP as isize));

            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let updated = (ex_style & !(WS_EX_WINDOWEDGE as isize))
                | (WS_EX_NOACTIVATE as isize)
                | (WS_EX_TOOLWINDOW as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
            let prev = SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                no_activate_wndproc as *const () as isize,
            );
            if prev != 0 {
                PREV_WNDPROC.store(prev, Ordering::Release);
            }
        }
    }

    unsafe extern "system" fn no_activate_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCALCSIZE && wparam != 0 {
            return 0;
        }
        if msg == WM_MOUSEACTIVATE {
            return LRESULT::try_from(MA_NOACTIVATE).unwrap_or(3);
        }
        let prev = PREV_WNDPROC.load(Ordering::Acquire);
        if prev != 0 {
            // SAFETY: `prev` is the original `WNDPROC` returned by `SetWindowLongPtrW`.
            let proc_fn: WNDPROC = unsafe { std::mem::transmute(prev) };
            // SAFETY: Forwards unhandled window messages to the original window procedure.
            return unsafe { CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam) };
        }
        0
    }
}

#[cfg(not(target_os = "windows"))]
mod win_focus {
    #[derive(Default)]
    pub struct FocusGuard;

    impl FocusGuard {
        pub fn ensure_attached(&mut self, _title: &str) {}
        pub fn sync_window_region(&mut self, _dropdown_open: bool, _pixels_per_point: f32) {}
        pub fn track_external_foreground(&mut self) {}
        pub fn restore_external_foreground(&self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_dropdown_height_and_inject_modes() {
        assert!((dropdown_window_height(false, 5) - PILL_HEIGHT).abs() < f32::EPSILON);
        assert!((dropdown_window_height(true, 1) - PILL_HEIGHT).abs() < f32::EPSILON);
        assert!(dropdown_window_height(true, 5) > PILL_HEIGHT);

        assert_eq!(
            next_inject_mode(InjectMode::ClipboardPaste),
            InjectMode::SimulatedTyping
        );
        assert_eq!(
            next_inject_mode(InjectMode::SimulatedTyping),
            InjectMode::ClipboardPaste
        );
    }

    #[test]
    fn maps_dictation_state_labels() {
        assert_eq!(state_label(DictationState::Idle), "Dictate");
        assert_eq!(state_label(DictationState::Listening), "Stop");
        assert_eq!(state_label(DictationState::Transcribing), "Working...");
    }

    #[test]
    fn maps_language_codes_to_full_names() {
        assert_eq!(language_display_name("en"), "English");
        assert_eq!(language_display_name("id"), "Indonesian");
        assert_eq!(language_display_name("ID"), "Indonesian");
        assert_eq!(language_display_name("ms"), "Malay");
        assert_eq!(language_display_name("ru"), "Russian");
        assert_eq!(language_display_name("uk"), "Ukrainian");
        assert_eq!(language_display_name("xx"), "XX");
    }
}
