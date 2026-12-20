//! The Discord side: slash commands, and one queue per server.
use crate::models::Song;
use crate::{audio, find, Engine};
use serenity::all::*;
use songbird::{tracks::TrackHandle, Songbird};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const QUEUE_LIMIT: usize = 500;
/// How long the bot stays in a voice channel nobody is listening in.
const ALONE: Duration = Duration::from_secs(60);
/// Never repeats, so what's left of a stopped session can't touch the next one.
static TURNS: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct Room {
    queue: VecDeque<Song>,
    current: Option<Song>,
    track: Option<TrackHandle>,
    /// Where the last /play was typed: "now playing" goes there.
    text: ChannelId,
    /// New whenever the current song changes, so a late "song ended" or a slow load of a skipped song is ignored.
    turn: u64,
}

struct Bot {
    engine: Engine,
    voice: Arc<Songbird>,
    rooms: Mutex<HashMap<GuildId, Room>>,
}

/// The gateway's handler. `Bot` is shared with the tasks that outlive a single event.
struct Handler(Arc<Bot>);

pub async fn run(token: &str, engine: Engine) -> Result<(), String> {
    let voice = Songbird::serenity();
    let bot = Arc::new(Bot { engine, voice: voice.clone(), rooms: Default::default() });
    let mut client = Client::builder(token, GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES)
        .event_handler(Handler(bot))
        .voice_manager_arc(voice)
        .await
        .map_err(|e| format!("Couldn't reach Discord: {e}"))?;
    let shards = client.shard_manager.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            shards.shutdown_all().await;
        }
    });
    client.start().await.map_err(|e| match &e {
        serenity::Error::Http(h) if h.status_code() == Some(StatusCode::UNAUTHORIZED) => {
            "Discord refused the token. Copy it again from the Developer Portal (Bot > Reset Token).".into()
        }
        _ => format!("Discord: {e}"),
    })
}

fn commands() -> Vec<CreateCommand> {
    let song = CreateCommandOption::new(CommandOptionType::String, "song", "A song name, or a YouTube song or playlist link")
        .required(true)
        .max_length(300);
    vec![
        CreateCommand::new("play").description("Play a song, or add it to the queue").add_option(song),
        CreateCommand::new("skip").description("Skip this song"),
        CreateCommand::new("pause").description("Pause, or carry on"),
        CreateCommand::new("queue").description("Show what's playing and what's next"),
        CreateCommand::new("stop").description("Clear the queue and leave"),
    ]
}

fn length(seconds: u32) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, 0) => String::new(),
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

