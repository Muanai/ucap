//! Non-blocking dictation controller shared by CLI and GUI frontends.

use crate::asr::AsrEngine;
use crate::audio::AudioCapture;
use crate::inject::inject_text;
use crate::InjectMode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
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

pub struct Controller {
    engine: Arc<AsrEngine>,
    config: DictationConfig,
    capture: Option<AudioCapture>,
    transcribing: Arc<AtomicBool>,
    tx: mpsc::Sender<EngineEvent>,
    rx: mpsc::Receiver<EngineEvent>,
}

impl Controller {
    pub fn new(engine: Arc<AsrEngine>, config: DictationConfig) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            engine,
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
        match AudioCapture::start() {
            Ok(capture) => {
                self.capture = Some(capture);
                let _ = self.tx.send(EngineEvent::StateChanged(DictationState::Listening));
            }
            Err(err) => {
                let _ = self
                    .tx
                    .send(EngineEvent::Error(format!("Failed to start audio capture: {err}")));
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

    fn finish_capture(&self, capture: AudioCapture) {
        self.transcribing.store(true, Ordering::Release);
        let _ = self
            .tx
            .send(EngineEvent::StateChanged(DictationState::Transcribing));

        let samples = capture.stop_and_take_16k();
        let engine = Arc::clone(&self.engine);
        let transcribing = Arc::clone(&self.transcribing);
        let tx = self.tx.clone();
        let cfg = self.config.clone();

        thread::spawn(move || {
            let text = engine.transcribe(&samples, &[cfg.lang.as_str()]);
            if !text.is_empty() {
                if let Err(err) = inject_text(&text, cfg.inject_mode, cfg.restore_clipboard) {
                    let _ = tx.send(EngineEvent::Error(format!("Failed to inject text: {err}")));
                }
            }
            let _ = tx.send(EngineEvent::Transcribed(text));
            transcribing.store(false, Ordering::Release);
            let _ = tx.send(EngineEvent::StateChanged(DictationState::Idle));
        });
    }
}
