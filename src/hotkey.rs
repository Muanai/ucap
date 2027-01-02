//! Global hotkey registration via `global-hotkey`.
//! Note: On Linux Wayland, global hotkeys may require a desktop portal or widget fallback.

use global_hotkey::hotkey::HotKey;
use global_hotkey::GlobalHotKeyManager;
use std::error::Error;

pub struct HotkeyHandle {
    manager: GlobalHotKeyManager,
    hotkey: HotKey,
}

impl HotkeyHandle {
    pub fn register(hotkey: HotKey) -> Result<Self, Box<dyn Error>> {
        let manager = GlobalHotKeyManager::new()?;
        manager.register(hotkey)?;
        Ok(Self { manager, hotkey })
    }
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        let _ = self.manager.unregister(self.hotkey);
    }
}
