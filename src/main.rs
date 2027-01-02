//! Ucap CLI / hotkey runner.
//! Press Ctrl+Alt+Space to start listening, press again to stop, transcribe, and inject text.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::env;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use ucap::asr::AsrEngine;
use ucap::controller::{Controller, DictationConfig, DictationState, EngineEvent};
use ucap::hotkey::HotkeyHandle;
use ucap::InjectMode;

#[derive(Debug, PartialEq, Eq)]
struct CliOptions {
    asr_path: PathBuf,
    vad_path: PathBuf,
    lang: String,
    inject_mode: InjectMode,
    restore_clipboard: bool,
}

fn parse_args<I>(args: I) -> Result<CliOptions, String>
where
    I: IntoIterator<Item = String>,
{
    let mut asr_path = resolve_default_model("model.tzf");
    let mut vad_path = resolve_default_model("silero_vad.onnx");
    let mut lang = String::from("en");
    let mut inject_mode = InjectMode::ClipboardPaste;
    let mut restore_clipboard = true;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--asr" => {
                asr_path = PathBuf::from(iter.next().ok_or("missing value for --asr")?);
            }
            "--vad" => {
                vad_path = PathBuf::from(iter.next().ok_or("missing value for --vad")?);
            }
            "--lang" => {
                lang = iter.next().ok_or("missing value for --lang")?;
            }
            "--inject" => {
                let mode = iter.next().ok_or("missing value for --inject")?;
                inject_mode = match mode.as_str() {
                    "paste" => InjectMode::ClipboardPaste,
                    "type" | "typing" => InjectMode::SimulatedTyping,
                    other => return Err(format!("unknown --inject mode: {other} (expected paste or type)")),
                };
            }
            "--no-restore-clipboard" => restore_clipboard = false,
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(CliOptions {
        asr_path,
        vad_path,
        lang,
        inject_mode,
        restore_clipboard,
    })
}

fn resolve_default_model(filename: &str) -> PathBuf {
    let local = Path::new("models").join(filename);
    if local.exists() {
        return local;
    }
    if let Ok(exe) = env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(3) {
            let candidate = ancestor.join("models").join(filename);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    local
}

fn main() -> Result<(), Box<dyn Error>> {
    let opts = match parse_args(env::args().skip(1)) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("Error: {msg}");
            eprintln!("Usage: ucap [--asr <path>] [--vad <path>] [--lang <code>] [--inject paste|type] [--no-restore-clipboard]");
            std::process::exit(2);
        }
    };

    if !opts.asr_path.exists() || !opts.vad_path.exists() {
        eprintln!(
            "Model files not found.\n  ASR: {}\n  VAD: {}\nDownload a .tzf pack and silero_vad.onnx from https://huggingface.co/TelegramMessenger/TinyASR",
            opts.asr_path.display(),
            opts.vad_path.display()
        );
        std::process::exit(1);
    }

    println!("Loading TinyASR models...");
    let engine = Arc::new(AsrEngine::load(&opts.asr_path, &opts.vad_path)?);
    let mut controller = Controller::new(
        engine,
        DictationConfig {
            lang: opts.lang.clone(),
            inject_mode: opts.inject_mode,
            restore_clipboard: opts.restore_clipboard,
        },
    );

    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
    let _hotkey_handle = HotkeyHandle::register(hotkey)?;
    let hotkey_id = hotkey.id();

    println!(
        "Ucap ready! Press Ctrl+Alt+Space to start/stop dictation (lang={}, inject={:?}).",
        opts.lang, opts.inject_mode
    );

    let receiver = GlobalHotKeyEvent::receiver();
    loop {
        pump_platform_events();

        while let Ok(event) = receiver.try_recv() {
            if event.id == hotkey_id && event.state == HotKeyState::Pressed {
                controller.toggle();
            }
        }

        for ev in controller.drain_events() {
            match ev {
                EngineEvent::StateChanged(DictationState::Listening) => println!("[Listening...]"),
                EngineEvent::StateChanged(DictationState::Transcribing) => {
                    println!("[Transcribing...]")
                }
                EngineEvent::StateChanged(DictationState::Idle) => {}
                EngineEvent::Transcribed(text) => {
                    if text.is_empty() {
                        println!("[No speech detected]");
                    } else {
                        println!("[Transcript] {text}");
                    }
                }
                EngineEvent::Error(err) => eprintln!("{err}"),
            }
        }

        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(target_os = "windows")]
fn pump_platform_events() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn pump_platform_events() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_flags() {
        let opts = parse_args([
            "--asr".into(),
            "a.tzf".into(),
            "--vad".into(),
            "v.onnx".into(),
            "--lang".into(),
            "id".into(),
            "--inject".into(),
            "type".into(),
            "--no-restore-clipboard".into(),
        ])
        .unwrap();

        assert_eq!(opts.asr_path, PathBuf::from("a.tzf"));
        assert_eq!(opts.vad_path, PathBuf::from("v.onnx"));
        assert_eq!(opts.lang, "id");
        assert_eq!(opts.inject_mode, InjectMode::SimulatedTyping);
        assert!(!opts.restore_clipboard);
    }

    #[test]
    fn rejects_unknown_flag_and_missing_value() {
        assert!(parse_args(["--bogus".into()]).is_err());
        assert!(parse_args(["--asr".into()]).is_err());
        assert!(parse_args(["--inject".into(), "magic".into()]).is_err());
    }
}
