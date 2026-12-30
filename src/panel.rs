use anyhow::{Context, Result};
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use crate::{
    Indicator,
    config::{Appearance, Theme},
};

pub const WIDTH: u32 = 304;
pub const HEIGHT: u32 = 84;

pub struct Panel {
    fonts: FontSystem,
    glyphs: SwashCache,
    theme: Theme,
    family: Option<String>,
}

impl Panel {
    pub fn new(appearance: Appearance) -> Self {
        let fonts = FontSystem::new();
        let family = appearance.font.as_ref().and_then(|name| {
            fonts
                .db()
                .faces()
                .flat_map(|face| &face.families)
                .find(|(family, _)| family.eq_ignore_ascii_case(name))
                .map(|(family, _)| family.clone())
        });
        Self {
            fonts,
            glyphs: SwashCache::new(),
            theme: appearance.theme,
            family,
        }
    }

    pub fn draw(
        &mut self,
        width: u32,
        height: u32,
        scale: u32,
        indicator: Indicator,
    ) -> Result<Pixmap> {
        let mut canvas =
            Pixmap::new(width * scale, height * scale).context("allocate Volt panel")?;
        let factor = scale as f32;
        let width = width as f32;
        let height = height as f32;
        let (label, status, level, active) = description(indicator);
        let colors = &self.theme.colors;
        let muted = colors.muted_text.0;
        let status_color = if active { colors.text.0 } else { muted };
        let accent = if active { colors.accent.0 } else { muted };
        let track_color = colors.track.0;
        let radius = self.theme.panel.corner_radius;
        let transform = Transform::from_scale(factor, factor);

        rounded(
            &mut canvas,
            [0.0, 0.0, width, height],
            radius,
            colors.border.0,
            transform,
        );
        rounded(
            &mut canvas,
            [1.0, 1.0, width - 2.0, height - 2.0],
            (radius - 1.0).max(0.0),
            colors.card.0,
            transform,
        );
        self.text(&mut canvas, label, [20.0, 15.0], 15.0, factor, muted);
        self.text(
            &mut canvas,
            &status,
            [20.0, 37.0],
            22.0,
            factor,
            status_color,
        );

        if let Some(level) = level {
            let track = (width - 135.0).max(12.0);
            rounded(
                &mut canvas,
                [114.0, 47.0, track, 8.0],
                4.0,
                track_color,
                transform,
            );
            if level > 0 {
                rounded(
                    &mut canvas,
                    [114.0, 47.0, track * f32::from(level) / 100.0, 8.0],
                    4.0,
                    accent,
                    transform,
                );
            }
        } else {
            rounded(
                &mut canvas,
                [width - 42.0, 41.0, 20.0, 12.0],
                6.0,
                accent,
                transform,
            );
        }
        Ok(canvas)
    }

    fn text(
        &mut self,
        canvas: &mut Pixmap,
        value: &str,
        position: [f32; 2],
        size: f32,
        scale: f32,
        color: [u8; 4],
    ) {
        let mut buffer = Buffer::new(
            &mut self.fonts,
            Metrics::new(size * scale, (size + 3.0) * scale),
        );
        buffer.set_text(
            &mut self.fonts,
            value,
            &Attrs::new()
                .family(
                    self.family
                        .as_deref()
                        .map_or(Family::SansSerif, Family::Name),
                )
                .weight(Weight::SEMIBOLD),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut self.fonts, false);
        let width = canvas.width() as i32;
        let height = canvas.height() as i32;
        let start_x = (position[0] * scale) as i32;
        let start_y = (position[1] * scale) as i32;
        let pixels = canvas.data_mut();
        buffer.draw(
            &mut self.fonts,
            &mut self.glyphs,
            Color::rgba(color[0], color[1], color[2], color[3]),
            |x, y, _, _, ink| {
                let x = start_x + x;
                let y = start_y + y;
                if (0..width).contains(&x) && (0..height).contains(&y) {
                    // Text is drawn inside the opaque panel.
                    let offset = ((y * width + x) * 4) as usize;
                    let alpha = u16::from(ink.a());
                    for (channel, source) in
                        pixels[offset..offset + 3]
                            .iter_mut()
                            .zip([ink.r(), ink.g(), ink.b()])
                    {
                        *channel = ((u16::from(source) * alpha
                            + u16::from(*channel) * (255 - alpha))
                            / 255) as u8;
                    }
                }
            },
        );
    }
}

fn description(indicator: Indicator) -> (&'static str, String, Option<u8>, bool) {
    let level = |label, value| (label, format!("{value}%"), Some(value), true);
    let toggle = |label, on| (label, if on { "On" } else { "Off" }.into(), None, on);
    match indicator {
        Indicator::Volume(value) => level("Volume", value),
        Indicator::Muted => ("Volume", "Muted".into(), None, false),
        Indicator::Microphone(on) => (
            "Microphone",
            if on { "On" } else { "Muted" }.into(),
            None,
            on,
        ),
        Indicator::Brightness(value) => level("Brightness", value),
        Indicator::KeyboardBrightness(value) => level("Keyboard backlight", value),
        Indicator::CapsLock(on) => toggle("Caps Lock", on),
        Indicator::NumLock(on) => toggle("Num Lock", on),
        Indicator::ScrollLock(on) => toggle("Scroll Lock", on),
    }
}

fn rounded(canvas: &mut Pixmap, area: [f32; 4], radius: f32, color: [u8; 4], transform: Transform) {
    let [x, y, width, height] = area;
    let right = x + width;
    let bottom = y + height;
    let r = radius.min(width / 2.0).min(height / 2.0);
    let mut path = PathBuilder::new();
    path.move_to(x + r, y);
    path.line_to(right - r, y);
    path.quad_to(right, y, right, y + r);
    path.line_to(right, bottom - r);
    path.quad_to(right, bottom, right - r, bottom);
    path.line_to(x + r, bottom);
    path.quad_to(x, bottom, x, bottom - r);
    path.line_to(x, y + r);
    path.quad_to(x, y, x + r, y);
    path.close();
    if let Some(path) = path.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        canvas.fill_path(&path, &paint, FillRule::Winding, transform, None);
    }
}
