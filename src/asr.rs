//! `TinyASR` wrapper for offline speech-to-text.
//! Uses INT4 `Zipformer` (`.tzf`) + `Silero` VAD (`.onnx`) via `tinyasr::Models` and `tinyasr::Session`.

use std::error::Error;
use std::fs;
use std::path::Path;
use tinyasr::{Event, Word};

pub trait Transcriber: Send + Sync + 'static {
    fn transcribe(&self, samples_16k: &[f32], langs: &[&str]) -> String;
}

pub struct AsrEngine {
    models: tinyasr::Models,
}

impl AsrEngine {
    pub fn load(asr_model_path: &Path, vad_model_path: &Path) -> Result<Self, Box<dyn Error>> {
        let asr_bytes = fs::read(asr_model_path)?;
        let vad_bytes = fs::read(vad_model_path)?;
        let files = tinyasr::Files {
            asr: &asr_bytes,
            vad: &vad_bytes,
        };
        let models = tinyasr::Models::load(files)?;
        Ok(Self { models })
    }

    pub fn transcribe(&self, samples_16k: &[f32], langs: &[&str]) -> String {
        let mut session = tinyasr::Session::new(&self.models, langs, tinyasr::Options::default());
        collect_transcript(
            session
                .push(samples_16k)
                .into_iter()
                .chain(session.finish()),
        )
    }
}

impl Transcriber for AsrEngine {
    fn transcribe(&self, samples_16k: &[f32], langs: &[&str]) -> String {
        Self::transcribe(self, samples_16k, langs)
    }
}

fn collect_transcript<I: IntoIterator<Item = Event>>(events: I) -> String {
    let mut words: Vec<Word> = Vec::new();
    for event in events {
        match event {
            Event::Commit(chunk) => words.extend(chunk),
            Event::Replace(all) => words = all,
            Event::Partial { .. } | Event::Language(_) | Event::Eou { .. } => {}
        }
    }
    format_words(&words)
}

fn format_words(words: &[Word]) -> String {
    let mut out = String::new();
    for word in words {
        if !out.is_empty() && !word.join {
            out.push(' ');
        }
        out.push_str(&word.text);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, join: bool) -> Word {
        Word {
            text: text.into(),
            start: 0.0,
            end: 0.1,
            join,
        }
    }

    #[test]
    fn formats_words_with_join_flag() {
        let words = vec![word("Hello", false), word(",", true), word("world!", false)];
        assert_eq!(format_words(&words), "Hello, world!");
    }

    #[test]
    fn formats_empty_leading_join_and_whitespace() {
        assert_eq!(format_words(&[]), "");

        let cjk_and_spaces = vec![word("  你", true), word("好", true), word("世界  ", true)];
        assert_eq!(format_words(&cjk_and_spaces), "你好世界");
    }

    #[test]
    fn collect_transcript_handles_commits_replace_and_ignores_partials() {
        let events = vec![
            Event::Language("en".into()),
            Event::Partial {
                open: vec![word("draft", false)],
                tail: vec![],
            },
            Event::Commit(vec![word("Hello", false)]),
            Event::Eou { at: 0.5, p: 0.9 },
            Event::Commit(vec![word("world", false)]),
        ];
        assert_eq!(collect_transcript(events), "Hello world");

        let replaced = vec![
            Event::Commit(vec![word("old", false), word("text", false)]),
            Event::Replace(vec![word("Final", false), word("!", true)]),
        ];
        assert_eq!(collect_transcript(replaced), "Final!");
    }

    #[test]
    fn load_errors_on_missing_or_invalid_model_files() {
        let dir = std::env::temp_dir().join(format!("ucap_test_{}_asr", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let asr_path = dir.join("model.tzf");
        let vad_path = dir.join("silero_vad.onnx");

        assert!(AsrEngine::load(&asr_path, &vad_path).is_err());

        fs::write(&asr_path, b"not a model").unwrap();
        assert!(AsrEngine::load(&asr_path, &vad_path).is_err());

        fs::write(&vad_path, b"not a vad").unwrap();
        assert!(AsrEngine::load(&asr_path, &vad_path).is_err());

        fs::remove_dir_all(&dir).unwrap();
    }
}
