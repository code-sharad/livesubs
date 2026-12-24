//! Output capture is the only part of the speech pipeline tied to the desktop OS.
use crate::options::Options;
use anyhow::{Context, Result, bail};
use std::{collections::VecDeque, process::Stdio};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
};

pub const RATE: u32 = 16000;
const FRAME_MS: u32 = 40;
pub const BYTES: usize = (RATE * FRAME_MS / 1000 * 2) as usize;
const MIN_SPEECH: usize = 200 / FRAME_MS as usize;

pub struct Capture {
    reader: Box<dyn AsyncRead + Unpin + Send>,
    child: Option<Child>,
}

impl Capture {
    pub async fn open(opts: &Options) -> Result<Self> {
        if opts.stdin {
            return Ok(Self {
                reader: Box::new(tokio::io::stdin()),
                child: None,
            });
        }
        if !cfg!(target_os = "linux") {
            bail!("System capture currently requires Linux. Use --stdin to supply raw PCM.");
        }
        let sink = match &opts.sink {
            Some(name) => name.clone(),
            None => {
                let output = Command::new("pactl")
                    .arg("get-default-sink")
                    .kill_on_drop(true)
                    .output()
                    .await
                    .context("Install pactl and parec to capture system audio")?;
                let name = String::from_utf8(output.stdout)?.trim().to_string();
                if !output.status.success() || name.is_empty() {
                    bail!("No default output. Check pactl list short sinks or choose --sink.");
                }
                name
            }
        };
        let monitor = if sink.ends_with(".monitor") {
            sink
        } else {
            format!("{sink}.monitor")
        };
        if opts.verbose {
            eprintln!("Capturing {monitor}");
        }
        let mut child = Command::new("parec")
            .args([format!("--device={monitor}"), format!("--rate={RATE}")])
            .args([
                "--format=s16le",
                "--channels=1",
                "--raw",
                "--latency-msec=60",
                "--process-time-msec=20",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("Could not launch parec. Install the PulseAudio command line tools.")?;
        Ok(Self {
            reader: Box::new(child.stdout.take().unwrap()),
            child: Some(child),
        })
    }

    pub async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        let mut frame = vec![0; BYTES];
        let mut n = 0;
        while n < BYTES {
            let bytes = self.reader.read(&mut frame[n..]).await?;
            if bytes == 0 {
                if let Some(child) = &mut self.child {
                    bail!(
                        "Audio capture stopped ({}). Check the selected output.",
                        child.wait().await?
                    );
                }
                if !n.is_multiple_of(2) {
                    bail!("Truncated 16-bit sample on stdin");
                }
                frame.truncate(n);
                break;
            }
            n += bytes;
        }
        Ok((n > 0).then_some(frame))
    }
}

fn level(frame: &[u8]) -> f32 {
    let (samples, _) = frame.as_chunks::<2>();
    let count = samples.len().max(1);
    let sum = samples
        .iter()
        .map(|&sample| (i16::from_le_bytes(sample) as f64).powi(2))
        .sum::<f64>();
    (sum / count as f64).sqrt() as f32 / 32768.
}

pub struct Segmenter {
    threshold: f32,
    pause: usize,
    limit: usize,
    lead: VecDeque<Vec<u8>>,
    audio: Vec<u8>,
    spoken: usize,
    quiet: usize,
}

impl Segmenter {
    pub fn new(threshold: f32, silence_ms: u32, seconds: f32) -> Self {
        Self {
            threshold,
            pause: silence_ms.div_ceil(FRAME_MS) as usize,
            limit: ((seconds * 1000. / FRAME_MS as f32).round() as usize).max(MIN_SPEECH),
            lead: VecDeque::new(),
            audio: vec![],
            spoken: 0,
            quiet: 0,
        }
    }

    pub fn push(&mut self, frame: Vec<u8>) -> Option<Vec<u8>> {
        let voice = level(&frame) >= self.threshold;
        if !voice && self.audio.is_empty() {
            self.lead.push_back(frame);
            if self.lead.len() > MIN_SPEECH.min(self.limit - MIN_SPEECH) {
                self.lead.pop_front();
            }
            return None;
        }
        for chunk in self.lead.drain(..) {
            self.audio.extend(chunk);
        }
        self.audio.extend(frame);
        if voice {
            self.spoken += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        if self.quiet >= self.pause || self.audio.len() >= self.limit * BYTES {
            self.flush()
        } else {
            None
        }
    }

    pub fn flush(&mut self) -> Option<Vec<u8>> {
        let enough = self.spoken >= MIN_SPEECH;
        self.spoken = 0;
        self.quiet = 0;
        let audio = std::mem::take(&mut self.audio);
        enough.then_some(audio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn speech() -> Vec<u8> {
        4096i16.to_le_bytes().repeat(BYTES / 2)
    }
    #[test]
    fn pcm_is_signed_little_endian() {
        assert_eq!(level(&[]), 0.);
        assert_eq!(level(&speech()), 0.125);
        assert_eq!(level(&[0, 128]), 1.);
    }
    #[test]
    fn pause_keeps_only_recent_lead_in() {
        let mut s = Segmenter::new(0.01, 80, 12.);
        for _ in 0..100 {
            assert!(s.push(vec![0; BYTES]).is_none());
        }
        for _ in 0..5 {
            assert!(s.push(speech()).is_none());
        }
        assert!(s.push(vec![0; BYTES]).is_none());
        assert_eq!(s.push(vec![0; BYTES]).unwrap().len(), 12 * BYTES);
        assert!(s.flush().is_none());
    }
    #[test]
    fn clicks_do_not_accumulate_across_pauses() {
        let mut s = Segmenter::new(0.01, 40, 12.);
        for _ in 0..50 {
            assert!(s.push(speech()).is_none());
            assert!(s.push(vec![0; BYTES]).is_none());
        }
        assert!(s.flush().is_none());
    }
    #[test]
    fn bounded_continuous_speech_and_eof() {
        let mut s = Segmenter::new(0.01, 700, 0.24);
        for _ in 0..5 {
            assert!(s.push(speech()).is_none());
        }
        assert_eq!(s.push(speech()).unwrap().len(), 6 * BYTES);
        for _ in 0..5 {
            assert!(s.push(speech()).is_none());
        }
        assert_eq!(s.flush().unwrap().len(), 5 * BYTES);
    }
}
