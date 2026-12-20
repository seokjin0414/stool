//! Menu bar text: a small label over a value per column, then download over upload.

use std::{cell::RefCell, ptr};

use objc2::{AnyThread, MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSAttributedStringNSExtendedStringDrawing, NSAttributedStringNSStringDrawing, NSBitmapImageRep,
    NSColor, NSDeviceRGBColorSpace, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
    NSGraphicsContext, NSImage, NSStatusBar, NSStatusBarButton, NSStatusItem,
    NSStringDrawingOptions,
};
use objc2_foundation::{NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString};

use crate::reading::{Reading, Texts};

pub const FONT_WEIGHT_REGULAR: f64 = 0.0;
const LABEL_FONT_SIZE: f64 = 8.0;
const VALUE_FONT_SIZE: f64 = 10.0;
const ROW_SPACING: f64 = 11.0;
const COLUMN_GAP: f64 = 8.0;
const LABEL_ALPHA: f64 = 0.65;
const DEFAULT_SCALE: f64 = 2.0;
const BITS_PER_SAMPLE: isize = 8;
const SAMPLES_PER_PIXEL: isize = 4;
const LABELS: [&str; 4] = ["CPU", "MEM", "DISK", "TEMP"];
const DOWN_ARROW: &str = "↓";
const UP_ARROW: &str = "↑";
/// Widest values, so that columns keep their width while the values change.
const VALUE_SAMPLES: [&str; 2] = ["88%", "88°"];
const RATE_SAMPLES: [&str; 2] = ["888K", "8.8M"];
/// Returns the baselines of the lower and the upper row, so that both rows are centered.
fn baselines(height: f64, descender: f64, cap_height: f64) -> (f64, f64) {
    let content = ROW_SPACING + cap_height - descender;
    let lower = ((height - content) / 2.0 - descender).round();
    (lower, lower + ROW_SPACING)
}

pub fn attributed(
    text: &str,
    font: &NSFont,
    color: &NSColor,
) -> Retained<NSMutableAttributedString> {
    let text = NSString::from_str(text);
    let all = NSRange::new(0, text.length());
    let styled =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &text);
    unsafe {
        styled.addAttribute_value_range(NSFontAttributeName, font, all);
        styled.addAttribute_value_range(NSForegroundColorAttributeName, color, all);
    }
    styled
}

fn widest(samples: &[&str], font: &NSFont) -> f64 {
    let color = NSColor::labelColor();
    samples
        .iter()
        .map(|sample| attributed(sample, font, &color).size().width)
        .fold(0.0, f64::max)
        .ceil()
}

/// Labels are drawn smaller and dimmer than values.
#[derive(Clone, Copy)]
enum Align {
    Center,
    Right,
}

/// Place of a value that changes.
struct Slot {
    x: f64,
    width: f64,
    align: Align,
    baseline: f64,
}

/// Draws a text with the start of its baseline at a point.
fn draw_at(text: &NSMutableAttributedString, at: NSPoint) {
    // Without UsesLineFragmentOrigin, the rect origin is the baseline origin.
    let rect = NSRect::new(at, text.size());
    text.drawWithRect_options_context(rect, NSStringDrawingOptions::empty(), None);
}

/// The status item button and the fixed layout of its text.
///
/// The text is drawn once into a bitmap whenever a value changes. The menu bar
/// then only copies that bitmap, also for its copies of the item on other displays.
pub struct TitleView {
    button: Retained<NSStatusBarButton>,
    value_font: Retained<NSFont>,
    black: Retained<NSColor>,
    /// Labels and arrows, which never change.
    fixed: Vec<(NSPoint, Retained<NSMutableAttributedString>)>,
    /// Four column values, then download and upload.
    slots: Vec<Slot>,
    size: NSSize,
    shown: RefCell<Option<Texts>>,
}

