//! Cross-platform text injection into the currently focused field.
//! Supports both clipboard paste (with optional restore) and simulated typing.

use crate::InjectMode;
use arboard::Clipboard;
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use std::error::Error;
use std::thread;
use std::time::Duration;

pub fn inject_text(
    text: &str,
    mode: InjectMode,
    restore_clipboard: bool,
) -> Result<(), Box<dyn Error>> {
    if text.is_empty() {
        return Ok(());
    }

    let mut enigo = Enigo::new(&Settings::default())?;

    match mode {
        InjectMode::SimulatedTyping => {
            enigo.text(text)?;
        }
        InjectMode::ClipboardPaste => {
            let mut clipboard = Clipboard::new()?;
            let previous = if restore_clipboard {
                clipboard.get_text().ok()
            } else {
                None
            };

            clipboard.set_text(text)?;

            #[cfg(target_os = "macos")]
            let modifier = Key::Meta;
            #[cfg(not(target_os = "macos"))]
            let modifier = Key::Control;

            enigo.key(modifier, Direction::Press)?;
            let click_res = enigo.key(Key::Unicode('v'), Direction::Click);
            // Always release modifier even if clicking 'v' fails, so Ctrl/Cmd never gets stuck down.
            let release_res = enigo.key(modifier, Direction::Release);
            click_res?;
            release_res?;

            if let Some(prev) = previous {
                thread::sleep(Duration::from_millis(80));
                let _ = clipboard.set_text(prev);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_empty_text() {
        let res = inject_text("", InjectMode::ClipboardPaste, true);
        assert!(res.is_ok());
    }
}
