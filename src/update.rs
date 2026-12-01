//! Update screen: on every start, rustudio asks GitHub for the latest
//! release. When it is newer than this build, a sleek full-panel Update
//! Available screen offers it. Update downloads this platform's file, checks
//! it against the release's SHA256SUMS, puts it in place of the running copy
//! and asks for a restart (or invokes the Android APK installer). A build from
//! source (running out of a cargo `target` folder) gets `git pull`
//! instructions instead. Dismissing the notice hides it for 12 hours.
//! `RUSTUDIO_NO_UPDATE_CHECK=1` turns the check off; `RUSTUDIO_UPDATE_URL`
//! points it at another release feed (for testing).

use crate::studio_ui::theme;
use egui::{Color32, CornerRadius, RichText, Sense, Stroke, Vec2};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// GitHub's latest release: never a draft or a pre-release, so a stable
/// build is only ever offered stable releases.
const FEED: &str = "https://api.github.com/repos/GoyDevv/Rustudio-Android/releases/latest";
const SNOOZE: Duration = Duration::from_secs(12 * 3600);

#[derive(Clone)]
pub struct Release {
    pub version: String,
    pub page: String,
    /// This platform's download: (file name, URL).
    asset: Option<(String, String)>,
    /// Asset file size in bytes (from GitHub release metadata), if known.
    asset_size: Option<u64>,
    /// Release notes markdown/plain text (from GitHub `body`), if present.
    notes: Option<String>,
    sums: Option<String>,
}

#[derive(Clone)]
enum Stage {
    Checking,
    Current,
    Available(Release),
    Downloading(Release),
    Installed(Release),
    Failed(Release, String),
}

pub struct Updater {
    stage: Arc<Mutex<Stage>>,
    hidden: bool,
    show_notes: bool,
    progress: Arc<Progress>,
}

/// Bytes of the download so far, and its size once the server says.
#[derive(Default)]
struct Progress {
    done: std::sync::atomic::AtomicU64,
    total: std::sync::atomic::AtomicU64,
}

impl Progress {
    fn fraction(&self) -> Option<f32> {
        use std::sync::atomic::Ordering::Relaxed;
        let t = self.total.load(Relaxed);
        (t > 0).then(|| (self.done.load(Relaxed) as f32 / t as f32).min(1.0))
    }
}

fn progress_text(p: &Progress) -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let mb = |b: u64| b as f64 / 1_048_576.0;
    match (p.done.load(Relaxed), p.total.load(Relaxed)) {
        (d, 0) => format!("{:.1} MB", mb(d)),
        (d, t) => format!("{:.1} of {:.1} MB", mb(d), mb(t)),
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        let mb = bytes as f64 / 1_048_576.0;
        if mb >= 10.0 {
            format!("{:.0} MB", mb)
        } else {
            format!("{:.1} MB", mb)
        }
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Where the newly installed executable is, once an update has been put in
/// place: a restart must start that one, not the renamed old file.
static INSTALLED_EXE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn installed_exe() -> Option<PathBuf> {
    INSTALLED_EXE.lock().ok()?.clone()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStageKind {
    Checking,
    Current,
    Available,
    Downloading,
    Installed,
    Failed,
}

#[derive(Clone, Debug)]
pub struct UpdateSnapshot {
    pub stage: UpdateStageKind,
    pub version: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub error: Option<String>,
}

pub enum Action {
    None,
    Restart,
}

/// Full-width primary accent button with a centered Tabler icon and bold label.
fn hero_primary_button(ui: &mut egui::Ui, width: f32, icon: &str, label: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 42.0), Sense::click());
    let p = ui.painter();
    let fill = if resp.is_pointer_button_down_on() {
        theme::SELECT_BG
    } else if resp.hovered() {
        theme::ACCENT_HOVER
    } else {
        theme::ACCENT
    };
    p.rect_filled(rect, CornerRadius::same(8), fill);

    let font = egui::FontId::proportional(14.0);
    let galley = p.layout_no_wrap(label.to_string(), font, Color32::WHITE);
    let icon_sz = 16.0;
    let gap = 8.0;
    let total_w = icon_sz + gap + galley.size().x;
    let start_x = rect.center().x - total_w * 0.5;
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(start_x + icon_sz * 0.5, rect.center().y),
        Vec2::splat(icon_sz),
    );
    rustudio_engine::ti::paint(p, icon_rect, icon, Color32::WHITE);
    p.galley(
        egui::pos2(start_x + icon_sz + gap, rect.center().y - galley.size().y * 0.5),
        galley,
        Color32::WHITE,
    );
    resp
}

