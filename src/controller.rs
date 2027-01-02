//! Non-blocking dictation controller shared by CLI and GUI frontends.

use crate::InjectMode;
use crate::asr::{AsrEngine, Transcriber};
use crate::audio::{ActiveCapture, AudioSource, DefaultAudioSource};
use crate::inject::{DefaultInjector, TextInjector};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationState {
    Idle,
    Listening,
    Transcribing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    StateChanged(DictationState),
    Transcribed(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct DictationConfig {
    pub lang: String,
    pub inject_mode: InjectMode,
    pub restore_clipboard: bool,
}

pub struct Controller<
    S: AudioSource = DefaultAudioSource,
    T: Transcriber = AsrEngine,
    I: TextInjector = DefaultInjector,
> {
    audio_source: S,
    engine: Arc<T>,
    injector: Arc<I>,
    config: DictationConfig,
    capture: Option<S::Capture>,
    transcribing: Arc<AtomicBool>,
    tx: mpsc::Sender<EngineEvent>,
    rx: mpsc::Receiver<EngineEvent>,
}

impl Controller<DefaultAudioSource, AsrEngine, DefaultInjector> {
    pub fn new(engine: Arc<AsrEngine>, config: DictationConfig) -> Self {
        Self::with_backends(
            DefaultAudioSource,
            engine,
            Arc::new(DefaultInjector),
            config,
        )
    }
}

impl<S: AudioSource, T: Transcriber, I: TextInjector> Controller<S, T, I> {
    pub fn with_backends(
        audio_source: S,
        engine: Arc<T>,
        injector: Arc<I>,
        config: DictationConfig,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            audio_source,
            engine,
            injector,
            config,
            capture: None,
            transcribing: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
        }
    }

    pub fn state(&self) -> DictationState {
        if self.capture.is_some() {
            DictationState::Listening
        } else if self.transcribing.load(Ordering::Acquire) {
            DictationState::Transcribing
        } else {
            DictationState::Idle
        }
    }

    pub fn toggle(&mut self) {
        if let Some(capture) = self.capture.take() {
            self.finish_capture(capture);
            return;
        }
        if self.transcribing.load(Ordering::Acquire) {
            return;
        }
        match self.audio_source.start() {
            Ok(capture) => {
                self.capture = Some(capture);
                let _ = self
                    .tx
                    .send(EngineEvent::StateChanged(DictationState::Listening));
            }
            Err(err) => {
                let _ = self.tx.send(EngineEvent::Error(format!(
                    "Failed to start audio capture: {err}"
                )));
            }
        }
    }

    pub fn drain_events(&self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    #[cfg(test)]
    fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<EngineEvent, mpsc::RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    fn finish_capture(&self, capture: S::Capture) {
        self.transcribing.store(true, Ordering::Release);
        let _ = self
            .tx
            .send(EngineEvent::StateChanged(DictationState::Transcribing));

        let samples = capture.stop_and_take_16k();
        let engine = Arc::clone(&self.engine);
        let injector = Arc::clone(&self.injector);
        let transcribing = Arc::clone(&self.transcribing);
        let tx = self.tx.clone();
        let cfg = self.config.clone();

        thread::spawn(move || {
            let text = engine.transcribe(&samples, &[cfg.lang.as_str()]);
            if !text.is_empty()
                && let Err(err) = injector.inject(&text, cfg.inject_mode, cfg.restore_clipboard)
            {
                let _ = tx.send(EngineEvent::Error(format!("Failed to inject text: {err}")));
            }
            let _ = tx.send(EngineEvent::Transcribed(text));
            transcribing.store(false, Ordering::Release);
            let _ = tx.send(EngineEvent::StateChanged(DictationState::Idle));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    struct FakeCapture(Vec<f32>);

    impl ActiveCapture for FakeCapture {
        fn stop_and_take_16k(self) -> Vec<f32> {
            self.0
        }
    }

    struct FakeAudioSource {
        start_count: usize,
        samples: Vec<f32>,
        fail_msg: Option<String>,
    }

    impl AudioSource for FakeAudioSource {
        type Capture = FakeCapture;

        fn start(&mut self) -> Result<Self::Capture, String> {
            self.start_count += 1;
            if let Some(msg) = &self.fail_msg {
                return Err(msg.clone());
            }
            Ok(FakeCapture(self.samples.clone()))
        }
    }

    struct FakeTranscriber {
        result: String,
        seen: Mutex<Vec<(usize, Vec<String>)>>,
        gate: Option<(mpsc::SyncSender<()>, Mutex<mpsc::Receiver<()>>)>,
    }

    impl Transcriber for FakeTranscriber {
        fn transcribe(&self, samples_16k: &[f32], langs: &[&str]) -> String {
            self.seen.lock().unwrap().push((
                samples_16k.len(),
                langs.iter().map(|s| (*s).into()).collect(),
            ));
            if let Some((entered, unblock)) = &self.gate {
                let _ = entered.send(());
                let _ = unblock.lock().unwrap().recv();
            }
            self.result.clone()
        }
    }

    struct FakeInjector {
        calls: Mutex<Vec<(String, InjectMode, bool)>>,
        fail_msg: Option<String>,
    }

    impl TextInjector for FakeInjector {
        fn inject(
            &self,
            text: &str,
            mode: InjectMode,
            restore_clipboard: bool,
        ) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push((text.into(), mode, restore_clipboard));
            if let Some(msg) = &self.fail_msg {
                return Err(msg.clone());
            }
            Ok(())
        }
    }

    fn config() -> DictationConfig {
        DictationConfig {
            lang: "id".into(),
            inject_mode: InjectMode::SimulatedTyping,
            restore_clipboard: false,
        }
    }

    #[test]
    fn full_cycle_idle_listening_transcribing_idle_and_injects() {
        let source = FakeAudioSource {
            start_count: 0,
            samples: vec![0.1, 0.2, 0.3],
            fail_msg: None,
        };
        let transcriber = Arc::new(FakeTranscriber {
            result: "Halo dunia".into(),
            seen: Mutex::new(Vec::new()),
            gate: None,
        });
        let injector = Arc::new(FakeInjector {
            calls: Mutex::new(Vec::new()),
            fail_msg: None,
        });

        let mut controller = Controller::with_backends(
            source,
            Arc::clone(&transcriber),
            Arc::clone(&injector),
            config(),
        );

        assert_eq!(controller.state(), DictationState::Idle);
        controller.toggle();
        assert_eq!(controller.state(), DictationState::Listening);
        assert_eq!(
            controller.drain_events(),
            vec![EngineEvent::StateChanged(DictationState::Listening)]
        );

        controller.toggle();
        let timeout = Duration::from_secs(2);
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Transcribing)
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::Transcribed("Halo dunia".into())
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Idle)
        );
        assert_eq!(controller.state(), DictationState::Idle);

        assert_eq!(
            *transcriber.seen.lock().unwrap(),
            vec![(3, vec!["id".into()])]
        );
        assert_eq!(
            *injector.calls.lock().unwrap(),
            vec![("Halo dunia".into(), InjectMode::SimulatedTyping, false)]
        );
    }

    #[test]
    fn audio_start_failure_emits_error_and_stays_idle() {
        let source = FakeAudioSource {
            start_count: 0,
            samples: vec![],
            fail_msg: Some("no mic".into()),
        };
        let transcriber = Arc::new(FakeTranscriber {
            result: String::new(),
            seen: Mutex::new(Vec::new()),
            gate: None,
        });
        let injector = Arc::new(FakeInjector {
            calls: Mutex::new(Vec::new()),
            fail_msg: None,
        });

        let mut controller = Controller::with_backends(source, transcriber, injector, config());
        controller.toggle();

        assert_eq!(controller.state(), DictationState::Idle);
        assert_eq!(
            controller.drain_events(),
            vec![EngineEvent::Error(
                "Failed to start audio capture: no mic".into()
            )]
        );
    }

    #[test]
    fn toggle_while_transcribing_is_ignored() {
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (unblock_tx, unblock_rx) = mpsc::sync_channel(1);

        let source = FakeAudioSource {
            start_count: 0,
            samples: vec![0.5],
            fail_msg: None,
        };
        let transcriber = Arc::new(FakeTranscriber {
            result: "done".into(),
            seen: Mutex::new(Vec::new()),
            gate: Some((entered_tx, Mutex::new(unblock_rx))),
        });
        let injector = Arc::new(FakeInjector {
            calls: Mutex::new(Vec::new()),
            fail_msg: None,
        });

        let mut controller = Controller::with_backends(source, transcriber, injector, config());
        controller.toggle();
        controller.toggle();

        let timeout = Duration::from_secs(2);
        entered_rx.recv_timeout(timeout).unwrap();
        assert_eq!(controller.state(), DictationState::Transcribing);

        // Calling toggle while decoding must not start a second capture.
        controller.toggle();
        assert_eq!(controller.state(), DictationState::Transcribing);
        assert_eq!(controller.audio_source.start_count, 1);

        unblock_tx.send(()).unwrap();
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Listening)
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Transcribing)
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::Transcribed("done".into())
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Idle)
        );
        assert_eq!(controller.state(), DictationState::Idle);
    }

    #[test]
    fn empty_transcript_skips_injection_and_returns_to_idle() {
        let source = FakeAudioSource {
            start_count: 0,
            samples: vec![0.0],
            fail_msg: None,
        };
        let transcriber = Arc::new(FakeTranscriber {
            result: String::new(),
            seen: Mutex::new(Vec::new()),
            gate: None,
        });
        let injector = Arc::new(FakeInjector {
            calls: Mutex::new(Vec::new()),
            fail_msg: None,
        });

        let mut controller =
            Controller::with_backends(source, transcriber, Arc::clone(&injector), config());
        controller.toggle();
        controller.toggle();

        let timeout = Duration::from_secs(2);
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Listening)
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Transcribing)
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::Transcribed(String::new())
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Idle)
        );
        assert!(injector.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn injection_failure_emits_error_and_still_recovers_to_idle() {
        let source = FakeAudioSource {
            start_count: 0,
            samples: vec![0.2],
            fail_msg: None,
        };
        let transcriber = Arc::new(FakeTranscriber {
            result: "text".into(),
            seen: Mutex::new(Vec::new()),
            gate: None,
        });
        let injector = Arc::new(FakeInjector {
            calls: Mutex::new(Vec::new()),
            fail_msg: Some("clipboard locked".into()),
        });

        let mut controller = Controller::with_backends(source, transcriber, injector, config());
        controller.toggle();
        controller.toggle();

        let timeout = Duration::from_secs(2);
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Listening)
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Transcribing)
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::Error("Failed to inject text: clipboard locked".into())
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::Transcribed("text".into())
        );
        assert_eq!(
            controller.recv_timeout(timeout).unwrap(),
            EngineEvent::StateChanged(DictationState::Idle)
        );
        assert_eq!(controller.state(), DictationState::Idle);
    }
}
