//! Draggable on-screen Virtual Mouse touchpad overlay (`Priority 7`).
//!
//! Injects relative pointer deltas, LMB/RMB/MMB clicks & drags, and 2-finger
//! scroll directly into the unified Android KBM `ImeOp::MouseCapture` pipeline
//! without triggering physical-mouse capture (`set_captured_hardware_mouse`),
//! so normal direct touch outside the pad continues to work seamlessly.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CornerRadius, Event, FontId, Id, LayerId, Order, Pos2, Rect, Stroke, StrokeKind, TouchId, TouchPhase, Vec2};
use rustudio_engine::touch_input::Zones;

const PAD_WIDTH: f32 = 224.0;
const PAD_HEIGHT: f32 = 176.0;
const PAD_MARGIN: f32 = 8.0;
const GRIP_HEIGHT: f32 = 26.0;
const BTN_ROW_HEIGHT: f32 = 36.0;
const INNER_PAD: f32 = 6.0;
const PILL_SIZE: Vec2 = Vec2::new(48.0, 28.0);

const TAP_MAX_DURATION: Duration = Duration::from_millis(260);
const TAP_MAX_TRAVEL_PT: f32 = 10.0;
const SCROLL_POINTS_PER_LINE: f32 = 22.0;

// Android MotionEvent constants matching `src/android/ime_bridge.rs`.
const ACTION_MOVE: i32 = 2;
const ACTION_SCROLL: i32 = 8;
const ACTION_BUTTON_PRESS: i32 = 11;
const ACTION_BUTTON_RELEASE: i32 = 12;
const BUTTON_PRIMARY: i32 = 1;
const BUTTON_SECONDARY: i32 = 2;
const BUTTON_TERTIARY: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PadButton {
    Lmb,
    Lock,
    Rmb,
    Mmb,
}

#[derive(Clone, Copy, Debug)]
enum PadTouchRole {
    Grip { grab_offset: Vec2 },
    HideBtn,
    Trackpad {
        last: Pos2,
        since: Instant,
        travel: f32,
        multi: bool,
    },
    Button(PadButton),
}

/// On-screen draggable touchpad that drives the unified virtual cursor.
pub struct VirtualMousePad {
    /// Persisted top-left position of the expanded pad (clamped to safe area).
    pub pos: Option<Pos2>,
    /// When collapsed, renders as a tiny edge-docked restore pill and hides the cursor.
    pub collapsed: bool,
    /// Latched LMB drag-lock state.
    drag_lock: bool,
    /// Currently held soft button mask (`BUTTON_PRIMARY | BUTTON_SECONDARY | BUTTON_TERTIARY`).
    held_buttons: i32,
    lmb_touches: BTreeSet<TouchId>,
    rmb_touches: BTreeSet<TouchId>,
    mmb_touches: BTreeSet<TouchId>,
    pad_touches: BTreeMap<TouchId, PadTouchRole>,
    /// Whether `ime_bridge::set_soft_virtual_mouse(true)` is currently active.
    soft_cursor_on: bool,
    /// Cached rects from the last rendered frame (logical points).
    pad_rect: Option<Rect>,
    grip_rect: Rect,
    hide_rect: Rect,
    trackpad_rect: Rect,
    lmb_rect: Rect,
    lock_rect: Rect,
    rmb_rect: Rect,
    mmb_rect: Rect,
    pill_rect: Option<Rect>,
}

impl Default for VirtualMousePad {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualMousePad {
    pub fn new() -> Self {
        Self {
            pos: None,
            collapsed: false,
            drag_lock: false,
            held_buttons: 0,
            lmb_touches: BTreeSet::new(),
            rmb_touches: BTreeSet::new(),
            mmb_touches: BTreeSet::new(),
            pad_touches: BTreeMap::new(),
            soft_cursor_on: false,
            pad_rect: None,
            grip_rect: Rect::NOTHING,
            hide_rect: Rect::NOTHING,
            trackpad_rect: Rect::NOTHING,
            lmb_rect: Rect::NOTHING,
            lock_rect: Rect::NOTHING,
            rmb_rect: Rect::NOTHING,
            mmb_rect: Rect::NOTHING,
            pill_rect: None,
        }
    }

    /// Returns true if the virtual mouse feature should currently be visible
    /// (enabled in settings and not auto-hidden by soft keyboard or physical mouse).
    pub fn is_visible(&self, kb_open: bool) -> bool {
        if !rustudio_core::rustudio_settings::virtual_mouse_enabled() {
            return false;
        }
        if kb_open {
            return false;
        }
        if rustudio_core::rustudio_settings::virtual_mouse_auto_hide() && is_physical_mouse_active() {
            return false;
        }
        true
    }