impl TitleView {
    /// Lays out the text for the status item button.
    ///
    /// Returns None if the status item has no button.
    pub fn install(item: &NSStatusItem, mtm: MainThreadMarker) -> Option<Self> {
        let button = item.button(mtm)?;
        let black = NSColor::blackColor();
        let dim = black.colorWithAlphaComponent(LABEL_ALPHA);
        let label_font = NSFont::systemFontOfSize(LABEL_FONT_SIZE);
        let value_font =
            NSFont::monospacedDigitSystemFontOfSize_weight(VALUE_FONT_SIZE, FONT_WEIGHT_REGULAR);
        let height = NSStatusBar::systemStatusBar().thickness();
        let (lower, upper) = baselines(height, value_font.descender(), value_font.capHeight());
        let value_width = widest(&VALUE_SAMPLES, &value_font);

        let mut fixed = Vec::new();
        let mut slots = Vec::new();
        let mut x = 0.0;
        for label in LABELS {
            let text = attributed(label, &label_font, &dim);
            let text_width = text.size().width;
            let width = text_width.ceil().max(value_width);
            fixed.push((
                NSPoint::new((x + (width - text_width) / 2.0).round(), upper),
                text,
            ));
            slots.push(Slot {
                x,
                width,
                align: Align::Center,
                baseline: lower,
            });
            x += width + COLUMN_GAP;
        }
        for (arrow, baseline) in [(DOWN_ARROW, upper), (UP_ARROW, lower)] {
            fixed.push((
                NSPoint::new(x, baseline),
                attributed(arrow, &value_font, &black),
            ));
        }
        x += widest(&[DOWN_ARROW, UP_ARROW], &value_font);
        // Rates are right-aligned, so the unit stays in place when the digits change.
        let rate_width = widest(&RATE_SAMPLES, &value_font);
        for baseline in [upper, lower] {
            slots.push(Slot {
                x,
                width: rate_width,
                align: Align::Right,
                baseline,
            });
        }
        Some(Self {
            button,
            value_font,
            black,
            fixed,
            slots,
            size: NSSize::new(x + rate_width, height),
            shown: RefCell::new(None),
        })
    }

    /// Shows a reading. Redraws only when the text changes.
    pub fn show(&self, reading: &Reading) {
        let texts = reading.texts();
        if self.shown.borrow().as_ref() == Some(&texts) {
            return;
        }
        if let Some(image) = self.render(&texts) {
            self.button.setImage(Some(&image));
        }
        self.shown.replace(Some(texts));
    }

    fn render(&self, texts: &Texts) -> Option<Retained<NSImage>> {
        let scale = self
            .button
            .window()
            .map_or(DEFAULT_SCALE, |window| window.backingScaleFactor());
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                ptr::null_mut(),
                (self.size.width * scale).ceil() as isize,
                (self.size.height * scale).ceil() as isize,
                BITS_PER_SAMPLE,
                SAMPLES_PER_PIXEL,
                true,
                false,
                NSDeviceRGBColorSpace,
                0,
                0,
            )
        }?;
        rep.setSize(self.size);
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;

        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        for (at, text) in &self.fixed {
            draw_at(text, *at);
        }
        let values = texts.columns.iter().chain([&texts.down, &texts.up]);
        for (slot, value) in self.slots.iter().zip(values) {
            let text = attributed(value, &self.value_font, &self.black);
            let room = slot.width - text.size().width;
            let x = match slot.align {
                Align::Center => slot.x + room / 2.0,
                Align::Right => slot.x + room,
            };
            draw_at(&text, NSPoint::new(x.round(), slot.baseline));
        }
        NSGraphicsContext::restoreGraphicsState_class();

        let image = NSImage::initWithSize(NSImage::alloc(), self.size);
        image.addRepresentation(&rep);
        image.setTemplate(true);
        Some(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_rows_are_centered_in_the_menu_bar() {
        assert_eq!(baselines(24.0, -2.6, 7.9), (4.0, 15.0));
        assert_eq!(baselines(22.0, -2.5, 8.0), (3.0, 14.0));
    }
}
