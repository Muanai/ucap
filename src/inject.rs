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
    if text.is_empty() {
        return Ok(());
    }
    wait_for_modifiers_released();
    inject_with(
        text,
        mode,
        restore_clipboard,
        || Ok(Enigo::new(&Settings::default())?),
        || Ok(Clipboard::new()?),
        thread::sleep,
    )
}

#[cfg(target_os = "windows")]
fn wait_for_modifiers_released() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_MENU};
    for _ in 0..30 {
        // SAFETY: `GetAsyncKeyState` takes a valid virtual-key code and has no pointer preconditions.
        let held = unsafe {
            GetAsyncKeyState(i32::from(VK_CONTROL)) < 0 || GetAsyncKeyState(i32::from(VK_MENU)) < 0
        };
        if !held {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(not(target_os = "windows"))]
fn wait_for_modifiers_released() {}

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

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn prop_inject_modifier_balance_and_clipboard_invariants(
                text in ".*",
                use_paste in any::<bool>(),
                restore_clipboard in any::<bool>(),
                initial_clip in proptest::option::of(".*"),
                fail_click_v in any::<bool>(),
                fail_release in any::<bool>(),
            ) {
                let state = Rc::new(RefCell::new(FakeState {
                    clipboard: initial_clip.clone(),
                    fail_click_v,
                    fail_release,
                    ..FakeState::default()
                }));
                let kb_state = Rc::clone(&state);
                let clip_state = Rc::clone(&state);
                let mode = if use_paste {
                    InjectMode::ClipboardPaste
                } else {
                    InjectMode::SimulatedTyping
                };

                let _ = inject_with(
                    &text,
                    mode,
                    restore_clipboard,
                    || Ok(FakeKeyboard(kb_state)),
                    || Ok(FakeClipboard(clip_state)),
                    |_| {},
                );

                let st = state.borrow();
                let downs = st.events.iter().filter(|e| e.as_str() == "mod_down").count();
                let ups = st.events.iter().filter(|e| e.as_str() == "mod_up").count();
                prop_assert_eq!(downs, ups);

                if text.is_empty() {
                    prop_assert!(st.events.is_empty());
                } else if !use_paste {
                    prop_assert_eq!(&st.events, &vec![format!("type:{text}")]);
                } else if restore_clipboard && !fail_click_v && !fail_release
                    && let Some(prev) = initial_clip
                {
                    prop_assert_eq!(st.clipboard.as_deref(), Some(prev.as_str()));
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;
    use std::cell::Cell;
    use std::fmt;

    #[derive(Debug)]
    struct SymbolicErr;

    impl fmt::Display for SymbolicErr {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("err")
        }
    }

    impl Error for SymbolicErr {}

    struct SymbolicKeyboard<'a> {
        modifier_down: &'a Cell<bool>,
        press_count: &'a Cell<u8>,
        release_count: &'a Cell<u8>,
        fail_type: bool,
        fail_press: bool,
        fail_click_v: bool,
        fail_release: bool,
    }

    impl KeyboardOps for SymbolicKeyboard<'_> {
        fn type_text(&mut self, _text: &str) -> Result<(), Box<dyn Error>> {
            if self.fail_type {
                Err(Box::new(SymbolicErr))
            } else {
                Ok(())
            }
        }

        fn press_paste_modifier(&mut self) -> Result<(), Box<dyn Error>> {
            if self.fail_press {
                return Err(Box::new(SymbolicErr));
            }
            self.modifier_down.set(true);
            self.press_count.set(self.press_count.get() + 1);
            Ok(())
        }

        fn click_v(&mut self) -> Result<(), Box<dyn Error>> {
            if self.fail_click_v {
                Err(Box::new(SymbolicErr))
            } else {
                Ok(())
            }
        }

        fn release_paste_modifier(&mut self) -> Result<(), Box<dyn Error>> {
            assert!(self.modifier_down.get());
            self.release_count.set(self.release_count.get() + 1);
            if self.fail_release {
                return Err(Box::new(SymbolicErr));
            }
            self.modifier_down.set(false);
            Ok(())
        }
    }

    struct SymbolicClipboard {
        has_prev_clip: bool,
        fail_set_clip: bool,
    }

    impl ClipboardOps for SymbolicClipboard {
        fn get_text(&mut self) -> Result<String, Box<dyn Error>> {
            if self.has_prev_clip {
                Ok(String::new())
            } else {
                Err(Box::new(SymbolicErr))
            }
        }

        fn set_text(&mut self, _text: &str) -> Result<(), Box<dyn Error>> {
            if self.fail_set_clip {
                Err(Box::new(SymbolicErr))
            } else {
                Ok(())
            }
        }
    }

    #[kani::proof]
    fn proof_inject_modifier_never_stuck() {
        let is_empty: bool = kani::any();
        let use_paste: bool = kani::any();
        let restore_clipboard: bool = kani::any();
        let has_prev_clip: bool = kani::any();
        let fail_make_kb: bool = kani::any();
        let fail_type: bool = kani::any();
        let fail_make_clip: bool = kani::any();
        let fail_set_clip: bool = kani::any();
        let fail_press: bool = kani::any();
        let fail_click_v: bool = kani::any();
        let fail_release: bool = kani::any();

        let modifier_down = Cell::new(false);
        let press_count = Cell::new(0_u8);
        let release_count = Cell::new(0_u8);

        let text = if is_empty { "" } else { "x" };
        let mode = if use_paste {
            InjectMode::ClipboardPaste
        } else {
            InjectMode::SimulatedTyping
        };

        let _ = inject_with(
            text,
            mode,
            restore_clipboard,
            || {
                if fail_make_kb {
                    Err(Box::new(SymbolicErr) as Box<dyn Error>)
                } else {
                    Ok(SymbolicKeyboard {
                        modifier_down: &modifier_down,
                        press_count: &press_count,
                        release_count: &release_count,
                        fail_type,
                        fail_press,
                        fail_click_v,
                        fail_release,
                    })
                }
            },
            || {
                if fail_make_clip {
                    Err(Box::new(SymbolicErr) as Box<dyn Error>)
                } else {
                    Ok(SymbolicClipboard {
                        has_prev_clip,
                        fail_set_clip,
                    })
                }
            },
            |_| {},
        );

        assert_eq!(press_count.get(), release_count.get());
        if !fail_release {
            assert!(!modifier_down.get());
        }
    }
}
