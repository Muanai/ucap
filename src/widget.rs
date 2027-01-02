//! Always-on-top floating pill widget for Ucap using `eframe` / `egui`.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Vec2, ViewportCommand};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::borrow::Cow;
use std::collections::HashMap;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ucap::InjectMode;
use ucap::asr::AsrEngine;
use ucap::controller::{Controller, DictationState, EngineEvent};

const WINDOW_TITLE: &str = "Ucap";
// Compact concentric pill geometry: outer radius 18 - inner control radius 14 = 4px padding.
const PILL_WIDTH: f32 = 144.0; // 4 + 22 (grip) + 80 (toggle) + 6 + 28 (menu) + 4
const PILL_HEIGHT: f32 = 36.0; // 4 + 28 + 4
const PILL_RADIUS: u8 = 18;
const CONTROL_HEIGHT: f32 = 28.0;
const CONTROL_RADIUS: u8 = 14;
const GRIP_WIDTH: f32 = 22.0;
const GRIP_CENTER_OFFSET_X: f32 = 14.0; // ~9px clear of left curve and ~9px clear of Dictate button
const PILL_PAD: f32 = 4.0;
const PILL_GAP: f32 = 6.0;

const MENU_WIDTH: f32 = 156.0;
const MENU_GAP: f32 = 6.0;
const MENU_RADIUS: u8 = 12;
const MENU_PAD: f32 = 8.0;
const MENU_ROW_HEIGHT: f32 = 28.0;
const MENU_ROW_GAP: f32 = 2.0;
const MENU_HEADER_HEIGHT: f32 = 14.0;
const MENU_DIVIDER_HEIGHT: f32 = 11.0; // 5px top + 1px line + 5px bottom
const MAX_VISIBLE_LANGS: usize = 5;
const LABEL_FONT_SIZE: f32 = 12.5;
const STATUS_NOTE_TTL: Duration = Duration::from_millis(2500);

// Uniform opaque smoked-charcoal palette (avoids uneven alpha overlays on WGL/DWM).
const COLOR_INK: Color32 = Color32::from_rgb(248, 249, 252);
const COLOR_CHARCOAL: Color32 = Color32::from_rgb(212, 216, 224);
const COLOR_STEEL: Color32 = Color32::from_rgb(148, 154, 166);
const COLOR_ASH: Color32 = Color32::from_rgb(112, 118, 128);
const COLOR_ON_LIGHT: Color32 = Color32::from_rgb(18, 20, 24);
const COLOR_LISTENING: Color32 = Color32::from_rgb(224, 86, 86);
const COLOR_STOP_BUSY: Color32 = Color32::from_rgb(138, 52, 56);
const COLOR_STOP_BUSY_TEXT: Color32 = Color32::from_rgb(206, 174, 176);
const COLOR_DESTRUCTIVE_HOVER: Color32 = Color32::from_rgb(242, 130, 130);
const COLOR_SURFACE_PILL: Color32 = Color32::from_rgb(28, 30, 36);
const COLOR_SURFACE_MENU: Color32 = Color32::from_rgb(22, 24, 30);
const COLOR_BORDER: Color32 = Color32::from_rgb(56, 60, 70);
const COLOR_CHIP: Color32 = Color32::from_rgb(40, 43, 52);
const COLOR_CHIP_HOVER: Color32 = Color32::from_rgb(52, 56, 68);
const COLOR_CHIP_PRESS: Color32 = Color32::from_rgb(64, 68, 82);
const COLOR_ACTIVE: Color32 = Color32::from_rgb(54, 58, 70);
const COLOR_DIVIDER: Color32 = Color32::from_rgb(44, 48, 58);
const COLOR_WHITE: Color32 = Color32::WHITE;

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
    let init_size = initial_window_size(lang_options.len());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([init_size.x, init_size.y])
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
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            cc.egui_ctx
                .set_visuals_of(egui::Theme::Dark, design_visuals());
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
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = COLOR_SURFACE_MENU;
    visuals.window_stroke = Stroke::new(1.0, COLOR_BORDER);
    visuals.override_text_color = Some(COLOR_INK);
    visuals.selection.bg_fill = COLOR_CHIP;
    visuals.selection.stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, COLOR_CHARCOAL);
    visuals.widgets.inactive.bg_fill = COLOR_CHIP;
    visuals.widgets.inactive.weak_bg_fill = COLOR_CHIP;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.bg_fill = COLOR_CHIP_HOVER;
    visuals.widgets.hovered.weak_bg_fill = COLOR_CHIP_HOVER;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.active.bg_fill = COLOR_ACTIVE;
    visuals.widgets.active.weak_bg_fill = COLOR_ACTIVE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, COLOR_INK);
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals
}

#[derive(Debug, Clone, Copy)]
struct Spring1D {
    value: f32,
    velocity: f32,
    response: f32,
}