/// Full-width dark secondary button matching the Update Available hero card.
fn hero_secondary_button(ui: &mut egui::Ui, width: f32, label: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::click());
    let p = ui.painter();
    let fill = if resp.is_pointer_button_down_on() {
        theme::ACTIVE_TAB
    } else if resp.hovered() {
        theme::PILL_HOVER
    } else {
        Color32::from_rgb(34, 38, 49)
    };
    p.rect_filled(rect, CornerRadius::same(8), fill);
    p.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, Color32::from_rgb(47, 53, 69)),
        egui::StrokeKind::Inside,
    );
    let font = egui::FontId::proportional(13.5);
    let galley = p.layout_no_wrap(label.to_string(), font, theme::TEXT);
    p.galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::TEXT,
    );
    resp
}

impl Updater {
    pub fn start() -> Self {
        let stage = Arc::new(Mutex::new(Stage::Checking));
        let off = !rustudio_core::rustudio_settings::update_check();
        if off {
            *stage.lock().unwrap() = Stage::Current;
        } else {
            let s = stage.clone();
            std::thread::Builder::new()
                .name("update check".into())
                .spawn(move || {
                    remove_leftovers();
                    let next = match check() {
                        Ok(Some(r)) => Stage::Available(r),
                        Ok(None) => Stage::Current,
                        Err(e) => {
                            eprintln!("update check: {e}");
                            Stage::Current
                        }
                    };
                    *s.lock().unwrap() = next;
                })
                .ok();
        }
        Updater {
            stage,
            hidden: snoozed(),
            show_notes: false,
            progress: Arc::default(),
        }
    }

    /// True while the full-panel Update Available modal is currently visible.
    pub fn is_visible(&self) -> bool {
        let stage = self.stage.lock().unwrap();
        match &*stage {
            Stage::Checking | Stage::Current => false,
            Stage::Available(_) => !self.hidden,
            Stage::Downloading(_) | Stage::Installed(_) | Stage::Failed(..) => true,
        }
    }

