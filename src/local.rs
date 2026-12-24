use crate::{
    audio::{Capture, Segmenter},
    options::Options,
    session::Transcript,
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{env, path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc,
};

/// Keep process handles beyond cancellation so the Python runtime can release its
/// resources when the last request pipe closes, even on Ctrl+C.
#[derive(Default)]
pub struct Workers(Vec<Child>);

impl Workers {
    pub async fn shutdown(self) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        for mut child in self.0 {
            if tokio::time::timeout_at(deadline, child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
            }
        }
    }
}

pub struct Model {
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

#[derive(Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub text: String,
    pub language: Option<String>,
    error: Option<String>,
    #[serde(default)]
    ready: bool,
}

impl Workers {
    pub async fn start(&mut self, args: &[&str]) -> Result<Model> {
        let venv = if cfg!(windows) {
            ".venv/Scripts/python.exe"
        } else {
            ".venv/bin/python"
        };
        let python = env::var_os("LIVESUBS_PYTHON").unwrap_or_else(|| {
            if Path::new(venv).is_file() {
                venv.into()
            } else {
                "python3".into()
            }
        });
        let mut child = Command::new(python)
            .args(["-u", "-c", include_str!("inference.py")])
            .args(args)
            .env_remove("FISH_API_KEY")
            .env_remove("FISH_AUDIO_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("Cannot launch the Python model worker. Check LIVESUBS_PYTHON.")?;
        let mut model = Model {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()).lines(),
        };
        self.0.push(child);
        if !model.read().await?.ready {
            bail!("Model did not signal readiness");
        }
        Ok(model)
    }
}

impl Model {
    async fn read(&mut self) -> Result<Reply> {
        let line = self
            .output
            .next_line()
            .await?
            .context("Model worker stopped unexpectedly")?;
        let reply: Reply =
            serde_json::from_str(&line).context("Invalid response from model worker")?;
        if let Some(error) = reply.error {
            bail!("Model worker failed: {error}");
        }
        Ok(reply)
    }

    pub async fn infer(&mut self, data: &[u8]) -> Result<Reply> {
        self.input.write_u32_le(data.len().try_into()?).await?;
        self.input.write_all(data).await?;
        self.input.flush().await?;
        self.read().await
    }
}

pub async fn listen(
    opts: &Options,
    workers: &mut Workers,
    tx: mpsc::Sender<Transcript>,
) -> Result<()> {
    let mut model = workers
        .start(&[
            "whisper",
            &opts.local_model,
            &opts.local_threads.to_string(),
            &opts.src,
        ])
        .await
        .context("Cannot load Whisper. Check the model and requirements-local.txt")?;
    let mut audio = Capture::open(opts).await?;
    eprintln!("Listening with local Whisper ({})", opts.local_model);
    let mut segmenter = Segmenter::new(
        opts.local_vad_threshold,
        opts.silence_ms,
        opts.local_max_utterance,
    );
    // Backpressure on finite files. For a live stream, bound the backlog on slow CPUs.
    let (send, mut recv) = mpsc::channel::<Vec<u8>>(2);
    let record = async move {
        while let Some(frame) = audio.next().await? {
            if let Some(phrase) = segmenter.push(frame) {
                if opts.stdin {
                    send.send(phrase).await?;
                } else if send.try_send(phrase).is_err() {
                    eprintln!(
                        "Whisper is behind real time. Try --local-model base. Skipping a phrase."
                    );
                }
            }
        }
        if let Some(last) = segmenter.flush() {
            send.send(last).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let transcribe = async move {
        let mut turn = 0;
        while let Some(bytes) = recv.recv().await {
            let reply = model.infer(&bytes).await?;
            turn += 1;
            tx.send(Transcript {
                text: reply.text,
                language: reply.language,
                turn,
                complete: true,
            })
            .await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::try_join!(record, transcribe)?;
    Ok(())
}