impl Spring1D {
    const fn new(initial: f32, response: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            response,
        }
    }

    /// Analytical critically-damped spring step (`damping_ratio = 1.0`, no overshoot).
    /// Returns `true` while still moving so the caller can request `VSync` repaints.
    fn step(&mut self, target: f32, dt: f32, reduced_motion: bool) -> bool {
        if reduced_motion {
            self.value = target;
            self.velocity = 0.0;
            return false;
        }
        let dt = dt.clamp(0.0, 0.05);
        if (self.value - target).abs() < 0.001 && self.velocity.abs() < 0.01 {
            self.value = target;
            self.velocity = 0.0;
            return false;
        }
        let omega = std::f32::consts::TAU / self.response.max(0.01);
        let x0 = self.value - target;
        let decay = (-omega * dt).exp();
        let c2 = self.velocity + omega * x0;
        self.value = target + (x0 + c2 * dt) * decay;
        self.velocity = (self.velocity - omega * c2 * dt) * decay;
        if (self.value - target).abs() < 0.001 && self.velocity.abs() < 0.01 {
            self.value = target;
            self.velocity = 0.0;
            return false;
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PressedButton {
    Toggle,
    Menu,
}

struct UcapApp {
    controller: Controller,
    lang_options: Vec<LanguageOption>,
    engines: HashMap<PathBuf, Arc<AsrEngine>>,
    vad_path: PathBuf,
    hotkey_id: u32,
    status_note: Option<(String, Instant)>,
    menu_open: bool,
    #[cfg(not(target_os = "windows"))]
    last_size: Vec2,
    reduced_motion: bool,
    last_frame: Instant,
    menu_btn_blend: Spring1D,
    menu_content_spring: Spring1D,
    mode_thumb: Spring1D,
    listening_blend: Spring1D,
    busy_blend: Spring1D,
    toggle_press: Spring1D,
    menu_press: Spring1D,
    pressed: Option<PressedButton>,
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
        let initial_mode = if controller.config().inject_mode == InjectMode::SimulatedTyping {
            1.0
        } else {
            0.0
        };
        let mut engines = HashMap::new();
        engines.insert(initial_model_path, initial_engine);
        Self {
            controller,
            lang_options,
            engines,
            vad_path,
            hotkey_id,
            status_note: None,
            menu_open: false,
            #[cfg(not(target_os = "windows"))]
            last_size: Vec2::new(PILL_WIDTH, PILL_HEIGHT),
            reduced_motion: win_focus::prefers_reduced_motion(),
            last_frame: Instant::now(),
            menu_btn_blend: Spring1D::new(0.0, 0.18),
            menu_content_spring: Spring1D::new(1.0, 0.18),
            mode_thumb: Spring1D::new(initial_mode, 0.20),
            listening_blend: Spring1D::new(0.0, 0.22),
            busy_blend: Spring1D::new(0.0, 0.16),
            toggle_press: Spring1D::new(0.0, 0.11),
            menu_press: Spring1D::new(0.0, 0.11),
            pressed: None,
            win_focus: win_focus::FocusGuard::new(),
        }
    }

    fn set_menu_open(&mut self, open: bool) {
        if open && !self.menu_open {
            self.menu_content_spring = Spring1D::new(0.0, 0.18);
        }
        self.menu_open = open;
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
                self.status_note = Some(("Load err".into(), Instant::now()));
            }
        }
    }

    fn draw_menu(&mut self, ui: &mut egui::Ui, can_edit_cfg: bool, suppress_clicks: bool) {
        let ctx = ui.ctx().clone();
        let menu_h = menu_card_height(self.lang_options.len());
        let (menu_rect, _) =
            ui.allocate_exact_size(Vec2::new(MENU_WIDTH, menu_h), egui::Sense::hover());
        paint_surface(ui.painter(), menu_rect, MENU_RADIUS, COLOR_SURFACE_MENU);
        let menu_bg = ui.interact(
            menu_rect,
            ui.scope_id().with("ucap_menu_drag"),
            egui::Sense::click_and_drag(),
        );
        let start_menu_drag = menu_bg.drag_started();

        let current_lang = self.controller.config().lang.clone();
        let current_mode = self.controller.config().inject_mode;
        let inner_w = MENU_WIDTH - MENU_PAD * 2.0;
        let slide_y = (1.0 - self.menu_content_spring.value) * -4.0;
        let content_rect = egui::Rect::from_min_size(
            egui::pos2(menu_rect.left(), menu_rect.top() + slide_y),
            Vec2::new(MENU_WIDTH, menu_h),
        )
        .shrink(MENU_PAD);
        let mut picked_lang: Option<LanguageOption> = None;

        ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
            ui.set_clip_rect(menu_rect.shrink(2.0));
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            if !self.lang_options.is_empty() {
                draw_menu_header(ui, inner_w, "LANGUAGE");
                ui.add_space(4.0);
                picked_lang = draw_language_rows(
                    ui,
                    inner_w,
                    &self.lang_options,
                    &current_lang,
                    can_edit_cfg,
                );
                draw_menu_divider(ui, inner_w);
            }

            draw_menu_header(ui, inner_w, "OUTPUT");
            ui.add_space(4.0);
            if let Some(new_mode) = draw_mode_segment(
                ui,
                inner_w,
                current_mode,
                self.mode_thumb.value,
                can_edit_cfg,
            ) {
                self.controller.set_inject_mode(new_mode);
            }

            draw_menu_divider(ui, inner_w);

            let (quit_rect, quit_resp) =
                ui.allocate_exact_size(Vec2::new(inner_w, MENU_ROW_HEIGHT), egui::Sense::click());
            let quit_down = quit_resp.is_pointer_button_down_on();
            if quit_resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if quit_down {
                ui.painter()
                    .rect_filled(quit_rect, CornerRadius::same(6), COLOR_CHIP_PRESS);
            } else if quit_resp.hovered() {
                ui.painter()
                    .rect_filled(quit_rect, CornerRadius::same(6), COLOR_CHIP_HOVER);
            }
            let quit_color = quit_text_color(quit_resp.hovered() || quit_down);
            ui.painter().text(
                egui::pos2(quit_rect.left() + 8.0, quit_rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Quit Ucap",
                egui::FontId::proportional(LABEL_FONT_SIZE),
                quit_color,
            );
            if !suppress_clicks && quit_resp.clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        });

        if let Some(opt) = picked_lang {
            self.select_language_option(&opt);
            self.set_menu_open(false);
        }
        if start_menu_drag {
            self.win_focus.begin_drag(&ctx);
        }
    }

    fn step_springs(&mut self, state: DictationState) -> bool {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;

        let mode_target = if self.controller.config().inject_mode == InjectMode::SimulatedTyping {
            1.0
        } else {
            0.0
        };
        let listen_target = if state == DictationState::Idle {
            0.0
        } else {
            1.0
        };
        let busy_target = if state == DictationState::Transcribing {
            1.0
        } else {
            0.0
        };
        let mut animating = false;
        animating |= self.menu_btn_blend.step(
            if self.menu_open { 1.0 } else { 0.0 },
            dt,
            self.reduced_motion,
        );
        if self.menu_open {
            animating |= self.menu_content_spring.step(1.0, dt, self.reduced_motion);
        }
        animating |= self.mode_thumb.step(mode_target, dt, self.reduced_motion);
        animating |= self
            .listening_blend
            .step(listen_target, dt, self.reduced_motion);
        animating |= self.busy_blend.step(busy_target, dt, self.reduced_motion);
        animating |= self.toggle_press.step(
            if self.pressed == Some(PressedButton::Toggle) {
                1.0
            } else {
                0.0
            },
            dt,
            self.reduced_motion,
        );
        animating |= self.menu_press.step(
            if self.pressed == Some(PressedButton::Menu) {
                1.0
            } else {
                0.0
            },
            dt,
            self.reduced_motion,
        );
        animating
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
                        self.status_note = Some(("No speech".into(), Instant::now()));
                    } else {
                        println!("[Transcript] {text}");
                    }
                }
                EngineEvent::Error(err) => {
                    eprintln!("{err}");
                    self.status_note = Some((err, Instant::now()));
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
        let (is_dragging, just_finished_drag) = self.win_focus.update_drag();
        let suppress_clicks = is_dragging || just_finished_drag;
        if is_dragging {
            self.pressed = None;
        }

        self.poll_events();
        if let Some((_, since)) = &self.status_note
            && since.elapsed() >= STATUS_NOTE_TTL
        {
            self.status_note = None;
        }

        let state = self.controller.state();
        let can_edit_cfg = state == DictationState::Idle;
        let animating = self.step_springs(state);

        let ctx = ui.ctx().clone();
        if is_dragging {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let was_open = self.menu_open;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(0.0, MENU_GAP);
                    self.draw_pill(ui, state, suppress_clicks);
                    if self.menu_open {
                        self.draw_menu(ui, can_edit_cfg && !suppress_clicks, suppress_clicks);
                    }
                });
            });

        #[cfg(not(target_os = "windows"))]
        {
            let target_size = window_size(self.menu_open, self.lang_options.len());
            if (target_size - self.last_size).length_sq() > 0.25 {
                self.last_size = target_size;
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(target_size));
            }
        }
        // Clip the HWND region after `draw_pill`/`draw_menu` so clicks that close or open the
        // menu take effect on the exact same frame before `SwapBuffers` runs.
        self.win_focus
            .sync_window_region(self.menu_open, ctx.pixels_per_point());

        if animating || is_dragging || self.menu_open != was_open {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }
}