    /// The Update Available screen, if there is something to show. Call once per frame.
    pub fn show(&mut self, ctx: &egui::Context) -> Action {
        let stage = self.stage.lock().unwrap().clone();
        match &stage {
            Stage::Checking | Stage::Current => return Action::None,
            Stage::Available(_) if self.hidden => return Action::None,
            Stage::Downloading(_) => ctx.request_repaint_after(Duration::from_millis(100)),
            _ => {}
        }
        let mut action = Action::None;
        let mut close = false;
        let ours = env!("CARGO_PKG_VERSION");
        let screen = ctx.content_rect();

        egui::Area::new(egui::Id::new("update notice"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.set_max_size(screen.size());

                // Full-panel deep #0F1117 backdrop (consumes pointer events beneath).
                let bg_resp = ui.allocate_rect(screen, Sense::click_and_drag());
                ui.painter().rect_filled(bg_resp.rect, 0.0, theme::BG);

                // Top-left Rustudio brand lockup (own bundled app icon + bold "rustudio").
                let brand_pos = screen.min + Vec2::new(18.0, 14.0);
                let brand_rect = egui::Rect::from_min_size(brand_pos, Vec2::new(180.0, 28.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(brand_rect), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        crate::icons::logo(ui, 22.0);
                        ui.label(
                            RichText::new("rustudio")
                                .size(15.5)
                                .strong()
                                .color(Color32::WHITE),
                        );
                    });
                });

                // Centered hero column with vertical scroll fallback for compact screens.
                let card_w = (screen.width() - 40.0).clamp(290.0, 440.0);
                let content_top = screen.min.y + 46.0;
                let content_rect = egui::Rect::from_min_max(
                    egui::pos2(screen.min.x, content_top),
                    screen.max,
                );

                ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("update_screen_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let est_h = if self.show_notes { 440.0 } else { 320.0 };
                            let top_pad = ((content_rect.height() - est_h) * 0.44).max(16.0);
                            ui.add_space(top_pad);

                            ui.vertical_centered(|ui| {
                                ui.set_width(card_w);
                                ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);

                                // Centered Rustudio app icon.
                                crate::icons::logo(ui, 52.0);
                                ui.add_space(14.0);

                                // Hero heading & subtitle.
                                let (heading, subtitle, heading_col) = match &stage {
                                    Stage::Available(_) => (
                                        "Update Available",
                                        "A new version of Rustudio is ready to install.",
                                        Color32::WHITE,
                                    ),
                                    Stage::Downloading(_) => (
                                        "Downloading Update",
                                        "Downloading the latest version of Rustudio…",
                                        Color32::WHITE,
                                    ),
                                    Stage::Installed(_) => (
                                        "Update Ready",
                                        if cfg!(target_os = "android") {
                                            "Download complete — follow the Android installer prompt."
                                        } else {
                                            "Restart Rustudio to finish installing the update."
                                        },
                                        Color32::WHITE,
                                    ),
                                    Stage::Failed(..) => (
                                        "Update Failed",
                                        "Something went wrong. Nothing was changed.",
                                        theme::ERROR,
                                    ),
                                    _ => unreachable!(),
                                };
                                ui.label(
                                    RichText::new(heading)
                                        .size(28.0)
                                        .strong()
                                        .color(heading_col),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(subtitle)
                                        .size(13.5)
                                        .color(theme::TEXT_DIM),
                                );
                                ui.add_space(22.0);

                                // Rounded version info card (#191C24, 1px #2A2F3D border, 10px radius).
                                let rel = match &stage {
                                    Stage::Available(r)
                                    | Stage::Downloading(r)
                                    | Stage::Installed(r)
                                    | Stage::Failed(r, _) => r,
                                    _ => unreachable!(),
                                };

                                egui::Frame::new()
                                    .fill(theme::CARD_BG)
                                    .stroke(Stroke::new(1.0, theme::CARD_BORDER))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(egui::Margin::symmetric(18, 14))
                                    .show(ui, |ui| {
                                        ui.set_width(card_w - 36.0);
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 3.0;
                                                ui.label(
                                                    RichText::new(format!("Rustudio {}", rel.version))
                                                        .size(16.0)
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                );
                                                let meta = match rel.asset_size.filter(|&b| b > 0) {
                                                    Some(sz) => format!(
                                                        "{}  •  Current: {ours}",
                                                        format_bytes(sz)
                                                    ),
                                                    None => format!("Current: {ours}"),
                                                };
                                                ui.label(
                                                    RichText::new(meta)
                                                        .size(12.5)
                                                        .color(theme::TEXT_DIM),
                                                );
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let notes_btn = egui::Button::new(
                                                        RichText::new("Release Notes")
                                                            .size(12.5)
                                                            .color(theme::TEXT),
                                                    )
                                                    .fill(if self.show_notes {
                                                        theme::ACTIVE_TAB
                                                    } else {
                                                        Color32::from_rgb(34, 38, 49)
                                                    })
                                                    .stroke(Stroke::new(
                                                        1.0,
                                                        Color32::from_rgb(52, 58, 74),
                                                    ))
                                                    .corner_radius(CornerRadius::same(6))
                                                    .min_size(Vec2::new(0.0, 30.0));
                                                    if ui.add(notes_btn).clicked() {
                                                        if rel.notes.as_deref().is_some_and(|n| !n.trim().is_empty()) {
                                                            self.show_notes = !self.show_notes;
                                                        } else {
                                                            ctx.open_url(egui::OpenUrl::new_tab(&rel.page));
                                                        }
                                                    }
                                                },
                                            );
                                        });

                                        // Collapsible Release Notes drawer inside the card.
                                        if self.show_notes {
                                            if let Some(notes) = rel.notes.as_deref().filter(|n| !n.trim().is_empty()) {
                                                ui.add_space(10.0);
                                                ui.separator();
                                                ui.add_space(6.0);
                                                egui::ScrollArea::vertical()
                                                    .id_salt("update_release_notes_scroll")
                                                    .max_height(130.0)
                                                    .auto_shrink([false, true])
                                                    .show(ui, |ui| {
                                                        ui.with_layout(
                                                            egui::Layout::top_down(egui::Align::LEFT),
                                                            |ui| {
                                                                ui.label(
                                                                    RichText::new(notes.trim())
                                                                        .size(12.0)
                                                                        .color(theme::TEXT),
                                                                );
                                                            },
                                                        );
                                                    });
                                                ui.add_space(6.0);
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new("Open on GitHub")
                                                                        .size(11.5)
                                                                        .color(theme::ACCENT),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .clicked()
                                                        {
                                                            ctx.open_url(egui::OpenUrl::new_tab(&rel.page));
                                                        }
                                                    },
                                                );
                                            }
                                        }

                                        // Stage-specific body inside the card.
                                        match &stage {
                                            Stage::Downloading(_) => {
                                                ui.add_space(12.0);
                                                let f = self.progress.fraction();
                                                let bar = egui::ProgressBar::new(f.unwrap_or(0.0))
                                                    .desired_height(6.0)
                                                    .fill(theme::ACCENT)
                                                    .corner_radius(3);
                                                ui.add(if f.is_none() { bar.animate(true) } else { bar });
                                                ui.add_space(6.0);
                                                ui.label(
                                                    RichText::new(progress_text(&self.progress))
                                                        .size(12.0)
                                                        .color(theme::TEXT_DIM),
                                                );
                                            }
                                            Stage::Failed(_, e) => {
                                                ui.add_space(10.0);
                                                ui.label(
                                                    RichText::new(e)
                                                        .size(12.0)
                                                        .color(theme::ERROR),
                                                );
                                            }
                                            Stage::Available(_) if source_build() => {
                                                ui.add_space(10.0);
                                                ui.label(
                                                    RichText::new("This copy was built from source. Update it with:")
                                                        .size(12.0)
                                                        .color(theme::TEXT_DIM),
                                                );
                                                ui.add_space(6.0);
                                                egui::Frame::new()
                                                    .fill(theme::BG)
                                                    .stroke(Stroke::new(1.0, theme::DIVIDER))
                                                    .corner_radius(CornerRadius::same(6))
                                                    .inner_margin(egui::Margin::symmetric(10, 6))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.label(
                                                            RichText::new("git pull && cargo build --release")
                                                                .monospace()
                                                                .size(12.0)
                                                                .color(theme::TEXT),
                                                        );
                                                    });
                                            }
                                            Stage::Available(r) if r.asset.is_none() => {
                                                ui.add_space(10.0);
                                                ui.label(
                                                    RichText::new("There's no download for this platform yet.")
                                                        .size(12.0)
                                                        .color(theme::TEXT_DIM),
                                                );
                                            }
                                            _ => {}
                                        }
                                    });

                                ui.add_space(14.0);

                                // Full-width action buttons below the card.
                                match &stage {
                                    Stage::Available(r) => {
                                        if !source_build() && r.asset.is_some() {
                                            if hero_primary_button(ui, card_w, "download", "Update Now").clicked() {
                                                self.install(r.clone());
                                            }
                                            ui.add_space(10.0);
                                        } else {
                                            if hero_primary_button(ui, card_w, "external-link", "Open Release Page").clicked() {
                                                ctx.open_url(egui::OpenUrl::new_tab(&r.page));
                                            }
                                            ui.add_space(10.0);
                                        }
                                        if hero_secondary_button(ui, card_w, "Not Now")
                                            .on_hover_text("Hide for 12 hours")
                                            .clicked()
                                        {
                                            close = true;
                                        }
                                    }
                                    Stage::Downloading(_) => {
                                        // Keep download uninterrupted; show subtle status pill.
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("Please keep Rustudio open while downloading…")
                                                .size(12.0)
                                                .color(theme::TEXT_DIM),
                                        );
                                    }
                                    Stage::Installed(_) => {
                                        if cfg!(target_os = "android") {
                                            if hero_primary_button(ui, card_w, "download", "Install Again").clicked() {
                                                #[cfg(target_os = "android")]
                                                if let Some(apk) = INSTALLED_EXE.lock().unwrap().clone() {
                                                    let _ = crate::android::jni::install_apk(&apk);
                                                }
                                            }
                                            ui.add_space(10.0);
                                            if hero_secondary_button(ui, card_w, "Not Now").clicked() {
                                                close = true;
                                            }
                                        } else {
                                            if hero_primary_button(ui, card_w, "refresh", "Restart Now").clicked() {
                                                action = Action::Restart;
                                            }
                                            ui.add_space(10.0);
                                            if hero_secondary_button(ui, card_w, "Later").clicked() {
                                                close = true;
                                            }
                                        }
                                    }
                                    Stage::Failed(r, _) => {
                                        if !source_build() && r.asset.is_some() {
                                            if hero_primary_button(ui, card_w, "refresh", "Retry Update").clicked() {
                                                self.install(r.clone());
                                            }
                                        } else if hero_primary_button(ui, card_w, "download", "Download Page").clicked() {
                                            ctx.open_url(egui::OpenUrl::new_tab(&r.page));
                                        }
                                        ui.add_space(10.0);
                                        if hero_secondary_button(ui, card_w, "Not Now").clicked() {
                                            close = true;
                                        }
                                    }
                                    _ => {}
                                }

                                ui.add_space(24.0);
                            });
                        });
                });
            });

        if close {
            self.show_notes = false;
            match stage {
                Stage::Available(_) => {
                    self.hidden = true;
                    snooze();
                }
                _ => *self.stage.lock().unwrap() = Stage::Current,
            }
        }
        action
    }

    pub fn is_snoozed(&self) -> bool {
        self.hidden
    }

    pub fn snapshot(&self) -> UpdateSnapshot {
        use std::sync::atomic::Ordering::Relaxed;
        let stage = self.stage.lock().unwrap().clone();
        let bytes_done = self.progress.done.load(Relaxed);
        let bytes_total = self.progress.total.load(Relaxed);
        match stage {
            Stage::Checking => UpdateSnapshot { stage: UpdateStageKind::Checking, version: None, bytes_done, bytes_total, error: None },
            Stage::Current => UpdateSnapshot { stage: UpdateStageKind::Current, version: None, bytes_done, bytes_total, error: None },
            Stage::Available(r) => UpdateSnapshot { stage: UpdateStageKind::Available, version: Some(r.version), bytes_done, bytes_total, error: None },
            Stage::Downloading(r) => UpdateSnapshot { stage: UpdateStageKind::Downloading, version: Some(r.version), bytes_done, bytes_total, error: None },
            Stage::Installed(r) => UpdateSnapshot { stage: UpdateStageKind::Installed, version: Some(r.version), bytes_done, bytes_total, error: None },
            Stage::Failed(r, err) => UpdateSnapshot { stage: UpdateStageKind::Failed, version: Some(r.version), bytes_done, bytes_total, error: Some(err) },
        }
    }

    pub fn start_install(&mut self) {
        let rel = match self.stage.lock().unwrap().clone() {
            Stage::Available(r) | Stage::Failed(r, _) => Some(r),
            _ => None,
        };
        if let Some(r) = rel {
            self.install(r);
        }
    }

    pub fn skip_update(&mut self) {
        self.hidden = true;
        snooze();
    }

    #[cfg(target_os = "android")]
    pub fn retry_install_prompt(&mut self) {
        if let Some(apk) = installed_exe() {
            let _ = crate::android::jni::install_apk(&apk);
        }
    }

    fn install(&self, r: Release) {
        *self.stage.lock().unwrap() = Stage::Downloading(r.clone());
        let s = self.stage.clone();
        let progress = self.progress.clone();
        std::thread::Builder::new()
            .name("update install".into())
            .spawn(move || {
                let next = match install(&r, &progress) {
                    Ok(exe) => {
                        *INSTALLED_EXE.lock().unwrap() = Some(exe);
                        Stage::Installed(r)
                    }
                    Err(e) => Stage::Failed(r, e),
                };
                *s.lock().unwrap() = next;
            })
            .ok();
    }
}