    fn effective_buttons(&self) -> i32 {
        let mut mask = 0;
        if self.drag_lock || !self.lmb_touches.is_empty() {
            mask |= BUTTON_PRIMARY;
        }
        if !self.rmb_touches.is_empty() {
            mask |= BUTTON_SECONDARY;
        }
        if !self.mmb_touches.is_empty() {
            mask |= BUTTON_TERTIARY;
        }
        mask
    }

    fn sync_buttons(&mut self) {
        let next = self.effective_buttons();
        if next == self.held_buttons {
            return;
        }
        let prev = self.held_buttons;
        self.held_buttons = next;
        for bit in [BUTTON_PRIMARY, BUTTON_SECONDARY, BUTTON_TERTIARY] {
            let was = (prev & bit) != 0;
            let now = (next & bit) != 0;
            if was != now {
                let action = if now { ACTION_BUTTON_PRESS } else { ACTION_BUTTON_RELEASE };
                emit_soft_mouse(action, 0.0, 0.0, next, bit, 0.0, 0.0);
            }
        }
    }

    fn release_all(&mut self) {
        self.pad_touches.clear();
        self.lmb_touches.clear();
        self.rmb_touches.clear();
        self.mmb_touches.clear();
        self.drag_lock = false;
        self.sync_buttons();
    }

    fn sync_soft_cursor(&mut self, active: bool) {
        if self.soft_cursor_on != active {
            self.soft_cursor_on = active;
            set_soft_virtual_mouse(active);
        }
    }

    fn classify_touch(&self, pos: Pos2, pad_rect: Rect) -> PadTouchRole {
        if self.hide_rect.expand(4.0).contains(pos) {
            PadTouchRole::HideBtn
        } else if self.grip_rect.contains(pos) {
            PadTouchRole::Grip { grab_offset: pos - pad_rect.min }
        } else if self.lmb_rect.contains(pos) {
            PadTouchRole::Button(PadButton::Lmb)
        } else if self.lock_rect.contains(pos) {
            PadTouchRole::Button(PadButton::Lock)
        } else if self.rmb_rect.contains(pos) {
            PadTouchRole::Button(PadButton::Rmb)
        } else if self.mmb_rect.contains(pos) {
            PadTouchRole::Button(PadButton::Mmb)
        } else {
            PadTouchRole::Trackpad {
                last: pos,
                since: Instant::now(),
                travel: 0.0,
                multi: false,
            }
        }
    }

    fn active_trackpad_count(&self) -> usize {
        self.pad_touches
            .values()
            .filter(|r| matches!(r, PadTouchRole::Trackpad { .. }))
            .count()
    }

