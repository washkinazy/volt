use std::{collections::HashMap, rc::Rc};

use gtk::{
    gdk,
    gdk_pixbuf::{Colorspace, InterpType, Pixbuf},
    gio, glib, pango,
    prelude::*,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use super::{
    bus,
    model::{Entry, Image},
};

const PANEL_WIDTH: i32 = 340;
const CARD_HEIGHT: i32 = 180;
const HISTORY_HEIGHT: i32 = 480;
const ICON_SIZE: i32 = 40;
const EDGE_MARGIN: i32 = 8;
const PADDING: i32 = 12;
const SPACING: i32 = 8;

pub(super) enum Event {
    Invoke { id: u32, action: String },
    Dismiss(u32),
    OpenHistoryEntry(u32),
    ClearHistory,
    SetDnd(bool),
    CloseHistory,
}

type EventHandler = Rc<dyn Fn(Event)>;

pub(super) struct Ui {
    on_event: EventHandler,
    popup: Option<gtk::Window>,
    history: Option<History>,
}

impl Ui {
    pub(super) fn new(on_event: impl Fn(Event) + 'static) -> Self {
        Self {
            on_event: Rc::new(on_event),
            popup: None,
            history: None,
        }
    }

    pub(super) fn show_popups<'a>(
        &mut self,
        entries: impl IntoIterator<Item = &'a Entry>,
        overflow: usize,
    ) {
        let mut entries = entries.into_iter().peekable();
        if entries.peek().is_none() {
            if let Some(window) = self.popup.take() {
                window.destroy();
            }
            return;
        }

        let stack = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        for entry in entries {
            stack.append(&popup_card(entry, &self.on_event));
        }
        if overflow > 0 {
            let more = gtk::Label::new(Some(&format!("+{overflow} more")));
            more.add_css_class("dim-label");
            stack.append(&more);
        }

        let visible = !self.history_visible();
        let window = self.popup.get_or_insert_with(|| {
            layer_window(
                "waynotice-notifications",
                "Notifications",
                KeyboardMode::None,
            )
        });
        window.set_child(Some(&stack));
        window.set_visible(visible);
    }

    pub(super) fn show_history<'a>(
        &mut self,
        entries: impl IntoIterator<Item = &'a Entry>,
        dnd: bool,
        can_open: impl Fn(&Entry) -> bool,
    ) {
        let history = self
            .history
            .get_or_insert_with(|| History::new(&self.on_event, dnd));
        history.update(entries, dnd, can_open, &self.on_event);
        if let Some(popup) = &self.popup {
            popup.set_visible(false);
        }
        if !history.window.is_visible() {
            history.window.present();
        }
    }

    pub(super) fn hide_history(&mut self) {
        self.history.take();
    }

    pub(super) fn history_visible(&self) -> bool {
        self.history.is_some()
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.history.take();
        if let Some(window) = self.popup.take() {
            window.destroy();
        }
    }
}

struct History {
    window: gtk::Window,
    catchers: Vec<gtk::Window>,
    monitor_watch: Option<(gio::ListModel, glib::SignalHandlerId)>,
    list: gtk::Box,
    clear: gtk::Button,
    switch: gtk::Switch,
    switch_handler: glib::SignalHandlerId,
    groups: HashMap<String, gtk::Expander>,
}

