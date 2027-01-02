//! Global hotkey registration via `global-hotkey`.
//! Note: On Linux `Wayland`, global hotkeys may require a desktop portal or widget fallback.

use global_hotkey::GlobalHotKeyManager;
use global_hotkey::hotkey::HotKey;
use std::error::Error;

pub trait HotkeyBackend {
    fn register_hotkey(&self, hotkey: HotKey) -> Result<(), Box<dyn Error>>;
    fn unregister_hotkey(&self, hotkey: HotKey) -> Result<(), Box<dyn Error>>;
}

impl HotkeyBackend for GlobalHotKeyManager {
    fn register_hotkey(&self, hotkey: HotKey) -> Result<(), Box<dyn Error>> {
        self.register(hotkey)?;
        Ok(())
    }

    fn unregister_hotkey(&self, hotkey: HotKey) -> Result<(), Box<dyn Error>> {
        self.unregister(hotkey)?;
        Ok(())
    }
}

pub struct HotkeyHandle<M: HotkeyBackend = GlobalHotKeyManager> {
    manager: M,
    hotkey: HotKey,
}

impl HotkeyHandle<GlobalHotKeyManager> {
    pub fn register(hotkey: HotKey) -> Result<Self, Box<dyn Error>> {
        let manager = GlobalHotKeyManager::new()?;
        Self::register_with(manager, hotkey)
    }
}

impl<M: HotkeyBackend> HotkeyHandle<M> {
    pub fn register_with(manager: M, hotkey: HotKey) -> Result<Self, Box<dyn Error>> {
        manager.register_hotkey(hotkey)?;
        Ok(Self { manager, hotkey })
    }
}

impl<M: HotkeyBackend> Drop for HotkeyHandle<M> {
    fn drop(&mut self) {
        let _ = self.manager.unregister_hotkey(self.hotkey);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use global_hotkey::hotkey::{Code, Modifiers};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct FakeBackend {
        calls: Rc<RefCell<Vec<(String, u32)>>>,
        fail_register: bool,
    }

    impl HotkeyBackend for FakeBackend {
        fn register_hotkey(&self, hotkey: HotKey) -> Result<(), Box<dyn Error>> {
            self.calls
                .borrow_mut()
                .push(("register".into(), hotkey.id()));
            if self.fail_register {
                return Err("register failed".into());
            }
            Ok(())
        }

        fn unregister_hotkey(&self, hotkey: HotKey) -> Result<(), Box<dyn Error>> {
            self.calls
                .borrow_mut()
                .push(("unregister".into(), hotkey.id()));
            Ok(())
        }
    }

    #[test]
    fn registers_and_unregisters_on_drop() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
        let id = hotkey.id();

        {
            let _handle = HotkeyHandle::register_with(
                FakeBackend {
                    calls: Rc::clone(&calls),
                    fail_register: false,
                },
                hotkey,
            )
            .unwrap();
            assert_eq!(*calls.borrow(), vec![("register".into(), id)]);
        }

        assert_eq!(
            *calls.borrow(),
            vec![("register".into(), id), ("unregister".into(), id)]
        );
    }

    #[test]
    fn propagates_register_error_without_unregister() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
        let id = hotkey.id();

        let res = HotkeyHandle::register_with(
            FakeBackend {
                calls: Rc::clone(&calls),
                fail_register: true,
            },
            hotkey,
        );
        assert!(res.is_err());
        assert_eq!(*calls.borrow(), vec![("register".into(), id)]);
    }
}