    /// Intercepts `Event::Touch` sequences starting inside `zones.virtual_mouse_pad`
    /// BEFORE `Touch::filter()` runs, stripping those touches and paired synthetic
    /// pointer events so the 3D viewport and touch filter never see them, and
    /// emitting `ImeOp::MouseCapture` ops drained on the same frame.
    pub fn process_touches(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        zones: &Zones,
        kb_open: bool,
    ) {
        if !self.is_visible(kb_open) || self.collapsed {
            if !self.pad_touches.is_empty() || self.held_buttons != 0 || self.drag_lock {
                self.release_all();
            }
            self.sync_soft_cursor(false);
            return;
        }
        let Some(pad_rect) = zones.virtual_mouse_pad.or(self.pad_rect) else {
            return;
        };

        let mut had_pad_touch = false;
        let mut had_other_touch = false;
        let mut intercepted: Vec<(TouchId, TouchPhase, Pos2)> = Vec::new();
        let mut focus_lost = false;

        // Pass 1: identify which touches belong to the pad vs outside.
        let mut kept: Vec<Event> = Vec::with_capacity(raw.events.len());
        for ev in raw.events.drain(..) {
            match ev {
                Event::WindowFocused(false) => {
                    focus_lost = true;
                    kept.push(ev);
                }
                Event::Touch { id, phase, pos, .. } => {
                    let belongs = match phase {
                        TouchPhase::Start => pad_rect.contains(pos),
                        _ => self.pad_touches.contains_key(&id),
                    };
                    if belongs {
                        had_pad_touch = true;
                        intercepted.push((id, phase, pos));
                        if phase == TouchPhase::Start {
                            let role = self.classify_touch(pos, pad_rect);
                            self.pad_touches.insert(id, role);
                        }
                    } else {
                        had_other_touch = true;
                        kept.push(ev);
                    }
                }
                other => kept.push(other),
            }
        }

        // Strip egui-winit's synthetic pointer events paired with pad touches when
        // no non-pad touch is present in this batch.
        let strip_synthetic = (had_pad_touch || !self.pad_touches.is_empty()) && !had_other_touch;
        if strip_synthetic {
            kept.retain(|e| {
                !matches!(
                    e,
                    Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone
                )
            });
        }
        raw.events = kept;

        if focus_lost {
            self.release_all();
            return;
        }
        if intercepted.is_empty() {
            return;
        }

        self.sync_soft_cursor(true);
        let ppp = ctx.pixels_per_point().max(0.5);
        let sens = rustudio_core::rustudio_settings::virtual_mouse_sensitivity();

        let mut move_dx = 0.0f32;
        let mut move_dy = 0.0f32;
        let mut scroll_dx = 0.0f32;
        let mut scroll_dy = 0.0f32;
        let mut tap_click = false;
        let mut collapse_requested = false;

        for (id, phase, pos) in intercepted {
            match phase {
                TouchPhase::Start => {
                    if let Some(role) = self.pad_touches.get(&id).copied() {
                        match role {
                            PadTouchRole::Button(PadButton::Lmb) => {
                                self.lmb_touches.insert(id);
                                self.sync_buttons();
                            }
                            PadTouchRole::Button(PadButton::Rmb) => {
                                self.rmb_touches.insert(id);
                                self.sync_buttons();
                            }
                            PadTouchRole::Button(PadButton::Mmb) => {
                                self.mmb_touches.insert(id);
                                self.sync_buttons();
                            }
                            PadTouchRole::Button(PadButton::Lock) => {
                                self.drag_lock = !self.drag_lock;
                                self.sync_buttons();
                            }
                            PadTouchRole::Trackpad { .. } => {
                                if self.active_trackpad_count() >= 2 {
                                    for r in self.pad_touches.values_mut() {
                                        if let PadTouchRole::Trackpad { multi, .. } = r {
                                            *multi = true;
                                        }
                                    }
                                }
                            }
                            PadTouchRole::Grip { .. } | PadTouchRole::HideBtn => {}
                        }
                    }
                }
                TouchPhase::Move => {
                    let tp_count = self.active_trackpad_count();
                    if let Some(role) = self.pad_touches.get_mut(&id) {
                        match role {
                            PadTouchRole::Grip { grab_offset } => {
                                self.pos = Some(pos - *grab_offset);
                            }
                            PadTouchRole::Trackpad { last, travel, multi, .. } => {
                                let delta = pos - *last;
                                *last = pos;
                                *travel += delta.length();
                                if tp_count >= 2 {
                                    *multi = true;
                                    let scale = 1.0 / (tp_count as f32);
                                    scroll_dx += delta.x * scale;
                                    scroll_dy += delta.y * scale;
                                } else if !*multi {
                                    move_dx += delta.x;
                                    move_dy += delta.y;
                                }
                            }
                            PadTouchRole::HideBtn | PadTouchRole::Button(_) => {}
                        }
                    }
                }
                TouchPhase::End | TouchPhase::Cancel => {
                    if let Some(role) = self.pad_touches.remove(&id) {
                        match role {
                            PadTouchRole::HideBtn => {
                                if phase == TouchPhase::End && self.hide_rect.expand(8.0).contains(pos) {
                                    collapse_requested = true;
                                }
                            }
                            PadTouchRole::Button(PadButton::Lmb) => {
                                self.lmb_touches.remove(&id);
                                self.sync_buttons();
                            }
                            PadTouchRole::Button(PadButton::Rmb) => {
                                self.rmb_touches.remove(&id);
                                self.sync_buttons();
                            }
                            PadTouchRole::Button(PadButton::Mmb) => {
                                self.mmb_touches.remove(&id);
                                self.sync_buttons();
                            }
                            PadTouchRole::Trackpad { since, travel, multi, .. } => {
                                if phase == TouchPhase::End
                                    && !multi
                                    && travel <= TAP_MAX_TRAVEL_PT
                                    && since.elapsed() <= TAP_MAX_DURATION
                                {
                                    tap_click = true;
                                }
                            }
                            PadTouchRole::Grip { .. } | PadTouchRole::Button(PadButton::Lock) => {}
                        }
                    }
                }
            }
        }

        if collapse_requested {
            self.collapsed = true;
            self.release_all();
            self.sync_soft_cursor(false);
            ctx.request_repaint();
            return;
        }

        let btns = self.held_buttons;
        if move_dx != 0.0 || move_dy != 0.0 {
            emit_soft_mouse(
                ACTION_MOVE,
                move_dx * sens * ppp,
                move_dy * sens * ppp,
                btns,
                0,
                0.0,
                0.0,
            );
        }
        if scroll_dx != 0.0 || scroll_dy != 0.0 {
            emit_soft_mouse(
                ACTION_SCROLL,
                0.0,
                0.0,
                btns,
                0,
                scroll_dx / SCROLL_POINTS_PER_LINE,
                scroll_dy / SCROLL_POINTS_PER_LINE,
            );
        }
        if tap_click && (btns & BUTTON_PRIMARY) == 0 {
            emit_soft_mouse(ACTION_BUTTON_PRESS, 0.0, 0.0, btns | BUTTON_PRIMARY, BUTTON_PRIMARY, 0.0, 0.0);
            emit_soft_mouse(ACTION_BUTTON_RELEASE, 0.0, 0.0, btns, BUTTON_PRIMARY, 0.0, 0.0);
        }
        ctx.request_repaint();
    }

