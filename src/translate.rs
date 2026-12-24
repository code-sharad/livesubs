use crate::{
    local::{Model, Workers},
    options::{Engine, Options, Translator},
    session::Transcript,
};
use anyhow::{Context, Result, bail};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::Instant};

const ARGOS: &str = "models/ja_en";

// Fish labels each draft and final independently. Never reuse the previous
// turn's language when a new line is unlabelled or the speaker switches.
fn google_source<'a>(opts: &'a Options, line: &'a Transcript) -> &'a str {
    if opts.src != "auto" || opts.stt != Engine::Fish || opts.translator != Translator::Google {
        return &opts.src;
    }
    if line.language.as_deref() == Some("en") && mixed_with_english(line) {
        return "auto";
    }
    line.language
        .as_deref()
        .filter(|code| code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase()))
        .unwrap_or("auto")
}

// An English tag can describe a mixed-language turn. Translate the text
// when it contains letters from other scripts, even if Fish tagged it English.
fn mixed_with_english(line: &Transcript) -> bool {
    line.text.chars().any(|c| {
        matches!(c,
            '\u{0600}'..='\u{06ff}' | '\u{0900}'..='\u{097f}' |
            '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' |
            '\u{ac00}'..='\u{d7af}' | '\u{ff66}'..='\u{ff9d}'
        ) && c.is_alphabetic()
    })
}

pub fn needs_translation(opts: &Options, line: &Transcript) -> bool {
    opts.translator != Translator::None && google_source(opts, line) != opts.dst
}

pub struct Translation {
    local: Option<Model>,
    retry_google: Instant,
}

fn japanese(opts: &Options, line: &Transcript) -> bool {
    opts.src == "ja"
        || (opts.src == "auto"
            && (line.language.as_deref() == Some("ja")
                || line
                    .text
                    .chars()
                    .any(|c| matches!(c, 'ぁ'..='ヿ' | 'ㇰ'..='ㇿ' | 'ｦ'..='ﾟ'))))
}

impl Translation {
    pub async fn new(opts: &Options, workers: &mut Workers) -> Result<Self> {
        let local = match opts.translator {
            Translator::Local if opts.dst != "en" || !matches!(opts.src.as_str(),"ja"|"auto") =>
                bail!("Local translation supports Japanese to English. Use --src ja --dst en."),
            Translator::Local => Some(workers.start(&["argos", ARGOS]).await.context(
                "Cannot load the Japanese model. Run .venv/bin/python scripts/install_argos_ja_en.py")?),
            Translator::Auto if opts.dst == "en" && matches!(opts.src.as_str(), "auto" | "ja")
                && Path::new(ARGOS).join("model/model.bin").exists() => {
                match workers.start(&["argos", ARGOS]).await {
                    Ok(model) => Some(model),
                    Err(e) => { eprintln!("Local translation unavailable: {e}"); None }
                }
            }
            _ => None,
        };
        Ok(Self {
            local,
            retry_google: Instant::now(),
        })
    }

    /// Speculate only in the explicit cloud mode and respect its cooldown.
    pub fn prefetch_opening(
        &self,
        opts: &Options,
        line: &Transcript,
    ) -> Option<impl Future<Output = Option<String>> + use<>> {
        if opts.stt != Engine::Fish
            || opts.translator != Translator::Google
            || Instant::now() < self.retry_google
            || !needs_translation(opts, line)
        {
            return None;
        }
        let src = google_source(opts, line).to_owned();
        let dst = opts.dst.clone();
        let text = line.text.clone();
        Some(async move { google(&src, &dst, &text, "2").await.ok() })
    }

    pub async fn run(&mut self, opts: &Options, line: &Transcript, context: &str) -> String {
        let src = google_source(opts, line);
        if src == opts.dst || opts.translator == Translator::None {
            return String::new();
        }
        let allow_google = matches!(opts.translator, Translator::Auto | Translator::Google);
        let use_local = self.local.is_some() && japanese(opts, line);
        let order = if line.complete {
            [false, true]
        } else {
            [true, false]
        };
        for local in order {
            if local && use_local {
                match self
                    .local
                    .as_mut()
                    .unwrap()
                    .infer(line.text.as_bytes())
                    .await
                {
                    Ok(reply) if !reply.text.is_empty() => return reply.text,
                    Err(e) => eprintln!("Local translation failed: {e}"),
                    _ => {}
                }
            } else if !local && allow_google && Instant::now() >= self.retry_google {
                match google_with_context(src, &opts.dst, &line.text, context).await {
                    Ok(text) => return text,
                    Err(e) => {
                        eprintln!("Translation unavailable ({e}). Retrying after a minute.");
                        self.retry_google = Instant::now() + Duration::from_secs(60);
                    }
                }
            }
        }
        String::new()
    }
}