impl UcapApp {
    fn draw_pill(&mut self, ui: &mut egui::Ui, state: DictationState, suppress_clicks: bool) {
        let ctx = ui.ctx().clone();
        let (pill_rect, _) =
            ui.allocate_exact_size(Vec2::new(PILL_WIDTH, PILL_HEIGHT), egui::Sense::hover());
        paint_surface(ui.painter(), pill_rect, PILL_RADIUS, COLOR_SURFACE_PILL);

        let bg = ui.interact(
            pill_rect,
            ui.scope_id().with("ucap_pill_drag"),
            egui::Sense::click_and_drag(),
        );

        let mut start_drag = bg.drag_started();
        let inner_rect = pill_rect.shrink(PILL_PAD);
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner_rect), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                start_drag |= draw_drag_grip(ui, &ctx, pill_rect.left() + GRIP_CENTER_OFFSET_X);

                let enabled = state != DictationState::Transcribing;
                let mut toggle_resp = ui
                    .allocate_exact_size(
                        Vec2::new(80.0, CONTROL_HEIGHT),
                        if enabled {
                            egui::Sense::click_and_drag()
                        } else {
                            egui::Sense::drag()
                        },
                    )
                    .1;
                let hovered = enabled && toggle_resp.hovered() && !toggle_resp.dragged();
                if hovered {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                start_drag |= toggle_resp.drag_started();
                let toggle_down =
                    enabled && toggle_resp.is_pointer_button_down_on() && !toggle_resp.dragged();

                let (fill, fg) = toggle_button_colors(
                    self.listening_blend.value,
                    self.busy_blend.value,
                    hovered,
                );
                let btn_rect = toggle_resp
                    .rect
                    .scale_from_center(1.0 - 0.05 * self.toggle_press.value);
                ui.painter()
                    .rect_filled(btn_rect, CornerRadius::same(CONTROL_RADIUS), fill);

                let label = match (&self.status_note, state) {
                    (Some((note, _)), DictationState::Idle) if note.len() <= 12 => note.as_str(),
                    _ => state_label(state),
                };
                if let Some((note, _)) = &self.status_note {
                    toggle_resp = toggle_resp.on_hover_text(note.as_str());
                }
                ui.painter().text(
                    btn_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(LABEL_FONT_SIZE),
                    fg,
                );
                if !suppress_clicks && enabled && toggle_resp.clicked() {
                    if state == DictationState::Listening {
                        self.win_focus.restore_external_foreground();
                    } else if state == DictationState::Idle {
                        self.set_menu_open(false);
                    }
                    self.status_note = None;
                    self.controller.toggle();
                }

                ui.add_space(PILL_GAP);

                let (menu_clicked, menu_down, menu_drag) =
                    draw_menu_button(ui, &ctx, self.menu_btn_blend.value, self.menu_press.value);
                start_drag |= menu_drag;
                self.pressed = (!suppress_clicks)
                    .then(|| {
                        toggle_down
                            .then_some(PressedButton::Toggle)
                            .or_else(|| menu_down.then_some(PressedButton::Menu))
                    })
                    .flatten();
                if !suppress_clicks && menu_clicked {
                    self.set_menu_open(!self.menu_open);
                }
            });
        });

        if start_drag {
            self.pressed = None;
            self.win_focus.begin_drag(&ctx);
        }
    }
}