    /// Renders the draggable touchpad (or collapsed edge-docked restore pill) on
    /// `egui::Order::Foreground` (below the `Order::Tooltip` virtual cursor) and
    /// publishes hit rects to `zones`.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        safe_rect: Rect,
        kb_open: bool,
        zones: &mut Zones,
    ) {
        if !safe_rect.is_positive() || !self.is_visible(kb_open) {
            if !self.pad_touches.is_empty() || self.held_buttons != 0 || self.drag_lock {
                self.release_all();
            }
            self.sync_soft_cursor(false);
            self.pad_rect = None;
            self.pill_rect = None;
            zones.virtual_mouse_pad = None;
            zones.virtual_mouse_pill = None;
            return;
        }

        let pad_w = PAD_WIDTH.min((safe_rect.width() - PAD_MARGIN * 2.0).max(140.0));
        let pad_h = PAD_HEIGHT.min((safe_rect.height() - PAD_MARGIN * 2.0).max(120.0));
        let pad_size = Vec2::new(pad_w, pad_h);

        let default_pos = Pos2::new(
            safe_rect.max.x - pad_size.x - PAD_MARGIN,
            safe_rect.max.y - pad_size.y - PAD_MARGIN,
        );
        let raw_pos = self.pos.unwrap_or(default_pos);
        let min_x = safe_rect.min.x + PAD_MARGIN;
        let max_x = (safe_rect.max.x - pad_size.x - PAD_MARGIN).max(min_x);
        let min_y = safe_rect.min.y + PAD_MARGIN;
        let max_y = (safe_rect.max.y - pad_size.y - PAD_MARGIN).max(min_y);
        let clamped_pos = Pos2::new(
            raw_pos.x.clamp(min_x, max_x),
            raw_pos.y.clamp(min_y, max_y),
        );
        self.pos = Some(clamped_pos);

        if self.collapsed {
            self.sync_soft_cursor(false);
            self.pad_rect = None;
            zones.virtual_mouse_pad = None;

            let center_x = clamped_pos.x + pad_size.x * 0.5;
            let dock_right = center_x >= safe_rect.center().x;
            let pill_x = if dock_right {
                safe_rect.max.x - PILL_SIZE.x - 4.0
            } else {
                safe_rect.min.x + 4.0
            };
            let pill_y = clamped_pos.y.clamp(
                safe_rect.min.y + PAD_MARGIN,
                (safe_rect.max.y - PILL_SIZE.y - PAD_MARGIN).max(safe_rect.min.y + PAD_MARGIN),
            );
            let pill_rect = Rect::from_min_size(Pos2::new(pill_x, pill_y), PILL_SIZE);
            self.pill_rect = Some(pill_rect);
            zones.virtual_mouse_pill = Some(pill_rect);

            egui::Area::new(Id::new("virtual_mouse_restore_pill"))
                .order(Order::Foreground)
                .fixed_pos(pill_rect.min)
                .show(ctx, |ui| {
                    let (rect, resp) = ui.allocate_exact_size(PILL_SIZE, egui::Sense::click());
                    let bg = if resp.hovered() {
                        Color32::from_rgba_unmultiplied(46, 52, 64, 238)
                    } else {
                        Color32::from_rgba_unmultiplied(28, 32, 40, 224)
                    };
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(14),
                        bg,
                        Stroke::new(1.0, Color32::from_rgb(86, 134, 196)),
                        StrokeKind::Inside,
                    );
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        "Mouse",
                        FontId::proportional(11.0),
                        Color32::from_rgb(230, 236, 245),
                    );
                    if resp.clicked() {
                        self.collapsed = false;
                        self.sync_soft_cursor(true);
                        ctx.request_repaint();
                    }
                });
            return;
        }

        self.sync_soft_cursor(true);
        self.pill_rect = None;
        zones.virtual_mouse_pill = None;

        let pad_rect = Rect::from_min_size(clamped_pos, pad_size);
        let grip_rect = Rect::from_min_max(
            pad_rect.min,
            Pos2::new(pad_rect.max.x, pad_rect.min.y + GRIP_HEIGHT),
        );
        let hide_rect = Rect::from_min_size(
            Pos2::new(grip_rect.max.x - 30.0, grip_rect.min.y + 3.0),
            Vec2::new(26.0, GRIP_HEIGHT - 6.0),
        );
        let btn_row_rect = Rect::from_min_max(
            Pos2::new(pad_rect.min.x + INNER_PAD, pad_rect.max.y - INNER_PAD - BTN_ROW_HEIGHT),
            Pos2::new(pad_rect.max.x - INNER_PAD, pad_rect.max.y - INNER_PAD),
        );
        let trackpad_rect = Rect::from_min_max(
            Pos2::new(pad_rect.min.x + INNER_PAD, grip_rect.max.y + INNER_PAD * 0.5),
            Pos2::new(pad_rect.max.x - INNER_PAD, btn_row_rect.min.y - INNER_PAD),
        );

        let gap = 4.0;
        let avail_w = (btn_row_rect.width() - gap * 3.0).max(80.0);
        let lmb_w = avail_w * 0.32;
        let lock_w = avail_w * 0.18;
        let rmb_w = avail_w * 0.28;
        let mmb_w = (avail_w - lmb_w - lock_w - rmb_w).max(20.0);

        let mut bx = btn_row_rect.min.x;
        let lmb_rect = Rect::from_min_size(Pos2::new(bx, btn_row_rect.min.y), Vec2::new(lmb_w, BTN_ROW_HEIGHT));
        bx += lmb_w + gap;
        let lock_rect = Rect::from_min_size(Pos2::new(bx, btn_row_rect.min.y), Vec2::new(lock_w, BTN_ROW_HEIGHT));
        bx += lock_w + gap;
        let rmb_rect = Rect::from_min_size(Pos2::new(bx, btn_row_rect.min.y), Vec2::new(rmb_w, BTN_ROW_HEIGHT));
        bx += rmb_w + gap;
        let mmb_rect = Rect::from_min_size(Pos2::new(bx, btn_row_rect.min.y), Vec2::new(mmb_w, BTN_ROW_HEIGHT));

        self.pad_rect = Some(pad_rect);
        self.grip_rect = grip_rect;
        self.hide_rect = hide_rect;
        self.trackpad_rect = trackpad_rect;
        self.lmb_rect = lmb_rect;
        self.lock_rect = lock_rect;
        self.rmb_rect = rmb_rect;
        self.mmb_rect = mmb_rect;
        zones.virtual_mouse_pad = Some(pad_rect);

        // Paint on Order::Foreground (below the Order::Tooltip virtual cursor).
        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("virtual_mouse_pad")));
        painter.rect(
            pad_rect,
            CornerRadius::same(10),
            Color32::from_rgba_unmultiplied(26, 29, 36, 226),
            Stroke::new(1.0, Color32::from_rgb(72, 78, 92)),
            StrokeKind::Inside,
        );

        // Grip header strip
        painter.rect(
            grip_rect,
            CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 },
            Color32::from_rgba_unmultiplied(36, 40, 50, 235),
            Stroke::NONE,
            StrokeKind::Inside,
        );
        // Grip dots
        let dot_color = Color32::from_rgb(132, 140, 156);
        for row in 0..2 {
            for col in 0..3 {
                let c = Pos2::new(
                    grip_rect.min.x + 10.0 + (col as f32) * 4.5,
                    grip_rect.center().y - 2.5 + (row as f32) * 5.0,
                );
                painter.circle_filled(c, 1.2, dot_color);
            }
        }
        painter.text(
            Pos2::new(grip_rect.min.x + 28.0, grip_rect.center().y),
            Align2::LEFT_CENTER,
            "Virtual Mouse",
            FontId::proportional(11.0),
            Color32::from_rgb(205, 212, 224),
        );

        // Hide button ("—")
        painter.rect(
            hide_rect,
            CornerRadius::same(5),
            Color32::from_rgba_unmultiplied(54, 60, 74, 220),
            Stroke::new(1.0, Color32::from_rgb(82, 90, 108)),
            StrokeKind::Inside,
        );
        painter.text(
            hide_rect.center(),
            Align2::CENTER_CENTER,
            "—",
            FontId::proportional(12.0),
            Color32::from_rgb(225, 230, 240),
        );

        // Recessed trackpad surface
        painter.rect(
            trackpad_rect,
            CornerRadius::same(7),
            Color32::from_rgba_unmultiplied(18, 20, 26, 222),
            Stroke::new(1.0, Color32::from_rgb(56, 62, 76)),
            StrokeKind::Inside,
        );
        let active_tp: Vec<Pos2> = self
            .pad_touches
            .values()
            .filter_map(|r| match r {
                PadTouchRole::Trackpad { last, .. } => Some(*last),
                _ => None,
            })
            .collect();
        if active_tp.is_empty() {
            painter.text(
                trackpad_rect.center(),
                Align2::CENTER_CENTER,
                "Slide • Tap • 2-Finger Scroll",
                FontId::proportional(10.0),
                Color32::from_rgb(104, 112, 128),
            );
        } else {
            for tp in active_tp {
                let p = trackpad_rect.clamp(tp);
                painter.circle_filled(p, 9.0, Color32::from_rgba_unmultiplied(64, 156, 255, 70));
                painter.circle_stroke(p, 9.0, Stroke::new(1.2, Color32::from_rgb(96, 176, 255)));
            }
        }

        // Bottom padded button row: LMB, Lock, RMB, MMB
        let paint_btn = |rect: Rect, label: &str, active: bool| {
            let fill = if active {
                Color32::from_rgb(0, 122, 204)
            } else {
                Color32::from_rgba_unmultiplied(44, 48, 60, 230)
            };
            let border = if active {
                Color32::from_rgb(100, 180, 255)
            } else {
                Color32::from_rgb(76, 82, 98)
            };
            let text_col = if active {
                Color32::WHITE
            } else {
                Color32::from_rgb(218, 224, 236)
            };
            painter.rect(rect, CornerRadius::same(6), fill, Stroke::new(1.0, border), StrokeKind::Inside);
            painter.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.0), text_col);
        };

        let lmb_active = (self.held_buttons & BUTTON_PRIMARY) != 0;
        let rmb_active = (self.held_buttons & BUTTON_SECONDARY) != 0;
        let mmb_active = (self.held_buttons & BUTTON_TERTIARY) != 0;

        paint_btn(lmb_rect, "LMB", lmb_active);
        paint_btn(lock_rect, if self.drag_lock { "Locked" } else { "Lock" }, self.drag_lock);
        paint_btn(rmb_rect, "RMB", rmb_active);
        paint_btn(mmb_rect, "MMB", mmb_active);
    }
}

