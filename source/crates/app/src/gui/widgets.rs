//! Small building blocks shared by the pages: cards, chips, headings and buttons.

use eframe::egui::{self, Color32, RichText};

use super::theme::{self, Fixed, Palette};

pub fn card<R>(ui: &mut egui::Ui, palette: &Palette, margin: egui::Margin, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // The margin and the edge go around the content, inside the width there is: the content gets what is left.
    let content = (ui.available_width() - (margin.left + margin.right) as f32 - 2.0 * theme::card_edge()).max(0.0);
    card_frame(palette)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(content);
            add(ui)
        })
        .inner
}

/// A card's frame: in the Hotel look a dark 2 px outline with a hard shadow under it.
pub fn card_frame(palette: &Palette) -> egui::Frame {
    let frame = egui::Frame::new().fill(palette.card).stroke(palette.card_stroke()).corner_radius(theme::card_corners());
    if theme::hotel() {
        frame.shadow(egui::Shadow { offset: [0, 3], blur: 0, spread: 0, color: theme::with_alpha(palette.outline, 0x40) })
    } else {
        frame
    }
}

/// A page or card title: Pixelify Sans in the Hotel look.
pub fn title_text(text: &str, size: f32) -> RichText {
    let text = RichText::new(text).size(size).family(theme::title_family());
    if theme::hotel() { text } else { text.strong() }
}

/// An on/off switch (a pill with a knob); true when it was flipped.
pub fn switch(ui: &mut egui::Ui, palette: &Palette, on: &mut bool) -> egui::Response {
    let size = egui::vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let enabled = ui.is_enabled();
    let track = if *on { Fixed::go() } else { palette.card_border_strong };
    let track = if enabled { track } else { theme::with_alpha(track, 110) };
    let painter = ui.painter();
    painter.rect_filled(rect, rect.height() / 2.0, track);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    painter.circle_filled(egui::pos2(x, rect.center().y), 8.0, Color32::WHITE);
    if response.hovered() && enabled {
        painter.rect_stroke(rect, rect.height() / 2.0, egui::Stroke::new(1.5_f32, palette.outline), egui::StrokeKind::Outside);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The main action: the hotel's green "go" button with a darker edge, or the brand colour.
pub fn primary_button(text: &str) -> egui::Button<'static> {
    let button = egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::WHITE)).min_size(egui::vec2(0.0, 32.0));
    if theme::hotel() {
        button.fill(Fixed::go()).stroke(egui::Stroke::new(2.0_f32, Fixed::go_edge())).corner_radius(6).min_size(egui::vec2(0.0, 34.0))
    } else {
        button.fill(Fixed::brand()).corner_radius(8).min_size(egui::vec2(0.0, 34.0))
    }
}

/// The look of a [`button`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// [`primary_button`]: the main action.
    Primary,
    /// [`secondary_button`].
    Secondary,
    /// A small button of a toolbar (12.5 points, 28 high).
    Small,
    /// [`primary_button`] 28 high, for a toolbar.
    SmallPrimary,
}

/// A button that can be off. egui draws a widget that is off faded halfway to the background, which left a green
/// Publish white on pale green and the small ones grey on grey; off, this one keeps the theme's button face with its
/// text dimmed, so it still reads, and does nothing when clicked. Its hover text shows either way.
pub fn button(ui: &mut egui::Ui, enabled: bool, look: Look, text: &str) -> egui::Response {
    if enabled {
        return ui.add(match look {
            Look::Primary => primary_button(text),
            Look::Secondary => secondary_button(text),
            Look::Small => small_button(text),
            Look::SmallPrimary => primary_button(text).min_size(egui::vec2(0.0, 28.0)),
        });
    }
    let visuals = ui.visuals();
    let face = visuals.widgets.inactive.weak_bg_fill;
    let ink = visuals.text_color().lerp_to_gamma(face, 0.45);
    let edge = visuals.widgets.inactive.bg_stroke;
    let edge = egui::Stroke::new(edge.width, edge.color.lerp_to_gamma(face, 0.5));
    let radius = if theme::hotel() { 6 } else { 8 };
    let (label, height) = match look {
        Look::Primary | Look::Secondary => (RichText::new(text.to_string()).strong().color(ink), 34.0),
        Look::SmallPrimary => (RichText::new(text.to_string()).strong().color(ink), 28.0),
        Look::Small => (RichText::new(text.to_string()).size(12.5).color(ink), 28.0),
    };
    let radius = if look == Look::Small { 8 } else { radius };
    let mut response = ui.add(egui::Button::new(label).fill(face).stroke(edge).corner_radius(radius).min_size(egui::vec2(0.0, height)).sense(egui::Sense::hover()));
    switched_off(&mut response);
    response
}

