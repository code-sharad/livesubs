//! One session owns the audio source, model processes, translation and caption timer.
use crate::{
    fish, local,
    options::{Engine, Options},
    translate::{Translation, needs_translation},
};
use anyhow::Result;
use std::time::Duration;
use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, sleep, sleep_until},
};

#[derive(Clone, Debug)]
pub struct Transcript {
    pub text: String,
    pub language: Option<String>,
    pub turn: u64,
    pub complete: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caption {
    pub original: Option<String>,
    pub main: String,
}

impl Caption {
    fn new(source: &str, translated: &str, bilingual: bool) -> Self {
        let distinct = !translated.is_empty() && translated != source;
        Self {
            original: (bilingual && distinct).then(|| source.to_owned()),
            main: if distinct { translated } else { source }.to_owned(),
        }
    }
}

fn clean(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some((before, tag)) = rest.split_once("<|") {
        let Some((_, after)) = tag.split_once("|>") else {
            break;
        };
        result.push_str(before);
        rest = after;
    }
    result.push_str(rest);
    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn run(
    opts: Options,
    stop: oneshot::Receiver<()>,
    display: impl FnMut(Option<Caption>),
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let mut workers = local::Workers::default();
        let result = tokio::select! {
            result = captions(&opts, &mut workers, display) => result,
            _ = stop => Ok(()),
            _ = interrupt() => Ok(()),
        };
        workers.shutdown().await;
        result
    });
    // A pipe can remain open without writing. Tokio's stdin reader blocks a
    // helper thread in that case, so cancellation must not wait for more input.
    runtime.shutdown_timeout(Duration::from_millis(200));
    result
}