#[cfg(target_os = "android")]
fn set_soft_virtual_mouse(active: bool) {
    crate::android::ime_bridge::set_soft_virtual_mouse(active);
}

#[cfg(not(target_os = "android"))]
fn set_soft_virtual_mouse(_active: bool) {}

#[cfg(target_os = "android")]
fn emit_soft_mouse(
    action: i32,
    dx: f32,
    dy: f32,
    button_state: i32,
    action_button: i32,
    scroll_x: f32,
    scroll_y: f32,
) {
    crate::android::ime_bridge::on_soft_mouse_capture(
        action,
        dx,
        dy,
        button_state,
        action_button,
        scroll_x,
        scroll_y,
    );
}

#[cfg(not(target_os = "android"))]
fn emit_soft_mouse(
    _action: i32,
    _dx: f32,
    _dy: f32,
    _button_state: i32,
    _action_button: i32,
    _scroll_x: f32,
    _scroll_y: f32,
) {}

#[cfg(target_os = "android")]
fn is_physical_mouse_active() -> bool {
    crate::android::ime_bridge::is_physical_mouse_active()
        || rustudio_engine::touch_input::captured_hardware_mouse()
}

#[cfg(not(target_os = "android"))]
fn is_physical_mouse_active() -> bool {
    rustudio_engine::touch_input::captured_hardware_mouse()
}
