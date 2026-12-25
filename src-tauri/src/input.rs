//! Hands: the only file that touches the mouse and keyboard library.

use crate::actions::{Key, Keys, Modifier};
use enigo::{Axis, Button, Direction, Enigo, Keyboard, Mouse, Settings};
use std::time::Duration;

const BORROWED_KEY_PAUSE: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Points are physical pixels on the whole desktop.
pub trait InputDriver: Send {
    /// Where the pointer is now.
    fn location(&mut self) -> Result<(i32, i32), String>;
    /// Moves the pointer and fails when it did not get there.
    fn move_to(&mut self, x: i32, y: i32) -> Result<(), String>;
    /// A point on the way to another: moves without looking whether it arrived.
    /// Never followed by a click; the way ends with `move_to`.
    fn pass_by(&mut self, x: i32, y: i32) -> Result<(), String>;
    /// Presses a button down, or lets it go. Whoever presses must let go.
    fn button(&mut self, button: MouseButton, down: bool) -> Result<(), String>;
    /// Wheel notches; positive is down, or right when `sideways`.
    fn scroll(&mut self, notches: i32, sideways: bool) -> Result<(), String>;
    fn type_char(&mut self, char: char) -> Result<(), String>;
    fn press(&mut self, keys: &Keys) -> Result<(), String>;
    /// Holds a modifier down, or lets it go. Whoever holds must let go.
    fn modifier(&mut self, modifier: Modifier, down: bool) -> Result<(), String>;
}

/// The driver, or the reason this computer cannot be controlled.
pub fn load() -> Result<Box<dyn InputDriver>, String> {
    if cfg!(target_os = "linux")
        && std::env::var("XDG_SESSION_TYPE").is_ok_and(|session| session == "wayland")
    {
        return Err("Computer control does not work on Wayland: sign in to an X11 (Xorg) session."
            .to_owned());
    }
    let enigo = Enigo::new(&Settings::default())
        .map_err(|err| format!("The mouse and keyboard cannot be used: {err}"))?;
    Ok(Box::new(Native(enigo)))
}

struct Native(Enigo);

fn failed(err: enigo::InputError) -> String {
    format!("The computer refused the input: {err}")
}

fn native_modifier(modifier: Modifier) -> enigo::Key {
    match modifier {
        Modifier::Ctrl => enigo::Key::Control,
        Modifier::Alt => enigo::Key::Alt,
        Modifier::Shift => enigo::Key::Shift,
    }
}

fn press_or_release(down: bool) -> Direction {
    if down { Direction::Press } else { Direction::Release }
}

impl InputDriver for Native {
    fn location(&mut self) -> Result<(i32, i32), String> {
        self.0.location().map_err(failed)
    }

    fn move_to(&mut self, x: i32, y: i32) -> Result<(), String> {
        set_pointer(&mut self.0, x, y)?;
        // A click in the wrong place is worse than none, so look where the pointer is.
        let (at_x, at_y) = self.0.location().map_err(failed)?;
        if (at_x - x).abs() > 1 || (at_y - y).abs() > 1 {
            return Err("The pointer did not reach that point: is someone moving the mouse?".into());
        }
        Ok(())
    }

    fn pass_by(&mut self, x: i32, y: i32) -> Result<(), String> {
        set_pointer(&mut self.0, x, y)
    }

    fn button(&mut self, button: MouseButton, down: bool) -> Result<(), String> {
        let button = match button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
        };
        self.0.button(button, press_or_release(down)).map_err(failed)
    }

    fn scroll(&mut self, notches: i32, sideways: bool) -> Result<(), String> {
        let axis = if sideways { Axis::Horizontal } else { Axis::Vertical };
        self.0.scroll(notches, axis).map_err(failed)
    }

    fn modifier(&mut self, modifier: Modifier, down: bool) -> Result<(), String> {
        self.0.key(native_modifier(modifier), press_or_release(down)).map_err(failed)
    }

    fn type_char(&mut self, char: char) -> Result<(), String> {
        match char {
            '\n' => self.0.key(enigo::Key::Return, Direction::Click),
            '\t' => self.0.key(enigo::Key::Tab, Direction::Click),
            _ => self.0.text(char.encode_utf8(&mut [0; 4])),
        }
        .map_err(failed)?;
        // On X11 enigo lends spare keys to characters that need Shift or are on no
        // key, and takes them back for the next ones. Without time to read the
        // character first, the target gets nothing or another one.
        if cfg!(target_os = "linux") && !(char.is_ascii_lowercase() || char.is_whitespace()) {
            std::thread::sleep(BORROWED_KEY_PAUSE);
        }
        Ok(())
    }

    fn press(&mut self, keys: &Keys) -> Result<(), String> {
        let mut result = Ok(());
        let mut held = Vec::new();
        for modifier in &keys.modifiers {
            let key = native_modifier(*modifier);
            held.push(key);
            result = result.and_then(|()| self.0.key(key, Direction::Press));
        }
        result = result.and_then(|()| self.0.key(native_key(keys.key), Direction::Click));
        // Always let go: a stuck Ctrl would change everything the person does next.
        for key in held.into_iter().rev() {
            let released = self.0.key(key, Direction::Release);
            result = result.and(released);
        }
        result.map_err(failed)
    }
}

/// enigo's absolute move knows only the main display on Windows, so ask Windows itself.
#[cfg(windows)]
#[allow(unsafe_code)]
fn set_pointer(_enigo: &mut Enigo, x: i32, y: i32) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;
    // Twice: the first call can land off target when it crosses to a display
    // with another scaling.
    for _ in 0..2 {
        // SAFETY: takes two integers and touches no memory of ours.
        if unsafe { SetCursorPos(x, y) } == 0 {
            return Err("Windows refused to move the pointer.".to_owned());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn set_pointer(enigo: &mut Enigo, x: i32, y: i32) -> Result<(), String> {
    enigo.move_mouse(x, y, enigo::Coordinate::Abs).map_err(failed)
}

fn native_key(key: Key) -> enigo::Key {
    use enigo::Key as Native;
    match key {
        Key::Char(char) => Native::Unicode(char),
        Key::Function(number) => match number {
            1 => Native::F1,
            2 => Native::F2,
            3 => Native::F3,
            4 => Native::F4,
            5 => Native::F5,
            6 => Native::F6,
            7 => Native::F7,
            8 => Native::F8,
            9 => Native::F9,
            10 => Native::F10,
            11 => Native::F11,
            _ => Native::F12,
        },
        Key::Enter => Native::Return,
        Key::Tab => Native::Tab,
        Key::Escape => Native::Escape,
        Key::Space => Native::Space,
        Key::Backspace => Native::Backspace,
        Key::Delete => Native::Delete,
        Key::Insert => Native::Insert,
        Key::Home => Native::Home,
        Key::End => Native::End,
        Key::PageUp => Native::PageUp,
        Key::PageDown => Native::PageDown,
        Key::Up => Native::UpArrow,
        Key::Down => Native::DownArrow,
        Key::Left => Native::LeftArrow,
        Key::Right => Native::RightArrow,
    }
}