/// Any widget that can be off ([`button`] for the usual buttons): off, it is drawn with the theme's colours and its
/// text dimmed instead of egui's fade halfway to the background, and does nothing. For a widget that changes a
/// value, use [`enabled_with`].
pub fn enabled(ui: &mut egui::Ui, enabled: bool, widget: impl egui::Widget) -> egui::Response {
    if enabled {
        return ui.add(widget);
    }
    ui.scope(|ui| {
        dim(ui);
        let mut response = ui.add(widget);
        switched_off(&mut response);
        response
    })
    .inner
}

/// [`enabled`] for a widget that changes a value (a checkbox, a number): off, it is shown with a copy, so nothing
/// it does reaches the value.
pub fn enabled_with<T: Copy>(ui: &mut egui::Ui, on: bool, value: &mut T, add: impl FnOnce(&mut egui::Ui, &mut T) -> egui::Response) -> egui::Response {
    if on {
        return add(ui, value);
    }
    let mut copy = *value;
    ui.scope(|ui| {
        dim(ui);
        let mut response = add(ui, &mut copy);
        switched_off(&mut response);
        response
    })
    .inner
}

/// The look of a widget that is off: the theme's faces without hover or press, the text and marks dimmed.
fn dim(ui: &mut egui::Ui) {
    let visuals = ui.visuals_mut();
    let face = visuals.widgets.inactive.weak_bg_fill;
    let ink = visuals.text_color().lerp_to_gamma(face, 0.45);
    let mut look = visuals.widgets.inactive;
    look.fg_stroke.color = ink;
    look.bg_stroke.color = look.bg_stroke.color.lerp_to_gamma(face, 0.5);
    visuals.widgets.inactive = look;
    visuals.widgets.hovered = look;
    visuals.widgets.active = look;
    visuals.override_text_color = Some(ink);
}

/// A widget that is off answers as egui's own do: not enabled (so `on_disabled_hover_text` shows), never clicked,
/// dragged or changed, and without the keyboard.
fn switched_off(response: &mut egui::Response) {
    use egui::response::Flags;
    response.flags.remove(
        Flags::ENABLED
            | Flags::CLICKED
            | Flags::FAKE_PRIMARY_CLICKED
            | Flags::LONG_TOUCHED
            | Flags::DRAG_STARTED
            | Flags::DRAGGED
            | Flags::DRAG_STOPPED
            | Flags::IS_POINTER_BUTTON_DOWN_ON
            | Flags::CHANGED,
    );
    if response.has_focus() {
        response.surrender_focus();
    }
}

/// The small button of a toolbar, on.
pub fn small_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(12.5)).corner_radius(8).min_size(egui::vec2(0.0, 28.0))
}

/// Any other action: the tinted button face of the theme, with bold text.
pub fn secondary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong()).corner_radius(if theme::hotel() { 6 } else { 8 }).min_size(egui::vec2(0.0, 34.0))
}

/// A wide button with a bold title and a description under it (the answers of a question).
pub fn described_button(ui: &mut egui::Ui, palette: &Palette, title: &str, description: &str, primary: bool) -> egui::Response {
    let width = ui.available_width();
    let (fill, text, stroke) = if primary {
        if theme::hotel() {
            (Fixed::go(), Color32::WHITE, egui::Stroke::new(2.0_f32, Fixed::go_edge()))
        } else {
            (Fixed::brand(), Color32::WHITE, egui::Stroke::NONE)
        }
    } else {
        (palette.card, palette.text, egui::Stroke::new(if theme::hotel() { 2.0_f32 } else { 1.0 }, palette.card_border_strong))
    };
    let response = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(width - 32.0);
            ui.label(RichText::new(title).size(13.5).strong().color(text));
            if !description.is_empty() {
                ui.label(RichText::new(description).size(12.0).color(theme::with_alpha(text, 220)));
            }
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter().rect_stroke(response.rect, 8.0, egui::Stroke::new(2.0_f32, if theme::hotel() { Fixed::hotel_yellow() } else { Fixed::brand() }), egui::StrokeKind::Inside);
    }
    ui.add_space(2.0);
    response
}

/// The coloured square with an icon at the left of a step's intro.
pub fn icon_badge(ui: &mut egui::Ui, icon: super::icons::Icon, size: f32) {
    egui::Frame::new().fill(theme::with_alpha(Fixed::brand(), 0x26)).corner_radius(12).inner_margin((size - 22.0) / 2.0).show(ui, |ui| {
        super::icons::show(ui, icon, 22.0, Fixed::brand());
    });
}