fn paint_surface(painter: &egui::Painter, rect: egui::Rect, radius: u8, base_fill: Color32) {
    painter.rect(
        rect.shrink(0.5),
        CornerRadius::same(radius),
        base_fill,
        Stroke::new(1.0, COLOR_BORDER),
        egui::StrokeKind::Inside,
    );
}

fn draw_drag_grip(ui: &mut egui::Ui, ctx: &egui::Context, center_x: f32) -> bool {
    let (_, resp) =
        ui.allocate_exact_size(Vec2::new(GRIP_WIDTH, CONTROL_HEIGHT), egui::Sense::drag());
    if resp.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }
    let color = if resp.hovered() || resp.dragged() {
        COLOR_CHARCOAL
    } else {
        COLOR_STEEL
    };
    // Symmetric 2x3 grid snapped to whole pixels, optically centered between the curved pill nose
    // and the primary button.
    let cx = center_x.round();
    let cy = resp.rect.center().y.round();
    for dx in [-2.0_f32, 2.0] {
        for dy in [-4.0_f32, 0.0, 4.0] {
            ui.painter()
                .circle_filled(egui::pos2(cx + dx, cy + dy), 1.2, color);
        }
    }
    resp.drag_started()
}

fn draw_menu_button(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    open_t: f32,
    press_t: f32,
) -> (bool, bool, bool) {
    let (_, resp) =
        ui.allocate_exact_size(Vec2::splat(CONTROL_HEIGHT), egui::Sense::click_and_drag());
    let hovered = resp.hovered() && !resp.dragged();
    if hovered {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let down = resp.is_pointer_button_down_on() && !resp.dragged();
    let base_chip = if hovered {
        COLOR_CHIP_HOVER
    } else {
        COLOR_CHIP
    };
    let fill = base_chip.lerp_to_gamma(COLOR_WHITE, open_t);
    let dot_color = COLOR_INK.lerp_to_gamma(COLOR_ON_LIGHT, open_t);
    let rect = resp.rect.scale_from_center(1.0 - 0.07 * press_t);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(CONTROL_RADIUS), fill);
    let center = rect.center();
    for dx in [-4.5_f32, 0.0, 4.5] {
        ui.painter()
            .circle_filled(egui::pos2(center.x + dx, center.y), 1.4, dot_color);
    }
    (resp.clicked(), down, resp.drag_started())
}

