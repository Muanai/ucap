//! Cross-platform text injection into the currently focused field.
//! Supports both clipboard paste (with optional restore) and simulated typing.

use crate::InjectMode;
use arboard::Clipboard;
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use std::error::Error;
use std::thread;
use std::time::Duration;

pub trait TextInjector: Send + Sync + 'static {
    fn inject(&self, text: &str, mode: InjectMode, restore_clipboard: bool) -> Result<(), String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultInjector;

impl TextInjector for DefaultInjector {
    fn inject(&self, text: &str, mode: InjectMode, restore_clipboard: bool) -> Result<(), String> {
        inject_text(text, mode, restore_clipboard).map_err(|err| err.to_string())
    }
}

trait KeyboardOps {
    fn type_text(&mut self, text: &str) -> Result<(), Box<dyn Error>>;
    fn press_paste_modifier(&mut self) -> Result<(), Box<dyn Error>>;
    fn click_v(&mut self) -> Result<(), Box<dyn Error>>;
    fn release_paste_modifier(&mut self) -> Result<(), Box<dyn Error>>;
}

trait ClipboardOps {
    fn get_text(&mut self) -> Result<String, Box<dyn Error>>;
    fn set_text(&mut self, text: &str) -> Result<(), Box<dyn Error>>;
}

#[cfg(target_os = "macos")]
const PASTE_MODIFIER: Key = Key::Meta;
#[cfg(not(target_os = "macos"))]
const PASTE_MODIFIER: Key = Key::Control;

impl KeyboardOps for Enigo {
    fn type_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        self.text(text)?;
        Ok(())
    }

    fn press_paste_modifier(&mut self) -> Result<(), Box<dyn Error>> {
        self.key(PASTE_MODIFIER, Direction::Press)?;
        Ok(())
    }

    fn click_v(&mut self) -> Result<(), Box<dyn Error>> {
        self.key(Key::Unicode('v'), Direction::Click)?;
        Ok(())
    }

    fn release_paste_modifier(&mut self) -> Result<(), Box<dyn Error>> {
        self.key(PASTE_MODIFIER, Direction::Release)?;
        Ok(())
    }
}

impl ClipboardOps for Clipboard {
    fn get_text(&mut self) -> Result<String, Box<dyn Error>> {
        Ok(Self::get_text(self)?)
    }

    fn set_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        Self::set_text(self, text)?;
        Ok(())
    }
}

pub fn inject_text(
    text: &str,
    mode: InjectMode,
    restore_clipboard: bool,
) -> Result<(), Box<dyn Error>> {
    inject_with(
        text,
        mode,
        restore_clipboard,
        || Ok(Enigo::new(&Settings::default())?),
        || Ok(Clipboard::new()?),
        thread::sleep,
    )
}