fn agent() -> ureq::Agent {
    rustudio_account::http::agent(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(600)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .user_agent(concat!("rustudio/", env!("CARGO_PKG_VERSION")))
            .build(),
    )
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    resp.body_mut().with_config().limit(1 << 30).read_to_vec().map_err(|e| format!("{url}: {e}"))
}

/// `get`, counting bytes into `progress` as they arrive.
fn download(url: &str, progress: &Progress) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::sync::atomic::Ordering::Relaxed;
    let mut resp = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).unwrap_or(0);
    progress.total.store(total, Relaxed);
    progress.done.store(0, Relaxed);
    let mut reader = resp.body_mut().with_config().limit(1 << 30).reader();
    let mut out = Vec::with_capacity(total as usize);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        progress.done.store(out.len() as u64, Relaxed);
    }
    Ok(out)
}

/// A release version that orders like semver for the tags rustudio uses:
/// `0.3.3-alpha.1 < 0.3.3-beta.1 < 0.3.3-rc.1 < 0.3.3`. A pre-release
/// sorts below its own release, so someone on an alpha is offered the
/// stable version once it is out. Build metadata (`+...`) is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    core: [u64; 3],
    /// (stage, number): alpha 0, beta 1, rc 2, unknown tags 0; a stable
    /// release is (3, 0), above every pre-release of the same core.
    pre: (u8, u64),
}