fn toggle_button_colors(listen_t: f32, busy_t: f32, hovered: bool) -> (Color32, Color32) {
    let stop_fill = COLOR_LISTENING.lerp_to_gamma(COLOR_STOP_BUSY, busy_t);
    let stop_fg = COLOR_WHITE.lerp_to_gamma(COLOR_STOP_BUSY_TEXT, busy_t);
    let mut fill = COLOR_WHITE.lerp_to_gamma(stop_fill, listen_t);
    let fg = COLOR_ON_LIGHT.lerp_to_gamma(stop_fg, listen_t);
    if hovered {
        fill = fill.lerp_to_gamma(COLOR_WHITE, 0.12);
    }
    (fill, fg)
}

fn draw_language_rows(
    ui: &mut egui::Ui,
    inner_w: f32,
    options: &[LanguageOption],
    current_lang: &str,
    can_edit_cfg: bool,
) -> Option<LanguageOption> {
    let mut picked = None;
    let sense = if can_edit_cfg {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    egui::ScrollArea::vertical()
        .max_height(lang_list_height(options.len()))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, MENU_ROW_GAP);
            for opt in options {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(inner_w, MENU_ROW_HEIGHT), sense);
                let selected = opt.lang.eq_ignore_ascii_case(current_lang);
                let hovered = can_edit_cfg && resp.hovered();
                let down = can_edit_cfg && resp.is_pointer_button_down_on();
                if hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if down {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(6), COLOR_CHIP_PRESS);
                } else if selected {
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(6),
                        COLOR_ACTIVE,
                        Stroke::new(1.0, COLOR_BORDER),
                        egui::StrokeKind::Inside,
                    );
                } else if hovered {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(6), COLOR_CHIP_HOVER);
                }
                let text_color = if !can_edit_cfg {
                    COLOR_ASH
                } else if selected || hovered {
                    COLOR_INK
                } else {
                    COLOR_CHARCOAL
                };
                ui.painter().text(
                    egui::pos2(rect.left() + 8.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    language_display_name(&opt.lang),
                    egui::FontId::proportional(LABEL_FONT_SIZE),
                    text_color,
                );
                if can_edit_cfg && resp.clicked() {
                    picked = Some(opt.clone());
                }
            }
        });
    picked
}

fn draw_menu_header(ui: &mut egui::Ui, width: f32, title: &str) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(width, MENU_HEADER_HEIGHT), egui::Sense::hover());
    let text = egui::RichText::new(title)
        .size(10.0)
        .strong()
        .color(COLOR_STEEL)
        .extra_letter_spacing(0.8);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(
            egui::pos2(rect.left() + 6.0, rect.top()),
            rect.max,
        )),
        |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(text);
            });
        },
    );
}

fn draw_menu_divider(ui: &mut egui::Ui, width: f32) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(width, MENU_DIVIDER_HEIGHT), egui::Sense::hover());
    ui.painter().hline(
        (rect.left() + 4.0)..=(rect.right() - 4.0),
        rect.center().y,
        Stroke::new(1.0, COLOR_DIVIDER),
    );
}

