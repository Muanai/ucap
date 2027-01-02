//! Ucap core library: audio capture, `TinyASR` transcription, hotkeys, and text injection.

pub mod asr;
pub mod audio;
pub mod controller;
pub mod hotkey;
pub mod inject;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectMode {
    ClipboardPaste,
    SimulatedTyping,
}