/// How a result box is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultKind {
    Success,
    Info,
    Warning,
    Error,
}

/// The coloured outcome box (ResultBanner).
pub fn result_banner(ui: &mut egui::Ui, palette: &Palette, kind: ResultKind, heading: &str, message: &str) {
    use super::icons::Icon;
    let (icon, fore, back) = match kind {
        ResultKind::Success => (Icon::Shield, palette.success_text, palette.success_back),
        ResultKind::Info => (Icon::Info, palette.info_text, palette.info_back),
        ResultKind::Warning => (Icon::Alert, palette.warning_text, palette.warning_back),
        ResultKind::Error => (Icon::Alert, palette.error_text, palette.error_back),
    };
    egui::Frame::new().fill(back).corner_radius(10).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            super::icons::show(ui, icon, 20.0, fore);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(heading).size(14.0).strong().color(fore));
                if !message.is_empty() {
                    ui.add(egui::Label::new(RichText::new(message).size(12.5)).wrap());
                }
            });
        });
    });
}

/// A list of steps ticked off as they finish (CheckList): before `running` done, `running` busy or failed.
pub fn check_list(ui: &mut egui::Ui, palette: &Palette, labels: &[String], details: &[String], running: usize, failed: bool) {
    use super::icons::Icon;
    for (i, label) in labels.iter().enumerate() {
        let done = i < running;
        let current = i == running;
        let (icon, color) = if done {
            (Icon::Check, palette.success_text)
        } else if current && failed {
            (Icon::Close, palette.error_text)
        } else if current {
            (Icon::ChevronRight, palette.accent_text)
        } else {
            (Icon::ChevronRight, palette.subtle)
        };
        ui.horizontal(|ui| {
            super::icons::show(ui, icon, 16.0, color);
            ui.add_space(4.0);
            let mut text = RichText::new(label).size(13.5).color(if done || current { palette.text } else { palette.muted });
            if current && !failed {
                text = text.strong();
            }
            ui.label(text);
            if done {
                if let Some(detail) = details.get(i).filter(|d| !d.is_empty()) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(detail).size(12.5).color(palette.muted));
                    });
                }
            }
        });
    }
}

/// Muted text that wraps.
pub fn muted(ui: &mut egui::Ui, palette: &Palette, text: &str, size: f32) {
    ui.add(egui::Label::new(RichText::new(text).size(size).color(palette.muted)).wrap());
}

/// Text that wraps.
pub fn text(ui: &mut egui::Ui, text: &str, size: f32) {
    ui.add(egui::Label::new(RichText::new(text).size(size)).wrap());
}

/// A text with a Copy button next to it (installation keys, passwords to paste elsewhere).
pub fn copy_field(ui: &mut egui::Ui, palette: &Palette, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).strong());
        egui::Frame::new().fill(palette.hover).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.label(RichText::new(value).monospace());
        });
        if ui.add(secondary_button(crate::i18n::t("Copy"))).clicked() {
            ui.ctx().copy_text(value.to_string());
        }
    });
}

/// An indeterminate progress bar: a lozenge that sweeps back and forth over a track.
///
/// egui's own `ProgressBar::new(0.0).animate(true)` draws its animation as a small arc at the
/// *right edge of the filled part*. With progress 0.0 that edge sits at the far left, and the arc's
/// radius comes from the bar's corner radius, so on a thin bar it is a dot that looks static: a long
/// step (git pull, build.sh) appears frozen. This draws the movement itself instead.
pub fn indeterminate_bar(ui: &mut egui::Ui, height: f32, fill: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    // Keep the frames coming while the step runs; without this egui only repaints on input.
    ui.ctx().request_repaint();

    let radius = height / 2.0;
    let painter = ui.painter();
    painter.rect_filled(rect, radius, ui.visuals().extreme_bg_color);

    // One sweep right and back every PERIOD seconds, slowing down at both ends.
    const PERIOD: f64 = 2.4;
    let phase = ui.input(|i| i.time).rem_euclid(PERIOD) / PERIOD;
    let eased = (0.5 - 0.5 * (phase * std::f64::consts::TAU).cos()) as f32;

    let lozenge = (rect.width() * 0.3).clamp(24.0_f32.min(rect.width()), rect.width());
    let left = rect.left() + (rect.width() - lozenge) * eased;
    painter.rect_filled(egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(lozenge, height)), radius, fill);

    response
}