fn artists(song: &Song) -> String {
    song.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// "Title · Artist", with nothing in it that Discord would format.
fn line(song: &Song) -> String {
    let who = artists(song);
    let text = if who.is_empty() { song.title.clone() } else { format!("{} · {who}", song.title) };
    let mut out = String::new();
    for c in text.chars().take(90) {
        if "\\*_~`|[]()<>#".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn card(heading: &str, song: &Song) -> CreateEmbed {
    let about: Vec<String> = [artists(song), length(song.duration_sec)].into_iter().filter(|s| !s.is_empty()).collect();
    let mut embed = CreateEmbed::new()
        .author(CreateEmbedAuthor::new(heading))
        .title(song.title.chars().take(250).collect::<String>())
        .url(format!("https://music.youtube.com/watch?v={}", song.id))
        .description(about.join(" · "));
    if let Some(art) = song.thumbnail.as_ref().filter(|t| t.starts_with("https://")) {
        embed = embed.thumbnail(art);
    }
    embed
}

fn note(text: impl Into<String>) -> CreateEmbed {
    CreateEmbed::new().description(text)
}

/// The voice channel someone is in.
fn channel_of(ctx: &Context, guild: GuildId, user: UserId) -> Option<ChannelId> {
    ctx.cache.guild(guild)?.voice_states.get(&user)?.channel_id
}

/// Whether anyone but bots is in the bot's voice channel. None when the bot isn't in one.
fn has_listeners(ctx: &Context, guild: GuildId) -> Option<bool> {
    let me = ctx.cache.current_user().id;
    let guild = ctx.cache.guild(guild)?;
    let here = guild.voice_states.get(&me)?.channel_id?;
    Some(guild.voice_states.values().any(|v| {
        let robot = v.member.as_ref().or_else(|| guild.members.get(&v.user_id)).is_some_and(|m| m.user.bot);
        v.channel_id == Some(here) && v.user_id != me && !robot
    }))
}

impl Bot {
    fn rooms(&self) -> MutexGuard<'_, HashMap<GuildId, Room>> {
        self.rooms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Moves on from song number `turn` to the next one that will play. Does nothing if that already happened.
    async fn advance(self: Arc<Self>, http: Arc<Http>, guild: GuildId, mut turn: u64) {
        let mut failures = 0;
        loop {
            let (song, text) = {
                let mut rooms = self.rooms();
                let Some(room) = rooms.get_mut(&guild).filter(|r| r.turn == turn) else { return };
                room.turn = TURNS.fetch_add(1, Ordering::Relaxed);
                turn = room.turn;
                room.track = None;
                room.current = room.queue.pop_front();
                let Some(song) = room.current.clone() else { return };
                (song, room.text)
            };
            let problem = match audio::Remote::open(self.engine.streams.clone(), &song.id).await {
                Ok(remote) => {
                    let Some(call) = self.voice.get(guild) else { return };
                    let mut call = call.lock().await;
                    let next = {
                        let mut rooms = self.rooms();
                        // Skipped or stopped while it was loading.
                        let Some(room) = rooms.get_mut(&guild).filter(|r| r.turn == turn) else { return };
                        let track = call.play_only_input(remote.into_input());
                        for event in [songbird::TrackEvent::End, songbird::TrackEvent::Error] {
                            let ended = Ended { bot: self.clone(), http: http.clone(), guild, turn };
                            let _ = track.add_event(songbird::Event::Track(event), ended);
                        }
                        room.track = Some(track);
                        room.queue.front().map(|s| s.id.clone())
                    };
                    drop(call);
                    let _ = text.send_message(&http, CreateMessage::new().embed(card("Now playing", &song))).await;
                    if let Some(id) = next {
                        self.engine.streams.prefetch(&id).await;
                    }
                    return;
                }
                Err(e) => e,
            };
            eprintln!("{} ({}): {problem}", song.title, song.id);
            failures += 1;
            // Several in a row means YouTube is refusing us, not that these songs are bad.
            let give_up = failures == 3;
            let mut message = format!("Couldn't play **{}**.", line(&song));
            if give_up {
                message += " That's three in a row, so I've cleared the queue. YouTube may be blocking me; try again later.";
                if let Some(room) = self.rooms().get_mut(&guild).filter(|r| r.turn == turn) {
                    room.queue.clear();
                }
            }
            let _ = text.send_message(&http, CreateMessage::new().embed(note(message))).await;
        }
    }

    async fn leave(&self, guild: GuildId) {
        self.rooms().remove(&guild);
        let _ = self.voice.remove(guild).await;
    }

    async fn play(self: &Arc<Self>, ctx: &Context, guild: GuildId, command: &CommandInteraction, voice: ChannelId) -> Result<CreateEmbed, String> {
        let asked = command.data.options.first().and_then(|o| o.value.as_str()).unwrap_or_default();
        let (mut songs, playlist) = find::songs(&self.engine.ytm, find::read(asked)?).await?;
        if self.voice.get(guild).is_none() || !self.rooms().contains_key(&guild) {
            let call = match self.voice.join(guild, voice).await {
                Ok(call) => call,
                Err(e) => {
                    eprintln!("joining voice: {e}");
                    self.leave(guild).await;
                    return Err("I couldn't join your voice channel. Check that I'm allowed to Connect and Speak there.".into());
                }
            };
            let _ = call.lock().await.deafen(true).await;
        }
        let (turn, waiting) = {
            let mut rooms = self.rooms();
            let room = rooms.entry(guild).or_insert_with(|| Room { turn: TURNS.fetch_add(1, Ordering::Relaxed), ..Room::default() });
            room.text = command.channel_id;
            let space = QUEUE_LIMIT - room.queue.len().min(QUEUE_LIMIT);
            if space == 0 {
                return Err(format!("The queue is full ({QUEUE_LIMIT} songs)."));
            }
            songs.truncate(space);
            room.queue.extend(songs.iter().cloned());
            (room.turn, room.current.is_some())
        };
        if !waiting {
            tokio::spawn(self.clone().advance(ctx.http.clone(), guild, turn));
        }
        Ok(match playlist {
            Some(title) if title.is_empty() => note(format!("Added {} songs.", songs.len())),
            Some(title) => note(format!("Added {} songs from **{}**.", songs.len(), line(&Song { title, ..Song::default() }))),
            None => card(if waiting { "Added to the queue" } else { "Loading" }, &songs[0]),
        })
    }

    async fn skip(self: &Arc<Self>, ctx: &Context, guild: GuildId) -> Result<CreateEmbed, String> {
        let (turn, song, track) = {
            let mut rooms = self.rooms();
            let room = rooms.get_mut(&guild).ok_or("Nothing is playing.")?;
            (room.turn, room.current.clone().ok_or("Nothing is playing.")?, room.track.take())
        };
        if let Some(track) = track {
            let _ = track.stop();
        }
        tokio::spawn(self.clone().advance(ctx.http.clone(), guild, turn));
        Ok(note(format!("Skipped **{}**.", line(&song))))
    }

    async fn pause(&self, guild: GuildId) -> Result<CreateEmbed, String> {
        let track = self.rooms().get(&guild).and_then(|r| r.track.clone()).ok_or("Nothing is playing.")?;
        let state = track.get_info().await.map_err(|_| "Nothing is playing.")?;
        let paused = state.playing == songbird::tracks::PlayMode::Pause;
        let done = if paused { track.play() } else { track.pause() };
        done.map_err(|_| "Nothing is playing.")?;
        Ok(note(if paused { "Playing again." } else { "Paused. /pause again to carry on." }))
    }

    fn queue(&self, guild: GuildId) -> Result<CreateEmbed, String> {
        let rooms = self.rooms();
        let room = rooms.get(&guild).ok_or("Nothing is playing.")?;
        let current = room.current.as_ref().ok_or("Nothing is playing.")?;
        let mut text = format!("**Now:** {}\n", line(current));
        for (i, song) in room.queue.iter().take(10).enumerate() {
            text += &format!("\n{}. {} {}", i + 1, line(song), length(song.duration_sec));
        }
        if room.queue.len() > 10 {
            text += &format!("\n\n…and {} more", room.queue.len() - 10);
        }
        Ok(note(text))
    }

    async fn answer(self: &Arc<Self>, ctx: &Context, command: &CommandInteraction) -> Result<CreateEmbed, String> {
        let guild = command.guild_id.ok_or("Use me in a server.")?;
        let name = command.data.name.as_str();
        if name == "queue" {
            return self.queue(guild);
        }
        // Only the people listening decide what plays.
        let theirs = channel_of(ctx, guild, command.user.id).ok_or("Join a voice channel first.")?;
        let mine = channel_of(ctx, guild, ctx.cache.current_user().id);
        if mine.is_some_and(|c| c != theirs) && self.rooms().contains_key(&guild) {
            return Err("I'm playing in another voice channel. Join me there.".into());
        }
        match name {
            "play" => self.play(ctx, guild, command, theirs).await,
            "skip" => self.skip(ctx, guild).await,
            "pause" => self.pause(guild).await,
            "stop" => {
                self.leave(guild).await;
                Ok(note("Stopped."))
            }
            _ => Err("I don't know that command.".into()),
        }
    }
}

struct Ended {
    bot: Arc<Bot>,
    http: Arc<Http>,
    guild: GuildId,
    turn: u64,
}

#[async_trait]
impl songbird::EventHandler for Ended {
    async fn act(&self, ctx: &songbird::EventContext<'_>) -> Option<songbird::Event> {
        if let songbird::EventContext::Track([(state, _), ..]) = ctx {
            if let songbird::tracks::PlayMode::Errored(e) = &state.playing {
                eprintln!("playback stopped early: {e}");
            }
        }
        tokio::spawn(self.bot.clone().advance(self.http.clone(), self.guild, self.turn));
        None
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, _: Context, me: Ready) {
        let rights = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::EMBED_LINKS | Permissions::CONNECT | Permissions::SPEAK;
        println!("{} is online in {} server(s). Press Ctrl+C to stop it.", me.user.name, me.guilds.len());
        println!(
            "Add it to a server: https://discord.com/oauth2/authorize?client_id={}&scope=bot+applications.commands&permissions={}",
            me.application.id,
            rights.bits()
        );
    }

    /// Commands set on a server show up at once; global ones can take a while.
    async fn guild_create(&self, ctx: Context, guild: Guild, _: Option<bool>) {
        if let Err(e) = guild.id.set_commands(&ctx.http, commands()).await {
            eprintln!("Couldn't add the commands to {}: {e}", guild.name);
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else { return };
        // Discord allows 3 seconds for a first answer; finding a song can take longer.
        if let Err(e) = command.defer(&ctx.http).await {
            eprintln!("/{}: {e}", command.data.name);
            return;
        }
        let embed = self.0.answer(&ctx, &command).await.unwrap_or_else(note);
        if let Err(e) = command.edit_response(&ctx.http, EditInteractionResponse::new().embed(embed)).await {
            eprintln!("/{}: {e}", command.data.name);
        }
    }

    async fn voice_state_update(&self, ctx: Context, _: Option<VoiceState>, new: VoiceState) {
        let Some(guild) = new.guild_id else { return };
        if !self.0.rooms().contains_key(&guild) {
            return;
        }
        // Disconnected by someone.
        if new.user_id == ctx.cache.current_user().id && new.channel_id.is_none() {
            self.0.leave(guild).await;
        } else if has_listeners(&ctx, guild) == Some(false) {
            let bot = self.0.clone();
            tokio::spawn(async move {
                tokio::time::sleep(ALONE).await;
                if has_listeners(&ctx, guild) == Some(false) {
                    bot.leave(guild).await;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_songs() {
        assert_eq!((length(0), length(65), length(3723)), (String::new(), "1:05".into(), "1:02:03".into()));
        let song = Song { title: "*Hi* [x](y)".into(), ..Song::default() };
        assert_eq!(line(&song), "\\*Hi\\* \\[x\\]\\(y\\)");
    }
}
