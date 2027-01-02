# Ucap

Cross-platform, offline speech-to-text dictation widget powered by [TinyASR](https://github.com/dkaraush/tinyasr), written in Rust.

Trigger dictation from a global hotkey (or planned floating widget), speak, trigger stop, and Ucap inserts the transcribed text into whichever text field is currently focused.

## Layout

```text
ucap/
├── Cargo.toml     # Single Rust crate (ucap library + binary)
├── src/
│   ├── lib.rs         # Public engine API
│   ├── controller.rs  # Non-blocking dictation state machine & worker events
│   ├── audio.rs       # cpal mic capture + 16 kHz mono resampling
│   ├── asr.rs         # TinyASR model loader & transcription
│   ├── hotkey.rs      # Global hotkey registration
│   ├── inject.rs      # Clipboard paste / simulated typing
│   └── main.rs        # CLI / hotkey runner
└── models/            # Local TinyASR (.tzf) & Silero VAD (.onnx) files (not committed)
```

## Prerequisites

1. **Rust toolchain:** Install via [rustup.rs](https://rustup.rs/) (`cargo`, `rustc`).
2. **TinyASR models:** Download a language pack (`.tzf`) and `silero_vad.onnx` from [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) into `models/`.

## Build & Run

```bash
cargo build
cargo run -- --asr models/<model>.tzf --vad models/silero_vad.onnx
```

## Verification

Local formatting, linting, unit tests, integration smoke tests, and `proptest` suites:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Model checking with [Kani](https://model-checking.github.io/kani/) runs on Linux/macOS (and in GitHub Actions via `.github/workflows/ci.yml`). On Windows, run it from WSL2 or a Linux container:

```bash
cargo install --locked kani-verifier
cargo kani setup
cargo kani
```

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