async fn google_with_context(src: &str, dst: &str, phrase: &str, context: &str) -> Result<String> {
    let context = context.trim();
    if !context.is_empty() {
        let input = format!("{context}\n{phrase}");
        if let Ok(translated) = google(src, dst, &input, "2").await
            && let Some(new_phrase) = translated_phrase(&translated)
        {
            return Ok(new_phrase.to_owned());
        }
    }
    google(src, dst, phrase, "8").await
}

// Google generally preserves the line boundary. Fall back to a plain request
// if it merges or splits lines, because replaying context would duplicate text.
fn translated_phrase(translation: &str) -> Option<&str> {
    let (context, phrase) = translation.split_once('\n')?;
    let phrase = phrase.trim();
    (!context.trim().is_empty() && !phrase.is_empty() && !phrase.contains('\n')).then_some(phrase)
}

async fn google(src: &str, dst: &str, source: &str, max_seconds: &str) -> Result<String> {
    // Feed text through stdin so private captions never appear in the process list.
    let mut curl = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            max_seconds,
            "--get",
            "https://translate.googleapis.com/translate_a/single?client=gtx&dt=t",
        ])
        .arg("--data-urlencode")
        .arg(format!("sl={src}"))
        .arg("--data-urlencode")
        .arg(format!("tl={dst}"))
        .args(["--data-urlencode", "q@-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Google translation needs curl")?;
    curl.stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .await?;
    let output = curl.wait_with_output().await?;
    if !output.status.success() {
        bail!("Google request failed");
    }
    decode_google(&output.stdout)
}

fn decode_google(data: &[u8]) -> Result<String> {
    let value: serde_json::Value = serde_json::from_slice(data)?;
    let result: String = value[0]
        .as_array()
        .context("Unexpected translation response")?
        .iter()
        .filter_map(|part| part[0].as_str())
        .collect();
    if result.trim().is_empty() {
        bail!("Empty translation");
    }
    Ok(result.trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[tokio::test]
    async fn fish_to_english_is_cloud_only_and_tracks_each_line() {
        let mut opts = Options::parse_from(["livesubs", "--stt", "fish", "--translator", "google"]);
        let mut workers = Workers::default();
        let mut translator = Translation::new(&opts, &mut workers).await.unwrap();
        assert!(translator.local.is_none());
        let mut line = Transcript {
            text: "Hello".into(),
            language: None,
            turn: 0,
            complete: true,
        };
        for (language, expected) in [
            (Some("ja"), "ja"),
            (Some("hi"), "hi"),
            (None, "auto"),
            (Some(""), "auto"),
            (Some("und"), "auto"),
            (Some("en"), "en"),
        ] {
            line.language = language.map(str::to_string);
            assert_eq!(google_source(&opts, &line), expected);
        }
        assert_eq!(translator.run(&opts, &line, "").await, "");
        opts.dst = "es".into();
        assert!(needs_translation(&opts, &line));
        opts.dst = "en".into();
        line.text = "Next, आज मौसम अच्छा है।".into();
        assert!(needs_translation(&opts, &line));
        assert_eq!(google_source(&opts, &line), "auto");
        opts.src = "fr".into();
        assert_eq!(google_source(&opts, &line), "fr");
    }
    #[test]
    fn skips_context_only_when_the_translation_preserves_the_boundary() {
        assert_eq!(
            translated_phrase("Previous words.\nNext phrase."),
            Some("Next phrase.")
        );
        assert_eq!(translated_phrase("Combined into one sentence."), None);
        assert_eq!(
            translated_phrase("Previous words.\nNext phrase.\nExtra line."),
            None
        );
    }
    #[test]
    fn handles_multiple_google_segments() {
        assert_eq!(
            decode_google(br#"[[["Good "],["morning."]]]"#).unwrap(),
            "Good morning."
        );
        assert!(decode_google(b"[]").is_err());
    }
}