fn version_of(tag: &str) -> Option<Version> {
    let tag = tag.trim().trim_start_matches('v');
    let tag = tag.split('+').next()?;
    let (core, pre) = match tag.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => {
            // Also support compact revision tags like `v1.0.4r1` without a hyphen.
            if let Some(pos) = tag.rfind(|c: char| c == 'r' || c == 'R') {
                let (head, tail) = tag.split_at(pos);
                if tail.len() > 1 && tail[1..].chars().all(|c| c.is_ascii_digit()) {
                    (head, Some(tail))
                } else {
                    (tag, None)
                }
            } else {
                (tag, None)
            }
        }
    };
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let core = [it.next()??, it.next()??, it.next()??];
    if it.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => (3, 0),
        Some(pre) => {
            let pre = pre.to_ascii_lowercase();
            let name = pre.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
            let number = pre[name.len()..].trim_start_matches('.').split('.').next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let stage = match name {
                "beta" => 1,
                "rc" => 2,
                "r" | "rev" => 4,
                _ => 0,
            };
            (stage, number)
        }
    };
    Some(Version { core, pre })
}

fn asset_suffix() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("macos-universal.zip")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x64.zip")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64.tar.gz")
    } else {
        None
    }
}

fn check() -> Result<Option<Release>, String> {
    let url = std::env::var("RUSTUDIO_UPDATE_URL").unwrap_or_else(|_| FEED.into());
    let feed: serde_json::Value = serde_json::from_slice(&get(&url)?).map_err(|e| format!("{url}: {e}"))?;
    let tag = feed["tag_name"].as_str().ok_or("release without tag_name")?;
    let (Some(latest), Some(ours)) = (version_of(tag), version_of(env!("CARGO_PKG_VERSION"))) else {
        return Err(format!("can't compare versions {tag} and {}", env!("CARGO_PKG_VERSION")));
    };
    // A feed that does list a pre-release (RUSTUDIO_UPDATE_URL) offers it
    // only to someone already on a pre-release.
    let stable = ours.pre.0 >= 3;
    if latest <= ours || (stable && feed["prerelease"].as_bool() == Some(true)) {
        return Ok(None);
    }
    let assets: Vec<(String, String, Option<u64>)> = feed["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some((
                        x["name"].as_str()?.to_string(),
                        x["browser_download_url"].as_str()?.to_string(),
                        x["size"].as_u64(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let matched = if cfg!(target_os = "android") {
        assets
            .iter()
            .find(|(n, _, _)| n.to_ascii_lowercase().ends_with(".apk"))
            .cloned()
    } else {
        asset_suffix().and_then(|suf| assets.iter().find(|(n, _, _)| n.ends_with(suf)).cloned())
    };
    let (asset, asset_size) = match matched {
        Some((n, u, sz)) => (Some((n, u)), sz),
        None => (None, None),
    };
    let notes = feed["body"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let sums = assets.iter().find(|(n, _, _)| n == "SHA256SUMS").map(|(_, u, _)| u.clone());
    Ok(Some(Release {
        version: tag.trim_start_matches('v').to_string(),
        page: feed["html_url"].as_str().unwrap_or("https://github.com/GoyDevv/Rustudio-Android/releases").to_string(),
        asset,
        asset_size,
        notes,
        sums,
    }))
}

/// Running out of a cargo `target/{debug,release}` folder: built from source.
fn source_build() -> bool {
    if cfg!(target_os = "android") {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let parts: Vec<_> = exe.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    parts.windows(2).any(|w| w[0] == "target" && (w[1] == "release" || w[1] == "debug"))
}

fn snooze_file() -> PathBuf {
    rustudio_core::paths::config().join("rustudio").join("update-dismissed")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn snoozed() -> bool {
    std::fs::read_to_string(snooze_file())
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .is_some_and(|t| now() < t + SNOOZE.as_secs())
}

fn snooze() {
    let f = snooze_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, now().to_string());
}

/// The folder whose contents an update replaces: the `.app` bundle on macOS,
/// else the executable's folder.
fn install_root() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().and_then(|e| e.canonicalize()).map_err(|e| format!("can't find rustudio's own file: {e}"))?;
    if cfg!(target_os = "macos") {
        exe.ancestors()
            .find(|p| p.extension().is_some_and(|x| x == "app"))
            .map(Path::to_path_buf)
            .ok_or_else(|| "rustudio isn't running from an .app bundle".into())
    } else {
        exe.parent().map(Path::to_path_buf).ok_or_else(|| "rustudio's folder is unknown".into())
    }
}

/// Old copies an earlier update renamed out of the way.
fn remove_leftovers() {
    let Ok(root) = install_root() else { return };
    if cfg!(target_os = "macos") {
        let _ = std::fs::remove_dir_all(root.with_extension("app.old"));
    } else if let Ok(dir) = std::fs::read_dir(&root) {
        for e in dir.flatten() {
            if e.file_name().to_string_lossy().ends_with(".update-old") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(target_os = "android")]
fn install(r: &Release, progress: &Progress) -> Result<PathBuf, String> {
    let (_name, url) = r.asset.as_ref().ok_or("No Android APK asset found in this release")?;
    let bytes = download(url, progress)?;
    let cache = crate::android::cache_dir();
    let _ = std::fs::create_dir_all(&cache);
    let apk_path = cache.join("rustudio-update.apk");
    std::fs::write(&apk_path, &bytes).map_err(|e| format!("Failed to write update APK: {e}"))?;
    let status = crate::android::jni::install_apk(&apk_path)
        .map_err(|e| format!("Failed to launch Android installer: {e}"))?;
    if let Some(err) = status.strip_prefix("error:") {
        return Err(format!("Installer failed: {err}"));
    }
    Ok(apk_path)
}

#[cfg(not(target_os = "android"))]
fn install(r: &Release, progress: &Progress) -> Result<PathBuf, String> {
    let (name, url) = r.asset.clone().ok_or("no download for this platform")?;
    let root = install_root()?;
    let data = download(&url, progress)?;
    let sums_url = r.sums.clone().ok_or("the release has no SHA256SUMS")?;
    let sums = String::from_utf8_lossy(&get(&sums_url)?).to_string();
    let want = sums
        .lines()
        .find_map(|l| {
            let mut it = l.split_whitespace();
            let (h, f) = (it.next()?, it.next()?);
            (f.trim_start_matches('*') == name).then(|| h.to_ascii_lowercase())
        })
        .ok_or_else(|| format!("{name} isn't in SHA256SUMS"))?;
    let got: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        return Err(format!("{name}: checksum mismatch, nothing was changed"));
    }
    // Unpack next to the install so the final renames stay on one disk.
    let stage = root.parent().ok_or("no folder above the install")?.join(format!(".rustudio-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| format!("can't write next to {}: {e}", root.display()))?;
    let result = unpack_and_swap(&data, &name, &stage, &root);
    let _ = std::fs::remove_dir_all(&stage);
    result
}

fn unpack_and_swap(data: &[u8], name: &str, stage: &Path, root: &Path) -> Result<PathBuf, String> {
    let archive = stage.join(name);
    std::fs::write(&archive, data).map_err(|e| e.to_string())?;
    let out = stage.join("out");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let status = if cfg!(target_os = "macos") {
        std::process::Command::new("ditto").arg("-x").arg("-k").arg(&archive).arg(&out).status()
    } else {
        // Windows 10+ ships bsdtar as tar.exe, which reads zip too.
        std::process::Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&out).status()
    };
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => return Err(format!("unpacking {name} failed ({s})")),
        Err(e) => return Err(format!("can't run the unpacker: {e}")),
    }
    if cfg!(target_os = "macos") {
        let new_app = out.join("rustudio.app");
        if !new_app.is_dir() {
            return Err(format!("{name} has no rustudio.app"));
        }
        let old = root.with_extension("app.old");
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(root, &old).map_err(|e| format!("can't move {}: {e}", root.display()))?;
        if let Err(e) = std::fs::rename(&new_app, root) {
            let _ = std::fs::rename(&old, root);
            return Err(format!("can't put the new app in place: {e}"));
        }
        return Ok(root.join("Contents/MacOS/rustudio"));
    }
    // Linux / Windows: one folder holding the executable and its data files.
    let folder = std::fs::read_dir(&out)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .ok_or_else(|| format!("{name} has no folder inside"))?;
    let exe_name = if cfg!(windows) { "rustudio.exe" } else { "rustudio" };
    if !folder.join(exe_name).is_file() {
        return Err(format!("{name} has no {exe_name}"));
    }
    for file in [exe_name, "api-dump.json"] {
        let src = folder.join(file);
        let dst = root.join(file);
        if !src.is_file() {
            continue;
        }
        let tmp = root.join(format!("{file}.update-new"));
        std::fs::copy(&src, &tmp).map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
        if dst.exists() {
            // A running executable can be renamed (Windows too), not overwritten.
            std::fs::rename(&dst, root.join(format!("{file}.update-old"))).map_err(|e| format!("can't move {}: {e}", dst.display()))?;
        }
        std::fs::rename(&tmp, &dst).map_err(|e| format!("can't put {} in place: {e}", dst.display()))?;
    }
    Ok(root.join(exe_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare() {
        let core = |v: &str| version_of(v).map(|v| v.core);
        assert_eq!(core("v0.1.0"), Some([0, 1, 0]));
        assert_eq!(core("0.10.2"), Some([0, 10, 2]));
        assert_eq!(core("v1.2.3-rc1"), Some([1, 2, 3]));
        assert!(version_of("v0.2.0") > version_of("v0.1.9"));
        assert!(version_of("v0.10.0") > version_of("v0.9.0"));
        assert_eq!(version_of("latest"), None);
        assert_eq!(version_of("0.1"), None);
    }

    #[test]
    fn pre_releases_compare() {
        let v = |s: &str| version_of(s).unwrap();
        assert_eq!(v("0.3.3-alpha.1").core, [0, 3, 3]);
        // A pre-release sorts below its own release and above the last one.
        assert!(v("v0.3.3-alpha.1") < v("v0.3.3"));
        assert!(v("v0.3.3-alpha.1") > v("v0.3.2"));
        assert!(v("v0.3.3-alpha.1") < v("v0.3.3-alpha.2"));
        assert!(v("v0.3.3-alpha.2") < v("v0.3.3-beta.1"));
        assert!(v("v0.3.3-beta.1") < v("v0.3.3-rc.1"));
        assert!(v("v0.3.3-rc.1") < v("v0.3.3"));
        assert!(v("v0.3.3-alpha.10") > v("v0.3.3-alpha.9"));
        assert_eq!(v("v1.2.3-rc1"), v("v1.2.3-rc.1"));
        assert_eq!(v("0.3.3+build.5"), v("0.3.3"));
        // Someone on the alpha is offered the stable release (the feed's
        // releases/latest never lists pre-releases); a stable user is not
        // offered an older alpha.
        assert!(v("v0.3.3") > v("v0.3.3-alpha.1"));
        assert!(v("v0.4.0") > v("v0.3.3-alpha.1"));
        assert!(v("v0.3.2") <= v("v0.3.2"));
        // This build's own version parses, whatever its suffix.
        assert!(version_of(env!("CARGO_PKG_VERSION")).is_some());
    }
}
