//! Relentless as a private Discord music bot. The YouTube Music engine is the desktop app's own source.
#![allow(dead_code)] // the engine does more than the bot asks of it

mod audio;
mod bot;
mod find;
#[path = "../../relentless-desktop/native/src/innertube.rs"]
mod innertube;
#[path = "../../relentless-desktop/native/src/json.rs"]
mod json;
#[path = "../../relentless-desktop/native/src/models.rs"]
mod models;
#[path = "../../relentless-desktop/native/src/parser.rs"]
mod parser;
#[path = "../../relentless-desktop/native/src/store.rs"]
mod store;
#[path = "../../relentless-desktop/native/src/stream.rs"]
mod stream;
#[path = "../../relentless-desktop/native/src/ytm.rs"]
mod ytm;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub struct Engine {
    pub ytm: ytm::YtMusic,
    pub streams: Arc<stream::Streams>,
}

impl Engine {
    /// Signed out, in the bot's own folder: never the desktop app's, whose account and history live there.
    fn open(data: PathBuf) -> Result<Engine, String> {
        let tools = data.join("tools");
        std::fs::create_dir_all(&tools).map_err(|e| format!("Can't write to {}: {e}", data.display()))?;
        let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("../relentless-desktop/native/bin");
        for name in ["yt-dlp", "qjs"] {
            let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            if !tools.join(&file).exists() && std::fs::copy(bundled.join(&file), tools.join(&file)).is_err() {
                eprintln!("{file} is missing from {}: some songs won't play", tools.display());
            }
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(40))
            .build()
            .map_err(|e| e.to_string())?;
        let store = Arc::new(store::Store::open(data));
        let api = Arc::new(innertube::InnerTube::new(http, store.clone()));
        Ok(Engine { streams: Arc::new(stream::Streams::new(api.clone(), store, tools)), ytm: ytm::YtMusic::new(api) })
    }
}

fn token() -> Result<String, String> {
    std::env::var("DISCORD_TOKEN")
        .ok()
        .or_else(|| std::fs::read_to_string("token.txt").ok())
        .map(|t| t.trim_start_matches('\u{feff}').trim().to_string())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| "No bot token. Put it in token.txt in this folder (see README.md).".into())
}

#[tokio::main]
async fn main() {
    let result = async {
        let token = token()?;
        let engine = Engine::open("data".into())?;
        // YouTube changes often enough that an old yt-dlp stops working.
        let streams = engine.streams.clone();
        tokio::spawn(async move {
            loop {
                streams.update_ytdlp().await;
                tokio::time::sleep(Duration::from_secs(7 * 86_400)).await;
            }
        });
        bot::run(&token, engine).await
    }
    .await;
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use songbird::input::codecs::{get_codec_registry, get_probe};

    /// Needs the network. Half-typed text, and fast enough for Discord.
    #[tokio::test]
    #[ignore]
    async fn live_suggestions() {
        let dir = std::env::temp_dir().join(format!("relentless-bot-suggest-{}", std::process::id()));
        let engine = Engine::open(dir.clone()).unwrap();
        for text in ["never gon", "villain k/d", "da", "sayeb el la3"] {
            let started = std::time::Instant::now();
            let songs = find::suggest(&engine.ytm, text).await;
            println!("{text:?} in {:?}", started.elapsed());
            for s in songs.iter().take(4) {
                println!("   {} / {}", s.title, s.artists.first().map_or("", |a| &a.name));
            }
            assert!(!songs.is_empty());
        }
        assert!(find::suggest(&engine.ytm, "https://youtu.be/dQw4w9WgXcQ").await.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Needs the network. An album's share link is a playlist link.
    #[tokio::test]
    #[ignore]
    async fn live_playlist_link() {
        let dir = std::env::temp_dir().join(format!("relentless-bot-list-{}", std::process::id()));
        let engine = Engine::open(dir.clone()).unwrap();
        let found = engine.ytm.search("daft punk discovery", "albums").await.unwrap();
        let id = engine.ytm.album(&found.items[0].id).await.unwrap().playlist_id.unwrap();
        let ask = find::read(&format!("https://music.youtube.com/playlist?list={id}&si=x")).unwrap();
        let (songs, title) = find::songs(&engine.ytm, ask).await.unwrap();
        println!("{title:?}: {} songs, first {}", songs.len(), songs[0].title);
        assert!(songs.len() > 5);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Needs the network: `cargo test live -- --ignored`. Everything up to Discord itself.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_search_to_sound() {
        let dir = std::env::temp_dir().join(format!("relentless-bot-test-{}", std::process::id()));
        let engine = Engine::open(dir.clone()).unwrap();
        let (songs, _) = find::songs(&engine.ytm, find::read("rick astley never gonna give you up").unwrap()).await.unwrap();
        println!("search: {} ({}) {}s", songs[0].title, songs[0].id, songs[0].duration_sec);
        let (linked, _) = find::songs(&engine.ytm, find::read("https://youtu.be/dQw4w9WgXcQ").unwrap()).await.unwrap();
        println!("link: {} by {:?}", linked[0].title, linked[0].artists);
        assert!(linked[0].title.contains("Never Gonna"));
        let started = std::time::Instant::now();
        let input = audio::Remote::open(engine.streams.clone(), &songs[0].id).await.unwrap().into_input();
        let mut input = input.make_playable_async(get_codec_registry(), get_probe()).await.unwrap();
        println!("ready to play after {:?}", started.elapsed());
        // The whole song, through songbird's own decoder setup.
        let seconds = tokio::task::spawn_blocking(move || {
            let parsed = input.parsed_mut().unwrap();
            let (mut frames, mut loud, mut rate) = (0u64, 0f32, 1);
            while let Ok(packet) = parsed.format.next_packet() {
                let sound = parsed.decoder.decode(&packet).unwrap();
                rate = sound.spec().rate;
                frames += sound.frames() as u64;
                let mut samples = symphonia::core::audio::SampleBuffer::<f32>::new(sound.capacity() as u64, *sound.spec());
                samples.copy_interleaved_ref(sound);
                loud = samples.samples().iter().fold(loud, |a, b| a.max(b.abs()));
            }
            println!("loudest sample {loud}");
            assert!(loud > 0.1, "silence");
            frames / rate as u64
        })
        .await
        .unwrap();
        println!("decoded {seconds}s");
        assert!(seconds.abs_diff(songs[0].duration_sec as u64) <= 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