async fn interrupt() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {},
                _ = term.recv() => {},
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn captions(
    opts: &Options,
    workers: &mut local::Workers,
    mut display: impl FnMut(Option<Caption>),
) -> Result<()> {
    if opts.demo {
        for (source, translation) in [
            (
                "こんにちは、今日はいい天気ですね。",
                "Hello, the weather is nice today.",
            ),
            (
                "この映画はとても面白いです。",
                "This movie is very interesting.",
            ),
            (
                "字幕が画面の下に表示されていますか？",
                "Can you see the subtitles at the bottom of your screen?",
            ),
        ] {
            display(Some(Caption::new(source, translation, opts.show_source)));
            sleep(Duration::from_millis(2400)).await;
        }
        return Ok(());
    }
    let mut translator = Translation::new(opts, workers).await?;
    let (tx, rx) = mpsc::channel(32);
    let capture = async {
        match opts.stt {
            Engine::Fish => fish::listen(opts, tx).await,
            Engine::Local => local::listen(opts, workers, tx).await,
        }
    };
    let (show, mut output) = mpsc::channel(4);
    let pipeline = translate_lines(opts, rx, &mut translator, show);
    let present = async move {
        let mut deadline = None;
        let mut last = None;
        loop {
            tokio::select! {
                caption = output.recv() => {
                    let Some(caption) = caption else {
                        // A short file can yield its only caption at EOF.
                        if opts.stdin && !opts.no_overlay && last.is_some() {
                            sleep(Duration::from_millis(2400)).await;
                        }
                        break;
                    };
                    if last.as_ref() != Some(&caption) {
                        display(Some(caption.clone()));
                        last = Some(caption);
                    }
                    if opts.clear_after > 0. {
                        deadline = Some(Instant::now()+Duration::from_secs_f32(opts.clear_after));
                    }
                }
                _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    display(None);
                    deadline = None;
                    last = None;
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::try_join!(capture, pipeline, present)?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CaptionChange {
    Replace(Vec<String>),
    Append(Vec<String>),
}

impl CaptionChange {
    fn text(&self) -> String {
        match self {
            Self::Replace(words) | Self::Append(words) => words.join(" "),
        }
    }
}

fn uses_character_boundaries(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, 'ぁ'..='ヿ' | 'ㇰ'..='ㇿ' | '㐀'..='䶿' | '一'..='鿿' | 'ｦ'..='ﾟ'))
}

/// Turns full ASR hypotheses into append-only translation work. Drafts translate
/// only unseen source suffixes; committed turns replace the caption once.
#[derive(Default)]
struct StableCaption {
    turn: Option<u64>,
    raw: Vec<String>,
    published_source_units: usize,
    prepared_source_units: usize,
    character_based: bool,
    pending: Vec<String>,
    visible: String,
}

impl StableCaption {
    fn prepare(&mut self, turn: u64, complete: bool, text: &str) -> Option<CaptionChange> {
        if self.turn != Some(turn) {
            self.turn = Some(turn);
            self.raw.clear();
            self.published_source_units = 0;
            self.prepared_source_units = 0;
            self.character_based = false;
            self.pending.clear();
            self.visible.clear();
        }
        if !self.character_based && self.visible.is_empty() && uses_character_boundaries(text) {
            self.character_based = true;
            self.raw.clear();
        }
        if self.character_based {
            return self.prepare_character_draft(complete, text);
        }
        let next: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        if next.is_empty() {
            return None;
        }
        self.prepared_source_units = next.len();
        if complete {
            self.raw = next.clone();
            self.pending.clear();
            return Some(CaptionChange::Replace(next));
        }
        if self.raw.is_empty() {
            self.raw = next.clone();
            self.pending = next.clone();
            return (next.len() >= 3).then_some(CaptionChange::Replace(next));
        }

        let same = |a: &str, b: &str| a == b || a.to_lowercase() == b.to_lowercase();
        let previous_len = self.raw.len();
        let common = self
            .raw
            .iter()
            .zip(&next)
            .take_while(|(a, b)| same(a, b))
            .count();
        self.raw = next.clone();

        if common == previous_len {
            self.pending.extend(next[previous_len..].iter().cloned());
        } else if common >= self.published_source_units {
            // Replace revised words that were queued but never shown.
            self.pending = next[self.published_source_units..].to_vec();
        } else {
            // The recognizer revised published speech. Keep that caption stable
            // and discard unshown words from the superseded hypothesis.
            self.pending.clear();
        }
        if self.pending.is_empty() || self.visible.is_empty() && self.pending.len() < 3 {
            return None;
        }
        let words = self.pending.clone();
        if self.visible.is_empty() {
            Some(CaptionChange::Replace(words))
        } else {
            Some(CaptionChange::Append(words))
        }
    }

    // Japanese and Chinese normally omit spaces. Compare characters across
    // successive drafts and translate only the newly stable phrase.
    fn prepare_character_draft(&mut self, complete: bool, text: &str) -> Option<CaptionChange> {
        let next: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        let stable_end = self
            .raw
            .iter()
            .zip(&next)
            .take_while(|(a, b)| a == b)
            .count();
        self.raw = next;
        if complete {
            self.prepared_source_units = self.raw.len();
            return Some(CaptionChange::Replace(vec![text.to_owned()]));
        }
        let from = self.published_source_units;
        if stable_end <= from {
            return None;
        }
        let stable = &self.raw[from..stable_end];
        let end = Self::phrase_end(stable, from == 0)?;
        self.prepared_source_units = from + end;
        let phrase = stable[..end].concat();
        if self.visible.is_empty() {
            Some(CaptionChange::Replace(vec![phrase]))
        } else {
            Some(CaptionChange::Append(vec![phrase]))
        }
    }

    fn phrase_end(stable: &[String], opening: bool) -> Option<usize> {
        // Prefer punctuation that closes a sentence. A slower speaker can go
        // several seconds without it, so also allow a longer stable fragment.
        // Start with one short, confirmed phrase. Later updates use more
        // context to avoid choppy translations throughout a long turn.
        let min_fragment = if opening { 8 } else { 22 };
        let min_sentence_chars = if opening { 4 } else { 7 };
        stable
            .iter()
            .enumerate()
            .rfind(|(i, c)| {
                *i >= min_sentence_chars && matches!(c.as_str(), "。" | "！" | "？" | "!" | "?")
            })
            .map(|(i, _)| i + 1)
            .or_else(|| {
                if stable.len() < 12 {
                    return None;
                }
                stable
                    .iter()
                    .enumerate()
                    .rfind(|(i, c)| *i >= 11 && matches!(c.as_str(), "、" | "，" | "；" | " "))
                    .map(|(i, _)| i + 1)
            })
            .or_else(|| (stable.len() >= min_fragment).then_some(stable.len()))
    }

    fn opening_candidate(&self) -> Option<String> {
        if !self.character_based || self.published_source_units != 0 {
            return None;
        }
        let end = Self::phrase_end(&self.raw, true)?;
        let phrase = self.raw[..end].concat();
        // Fish marks unfinished drafts with an ellipsis. If the last few
        // characters follow a possessive particle, translate the noun phrase
        // ahead of that incomplete continuation.
        let phrase = phrase
            .strip_suffix('…')
            .and_then(|text| text.rsplit_once('の'))
            .filter(|(prefix, tail)| prefix.chars().count() >= 8 && tail.chars().count() <= 3)
            .map_or(phrase.as_str(), |(prefix, _)| prefix);
        Some(opening_key(phrase).to_owned())
    }

    fn apply(&mut self, change: &CaptionChange, text: &str) {
        match change {
            CaptionChange::Replace(_) => self.visible = text.to_owned(),
            CaptionChange::Append(_) => {
                if !text.is_empty() {
                    if !self.visible.is_empty() {
                        self.visible.push(' ');
                    }
                    self.visible.push_str(text);
                }
            }
        }
        self.published_source_units = self.prepared_source_units;
        self.pending.clear();
    }
}

// ASR may change a trailing full stop into a continuation. The phrase
// itself must still match exactly before its prefetched translation is used.
fn opening_key(text: &str) -> &str {
    let text = text.trim_end_matches('。').trim_end();
    text.strip_suffix('の').unwrap_or(text)
}

async fn translate_lines(
    opts: &Options,
    mut lines: mpsc::Receiver<Transcript>,
    translator: &mut Translation,
    show: mpsc::Sender<Caption>,
) -> Result<()> {
    let mut next_draft = Instant::now();
    let mut pending = None;
    let mut stable = StableCaption::default();
    let mut opening = tokio::task::JoinSet::new();
    let mut opening_request: Option<(u64, String, tokio::task::Id)> = None;
    let mut next_prefetch = Instant::now();
    loop {
        let mut line = match pending.take() {
            Some(next) => next,
            None => match lines.recv().await {
                Some(next) => next,
                None => break,
            },
        };
        line.text = clean(&line.text);
        if line.text.is_empty() {
            continue;
        }
        if opts.verbose && line.complete {
            eprintln!("Turn {}: {}", line.turn, line.text);
        }
        let Some(change) = stable.prepare(line.turn, line.complete, &line.text) else {
            let candidate = stable.opening_candidate().map(|text| (line.turn, text));
            if candidate.as_ref().map(|(turn, text)| (*turn, text))
                != opening_request
                    .as_ref()
                    .map(|(turn, text, _)| (*turn, text))
            {
                opening.abort_all();
                while opening.try_join_next().is_some() {}
                opening_request = None;
                if let Some((turn, text)) = candidate
                    && Instant::now() >= next_prefetch
                {
                    let mut request = line.clone();
                    request.text.clone_from(&text);
                    if let Some(translation) = translator.prefetch_opening(opts, &request) {
                        let task = opening.spawn(translation);
                        opening_request = Some((turn, text, task.id()));
                        next_prefetch = Instant::now() + Duration::from_millis(400);
                    }
                }
            }
            continue;
        };
        let source = change.text();
        let confirmed_opening = opening_request.take().and_then(|(turn, text, id)| {
            (!line.complete && turn == line.turn && text == opening_key(&source)).then_some(id)
        });
        if confirmed_opening.is_none() {
            opening.abort_all();
        }
        // Previously shown speech can disambiguate the new phrase. Only send a
        // short window, and never publish its translation a second time.
        let context = if stable.character_based && !line.complete {
            let end = stable.published_source_units.min(stable.raw.len());
            stable.raw[end.saturating_sub(64)..end].concat()
        } else {
            String::new()
        };
        let mut request = line.clone();
        request.text.clone_from(&source);
        let direct = !needs_translation(opts, &request);
        // One-word cloud translations lack context and read poorly. Keep a short
        // suffix pending until there are four words; English stays immediate.
        if !direct
            && !line.complete
            && !stable.character_based
            && matches!(&change, CaptionChange::Append(words) if words.len() < 4)
        {
            continue;
        }
        // Throttle partial network requests, but let a final line interrupt the wait.
        if !direct && !line.complete && Instant::now() < next_draft {
            tokio::select! {
                Some(newer) = lines.recv() => { pending = Some(newer); continue; }
                _ = sleep_until(next_draft) => {}
            }
        }
        if !direct && !line.complete {
            next_draft = Instant::now() + Duration::from_millis(800);
        }
        let translated = if direct {
            String::new()
        } else if line.complete {
            translator.run(opts, &request, &context).await
        } else {
            let translated = {
                let translation = async {
                    if let Some(expected) = confirmed_opening {
                        while let Some(result) = opening.join_next_with_id().await {
                            if let Ok((id, text)) = result
                                && id == expected
                            {
                                if let Some(text) = text {
                                    if opts.verbose {
                                        eprintln!("Used early translation for turn {}", line.turn);
                                    }
                                    return text;
                                }
                                break;
                            }
                        }
                    }
                    translator.run(opts, &request, &context).await
                };
                tokio::pin!(translation);
                loop {
                    tokio::select! {
                        biased;
                        Some(newer) = lines.recv() => {
                            let superseded = newer.turn != line.turn || newer.complete;
                            pending = Some(newer);
                            if superseded {
                                break None;
                            }
                        }
                        text = &mut translation => break Some(text),
                    }
                }
            };
            let Some(translated) = translated else {
                opening.abort_all();
                // Drop the obsolete request immediately so it cannot hold up
                // a final result or the first caption of the next turn.
                continue;
            };
            translated
        };
        let text = if translated.is_empty() {
            source.as_str()
        } else {
            translated.as_str()
        };
        stable.apply(&change, text);
        let original =
            (opts.show_source && !translated.is_empty() && translated != source).then_some(source);
        let main = stable.visible.clone();
        show.send(Caption { original, main }).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[tokio::test]
    #[ignore = "sends fixed sample sentences to Google Translate"]
    async fn multilingual_cloud_captions() {
        let opts = Options::parse_from([
            "livesubs",
            "--stt",
            "fish",
            "--translator",
            "google",
            "--show-source",
        ]);
        let mut workers = local::Workers::default();
        let mut translator = Translation::new(&opts, &mut workers).await.unwrap();
        let (input, lines) = mpsc::channel(4);
        let (show, mut output) = mpsc::channel(4);
        let examples = [
            (Some("ja"), "今日はいい天気ですね。"),
            (Some("hi"), "आज मौसम अच्छा है।"),
            (None, "今日の天気はどうですか？"),
            (Some("en"), "Already in English."),
        ];
        for (turn, (lang, text)) in examples.iter().enumerate() {
            input
                .send(Transcript {
                    text: text.to_string(),
                    language: lang.map(String::from),
                    turn: turn as u64,
                    complete: true,
                })
                .await
                .unwrap();
        }
        drop(input);
        translate_lines(&opts, lines, &mut translator, show)
            .await
            .unwrap();
        for (lang, text) in examples {
            let caption = output.recv().await.unwrap();
            if lang == Some("en") {
                assert_eq!(caption.main, text);
                assert!(caption.original.is_none());
            } else {
                assert_eq!(caption.original.as_deref(), Some(text));
                assert!(
                    caption.main.to_lowercase().contains("weather"),
                    "{caption:?}"
                );
            }
        }
    }
    #[tokio::test]
    async fn live_drafts_append_without_repainting_alternative_hypotheses() {
        let opts = Options::parse_from(["livesubs", "--stt", "fish", "--translator", "none"]);
        let mut workers = local::Workers::default();
        let mut translator = Translation::new(&opts, &mut workers).await.unwrap();
        let (input, lines) = mpsc::channel(8);
        let (show, mut output) = mpsc::channel(8);
        // These revisions come from the real YouTube code-switching trace.
        let drafts = [
            "My belief says, I should do it.",
            "My belief says, I will do it.",
            "My belief says, I will do it. Now I will double it.",
            "My belief says, I will do it. Now I will double it. And this is a belief, I don't know from where.",
            "My belief says, I will do it. Now I will double it. And this is a belief, I don't know where it comes from, but actually many people...",
        ];
        for (index, text) in drafts.iter().enumerate() {
            input
                .send(Transcript {
                    text: (*text).into(),
                    language: Some("en".into()),
                    turn: 7,
                    complete: index + 1 == drafts.len(),
                })
                .await
                .unwrap();
        }
        drop(input);
        translate_lines(&opts, lines, &mut translator, show)
            .await
            .unwrap();
        let mut captions = Vec::new();
        while let Some(caption) = output.recv().await {
            captions.push(caption.main);
        }
        assert!(captions.len() < drafts.len());
        for pair in captions[..captions.len() - 1].windows(2) {
            let previous: Vec<_> = pair[0].split_whitespace().collect();
            let next: Vec<_> = pair[1].split_whitespace().collect();
            let frozen = previous.len().saturating_sub(3);
            assert_eq!(
                &previous[..frozen],
                &next[..frozen],
                "stable words changed: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }
        assert!(captions[0].contains("should do it"));
        assert!(captions[1].contains("should do it"));
        assert_eq!(captions.last().unwrap(), drafts.last().unwrap());
    }

    #[test]
    fn draft_changes_translate_only_new_suffixes_and_keep_stale_suffixes() {
        let mut stable = StableCaption::default();
        assert_eq!(stable.prepare(0, false, "right of"), None);
        let initial = stable.prepare(0, false, "Right of owner.").unwrap();
        assert_eq!(
            initial,
            CaptionChange::Replace(vec!["right".into(), "of".into(), "owner.".into()])
        );
        stable.apply(&initial, "right of owner.");
        let append = stable
            .prepare(0, false, "Right of owner. मेरा belief")
            .unwrap();
        assert_eq!(
            append,
            CaptionChange::Append(vec!["मेरा".into(), "belief".into()])
        );
        // Do not apply this one, simulating a stale network answer. The next
        // draft must carry both unseen words rather than dropping the first.
        let next = stable
            .prepare(0, false, "Right of owner. मेरा belief ये है")
            .unwrap();
        assert_eq!(
            next,
            CaptionChange::Append(vec!["मेरा".into(), "belief".into(), "ये".into(), "है".into()])
        );
    }

    #[test]
    fn prefetch_candidate_survives_punctuation_but_needs_identical_confirmed_words() {
        let mut caption = StableCaption::default();
        assert!(
            caption
                .prepare(0, false, "行う、えー、災害対応。")
                .is_none()
        );
        let candidate = caption.opening_candidate().unwrap();
        let confirmed = caption
            .prepare(0, false, "行う、えー、災害対応の指揮。")
            .unwrap();
        assert_eq!(opening_key(&confirmed.text()), candidate);

        let mut caption = StableCaption::default();
        assert!(
            caption
                .prepare(0, false, "来年度の計画を開始する。")
                .is_none()
        );
        let stale = caption.opening_candidate();
        assert!(
            caption
                .prepare(0, false, "来年度の計画は延期される。")
                .is_none()
        );
        assert_ne!(caption.opening_candidate(), stale);

        let mut caption = StableCaption::default();
        assert!(
            caption
                .prepare(0, false, "行う、えー、災害対応のし…")
                .is_none()
        );
        let candidate = caption.opening_candidate().unwrap();
        let confirmed = caption
            .prepare(0, false, "行う、えー、災害対応の司令塔。")
            .unwrap();
        assert_eq!(opening_key(&confirmed.text()), candidate);
    }

    #[test]
    fn short_japanese_opening_waits_for_confirmation_once() {
        let mut caption = StableCaption::default();
        assert!(caption.prepare(0, false, "行う。").is_none());
        assert!(caption.prepare(0, false, "行う。").is_none());
        assert!(caption.prepare(0, false, "すぐ行う。").is_none());
        let opening = caption.prepare(0, false, "すぐ行う。次は").unwrap();
        assert_eq!(opening.text(), "すぐ行う。");
        caption.apply(&opening, "Do it now.");
        assert!(caption.prepare(0, false, "すぐ行う。次はここ。").is_none());
        assert!(caption.prepare(0, false, "すぐ行う。次はここ。").is_none());
    }

    #[test]
    fn first_japanese_phrase_can_appear_before_a_sentence_ends() {
        let mut caption = StableCaption::default();
        let first = "国民の皆様の暮らしを守るため";
        assert!(caption.prepare(0, false, first).is_none());
        let next = format!("{first}の施策を進めます");
        assert_eq!(caption.prepare(0, false, &next).unwrap().text(), first);
    }

    #[test]
    fn japanese_drafts_advance_without_spaces_or_repeating_a_published_phrase() {
        let mut stable = StableCaption::default();
        let first = "災害対応の司令塔となる防災庁を設置します。";
        assert!(stable.prepare(0, false, first).is_none());
        let next = format!("{first}さまざまな施策を進めます。");
        let initial = stable.prepare(0, false, &next).unwrap();
        assert_eq!(initial.text(), first);
        stable.apply(&initial, "We will establish a disaster response agency.");
        let expanded = format!("{next}また、新たな法案についても議論します。");
        let append = stable.prepare(0, false, &expanded).unwrap();
        assert!(matches!(append, CaptionChange::Append(_)));
        assert_eq!(append.text(), "さまざまな施策を進めます。");
        let final_caption = stable.prepare(0, true, &expanded).unwrap();
        assert_eq!(final_caption.text(), expanded);
    }

    #[test]
    fn draft_revision_replaces_words_still_waiting_for_translation() {
        let mut stable = StableCaption::default();
        let initial = stable.prepare(0, false, "We were thinking").unwrap();
        stable.apply(&initial, "We were thinking");
        assert!(
            stable
                .prepare(0, false, "We were thinking it might")
                .is_some()
        );
        let revised = stable
            .prepare(0, false, "We were thinking we could go")
            .unwrap();
        assert_eq!(revised.text(), "we could go");
    }

    #[tokio::test]
    async fn alternative_draft_hypotheses_do_not_duplicate_final_text() {
        let opts = Options::parse_from(["livesubs", "--stt", "fish", "--translator", "none"]);
        let mut workers = local::Workers::default();
        let mut translator = Translation::new(&opts, &mut workers).await.unwrap();
        let (input, lines) = mpsc::channel(8);
        let (show, mut output) = mpsc::channel(8);
        let drafts = [
            "right of",
            "Right of owner.",
            "Right of owner. मेरा belief",
            "right of owner. मेरा belief ये है",
            "मेरा belief ये कहता है, मैं तो कर दूँ।",
            "मेरा belief ये कहता है, मैं तो कर दूँ। अब मैं इसे double करूँगा।",
        ];
        for (index, text) in drafts.iter().enumerate() {
            input
                .send(Transcript {
                    text: (*text).into(),
                    language: Some("hi".into()),
                    turn: 0,
                    complete: index + 1 == drafts.len(),
                })
                .await
                .unwrap();
        }
        drop(input);
        translate_lines(&opts, lines, &mut translator, show)
            .await
            .unwrap();
        let mut captions = Vec::new();
        while let Some(caption) = output.recv().await {
            captions.push(caption.main);
        }
        for pair in captions[..captions.len() - 1].windows(2) {
            let previous: Vec<_> = pair[0].split_whitespace().collect();
            let next: Vec<_> = pair[1].split_whitespace().collect();
            let frozen = previous.len().saturating_sub(3);
            assert_eq!(
                &previous[..frozen],
                &next[..frozen],
                "stable words changed: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }
        assert_eq!(captions.last().unwrap(), drafts.last().unwrap());
    }

    #[test]
    fn speech_tags_are_removed_without_damaging_multilingual_text() {
        assert_eq!(
            clean(" <|speaker:0|> ありがとう\n  hello  "),
            "ありがとう hello"
        );
        assert_eq!(clean("a <| unfinished"), "a <| unfinished");
    }
    #[test]
    fn original_is_visible_if_translation_fails_or_is_disabled() {
        let c = Caption::new("Hallo", "", false);
        assert_eq!(c.main, "Hallo");
        assert!(c.original.is_none());
        assert!(Caption::new("hello", "hello", true).original.is_none());
        assert_eq!(
            Caption::new("Hallo", "Hello", true).original.as_deref(),
            Some("Hallo")
        );
    }
}
