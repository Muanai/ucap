//! `TinyASR` wrapper for offline speech-to-text.
//! Uses INT4 `Zipformer` (`.tzf`) + `Silero` VAD (`.onnx`) via `tinyasr::Models` and `tinyasr::Session`.

use std::error::Error;
use std::fs;
use std::path::Path;
use tinyasr::{Event, Word};

pub trait TranscribeSession {
    fn push(&mut self, samples_16k: &[f32]);
    fn finish(self) -> String;
}

pub trait Transcriber: Send + Sync + 'static {
    type Session<'a>: TranscribeSession
    where
        Self: 'a;

    fn start_session<'a>(&'a self, langs: &[&str]) -> Self::Session<'a>;

    fn transcribe(&self, samples_16k: &[f32], langs: &[&str]) -> String {
        let mut session = self.start_session(langs);
        session.push(samples_16k);
        session.finish()
    }
}

pub struct AsrSession<'a> {
    session: tinyasr::Session<'a>,
    words: Vec<Word>,
}

impl TranscribeSession for AsrSession<'_> {
    fn push(&mut self, samples_16k: &[f32]) {
        if samples_16k.is_empty() {
            return;
        }
        apply_events(&mut self.words, self.session.push(samples_16k));
    }

    fn finish(mut self) -> String {
        apply_events(&mut self.words, self.session.finish());
        format_words(&self.words)
    }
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
        let mut models = tinyasr::Models::load(files)?;
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
        models.set_threads(threads);
        Ok(Self { models })
    }

    pub fn langs(&self) -> Vec<&str> {
        self.models.langs()
    }

    pub fn transcribe(&self, samples_16k: &[f32], langs: &[&str]) -> String {
        <Self as Transcriber>::transcribe(self, samples_16k, langs)
    }
}

impl Transcriber for AsrEngine {
    type Session<'a>
        = AsrSession<'a>
    where
        Self: 'a;

    fn start_session<'a>(&'a self, langs: &[&str]) -> Self::Session<'a> {
        let started = std::time::Instant::now();
        let options = tinyasr::Options {
            clock: Some(Box::new(move || started.elapsed().as_secs_f64())),
            ..tinyasr::Options::default()
        };
        AsrSession {
            session: tinyasr::Session::new(&self.models, langs, options),
            words: Vec::new(),
        }
    }
}

fn apply_events<I: IntoIterator<Item = Event>>(words: &mut Vec<Word>, events: I) {
    for event in events {
        match event {
            Event::Commit(chunk) => words.extend(chunk),
            Event::Replace(all) => *words = all,
            Event::Partial { .. } | Event::Language(_) | Event::Eou { .. } => {}
        }
    }
}

#[cfg(test)]
fn collect_transcript<I: IntoIterator<Item = Event>>(events: I) -> String {
    let mut words: Vec<Word> = Vec::new();
    apply_events(&mut words, events);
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

    mod proptests {
        use super::*;
        use proptest::collection::vec as prop_vec;
        use proptest::prelude::*;

        #[derive(Debug, Clone)]
        enum Step {
            Commit(Vec<(String, bool)>),
            Replace(Vec<(String, bool)>),
            Partial(Vec<(String, bool)>),
            Language(String),
            Eou(f32, f32),
        }

        fn step_strategy() -> impl Strategy<Value = Step> {
            let word_vec = prop_vec(("[a-zA-Z0-9,.!?]{1,8}", any::<bool>()), 0..6);
            prop_oneof![
                word_vec.clone().prop_map(Step::Commit),
                word_vec.clone().prop_map(Step::Replace),
                word_vec.prop_map(Step::Partial),
                "[a-z]{2}".prop_map(Step::Language),
                (0.0_f32..10.0, 0.0_f32..=1.0).prop_map(|(at, p)| Step::Eou(at, p)),
            ]
        }

        fn to_event(step: &Step) -> Event {
            match step {
                Step::Commit(ws) => Event::Commit(ws.iter().map(|(t, j)| word(t, *j)).collect()),
                Step::Replace(ws) => Event::Replace(ws.iter().map(|(t, j)| word(t, *j)).collect()),
                Step::Partial(ws) => Event::Partial {
                    open: ws.iter().map(|(t, j)| word(t, *j)).collect(),
                    tail: Vec::new(),
                },
                Step::Language(l) => Event::Language(l.clone()),
                Step::Eou(at, p) => Event::Eou { at: *at, p: *p },
            }
        }

        proptest! {
            #[test]
            fn prop_format_words_trim_and_join_invariants(
                raw_words in prop_vec(("\\PC{0,16}", any::<bool>()), 0..32),
                tokens in prop_vec("[a-zA-Z0-9]{1,8}", 1..20),
            ) {
                let words: Vec<Word> = raw_words.iter().map(|(t, j)| word(t, *j)).collect();
                let formatted = format_words(&words);
                prop_assert_eq!(formatted.as_str(), formatted.trim());

                let spaced: Vec<Word> = tokens.iter().map(|t| word(t, false)).collect();
                let spaced_out = format_words(&spaced);
                let split_tokens: Vec<&str> = spaced_out.split(' ').collect();
                let expected: Vec<&str> = tokens.iter().map(String::as_str).collect();
                prop_assert_eq!(split_tokens, expected);

                let joined: Vec<Word> = tokens.iter().map(|t| word(t, true)).collect();
                let joined_out = format_words(&joined);
                prop_assert!(!joined_out.contains(' '));
                prop_assert_eq!(joined_out, tokens.concat());
            }

            #[test]
            fn prop_collect_transcript_ignores_non_commit_and_replace_dominates(
                steps in prop_vec(step_strategy(), 0..32),
            ) {
                let all_events: Vec<Event> = steps.iter().map(to_event).collect();
                let filtered: Vec<Event> = all_events
                    .iter()
                    .filter(|e| matches!(e, Event::Commit(_) | Event::Replace(_)))
                    .cloned()
                    .collect();

                let full_out = collect_transcript(all_events.clone());
                let filtered_out = collect_transcript(filtered);
                prop_assert_eq!(&full_out, &filtered_out);

                if let Some(last_idx) = all_events
                    .iter()
                    .rposition(|e| matches!(e, Event::Replace(_)))
                {
                    prop_assert_eq!(
                        full_out,
                        collect_transcript(all_events[last_idx..].to_vec())
                    );
                }
            }

            #[test]
            fn prop_apply_events_chunked_equals_all_at_once(
                steps in prop_vec(step_strategy(), 0..32),
                split in 0_usize..32,
            ) {
                let events: Vec<Event> = steps.iter().map(to_event).collect();
                let split_at = split.min(events.len());
                let (left, right) = events.split_at(split_at);

                let mut words = Vec::new();
                apply_events(&mut words, left.iter().cloned());
                apply_events(&mut words, right.iter().cloned());

                let expected = collect_transcript(events);
                prop_assert_eq!(format_words(&words), expected);
            }
        }
    }
}
