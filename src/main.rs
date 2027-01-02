//! Ucap CLI / hotkey runner.
//! Press `Ctrl+Alt+Space` to start listening, press again to stop, transcribe, and inject text.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::env;
use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use ucap::InjectMode;
use ucap::asr::AsrEngine;
use ucap::controller::{Controller, DictationConfig, DictationState, EngineEvent};
use ucap::hotkey::HotkeyHandle;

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
                    other => {
                        return Err(format!(
                            "unknown --inject mode: {other} (expected paste or type)"
                        ));
                    }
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
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe = env::current_exe().ok();
    resolve_model_from(filename, &cwd, exe.as_deref())
}

fn resolve_model_from(filename: &str, cwd: &Path, exe_path: Option<&Path>) -> PathBuf {
    let local = cwd.join("models").join(filename);
    if local.exists() {
        return local;
    }
    if let Some(exe) = exe_path {
        for ancestor in exe.ancestors().skip(1).take(3) {
            let candidate = ancestor.join("models").join(filename);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    Path::new("models").join(filename)
}

fn should_toggle_on_hotkey(event: GlobalHotKeyEvent, expected_id: u32) -> bool {
    event.id == expected_id && event.state == HotKeyState::Pressed
}

fn write_engine_event(
    ev: &EngineEvent,
    out: &mut impl Write,
    err: &mut impl Write,
) -> std::io::Result<()> {
    match ev {
        EngineEvent::StateChanged(DictationState::Listening) => writeln!(out, "[Listening...]"),
        EngineEvent::StateChanged(DictationState::Transcribing) => {
            writeln!(out, "[Transcribing...]")
        }
        EngineEvent::StateChanged(DictationState::Idle) => Ok(()),
        EngineEvent::Transcribed(text) => {
            if text.is_empty() {
                writeln!(out, "[No speech detected]")
            } else {
                writeln!(out, "[Transcript] {text}")
            }
        }
        EngineEvent::Error(msg) => writeln!(err, "{msg}"),
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let opts = match parse_args(env::args().skip(1)) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("Error: {msg}");
            eprintln!(
                "Usage: ucap [--asr <path>] [--vad <path>] [--lang <code>] [--inject paste|type] [--no-restore-clipboard]"
            );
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
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    loop {
        pump_platform_events();

        while let Ok(event) = receiver.try_recv() {
            if should_toggle_on_hotkey(event, hotkey_id) {
                controller.toggle();
            }
        }

        for ev in controller.drain_events() {
            let _ = write_engine_event(&ev, &mut stdout, &mut stderr);
        }

        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(target_os = "windows")]
fn pump_platform_events() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };
    // SAFETY: `MSG` is a plain-old-data Win32 struct valid when zero-initialized,
    // and passing a null `HWND` drains messages queued for the calling thread.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn pump_platform_events() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_valid_flags_and_defaults() {
        let defaults = parse_args([]).unwrap();
        assert_eq!(defaults.lang, "en");
        assert_eq!(defaults.inject_mode, InjectMode::ClipboardPaste);
        assert!(defaults.restore_clipboard);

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

        assert_eq!(
            parse_args(["--inject".into(), "paste".into()])
                .unwrap()
                .inject_mode,
            InjectMode::ClipboardPaste
        );
        assert_eq!(
            parse_args(["--inject".into(), "typing".into()])
                .unwrap()
                .inject_mode,
            InjectMode::SimulatedTyping
        );
    }

    #[test]
    fn rejects_unknown_flag_and_missing_value() {
        assert!(parse_args(["--bogus".into()]).is_err());
        assert!(parse_args(["--asr".into()]).is_err());
        assert!(parse_args(["--vad".into()]).is_err());
        assert!(parse_args(["--lang".into()]).is_err());
        assert!(parse_args(["--inject".into()]).is_err());
        assert!(parse_args(["--inject".into(), "magic".into()]).is_err());
    }

    #[test]
    fn resolves_model_from_cwd_then_exe_ancestors_then_fallback() {
        let root = std::env::temp_dir().join(format!("ucap_test_{}_models", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        let cwd = root.join("cwd");
        let empty_cwd = root.join("empty_cwd");
        let exe_dir = root.join("repo").join("target").join("debug");
        fs::create_dir_all(cwd.join("models")).unwrap();
        fs::create_dir_all(&empty_cwd).unwrap();
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(root.join("repo").join("models")).unwrap();

        let cwd_model = cwd.join("models").join("model.tzf");
        let repo_model = root.join("repo").join("models").join("model.tzf");
        fs::write(&cwd_model, b"").unwrap();
        fs::write(&repo_model, b"").unwrap();

        let exe_path = exe_dir.join("ucap.exe");
        assert_eq!(
            resolve_model_from("model.tzf", &cwd, Some(&exe_path)),
            cwd_model
        );
        assert_eq!(
            resolve_model_from("model.tzf", &empty_cwd, Some(&exe_path)),
            repo_model
        );
        assert_eq!(
            resolve_model_from("missing.tzf", &empty_cwd, Some(&exe_path)),
            PathBuf::from("models").join("missing.tzf")
        );

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn filters_hotkey_events_by_id_and_pressed_state() {
        let matched = GlobalHotKeyEvent {
            id: 42,
            state: HotKeyState::Pressed,
        };
        let released = GlobalHotKeyEvent {
            id: 42,
            state: HotKeyState::Released,
        };
        let wrong_id = GlobalHotKeyEvent {
            id: 7,
            state: HotKeyState::Pressed,
        };

        assert!(should_toggle_on_hotkey(matched, 42));
        assert!(!should_toggle_on_hotkey(released, 42));
        assert!(!should_toggle_on_hotkey(wrong_id, 42));
    }

    #[test]
    fn formats_all_engine_events_to_stdout_and_stderr() {
        let mut out = Vec::new();
        let mut err = Vec::new();

        for ev in [
            EngineEvent::StateChanged(DictationState::Listening),
            EngineEvent::StateChanged(DictationState::Transcribing),
            EngineEvent::StateChanged(DictationState::Idle),
            EngineEvent::Transcribed(String::new()),
            EngineEvent::Transcribed("Hello world".into()),
            EngineEvent::Error("boom".into()),
        ] {
            write_engine_event(&ev, &mut out, &mut err).unwrap();
        }

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[Listening...]\n[Transcribing...]\n[No speech detected]\n[Transcript] Hello world\n"
        );
        assert_eq!(String::from_utf8(err).unwrap(), "boom\n");
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn prop_parse_args_roundtrip(
                asr in "[a-zA-Z0-9_./-]{1,24}",
                vad in "[a-zA-Z0-9_./-]{1,24}",
                lang in "[a-z]{2,8}",
                use_typing in any::<bool>(),
                restore_clipboard in any::<bool>(),
            ) {
                let mut args = vec![
                    "--asr".into(),
                    asr.clone(),
                    "--vad".into(),
                    vad.clone(),
                    "--lang".into(),
                    lang.clone(),
                    "--inject".into(),
                    if use_typing { "type".into() } else { "paste".into() },
                ];
                if !restore_clipboard {
                    args.push("--no-restore-clipboard".into());
                }

                let opts = parse_args(args).unwrap();
                prop_assert_eq!(opts.asr_path, PathBuf::from(asr));
                prop_assert_eq!(opts.vad_path, PathBuf::from(vad));
                prop_assert_eq!(opts.lang, lang);
                prop_assert_eq!(
                    opts.inject_mode,
                    if use_typing {
                        InjectMode::SimulatedTyping
                    } else {
                        InjectMode::ClipboardPaste
                    }
                );
                prop_assert_eq!(opts.restore_clipboard, restore_clipboard);
            }

            #[test]
            fn prop_parse_args_rejects_arbitrary_unknown_flags(flag in ".*") {
                prop_assume!(
                    !matches!(
                        flag.as_str(),
                        "--asr" | "--vad" | "--lang" | "--inject" | "--no-restore-clipboard"
                    )
                );
                prop_assert!(parse_args([flag]).is_err());
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn proof_should_toggle_on_hotkey() {
        let id: u32 = kani::any();
        let expected_id: u32 = kani::any();
        let pressed: bool = kani::any();
        let event = GlobalHotKeyEvent {
            id,
            state: if pressed {
                HotKeyState::Pressed
            } else {
                HotKeyState::Released
            },
        };
        assert_eq!(
            should_toggle_on_hotkey(event, expected_id),
            id == expected_id && pressed
        );
    }
}
