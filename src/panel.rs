use gtk::{gdk, pango, prelude::*};

use crate::{
    Indicator,
    config::{Appearance, Color},
};

pub const WIDTH: i32 = 304;
const HEIGHT: i32 = 84;
const COMPACT_HEIGHT: i32 = 54;

pub fn height(indicator: Indicator) -> i32 {
    match Content::from(indicator) {
        Content::Level { label: Some(_), .. } => HEIGHT,
        _ => COMPACT_HEIGHT,
    }
}

pub fn install_style(display: &gdk::Display, appearance: &Appearance) {
    let provider = gtk::CssProvider::new();
    let mut css = String::from(
        r"
        window.waynotice-osd { background: transparent; }
        .waynotice-osd .waynotice-card {
            background-color: @theme_bg_color;
            border: 1px solid alpha(@theme_fg_color, 0.25);
            border-radius: 4px;
        }
        .waynotice-osd .waynotice-caption { font-size: 0.85em; }
        .waynotice-osd .waynotice-status { font-size: 1.15em; font-weight: 600; }
        .waynotice-osd .waynotice-muted { opacity: 0.78; }
        .waynotice-osd progressbar > trough,
        .waynotice-osd progressbar > trough > progress {
            min-height: 4px;
        }
        ",
    );

    if let Some(theme) = &appearance.theme {
        let colors = theme.colors;
        let hex = |color: Color| {
            let [red, green, blue, _] = color.0;
            format!("#{red:02X}{green:02X}{blue:02X}")
        };
        css.push_str(&format!(
            r"
            .waynotice-osd .waynotice-card {{
                background-color: {};
                border-color: {};
                border-radius: {}px;
                color: {};
            }}
            .waynotice-osd .waynotice-muted {{ color: {}; opacity: 1; }}
            .waynotice-osd .waynotice-active-icon {{ color: {}; }}
            .waynotice-osd progressbar > trough {{
                background-color: {};
                background-image: none;
            }}
            .waynotice-osd progressbar > trough > progress {{
                background-color: {};
                background-image: none;
            }}
            ",
            hex(colors.card),
            hex(colors.border),
            theme.panel.corner_radius,
            hex(colors.text),
            hex(colors.muted_text),
            hex(colors.accent),
            hex(colors.track),
            hex(colors.accent),
        ));
    }
    provider.load_from_data(&css);
    gtk::style_context_add_provider_for_display(
        display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

pub fn build(indicator: Indicator, font: Option<&str>) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("waynotice-card");
    card.set_size_request(WIDTH, height(indicator));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 5);
    content.set_valign(gtk::Align::Center);
    content.set_vexpand(true);
    content.set_margin_start(19);
    content.set_margin_end(19);
    card.append(&content);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.set_valign(gtk::Align::Center);
    match Content::from(indicator) {
        Content::Level { label, level } => {
            if let Some(label) = label {
                let caption = label_widget(label, "waynotice-caption", font);
                caption.add_css_class("waynotice-muted");
                caption.set_halign(gtk::Align::Start);
                content.append(&caption);
            }
            let value = label_widget(&format!("{level}%"), "waynotice-status", font);
            value.set_xalign(0.0);
            value.set_size_request(if label.is_some() { 84 } else { 60 }, -1);
            row.append(&value);
            let progress = gtk::ProgressBar::new();
            progress.set_fraction(f64::from(level) / 100.0);
            progress.set_hexpand(true);
            progress.set_valign(gtk::Align::Center);
            row.append(&progress);
        }
        Content::Status { text, icon, active } => {
            row.set_halign(gtk::Align::Center);
            let icon = match icon {
                StatusIcon::Keyboard => keyboard_icon().upcast::<gtk::Widget>(),
                StatusIcon::Symbolic(name) => {
                    let image = gtk::Image::from_icon_name(name);
                    image.set_pixel_size(24);
                    image.upcast()
                }
            };
            let status = label_widget(text, "waynotice-status", font);
            if active {
                icon.add_css_class("waynotice-active-icon");
            } else {
                icon.add_css_class("waynotice-muted");
                status.add_css_class("waynotice-muted");
            }
            row.append(&icon);
            row.append(&status);
        }
    }
    content.append(&row);
    card
}

fn keyboard_icon() -> gtk::DrawingArea {
    let icon = gtk::DrawingArea::builder()
        .content_width(24)
        .content_height(24)
        .valign(gtk::Align::Center)
        .build();
    icon.set_draw_func(|widget, cr, _, _| {
        let color = widget.style_context().color();
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.rectangle(2.0, 5.0, 20.0, 14.0);
        cr.set_line_width(2.0);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        let _ = cr.stroke();
        for y in [8.0, 11.0] {
            for x in [5.0, 9.0, 13.0, 17.0] {
                cr.rectangle(x, y, 2.0, 2.0);
            }
        }
        cr.rectangle(7.0, 14.0, 10.0, 2.0);
        let _ = cr.fill();
    });
    icon
}

fn label_widget(text: &str, style: &str, font: Option<&str>) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(style);
    if let Some(font) = font {
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrString::new_family(font));
        label.set_attributes(Some(&attrs));
    }
    label
}

enum Content {
    Level {
        label: Option<&'static str>,
        level: u8,
    },
    Status {
        text: &'static str,
        icon: StatusIcon,
        active: bool,
    },
}

enum StatusIcon {
    Keyboard,
    Symbolic(&'static str),
}

impl From<Indicator> for Content {
    fn from(indicator: Indicator) -> Self {
        let level = |label, value| Self::Level {
            label,
            level: value,
        };
        let status = |text, name, active| Self::Status {
            text,
            icon: StatusIcon::Symbolic(name),
            active,
        };
        let keyboard = |on, enabled, disabled| Self::Status {
            text: if on { enabled } else { disabled },
            icon: StatusIcon::Keyboard,
            active: on,
        };

        match indicator {
            Indicator::Volume(value) => level(None, value),
            Indicator::Brightness(value) => level(Some("Brightness"), value),
            Indicator::KeyboardBrightness(value) => level(Some("Keyboard backlight"), value),
            Indicator::Muted => status("Volume Muted", "audio-volume-muted-symbolic", false),
            Indicator::Microphone(true) => {
                status("Microphone On", "audio-input-microphone-symbolic", true)
            }
            Indicator::Microphone(false) => status(
                "Microphone Muted",
                "microphone-sensitivity-muted-symbolic",
                false,
            ),
            Indicator::CapsLock(on) => keyboard(on, "Caps Lock On", "Caps Lock Off"),
            Indicator::NumLock(on) => keyboard(on, "Num Lock On", "Num Lock Off"),
            Indicator::ScrollLock(on) => keyboard(on, "Scroll Lock On", "Scroll Lock Off"),
        }
    }
}
