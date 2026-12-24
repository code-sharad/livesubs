//! Fish realtime ASR. Only start capture after the server accepts the session.
use crate::{
    audio::{Capture, RATE},
    options::{Options, TurnMode},
    session::Transcript,
};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{env, fs, time::Duration};
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest},
};

const ENDPOINT: &str = "wss://api.fish.audio/v1/asr/realtime";
const NAMES: [&str; 2] = ["FISH_API_KEY", "FISH_AUDIO_API_KEY"];

fn parse_key(contents: &str) -> Option<String> {
    contents.lines().find_map(|raw| {
        let line = raw.trim();
        if line.starts_with('#') || line.is_empty() {
            return None;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim();
        let value = match line.split_once('=') {
            Some((name, value)) if NAMES.contains(&name.trim()) => value.trim(),
            Some(_) => return None,
            None => line,
        };
        let value = value.trim_matches(['\'', '"']).trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

fn credentials(opts: &Options) -> Result<String> {
    if let Some(path) = &opts.key_file {
        return parse_key(&fs::read_to_string(path).context("Cannot read --key-file")?)
            .context("No Fish key in --key-file");
    }
    for name in NAMES {
        if let Ok(value) = env::var(name)
            && !value.trim().is_empty()
        {
            return Ok(value.trim().to_string());
        }
    }
    if let Some(home) = env::home_dir() {
        for name in ["livesubs.env", "fish-subtitles.env", "fish-audio.env"] {
            if let Ok(data) = fs::read_to_string(home.join(".config").join(name))
                && let Some(key) = parse_key(&data)
            {
                return Ok(key);
            }
        }
    }
    bail!("Set FISH_API_KEY or use --stt local --translator none for private subtitles.")
}

fn config(opts: &Options) -> serde_json::Value {
    let detection = match opts.turn_mode {
        TurnMode::Auto => json!({"mode":"auto","eager":true}),
        TurnMode::Vad => json!({"mode":"vad","silence_timeout_ms":opts.silence_ms.max(300)}),
    };
    let mut value = json!({
        "type": "config",
        "audio":{"format":"pcm_s16le","sample_rate":RATE,"channels":1},
        "turn_detection":detection,
        "results":{"drafts":true,"diarize":false,"tag_audio_events":false,"verbatim":false}
    });
    if opts.src != "auto" {
        value["language_hints"] = json!([opts.src]);
    }
    value
}

#[derive(Serialize)]
struct Audio<'a> {
    r#type: &'static str,
    #[serde(with = "serde_bytes")]
    data: &'a [u8],
}

#[derive(Deserialize)]
struct Event {
    r#type: String,
    text: Option<String>,
    language_code: Option<String>,
    turn_index: Option<u64>,
    recoverable: Option<bool>,
    error_type: Option<String>,
}

fn packet(value: &impl Serialize) -> Result<Message> {
    Ok(Message::Binary(rmp_serde::to_vec_named(value)?.into()))
}

async fn exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut socket: tokio_tungstenite::WebSocketStream<S>,
    opts: &Options,
    ready: tokio::sync::oneshot::Sender<()>,
    mut frames: mpsc::Receiver<Vec<u8>>,
    tx: &mpsc::Sender<Transcript>,
) -> Result<()> {
    socket.send(packet(&config(opts))?).await?;
    let mut start = Some(ready);
    let mut done = false;
    let mut turn = 0;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
    heartbeat.tick().await;
    let mut waiting = false;
    loop {
        let data = tokio::select! {
            _ = heartbeat.tick() => {
                if waiting || start.is_some() || done { return Err(Error::ConnectionClosed.into()); }
                socket.send(Message::Ping(Default::default())).await?;
                waiting = true;
                continue;
            }
            chunk = frames.recv(), if !done && start.is_none() => {
                if let Some(data) = chunk {
                    socket.send(packet(&Audio {r#type:"audio", data:&data})?).await?;
                } else {
                    done = true;
                    socket.send(packet(&json!({"type":"audio_done"}))?).await?;
                }
                continue;
            }
            incoming = socket.next() => {
                waiting = false;
                match incoming.ok_or(Error::ConnectionClosed)?? {
                    Message::Binary(data) => data,
                    Message::Close(_) if done => return Ok(()),
                    Message::Close(_) => return Err(Error::ConnectionClosed.into()),
                    _ => continue,
                }
            }
        };
        let event: Event = rmp_serde::from_slice(&data).context("Invalid Fish event")?;
        match event.r#type.as_str() {
            "session_started" => {
                if let Some(start) = start.take() {
                    let _ = start.send(());
                }
                eprintln!("Connected to Fish Audio");
            }
            "draft" | "eager_end_of_turn" | "committed" => {
                let complete = event.r#type != "draft";
                let index = event.turn_index.unwrap_or(turn);
                if let Some(text) = event.text {
                    tx.send(Transcript {
                        text,
                        turn: index,
                        language: event.language_code,
                        complete,
                    })
                    .await?;
                }
                if event.r#type == "committed" {
                    turn = index.saturating_add(1);
                }
            }
            "error" => {
                let kind = event.error_type.as_deref().unwrap_or("unknown");
                if event.recoverable == Some(false) {
                    bail!("Fish Audio error ({kind})");
                }
                eprintln!("Fish Audio warning ({kind})");
            }
            "session_done" if done => return Ok(()),
            "session_done" => return Err(Error::ConnectionClosed.into()),
            _ => {}
        }
    }
}

pub async fn listen(opts: &Options, tx: mpsc::Sender<Transcript>) -> Result<()> {
    let key = credentials(opts)?;
    let mut delay = 1;
    loop {
        let mut request = ENDPOINT.into_client_request()?;
        request
            .headers_mut()
            .insert("Authorization", format!("Bearer {key}").parse()?);
        request.headers_mut().insert("model", opts.model.parse()?);
        let reason = match timeout(Duration::from_secs(15), connect_async(request)).await {
            Ok(Ok((socket, _))) => {
                let (send, frames) = mpsc::channel(8);
                let (start, ready) = tokio::sync::oneshot::channel::<()>();
                let capture = async move {
                    ready.await?;
                    let mut audio = Capture::open(opts).await?;
                    while let Some(frame) = audio.next().await? {
                        send.send(frame).await?;
                    }
                    Ok::<_, anyhow::Error>(())
                };
                delay = 1;
                match tokio::try_join!(exchange(socket, opts, start, frames, &tx), capture) {
                    Ok(_) => return Ok(()),
                    Err(e) if e.is::<Error>() => "connection closed",
                    Err(e) => return Err(e),
                }
            }
            Ok(Err(Error::Http(resp)))
                if resp.status().is_client_error() && resp.status().as_u16() != 429 =>
            {
                bail!(
                    "Fish Audio refused the session ({}). Check your key, stt:write access and balance.",
                    resp.status()
                );
            }
            Ok(Err(_)) => "could not connect",
            Err(_) => "connection timed out",
        };
        if opts.stdin {
            bail!("Fish Audio {reason} while reading stdin");
        }
        eprintln!("Fish Audio {reason}. Reconnecting in {delay}s…");
        sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    #[test]
    fn key_files_ignore_other_settings() {
        assert_eq!(
            parse_key("# note\nOTHER=no\nexport FISH_AUDIO_API_KEY='ok'").as_deref(),
            Some("ok")
        );
        assert_eq!(parse_key("FISH_API_KEY=\n"), None);
    }
    #[test]
    fn fish_only_sends_explicit_language_hints() {
        let mut o = Options::parse_from(["livesubs"]);
        assert!(config(&o).get("language_hints").is_none());
        o.src = "ko".into();
        assert_eq!(config(&o)["language_hints"], json!(["ko"]));
    }
    #[test]
    fn audio_is_msgpack_binary() {
        let data = rmp_serde::to_vec_named(&Audio {
            r#type: "audio",
            data: &[1, 2, 3],
        })
        .unwrap();
        assert!(data.ends_with(&[0xc4, 3, 1, 2, 3]));
    }
    #[tokio::test]
    async fn streaming_session_waits_for_acceptance_and_drains_final_text() {
        use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};
        let (client, server) = tokio::io::duplex(8192);
        let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let opts = Options::parse_from(["livesubs"]);
        let (ready, started) = tokio::sync::oneshot::channel();
        let (supply, frames) = mpsc::channel(1);
        let (tx, mut lines) = mpsc::channel(3);
        let service = async {
            let config = server.next().await.unwrap()?.into_data();
            let request: serde_json::Value = rmp_serde::from_slice(&config)?;
            assert_eq!(request["audio"]["sample_rate"], 16000);
            assert!(request.get("language_hints").is_none());
            server
                .send(packet(&json!({"type":"session_started"}))?)
                .await?;
            started.await?;
            supply.send(vec![0, 1]).await?;
            drop(supply);
            let audio = server.next().await.unwrap()?.into_data();
            assert!(audio.ends_with(&[0xc4, 2, 0, 1]));
            let end: serde_json::Value =
                rmp_serde::from_slice(&server.next().await.unwrap()?.into_data())?;
            assert_eq!(end["type"], "audio_done");
            for event in [
                json!({"type":"draft", "text":"こんにちは", "turn_index":3}),
                json!({"type":"committed", "text":"こんにちは", "language_code":"ja", "turn_index":3}),
                json!({"type":"committed", "text":"नमस्ते", "language_code":"hi", "turn_index":4}),
            ] {
                server.send(packet(&event)?).await?;
            }
            server
                .send(packet(&json!({"type":"session_done"}))?)
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::try_join!(exchange(client, &opts, ready, frames, &tx), service)
        })
        .await
        .unwrap()
        .unwrap();
        let draft = lines.try_recv().unwrap();
        assert!(!draft.complete);
        assert_eq!(draft.language, None);
        let last = lines.try_recv().unwrap();
        assert!(last.complete);
        assert_eq!(last.turn, 3);
        assert_eq!(last.text, "こんにちは");
        assert_eq!(last.language.as_deref(), Some("ja"));
        let hindi = lines.try_recv().unwrap();
        assert_eq!(hindi.turn, 4);
        assert_eq!(hindi.language.as_deref(), Some("hi"));
        assert_eq!(hindi.text, "नमस्ते");
    }
}
