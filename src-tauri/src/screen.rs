//! Eyes: displays and screenshots, with where each one sits on the desktop.

use base64::{Engine, prelude::BASE64_STANDARD};
use image::{DynamicImage, RgbImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use serde::Serialize;
use std::{sync::Arc, time::Instant};
use xcap::Monitor;

/// Longest side of a capture. Larger images cost more and help a model little.
const MAX_SIDE: u32 = 1568;
const JPEG_QUALITY: u8 = 80;
/// Half the side of the square around a point that must still look the same.
const NEAR: u32 = 24;

#[derive(Clone, Debug, Serialize)]
pub struct DisplayInfo {
    pub id: u32,
    pub label: String,
    pub primary: bool,
}

/// What the window or the agent gets to see.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capture {
    pub id: String,
    pub display_id: u32,
    /// Size of the image in pixels: action points are inside it.
    pub width: u32,
    pub height: u32,
    /// JPEG as a `data:` URL.
    pub image: String,
}

/// What is kept about the newest capture, to place an action on the screen.
#[derive(Clone, Debug)]
pub struct Frame {
    pub capture_id: String,
    pub taken_at: Instant,
    pub width: u32,
    pub height: u32,
    /// The display in physical desktop pixels.
    pub screen: Area,
    pub picture: Arc<RgbImage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    /// A pixel of the capture to the physical screen pixel under its middle.
    pub fn to_screen(&self, x: u32, y: u32) -> Option<(i32, i32)> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let scale = |at: u32, from: u32, to: u32| {
            let pixel = (2 * u64::from(at) + 1) * u64::from(to) / (2 * u64::from(from));
            i32::try_from(pixel).ok()
        };
        Some((
            self.screen.x + scale(x, self.width, self.screen.width)?,
            self.screen.y + scale(y, self.height, self.screen.height)?,
        ))
    }

    /// Whether `now` shows something else: around a point, or anywhere when
    /// there is none (another window in front, say). Small changes (a clock, a
    /// blinking cursor) do not count.
    pub fn changed(&self, now: &Self, point: Option<(u32, u32)>) -> bool {
        if (self.width, self.height, self.screen) != (now.width, now.height, now.screen) {
            return true;
        }
        let (xs, ys) = match point {
            Some((x, y)) => (
                x.saturating_sub(NEAR)..(x + NEAR).min(self.width),
                y.saturating_sub(NEAR)..(y + NEAR).min(self.height),
            ),
            None => (0..self.width, 0..self.height),
        };
        let (mut seen, mut different) = (0_u64, 0_u64);
        for y in ys {
            for x in xs.clone() {
                let (a, b) = (self.picture.get_pixel(x, y), now.picture.get_pixel(x, y));
                seen += 1;
                different += u64::from(a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 40));
            }
        }
        different * 4 > seen
    }
}

fn failed(err: xcap::XCapError) -> String {
    format!("The screen could not be read: {err}")
}

pub fn list_displays() -> Result<Vec<DisplayInfo>, String> {
    let monitors = Monitor::all().map_err(failed)?;
    monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| {
            let label = monitor.friendly_name().unwrap_or_default();
            Ok(DisplayInfo {
                id: monitor.id().map_err(failed)?,
                label: if label.is_empty() { format!("Display {}", index + 1) } else { label },
                primary: monitor.is_primary().unwrap_or(false),
            })
        })
        .collect()
}

pub fn capture(display_id: u32) -> Result<(Capture, Frame), String> {
    let (screen, taken_at, picture) = take(display_id, MAX_SIDE)?;
    let image = encode(&picture, JPEG_QUALITY)?;
    let id = uuid::Uuid::new_v4().to_string();
    let (width, height) = picture.dimensions();
    Ok((
        Capture { id: id.clone(), display_id, width, height, image },
        Frame { capture_id: id, taken_at, width, height, screen, picture: Arc::new(picture) },
    ))
}