fn draw_mode_segment(
    ui: &mut egui::Ui,
    width: f32,
    current: InjectMode,
    thumb_t: f32,
    enabled: bool,
) -> Option<InjectMode> {
    let (track_rect, _) =
        ui.allocate_exact_size(Vec2::new(width, MENU_ROW_HEIGHT), egui::Sense::hover());
    ui.painter()
        .rect_filled(track_rect, CornerRadius::same(8), COLOR_CHIP);

    let inner = track_rect.shrink(2.0);
    let half_w = (inner.width() - 2.0) * 0.5;
    let thumb_x = egui::lerp(inner.left()..=(inner.left() + half_w + 2.0), thumb_t);
    let thumb_rect = egui::Rect::from_min_size(
        egui::pos2(thumb_x, inner.top()),
        Vec2::new(half_w, inner.height()),
    );

    let mut picked = None;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let mut slot_states = [(egui::Rect::NOTHING, false, false, false, ""); 2];
    for (i, (mode, label)) in [
        (InjectMode::ClipboardPaste, "Paste"),
        (InjectMode::SimulatedTyping, "Type"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = if i == 0 {
            inner.left()
        } else {
            inner.left() + half_w + 2.0
        };
        let slot = egui::Rect::from_min_size(
            egui::pos2(x, inner.top()),
            Vec2::new(half_w, inner.height()),
        );
        let resp = ui.interact(slot, ui.scope_id().with(("mode_seg", i)), sense);
        let selected = current == mode;
        let hovered = enabled && resp.hovered();
        let down = enabled && resp.is_pointer_button_down_on();
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if !selected && down {
            ui.painter()
                .rect_filled(slot, CornerRadius::same(6), COLOR_CHIP_PRESS);
        } else if !selected && hovered {
            ui.painter()
                .rect_filled(slot, CornerRadius::same(6), COLOR_CHIP_HOVER);
        }
        slot_states[i] = (slot, selected, hovered, down, label);
        if resp.clicked() && !selected {
            picked = Some(mode);
        }
    }

    // Paint the sliding active thumb above hover tracks, below labels.
    ui.painter().rect(
        thumb_rect,
        CornerRadius::same(6),
        COLOR_ACTIVE,
        Stroke::new(1.0, COLOR_BORDER),
        egui::StrokeKind::Inside,
    );
    for (slot, selected, hovered, down, label) in slot_states {
        let color = if !enabled {
            COLOR_ASH
        } else if selected || hovered || down {
            COLOR_INK
        } else {
            COLOR_CHARCOAL
        };
        ui.painter().text(
            slot.center(),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(LABEL_FONT_SIZE),
            color,
        );
    }

    picked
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

const fn quit_text_color(active: bool) -> Color32 {
    if active {
        COLOR_DESTRUCTIVE_HOVER
    } else {
        COLOR_LISTENING
    }
}

const fn state_label(state: DictationState) -> &'static str {
    match state {
        DictationState::Idle => "Dictate",
        DictationState::Listening | DictationState::Transcribing => "Stop",
    }
}

#[allow(clippy::cast_precision_loss)]
fn lang_list_height(lang_count: usize) -> f32 {
    if lang_count == 0 {
        return 0.0;
    }
    let rows = lang_count.min(MAX_VISIBLE_LANGS) as f32;
    rows * MENU_ROW_HEIGHT + (rows - 1.0) * MENU_ROW_GAP
}

fn menu_card_height(lang_count: usize) -> f32 {
    let lang_section = if lang_count > 0 {
        MENU_HEADER_HEIGHT + 4.0 + lang_list_height(lang_count) + MENU_DIVIDER_HEIGHT
    } else {
        0.0
    };
    let output_section = MENU_HEADER_HEIGHT + 4.0 + MENU_ROW_HEIGHT;
    MENU_PAD * 2.0 + lang_section + output_section + MENU_DIVIDER_HEIGHT + MENU_ROW_HEIGHT
}

fn initial_window_size(lang_count: usize) -> Vec2 {
    if cfg!(target_os = "windows") {
        // Keep a fixed HWND size on Windows and clip via `SetWindowRgn` (visual + click-through)
        // so toggling the menu never triggers eframe's mid-frame GL swapchain resize glitch.
        window_size(true, lang_count)
    } else {
        Vec2::new(PILL_WIDTH, PILL_HEIGHT)
    }
}

fn window_size(menu_open: bool, lang_count: usize) -> Vec2 {
    if !menu_open {
        return Vec2::new(PILL_WIDTH, PILL_HEIGHT);
    }
    Vec2::new(
        MENU_WIDTH,
        PILL_HEIGHT + MENU_GAP + menu_card_height(lang_count),
    )
}

#[cfg(target_os = "windows")]
mod win_focus {
    use super::{MENU_GAP, MENU_RADIUS, PILL_HEIGHT, PILL_WIDTH};
    use eframe::egui;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CombineRgn, CreateRoundRectRgn, DeleteObject, RGN_OR, SetWindowRgn,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, EnumWindows, GWL_EXSTYLE, GWL_STYLE, GWLP_WNDPROC, GetClientRect,
        GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
        GetWindowThreadProcessId, MA_NOACTIVATE, SPI_GETCLIENTAREAANIMATION, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW, WM_MOUSEACTIVATE, WM_NCCALCSIZE,
        WNDPROC, WS_BORDER, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE,
        WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };

    static PREV_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    fn is_lbutton_down() -> bool {
        // SAFETY: `GetAsyncKeyState` has no preconditions; sign bit indicates physical press.
        unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) < 0 }
    }

    pub fn prefers_reduced_motion() -> bool {
        let mut animations_enabled: BOOL = 1;
        // SAFETY: `animations_enabled` is a valid stack `BOOL` out-parameter for `SPI_GETCLIENTAREAANIMATION`.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&raw mut animations_enabled).cast(),
                0,
            )
        };
        ok != 0 && animations_enabled == 0
    }

    #[derive(Default)]
    pub struct FocusGuard {
        own_hwnd: Option<HWND>,
        last_target: Option<HWND>,
        last_region: Option<(i32, i32, bool)>,
        drag_offset: Option<(i32, i32)>,
    }

    impl FocusGuard {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn ensure_attached(&mut self, title: &str) {
            if self.own_hwnd.is_some() {
                return;
            }
            if let Some(hwnd) = find_own_window(title) {
                install_no_activate(hwnd);
                self.own_hwnd = Some(hwnd);
            }
        }

        /// Direct 1:1 Win32 drag (`GetCursorPos` + `SetWindowPos`) bypassing winit's
        /// `drag_window()` bug where `WindowState::dragging` permanently sticks at `true`
        /// if the mouse releases before `PostMessageW(WM_NCLBUTTONDOWN)` is processed.
        pub fn begin_drag(&mut self, _ctx: &egui::Context) {
            let Some(hwnd) = self.own_hwnd else {
                return;
            };
            if self.drag_offset.is_some() || !is_lbutton_down() {
                return;
            }
            let mut cursor = POINT { x: 0, y: 0 };
            let mut win = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: `cursor` and `win` are valid writable structs on the stack.
            let ok = unsafe {
                GetCursorPos(&raw mut cursor) != 0 && GetWindowRect(hwnd, &raw mut win) != 0
            };
            if ok {
                self.drag_offset = Some((cursor.x - win.left, cursor.y - win.top));
            }
        }

        pub fn update_drag(&mut self) -> (bool, bool) {
            let Some((dx, dy)) = self.drag_offset else {
                return (false, false);
            };
            if !is_lbutton_down() {
                self.drag_offset = None;
                return (false, true);
            }
            let Some(hwnd) = self.own_hwnd else {
                self.drag_offset = None;
                return (false, true);
            };
            let mut cursor = POINT { x: 0, y: 0 };
            // SAFETY: `cursor` is a valid stack `POINT`; `SetWindowPos` moves `hwnd` without activating it.
            unsafe {
                if GetCursorPos(&raw mut cursor) != 0 {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        cursor.x - dx,
                        cursor.y - dy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            (true, false)
        }

        pub fn sync_window_region(&mut self, menu_open: bool, pixels_per_point: f32) {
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
            let key = (w, h, menu_open);
            if self.last_region == Some(key) {
                return;
            }

            let pill_w = scale_px(PILL_WIDTH, pixels_per_point).clamp(1, w);
            let pill_h = scale_px(PILL_HEIGHT, pixels_per_point).clamp(1, h);
            let gap = scale_px(MENU_GAP, pixels_per_point);
            // SAFETY: GDI region calls only pass handles created in this scope.
            unsafe {
                let pill_rgn = CreateRoundRectRgn(0, 0, pill_w + 1, pill_h + 1, pill_h, pill_h);
                if pill_rgn.is_null() {
                    return;
                }
                if menu_open && h > pill_h + gap {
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
#[allow(clippy::unused_self)]
mod win_focus {
    use eframe::egui;

    pub fn prefers_reduced_motion() -> bool {
        false
    }

    #[derive(Default)]
    pub struct FocusGuard;

    impl FocusGuard {
        pub fn new() -> Self {
            Self
        }
        pub fn ensure_attached(&mut self, _title: &str) {}
        pub fn begin_drag(&mut self, ctx: &egui::Context) {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        pub fn update_drag(&mut self) -> (bool, bool) {
            (false, false)
        }
        pub fn sync_window_region(&mut self, _menu_open: bool, _pixels_per_point: f32) {}
        pub fn track_external_foreground(&mut self) {}
        pub fn restore_external_foreground(&self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_compact_and_menu_window_sizes() {
        assert_eq!(window_size(false, 5), Vec2::new(PILL_WIDTH, PILL_HEIGHT));
        assert!((window_size(true, 1).x - MENU_WIDTH).abs() < f32::EPSILON);
        assert!(window_size(true, 1).y > PILL_HEIGHT);
        assert!(window_size(true, 5).y > window_size(true, 1).y);
        assert_eq!(window_size(true, 10), window_size(true, 5));
    }

    #[test]
    fn maps_dictation_state_labels() {
        assert_eq!(state_label(DictationState::Idle), "Dictate");
        assert_eq!(state_label(DictationState::Listening), "Stop");
        assert_eq!(state_label(DictationState::Transcribing), "Stop");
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

    #[test]
    fn spring_converges_and_preserves_interruptibility() {
        let mut s = Spring1D::new(0.0, 0.24);
        let mut moving = true;
        for _ in 0..120 {
            moving = s.step(1.0, 0.016, false);
            assert!(s.value <= 1.0001);
            if !moving {
                break;
            }
        }
        assert!(!moving);
        assert!((s.value - 1.0).abs() < f32::EPSILON);
        assert!(s.velocity.abs() < f32::EPSILON);

        let mut interrupted = Spring1D::new(0.0, 0.24);
        for _ in 0..4 {
            interrupted.step(1.0, 0.016, false);
        }
        assert!(interrupted.value > 0.1 && interrupted.velocity > 0.0);
        let before = interrupted.value;
        // First step after reversing target keeps upward momentum rather than snapping.
        interrupted.step(0.0, 0.016, false);
        assert!(interrupted.value > before - 0.1);
        for _ in 0..120 {
            if !interrupted.step(0.0, 0.016, false) {
                break;
            }
        }
        assert!(interrupted.value.abs() < f32::EPSILON);

        assert!(!interrupted.step(1.0, 0.016, true));
        assert!((interrupted.value - 1.0).abs() < f32::EPSILON);
        assert!(interrupted.velocity.abs() < f32::EPSILON);
    }

    #[test]
    fn visuals_and_surfaces_stay_dark_and_opaque() {
        let visuals = design_visuals();
        assert!(visuals.dark_mode);
        assert_eq!(visuals.panel_fill, Color32::TRANSPARENT);
        assert_eq!(visuals.window_fill, COLOR_SURFACE_MENU);
        assert!(COLOR_SURFACE_PILL.is_opaque());
        assert!(COLOR_SURFACE_MENU.is_opaque());
        assert_ne!(COLOR_SURFACE_PILL, COLOR_SURFACE_MENU);
    }

    #[test]
    fn pill_geometry_and_grip_are_concentric_and_balanced() {
        assert!((f32::from(PILL_RADIUS - CONTROL_RADIUS) - PILL_PAD).abs() < f32::EPSILON);
        assert!((PILL_PAD * 2.0 + CONTROL_HEIGHT - PILL_HEIGHT).abs() < f32::EPSILON);
        let total_w = PILL_PAD + GRIP_WIDTH + 80.0 + PILL_GAP + CONTROL_HEIGHT + PILL_PAD;
        assert!((total_w - PILL_WIDTH).abs() < f32::EPSILON);

        let left_dot_edge = GRIP_CENTER_OFFSET_X - 2.0;
        let right_dot_edge = GRIP_CENTER_OFFSET_X + 2.0;
        let toggle_left = PILL_PAD + GRIP_WIDTH;
        assert!(left_dot_edge >= 10.0);
        assert!(toggle_left - right_dot_edge >= 8.0);
    }

    #[test]
    fn toggle_button_colors_darken_when_busy_without_turning_gray() {
        let (idle_fill, idle_fg) = toggle_button_colors(0.0, 0.0, false);
        let (listen_fill, listen_fg) = toggle_button_colors(1.0, 0.0, false);
        let (busy_fill, busy_fg) = toggle_button_colors(1.0, 1.0, false);

        assert_eq!(idle_fill, COLOR_WHITE);
        assert_eq!(idle_fg, COLOR_ON_LIGHT);

        assert!(listen_fill.r() > listen_fill.g() && listen_fill.r() > listen_fill.b());
        assert!(busy_fill.r() > busy_fill.g() && busy_fill.r() > busy_fill.b());
        assert!(busy_fill.r() < listen_fill.r());
        assert!(busy_fg.r() <= listen_fg.r());
    }

    #[test]
    fn quit_text_color_is_red_at_rest_and_brightens_on_hover() {
        let rest = quit_text_color(false);
        let active = quit_text_color(true);
        assert_eq!(rest, COLOR_LISTENING);
        assert_eq!(active, COLOR_DESTRUCTIVE_HOVER);
        assert!(rest.r() > rest.g() && rest.r() > rest.b());
        assert!(active.r() > rest.r());
    }

    #[test]
    fn initial_window_and_focus_guard_smoke() {
        let _ = win_focus::prefers_reduced_motion();
        let mut guard = win_focus::FocusGuard::new();
        guard.ensure_attached("UcapNonexistentWindowTestTitle");
        guard.track_external_foreground();
        guard.restore_external_foreground();
        guard.sync_window_region(true, 1.0);
        guard.sync_window_region(false, 1.0);
        assert_eq!(guard.update_drag(), (false, false));

        let init = initial_window_size(3);
        if cfg!(target_os = "windows") {
            assert_eq!(init, window_size(true, 3));
        } else {
            assert_eq!(init, Vec2::new(PILL_WIDTH, PILL_HEIGHT));
        }
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn prop_spring_stays_finite_bounded_and_snaps_on_reduced_motion(
                start in -10.0_f32..=10.0_f32,
                target in -10.0_f32..=10.0_f32,
                dt in 0.001_f32..=0.05_f32,
                response in 0.05_f32..=1.0_f32,
            ) {
                let mut spring = Spring1D::new(start, response);
                let low = start.min(target) - 0.01;
                let high = start.max(target) + 0.01;
                for _ in 0..400 {
                    let moving = spring.step(target, dt, false);
                    prop_assert!(spring.value.is_finite());
                    prop_assert!(spring.velocity.is_finite());
                    prop_assert!(spring.value >= low && spring.value <= high);
                    if !moving {
                        break;
                    }
                }

                let mut snapped = Spring1D::new(start, response);
                prop_assert!(!snapped.step(target, dt, true));
                prop_assert!((snapped.value - target).abs() <= f32::EPSILON);
                prop_assert!(snapped.velocity.abs() <= f32::EPSILON);
            }

            #[test]
            fn prop_language_display_name_omits_pack_filenames(code in "[a-zA-Z]{1,8}") {
                let display = language_display_name(&code);
                prop_assert!(!display.is_empty());
                prop_assert!(!display.contains(".tzf"));
                prop_assert!(!display.contains('('));
                prop_assert!(!display.contains(')'));
            }

            #[test]
            fn prop_window_size_monotonic_and_capped(count in 0_usize..=20_usize) {
                let closed = window_size(false, count);
                prop_assert_eq!(closed, Vec2::new(PILL_WIDTH, PILL_HEIGHT));

                let open = window_size(true, count);
                prop_assert!((open.x - MENU_WIDTH).abs() < f32::EPSILON);
                prop_assert!(open.y > PILL_HEIGHT);
                if count >= MAX_VISIBLE_LANGS {
                    prop_assert_eq!(open, window_size(true, MAX_VISIBLE_LANGS));
                } else {
                    prop_assert!(window_size(true, count + 1).y > open.y);
                }
            }
        }
    }
}
