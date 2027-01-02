//! TinyASR wrapper for offline speech-to-text.
//! Uses INT4 Zipformer (.tzf) + Silero VAD (.onnx) via tinyasr::Models and tinyasr::Session.

use std::error::Error;
use std::fs;
use std::path::Path;
use tinyasr::{Event, Word};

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
        let mut session = tinyasr::Session::new(&self.models, langs, Default::default());
        let mut words: Vec<Word> = Vec::new();

        for event in session
            .push(samples_16k)
            .into_iter()
            .chain(session.finish())
        {
            match event {
                Event::Commit(chunk) => words.extend(chunk),
                Event::Replace(all) => words = all,
                _ => {}
            }
        }

        format_words(&words)
    }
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

    #[test]
    fn formats_words_with_join_flag() {
        let words = vec![
            Word {
                text: "Hello".into(),
                start: 0.0,
                end: 0.4,
                join: false,
            },
            Word {
                text: ",".into(),
                start: 0.4,
                end: 0.45,
                join: true,
            },
            Word {
                text: "world!".into(),
                start: 0.5,
                end: 0.9,
                join: false,
            },
        ];
        assert_eq!(format_words(&words), "Hello, world!");
    }
}