/// Longest side of what the device room sees: enough to follow, cheap to send.
const PREVIEW_SIDE: u32 = 1280;
const PREVIEW_QUALITY: u8 = 60;

/// What the device room sees (room.rs). Never used to decide an action.
#[derive(Clone, Debug)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    /// JPEG as a `data:` URL.
    pub image: String,
}

pub fn preview(display_id: u32) -> Result<Preview, String> {
    let (_, _, picture) = take(display_id, PREVIEW_SIDE)?;
    let (width, height) = picture.dimensions();
    Ok(Preview { width, height, image: encode(&picture, PREVIEW_QUALITY)? })
}

/// The display as it is now, no larger than `side` either way.
fn take(display_id: u32, side: u32) -> Result<(Area, Instant, RgbImage), String> {
    let monitor = Monitor::all()
        .map_err(failed)?
        .into_iter()
        .find(|monitor| monitor.id().is_ok_and(|id| id == display_id))
        .ok_or("That display is not connected.")?;
    let (x, y) = origin(&monitor)?;
    let taken_at = Instant::now();
    let shot = monitor.capture_image().map_err(failed)?;
    let screen = Area { x, y, width: shot.width(), height: shot.height() };
    if screen.width == 0 || screen.height == 0 {
        return Err("The screen could not be read: the picture is empty.".to_owned());
    }
    let mut picture = DynamicImage::ImageRgba8(shot);
    if screen.width.max(screen.height) > side {
        picture = picture.resize(side, side, FilterType::Triangle);
    }
    Ok((screen, taken_at, picture.into_rgb8()))
}

fn encode(picture: &RgbImage, quality: u8) -> Result<String, String> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode_image(picture)
        .map_err(|err| format!("The capture could not be saved: {err}"))?;
    Ok(format!("data:image/jpeg;base64,{}", BASE64_STANDARD.encode(jpeg)))
}

/// The display's top left corner in physical desktop pixels.
fn origin(monitor: &Monitor) -> Result<(i32, i32), String> {
    let (x, y) = (monitor.x().map_err(failed)?, monitor.y().map_err(failed)?);
    if cfg!(target_os = "linux") {
        // xcap divides by the desktop scaling on Linux.
        let scale = monitor.scale_factor().map_err(failed)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        return Ok(((x as f32 * scale).round() as i32, (y as f32 * scale).round() as i32));
    }
    Ok((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_capture_pixels_on_the_display() {
        let frame = Frame {
            capture_id: "a".into(),
            taken_at: Instant::now(),
            width: 1568,
            height: 882,
            // A 4K display left of the main one.
            screen: Area { x: -3840, y: 100, width: 3840, height: 2160 },
            picture: Arc::default(),
        };
        assert_eq!(frame.to_screen(0, 0), Some((-3839, 101)));
        assert_eq!(frame.to_screen(784, 441), Some((-1919, 1181)));
        assert_eq!(frame.to_screen(1567, 881), Some((-2, 2258)));
        assert_eq!(frame.to_screen(1568, 0), None);
        assert_eq!(frame.to_screen(0, 882), None);
    }

    #[test]
    fn notices_what_changed_where_it_matters() {
        let shot = |paint: &dyn Fn(u32, u32) -> bool| Frame {
            capture_id: "a".into(),
            taken_at: Instant::now(),
            width: 400,
            height: 300,
            screen: Area { x: 0, y: 0, width: 400, height: 300 },
            picture: Arc::new(RgbImage::from_fn(400, 300, |x, y| {
                image::Rgb([if paint(x, y) { 255 } else { 0 }; 3])
            })),
        };
        let empty = shot(&|_, _| false);
        let popup = shot(&|x, y| x > 300 && y > 200);
        let dialog = shot(&|x, _| x > 100);
        assert!(!empty.changed(&empty, None));
        assert!(popup.changed(&empty, Some((390, 290))));
        assert!(!popup.changed(&empty, Some((50, 50))));
        assert!(!popup.changed(&empty, None));
        assert!(dialog.changed(&empty, None));
    }
}