fn inject_with<K: KeyboardOps, C: ClipboardOps>(
    text: &str,
    mode: InjectMode,
    restore_clipboard: bool,
    make_keyboard: impl FnOnce() -> Result<K, Box<dyn Error>>,
    make_clipboard: impl FnOnce() -> Result<C, Box<dyn Error>>,
    sleep_fn: impl FnOnce(Duration),
) -> Result<(), Box<dyn Error>> {
    if text.is_empty() {
        return Ok(());
    }

    let mut keyboard = make_keyboard()?;

    match mode {
        InjectMode::SimulatedTyping => {
            keyboard.type_text(text)?;
        }
        InjectMode::ClipboardPaste => {
            let mut clipboard = make_clipboard()?;
            let previous = if restore_clipboard {
                clipboard.get_text().ok()
            } else {
                None
            };

            clipboard.set_text(text)?;

            keyboard.press_paste_modifier()?;
            let click_res = keyboard.click_v();
            // Always release modifier even if clicking 'v' fails, so Ctrl/Cmd never gets stuck down.
            let release_res = keyboard.release_paste_modifier();
            click_res?;
            release_res?;

            if let Some(prev) = previous {
                sleep_fn(Duration::from_millis(80));
                let _ = clipboard.set_text(&prev);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct FakeState {
        events: Vec<String>,
        clipboard: Option<String>,
        slept: Option<Duration>,
        fail_click_v: bool,
        fail_release: bool,
    }

    struct FakeKeyboard(Rc<RefCell<FakeState>>);

    impl KeyboardOps for FakeKeyboard {
        fn type_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
            self.0.borrow_mut().events.push(format!("type:{text}"));
            Ok(())
        }

        fn press_paste_modifier(&mut self) -> Result<(), Box<dyn Error>> {
            self.0.borrow_mut().events.push("mod_down".into());
            Ok(())
        }

        fn click_v(&mut self) -> Result<(), Box<dyn Error>> {
            let mut st = self.0.borrow_mut();
            st.events.push("click_v".into());
            if st.fail_click_v {
                return Err("click failed".into());
            }
            Ok(())
        }

        fn release_paste_modifier(&mut self) -> Result<(), Box<dyn Error>> {
            let mut st = self.0.borrow_mut();
            st.events.push("mod_up".into());
            if st.fail_release {
                return Err("release failed".into());
            }
            Ok(())
        }
    }

    struct FakeClipboard(Rc<RefCell<FakeState>>);

    impl ClipboardOps for FakeClipboard {
        fn get_text(&mut self) -> Result<String, Box<dyn Error>> {
            let st = self.0.borrow();
            st.clipboard
                .clone()
                .ok_or_else(|| "clipboard empty or non-text".into())
        }

        fn set_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
            let mut st = self.0.borrow_mut();
            st.events.push(format!("clip_set:{text}"));
            st.clipboard = Some(text.into());
            Ok(())
        }
    }

    #[test]
    fn skips_empty_text_without_initializing_backends() {
        let res = inject_with::<FakeKeyboard, FakeClipboard>(
            "",
            InjectMode::ClipboardPaste,
            true,
            || panic!("keyboard should not be created"),
            || panic!("clipboard should not be created"),
            |_| panic!("sleep should not be called"),
        );
        assert!(res.is_ok());
    }

    #[test]
    fn simulated_typing_types_text_without_touching_clipboard() {
        let state = Rc::new(RefCell::new(FakeState::default()));
        let kb_state = Rc::clone(&state);

        inject_with::<FakeKeyboard, FakeClipboard>(
            "hello",
            InjectMode::SimulatedTyping,
            true,
            || Ok(FakeKeyboard(kb_state)),
            || panic!("clipboard should not be created"),
            |_| panic!("sleep should not be called"),
        )
        .unwrap();

        assert_eq!(state.borrow().events, vec!["type:hello"]);
    }

    #[test]
    fn clipboard_paste_restores_previous_clipboard_after_delay() {
        let state = Rc::new(RefCell::new(FakeState {
            clipboard: Some("old".into()),
            ..FakeState::default()
        }));
        let kb_state = Rc::clone(&state);
        let clip_state = Rc::clone(&state);
        let sleep_state = Rc::clone(&state);

        inject_with(
            "new text",
            InjectMode::ClipboardPaste,
            true,
            || Ok(FakeKeyboard(kb_state)),
            || Ok(FakeClipboard(clip_state)),
            |d| sleep_state.borrow_mut().slept = Some(d),
        )
        .unwrap();

        let st = state.borrow();
        assert_eq!(
            st.events,
            vec![
                "clip_set:new text",
                "mod_down",
                "click_v",
                "mod_up",
                "clip_set:old",
            ]
        );
        assert_eq!(st.clipboard.as_deref(), Some("old"));
        assert_eq!(st.slept, Some(Duration::from_millis(80)));
    }

    #[test]
    fn clipboard_paste_without_restore_leaves_injected_text() {
        let state = Rc::new(RefCell::new(FakeState {
            clipboard: Some("old".into()),
            ..FakeState::default()
        }));
        let kb_state = Rc::clone(&state);
        let clip_state = Rc::clone(&state);

        inject_with(
            "dictated",
            InjectMode::ClipboardPaste,
            false,
            || Ok(FakeKeyboard(kb_state)),
            || Ok(FakeClipboard(clip_state)),
            |_| panic!("sleep should not be called without restore"),
        )
        .unwrap();

        let st = state.borrow();
        assert_eq!(
            st.events,
            vec!["clip_set:dictated", "mod_down", "click_v", "mod_up"]
        );
        assert_eq!(st.clipboard.as_deref(), Some("dictated"));
    }

    #[test]
    fn clipboard_paste_handles_empty_or_non_text_previous_clipboard() {
        let state = Rc::new(RefCell::new(FakeState::default()));
        let kb_state = Rc::clone(&state);
        let clip_state = Rc::clone(&state);

        inject_with(
            "dictated",
            InjectMode::ClipboardPaste,
            true,
            || Ok(FakeKeyboard(kb_state)),
            || Ok(FakeClipboard(clip_state)),
            |_| panic!("sleep should not be called when there is nothing to restore"),
        )
        .unwrap();

        let st = state.borrow();
        assert_eq!(
            st.events,
            vec!["clip_set:dictated", "mod_down", "click_v", "mod_up"]
        );
        assert_eq!(st.clipboard.as_deref(), Some("dictated"));
    }

    #[test]
    fn clipboard_paste_releases_modifier_when_click_v_fails() {
        let state = Rc::new(RefCell::new(FakeState {
            clipboard: Some("old".into()),
            fail_click_v: true,
            ..FakeState::default()
        }));
        let kb_state = Rc::clone(&state);
        let clip_state = Rc::clone(&state);

        let err = inject_with(
            "dictated",
            InjectMode::ClipboardPaste,
            true,
            || Ok(FakeKeyboard(kb_state)),
            || Ok(FakeClipboard(clip_state)),
            |_| panic!("sleep should not be called on failed paste"),
        )
        .unwrap_err();

        assert_eq!(err.to_string(), "click failed");
        assert_eq!(
            state.borrow().events,
            vec!["clip_set:dictated", "mod_down", "click_v", "mod_up"]
        );
    }

    #[test]
    fn clipboard_paste_propagates_release_error() {
        let state = Rc::new(RefCell::new(FakeState {
            clipboard: Some("old".into()),
            fail_release: true,
            ..FakeState::default()
        }));
        let kb_state = Rc::clone(&state);
        let clip_state = Rc::clone(&state);

        let err = inject_with(
            "dictated",
            InjectMode::ClipboardPaste,
            true,
            || Ok(FakeKeyboard(kb_state)),
            || Ok(FakeClipboard(clip_state)),
            |_| panic!("sleep should not be called when release fails"),
        )
        .unwrap_err();

        assert_eq!(err.to_string(), "release failed");
        assert_eq!(
            state.borrow().events,
            vec!["clip_set:dictated", "mod_down", "click_v", "mod_up"]
        );
    }
}