impl History {
    fn new(on_event: &EventHandler, dnd: bool) -> Self {
        let (catchers, monitor_watch) = gdk::Display::default().map_or_else(
            || (Vec::new(), None),
            |display| {
                let monitors = display.monitors();
                let catchers = history_catchers(&monitors, on_event);
                let on_event = on_event.clone();
                // Reopening history rebuilds the catcher stack for the new outputs.
                let handler = monitors.connect_items_changed(move |_, _, _, _| {
                    on_event(Event::CloseHistory);
                });
                (catchers, Some((monitors, handler)))
            },
        );
        let window = layer_window(
            "waynotice-history",
            "Notification history",
            KeyboardMode::OnDemand,
        );
        window.set_respect_close(true);
        window.connect_close_request({
            let on_event = on_event.clone();
            move |_| {
                on_event(Event::CloseHistory);
                glib::Propagation::Stop
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed({
            let on_event = on_event.clone();
            move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    on_event(Event::CloseHistory);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);

        let content = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        set_margins(&content, PADDING);

        let dnd_label = text_label("Do not disturb", 1);
        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.update_property(&[gtk::accessible::Property::Label("Do not disturb")]);
        switch.set_active(dnd);
        let switch_handler = switch.connect_active_notify({
            let on_event = on_event.clone();
            move |switch| on_event(Event::SetDnd(switch.is_active()))
        });
        let dnd_row = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
        dnd_row.append(&dnd_label);
        dnd_row.append(&switch);
        content.append(&dnd_row);

        let list = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        let scroll = bounded_scroll(HISTORY_HEIGHT);
        scroll.set_child(Some(&list));
        content.append(&scroll);

        let clear = gtk::Button::with_label("Clear");
        clear.set_halign(gtk::Align::End);
        clear.set_tooltip_text(Some("Clear notification history"));
        clear.set_sensitive(false);
        clear.connect_clicked({
            let on_event = on_event.clone();
            move |_| on_event(Event::ClearHistory)
        });
        content.append(&clear);

        window.set_child(Some(&content));
        Self {
            window,
            catchers,
            monitor_watch,
            list,
            clear,
            switch,
            switch_handler,
            groups: HashMap::new(),
        }
    }

    fn update<'a>(
        &mut self,
        entries: impl IntoIterator<Item = &'a Entry>,
        dnd: bool,
        can_open: impl Fn(&Entry) -> bool,
        on_event: &EventHandler,
    ) {
        self.switch.block_signal(&self.switch_handler);
        self.switch.set_active(dnd);
        self.switch.unblock_signal(&self.switch_handler);

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let mut old_groups = std::mem::take(&mut self.groups);
        let mut grouped_rows = HashMap::new();
        for entry in entries {
            let card = history_card(entry, can_open(entry), on_event);
            let Some(key) = entry.group.as_deref() else {
                self.list.append(&card);
                continue;
            };
            let rows = grouped_rows.entry(key).or_insert_with(|| {
                let group = gtk::Expander::new(None);
                let label = text_label(app_name(entry), 1);
                label.add_css_class("heading");
                group.set_label_widget(Some(&label));
                group.set_expanded(old_groups.remove(key).is_none_or(|old| old.is_expanded()));
                let rows = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
                rows.set_margin_top(SPACING);
                group.set_child(Some(&rows));
                self.list.append(&group);
                self.groups.insert(key.to_owned(), group);
                rows
            });
            rows.append(&card);
        }
        let is_empty = self.list.first_child().is_none();
        self.clear.set_sensitive(!is_empty);
        if is_empty {
            let empty = text_label("No notifications", 1);
            empty.add_css_class("dim-label");
            self.list.append(&empty);
        }
    }
}

impl Drop for History {
    fn drop(&mut self) {
        if let Some((monitors, handler)) = self.monitor_watch.take() {
            monitors.disconnect(handler);
        }
        self.window.destroy();
        for catcher in &self.catchers {
            catcher.destroy();
        }
    }
}

fn history_catchers(monitors: &gio::ListModel, on_event: &EventHandler) -> Vec<gtk::Window> {
    let transparent = gtk::CssProvider::new();
    transparent.load_from_data(
        ".waynotice-outside { background: transparent; box-shadow: none; border: none; }",
    );

    // A transparent texture supplies a buffer even when CSS draws no background.
    let pixel = glib::Bytes::from_static(&[0, 0, 0, 0]);
    let texture = gdk::MemoryTexture::new(1, 1, gdk::MemoryFormat::R8g8b8a8, &pixel, 4);

    // Map these first so the history window appears above them on the same layer.
    (0..monitors.n_items())
        .filter_map(|index| monitors.item(index).and_downcast::<gdk::Monitor>())
        .map(|monitor| {
            let catcher = gtk::Window::builder()
                .decorated(false)
                .focusable(false)
                .build();
            catcher.add_css_class("waynotice-outside");
            catcher.set_child(Some(&gtk::Picture::for_paintable(&texture)));
            catcher
                .style_context()
                .add_provider(&transparent, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

            catcher.init_layer_shell();
            catcher.set_namespace(Some("waynotice-history-outside"));
            catcher.set_layer(Layer::Top);
            catcher.set_monitor(Some(&monitor));
            catcher.set_exclusive_zone(0);
            catcher.set_keyboard_mode(KeyboardMode::None);
            catcher.set_respect_close(true);
            for edge in [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left] {
                catcher.set_anchor(edge, true);
            }

            // Closing on release consumes the whole outside click on this surface.
            let click = gtk::GestureClick::builder().button(0).build();
            let on_event = on_event.clone();
            click.connect_released(move |_, _, _, _| on_event(Event::CloseHistory));
            catcher.add_controller(click);
            catcher.set_visible(true);
            catcher
        })
        .collect()
}

fn layer_window(namespace: &str, title: &str, mode: KeyboardMode) -> gtk::Window {
    let window = gtk::Window::builder()
        .title(title)
        .default_width(PANEL_WIDTH)
        .decorated(false)
        .resizable(false)
        .focusable(mode != KeyboardMode::None)
        .build();
    window.init_layer_shell();
    window.set_namespace(Some(namespace));
    window.set_layer(Layer::Top);
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Right, true);
    window.set_margin(Edge::Top, EDGE_MARGIN);
    window.set_margin(Edge::Right, EDGE_MARGIN);
    window.set_keyboard_mode(mode);
    window
}

fn popup_card(entry: &Entry, on_event: &EventHandler) -> gtk::Frame {
    let id = entry.id;
    let content = card_content(entry, true);

    if entry.can_invoke_actions() {
        if let Some(default) = entry
            .notification
            .actions
            .iter()
            .find(|action| action.key == "default")
        {
            let primary = gtk::GestureClick::builder()
                .button(gdk::BUTTON_PRIMARY)
                .build();
            let action = default.key.clone();
            let on_event = on_event.clone();
            primary.connect_released(move |gesture, _, x, y| {
                let on_button = gesture
                    .widget()
                    .and_then(|card| card.pick(x, y, gtk::PickFlags::DEFAULT))
                    .is_some_and(|target| {
                        target.is::<gtk::Button>()
                            || target.ancestor(gtk::Button::static_type()).is_some()
                    });
                if !on_button {
                    on_event(Event::Invoke {
                        id,
                        action: action.clone(),
                    });
                }
            });
            content.add_controller(primary);
        }
        let actions = entry
            .notification
            .actions
            .iter()
            .filter(|action| action.key != "default");
        let mut actions = actions.peekable();
        while actions.peek().is_some() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
            row.set_homogeneous(true);
            for action in actions.by_ref().take(2) {
                let label = text_label(&action.label, 1);
                let button = gtk::Button::builder().child(&label).build();
                button.set_tooltip_text(Some(&action.label));
                let key = action.key.clone();
                let on_event = on_event.clone();
                button.connect_clicked(move |_| {
                    on_event(Event::Invoke {
                        id,
                        action: key.clone(),
                    })
                });
                row.append(&button);
            }
            content.append(&row);
        }
    }

    let card = bounded_card(&content);
    let secondary = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    let on_event = on_event.clone();
    secondary.connect_released(move |_, _, _, _| on_event(Event::Dismiss(id)));
    card.add_controller(secondary);
    card
}

fn history_card(entry: &Entry, can_open: bool, on_event: &EventHandler) -> gtk::Widget {
    let content = card_content(entry, entry.group.is_none());
    if !can_open {
        return gtk::Frame::builder().child(&content).build().upcast();
    }

    let accessible_name = if entry.notification.summary.trim().is_empty() {
        app_name(entry)
    } else {
        &entry.notification.summary
    };
    let button = gtk::Button::builder().child(&content).build();
    button.update_property(&[gtk::accessible::Property::Label(accessible_name)]);
    button.set_tooltip_text(Some("Open notification"));
    let id = entry.id;
    let on_event = on_event.clone();
    button.connect_clicked(move |_| on_event(Event::OpenHistoryEntry(id)));
    button.upcast()
}

fn card_content(entry: &Entry, show_application: bool) -> gtk::Box {
    let request = &entry.notification;
    let content = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
    set_margins(&content, PADDING);

    let heading = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
    heading.append(&notification_icon(
        request.image.as_ref(),
        request.app_icon.as_deref(),
    ));
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    if show_application {
        let name = text_label(app_name(entry), 1);
        name.add_css_class("dim-label");
        text.append(&name);
    }
    if !request.summary.is_empty() {
        let summary = text_label(&request.summary, 2);
        summary.add_css_class("heading");
        text.append(&summary);
    }
    if !request.body.is_empty() {
        let body = text_label(&request.body, 3);
        if let Some(markup) = bus::body_markup(&request.body) {
            body.set_markup(&markup);
        }
        text.append(&body);
    }
    heading.append(&text);
    content.append(&heading);

    if let Some(progress) = request.progress {
        let bar = gtk::ProgressBar::new();
        bar.set_fraction(f64::from(progress.min(100)) / 100.0);
        content.append(&bar);
    }
    content
}

fn notification_icon(image: Option<&Image>, theme_name: Option<&str>) -> gtk::Image {
    let icon = if let Some(texture) = image.and_then(image_texture) {
        gtk::Image::from_paintable(Some(&texture))
    } else {
        let name = theme_name.filter(|name| {
            !name.is_empty()
                && !name.contains('/')
                && gdk::Display::default()
                    .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(name))
        });
        gtk::Image::from_icon_name(name.unwrap_or("dialog-information-symbolic"))
    };
    icon.set_pixel_size(ICON_SIZE);
    icon.set_size_request(ICON_SIZE, ICON_SIZE);
    icon.set_valign(gtk::Align::Start);
    icon
}

fn image_texture(image: &Image) -> Option<gdk::Texture> {
    let width = usize::try_from(image.width).ok()?;
    let height = usize::try_from(image.height).ok()?;
    let channels = if image.has_alpha { 4 } else { 3 };
    if width == 0 || width.checked_mul(channels)? > image.stride {
        return None;
    }
    let required = height
        .checked_sub(1)?
        .checked_mul(image.stride)?
        .checked_add(width * channels)?;
    if image.bytes.len() < required {
        return None;
    }

    let pixels = Pixbuf::from_bytes(
        &glib::Bytes::from(&image.bytes),
        Colorspace::Rgb,
        image.has_alpha,
        8,
        image.width,
        image.height,
        i32::try_from(image.stride).ok()?,
    );
    let longest = image.width.max(image.height);
    let scale =
        |size| ((i64::from(size) * i64::from(ICON_SIZE)) / i64::from(longest)).max(1) as i32;
    let scaled = pixels.scale_simple(
        scale(image.width),
        scale(image.height),
        InterpType::Bilinear,
    )?;
    Some(gdk::Texture::for_pixbuf(&scaled))
}

fn app_name(entry: &Entry) -> &str {
    let name = entry.notification.app_name.as_str();
    if name.trim().is_empty() {
        "Unknown application"
    } else {
        name
    }
}

fn text_label(text: &str, lines: i32) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_width_chars(1);
    label.set_max_width_chars(28);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_lines(lines);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label
}

fn bounded_card(content: &gtk::Box) -> gtk::Frame {
    let scroll = bounded_scroll(CARD_HEIGHT);
    scroll.set_child(Some(content));
    gtk::Frame::builder().child(&scroll).build()
}

fn bounded_scroll(height: i32) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .max_content_height(height)
        .propagate_natural_height(true)
        .build()
}

fn set_margins(widget: &impl IsA<gtk::Widget>, size: i32) {
    widget.set_margin_top(size);
    widget.set_margin_bottom(size);
    widget.set_margin_start(size);
    widget.set_margin_end(size);
}
