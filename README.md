<div align="center">

<img src="icon.svg" width="96" alt="Relentless">

# Relentless Bot

**A self-hosted Discord music bot, in Rust.**

Type a song name or paste a YouTube link. It joins your voice channel and plays.

[![Language](https://img.shields.io/badge/Rust-2021-3ddc84?labelColor=14191c&style=flat-square)](Cargo.toml)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011-3ddc84?labelColor=14191c&style=flat-square)](#build)
[![License](https://img.shields.io/badge/license-GPL--3.0-3ddc84?labelColor=14191c&style=flat-square)](LICENSE)

[Commands](#commands) · [Build](#build) · [Set up Discord](#set-up-discord) · [Hosting](#hosting) · [How it works](#how-it-works)

</div>

<br>

> [!NOTE]
> Early version. Search, links and audio decoding are tested; playback inside Discord is still being tried out.

## Commands

| Command | What it does |
|---|---|
| `/play` | Plays a song, or adds it to the queue. Suggests songs as you type. Takes a song name, or a YouTube or YouTube Music link to a song, album or playlist |
| `/skip` | Skips to the next song |
| `/pause` | Pauses; use it again to carry on |
| `/queue` | Shows what's playing and the next 10 songs |
| `/stop` | Clears the queue and leaves |

- `!play`, `!skip` and the rest work too, once *Message Content Intent* is on (see below). Suggestions are for `/play` only.
- Each server has its own queue, up to 500 songs.
- The next song is fetched while the current one plays.
- Only people in the bot's voice channel can control it.
- It leaves about a minute after the last listener does.
- It runs signed out: no Google account. With `!` commands on, it looks at messages only to spot those commands, and keeps none.

<br>

## Build

You need [Rust](https://rustup.rs) (MSVC toolchain), the Visual Studio Build Tools with the C++ workload, and
[CMake](https://cmake.org/download/) on your `PATH`.

The bot compiles the music engine straight from [Relentless for Windows](https://github.com/amine-fatnassi/Relentless-Desktop),
so clone both next to each other, with these folder names:

```powershell
git clone https://github.com/amine-fatnassi/Relentless-Desktop.git relentless-desktop
git clone https://github.com/amine-fatnassi/Relentless-Bot.git relentless-bot
cd relentless-bot
cargo build --release
```

The first build takes several minutes.

<br>

## Set up Discord

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and choose **New Application**.
2. Under **Installation**, set *Install Link* to **None**. Under **Bot**, turn **Public Bot** off, so only you can add it.
3. Under **Bot**, choose **Reset Token** and copy it. Save it, alone, in a file named `token.txt` in the `relentless-bot` folder.
4. For `!` commands, turn on **Message Content Intent** under **Bot**. Without it, only `/` commands work.
5. Upload `bot-icon.png` as the **App Icon** under **General Information** and as the **Icon** under **Bot**.
   Discord shows it beside the commands and on the bot's replies.
6. Run `start.cmd`. It prints an **Add it to a server** link: open it and pick your server.
7. Join a voice channel and type `/play`.

> [!WARNING]
> Anyone with the token controls your bot. `token.txt` is ignored by git; never share it. If it leaks, reset it in the portal.

The token can also come from the `DISCORD_TOKEN` environment variable.

<br>

## Hosting

The bot is online only while it runs, so it needs a machine that stays on and allows outgoing UDP.

- **A PC at home** works today: leave `start.cmd` running.
- **Linux** (a Raspberry Pi or a server) is planned and not supported yet.
- **Serverless hosts** such as Cloudflare Workers can't hold a Discord voice connection.

YouTube often refuses requests from data centers, so a home connection tends to be more reliable than a cloud server.

<br>

## How it works

| File | Job |
|---|---|
| `src/bot.rs` | Slash commands and one queue per server, with [serenity](https://github.com/serenity-rs/serenity) |
| `src/find.rs` | Turns a name or link into songs |
| `src/audio.rs` | Streams a song in 1 MB pieces to [songbird](https://github.com/serenity-rs/songbird), which handles voice and Discord's end-to-end encryption (DAVE) |
| `../relentless-desktop/native/src` | The shared engine: YouTube Music search, playlists, stream links and the play cache |

Everything it saves goes in `data/`: the play cache (512 MB at most), and `yt-dlp` and `qjs`, the backup route when
YouTube refuses a direct link. `yt-dlp` updates itself when the bot starts and then weekly.

```powershell
cargo test                      # unit tests
cargo test live -- --ignored    # live checks against YouTube (network)
```

<br>

## Fair use

This is a personal project for private servers, not affiliated with YouTube, Google or Discord. Playing YouTube audio
this way isn't allowed by YouTube's terms of service. Running it is your own responsibility.

## Credits

Built on [Relentless for Windows](https://github.com/amine-fatnassi/Relentless-Desktop), whose YouTube Music code is
ported from the Android app [Relentless](https://github.com/amine-fatnassi/Relentless) and builds on Prism. Made with
[serenity](https://github.com/serenity-rs/serenity), [songbird](https://github.com/serenity-rs/songbird),
[symphonia](https://github.com/pdeljanov/Symphonia), [yt-dlp](https://github.com/yt-dlp/yt-dlp) and
[QuickJS-ng](https://github.com/quickjs-ng/quickjs).

Released under the [GPL-3.0-or-later](LICENSE) licence.
