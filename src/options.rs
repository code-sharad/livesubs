use clap::{Parser, ValueEnum};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Engine {
    Fish,
    Local,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Translator {
    Auto,
    Google,
    Local,
    None,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum TurnMode {
    Vad,
    Auto,
}

#[derive(Clone, Debug, Parser)]
#[command(
    version,
    about,
    after_help = "Run without arguments for desktop controls. Fish streams audio to Fish Audio. Auto and Google translation can send text to Google. For private captions use --stt local --translator none."
)]
pub struct Options {
    /// Run three sample captions without audio, models or credentials
    #[arg(long, conflicts_with = "stdin")]
    pub demo: bool,
    /// Print captions instead of opening a desktop overlay
    #[arg(long)]
    pub no_overlay: bool,
    /// Read 16 kHz mono signed little-endian PCM from standard input
    #[arg(long, conflicts_with = "sink")]
    pub stdin: bool,
    /// Capture this output device instead of the default
    #[arg(long)]
    pub sink: Option<String>,
    /// Choose local Whisper or Fish Audio streaming
    #[arg(long, value_enum, default_value = "fish")]
    pub stt: Engine,
    #[arg(long)]
    pub key_file: Option<PathBuf>,
    #[arg(long, default_value = "transcribe-stream-2")]
    pub model: String,
    #[arg(long, value_enum, default_value = "vad")]
    pub turn_mode: TurnMode,
    #[arg(long, default_value = "small")]
    pub local_model: String,
    #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u16).range(1..=256))]
    pub local_threads: u16,
    /// Minimum normalized audio level for local speech
    #[arg(long, default_value_t = 0.01, value_parser = threshold)]
    pub local_vad_threshold: f32,
    /// Maximum seconds of continuous local speech
    #[arg(long, default_value_t = 12.0, value_parser = utterance)]
    pub local_max_utterance: f32,
    #[arg(long, default_value_t = 700, value_parser = clap::value_parser!(u32).range(1..=60000))]
    pub silence_ms: u32,
    /// Spoken language code or auto
    #[arg(long, default_value = "auto")]
    pub src: String,
    /// Translation language code
    #[arg(long, default_value = "en")]
    pub dst: String,
    #[arg(long, value_enum, default_value = "auto")]
    pub translator: Translator,
    /// Seconds until captions disappear, zero keeps them visible
    #[arg(long, default_value_t = 6.0, value_parser = clear_delay)]
    pub clear_after: f32,
    #[arg(long, default_value_t = 22, value_parser = clap::value_parser!(u8).range(10..=64))]
    pub font_size: u8,
    /// Print original text above the translation in terminal output
    #[arg(long, overrides_with = "no_show_source")]
    pub show_source: bool,
    #[arg(long, hide = true)]
    pub no_show_source: bool,
    #[arg(long)]
    pub verbose: bool,
}

fn number(s: &str, min: f32, max: f32) -> Result<f32, String> {
    s.parse::<f32>()
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("expected a number from {min} to {max}"))
}
fn threshold(s: &str) -> Result<f32, String> {
    number(s, 0.0001, 1.)
}
fn utterance(s: &str) -> Result<f32, String> {
    number(s, 0.2, 120.)
}
fn clear_delay(s: &str) -> Result<f32, String> {
    number(s, 0., 86400.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unbounded_buffers_and_invalid_timeouts() {
        for (flag, value) in [
            ("--local-max-utterance", "inf"),
            ("--local-max-utterance", "0.01"),
            ("--clear-after", "NaN"),
            ("--local-vad-threshold", "0"),
            ("--local-threads", "0"),
        ] {
            assert!(Options::try_parse_from(["livesubs", flag, value]).is_err());
        }
    }
}
