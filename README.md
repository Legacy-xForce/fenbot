<div align="center">
  <h1>🤖 FenBot 🔥</h1>
  <p><em>The ultimate Discord bot for mass messaging mayhem</em></p>
  <p><em>100% vibe coded, now in Rust</em></p>

![Rust](https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white)
![Discord](https://img.shields.io/badge/Discord-Bot-7289da?style=for-the-badge&logo=discord&logoColor=white)
![Docker](https://img.shields.io/badge/Docker-2496ED?style=for-the-badge&logo=docker&logoColor=white)
</div>

## ✨ Features

- 💬 **Mass DM Command**: Send messages to all users with a specific role
- 🖼️ **Embed Responses**: Every reply, summary and announcement is a rich embed
- 🕑 **"Sto arrivando" Button**: The button in each DM lets recipients say they are
  coming, with an optional free-text time (`18:30`, `tra 10 minuti`, …)
- 🔊 **Voice Member List**: The summary lists who is in the configured voice
  channel (and was therefore skipped), with mute/deaf/stream/video icons
- 👥 **Paginated Member List**: Who got the DM and who could not be reached
- 🧪 **Dry Run**: `dry_run` previews recipients without sending anything or
  consuming the cooldown
- 📈 **Live Progress**: The deferred reply updates while the DMs are going out
- ⏰ **Smart Cooldowns**: 15-minute cooldown system to prevent spam
- 💾 **Persistent Runs**: Summary buttons and "Sto arrivando" answers are stored
  in SQLite and keep working after restarts
- 🚫 **Anti-Pertichini Protection**: Automatic timeout for spam attempts
- 🏥 **Health Check**: Built-in HTTP server for monitoring
- 🛡️ **Error Handling**: Colored error reports with span traces via `color-eyre`

## 🚀 Quick Start

### Prerequisites

- Rust stable (tested with 1.100) 📦
- Discord Bot Token 🔑
- A Discord server with proper permissions 🏠

### Installation

```bash
# Clone the repository
git clone https://github.com/Legacy-xForce/fenbot
cd fenbot

# Set up environment variables
cp .env.example .env
# Then edit .env with your credentials

# Build
cargo build --release
```

Members are fetched through the REST API, so the bot needs the **Server Members
Intent** enabled in the Discord Developer Portal. Voice-channel exclusion uses
gateway voice states and the **Server Voice States Intent**.

### Environment Setup

Create a `.env` file with the environment variables contained in the example.

| Variable | Required | Description |
| -------- | -------- | ----------- |
| `DISCORD_TOKEN` | yes | Bot token |
| `GUILD_ID` | yes | Guild used by `/fen` |
| `ROLE_ID` | yes | Role whose members receive DMs |
| `CHANNEL_ID` | no | Voice channel whose members are excluded |
| `CLIENT_ID` | deploy only | Application ID for command registration |
| `PORT` | no | Health server port (default `3000`) |
| `LOG_LEVEL` | no | Any `tracing` filter directive, e.g. `info` or `fenbot=debug,serenity=warn` (default `info`) |
| `DATABASE_PATH` | no | SQLite database file (default `fenbot.db`, container default `/data/fenbot.db`) |

### Running the Bot

```bash
# Register the slash command (needs CLIENT_ID)
cargo run --bin deploy

# Development
cargo run

# Production
cargo build --release
./target/release/fenbot
```

## 🎮 Commands

| Command | Description                                     | Cooldown   |
| ------- | ----------------------------------------------- | ---------- |
| `/fen`  | 📨 Send "fen" to all users with the target role | 15 minutes |

`/fen` also accepts:

- `custom_message` (string, optional): text sent instead of the default `fen`
- `dry_run` (boolean, optional): list who would receive the DM without sending
  anything or consuming the cooldown

The command is registered globally but only responds in the guild configured by
`GUILD_ID` or in a DM from a member of that guild; invocations in other guilds
or in DMs from non-members get an ephemeral rejection.

## ⚙️ How It Works

1. 🎯 User runs `/fen`
2. 🔍 Bot checks for cooldown and spam protection
3. 📋 Fetches all members with the specified role
4. 💌 Sends a DM to each member, excluding the caller, bots and anyone in the
   configured voice channel; every DM carries a **Sto arrivando** button
5. 🕑 Pressing it opens a modal with an optional time; the answer is announced
   in the voice channel text chat (fallback: the command channel)
6. ✅ Reports an embed summary with the member count, failures, duration, the
   members skipped because they are in voice, and paginated recipient lists
7. 💾 Stores the run in SQLite so the summary and "Sto arrivando" buttons keep
   working indefinitely, including across restarts

## 🛡️ Anti-Spam Features

- **Cooldown System**: 15-minute wait between uses
- **Pertichini Detection**: 3 attempts during cooldown = 5-minute timeout
- **Auto-Moderation**: Automatic member timeout for spam
- **No lost cooldowns**: failed runs do not consume the cooldown

## 📊 Health Monitoring

The bot includes a health check endpoint:

- **URL**: `http://localhost:3000`
- **Response**: `{"status":"OK","bot":true}`

`bot` is `false` until the gateway reports ready and while a shard is
disconnected, so the endpoint reflects the actual Discord connection.

## 🐳 Docker

```bash
docker build -t fenbot .
docker run --env-file .env -p 3000:3000 -v fenbot-data:/data fenbot
```

Mount a persistent volume at `/data` (the image sets
`DATABASE_PATH=/data/fenbot.db` by default); without it the SQLite database is
lost when the container is recreated. The image builds both `fenbot` and
`deploy`. Run the deploy binary once with
`docker run --env-file .env fenbot ./deploy`.

CI publishes multi-arch images to GHCR for `linux/amd64` and `linux/arm64`. To
build both locally, use `docker buildx build --platform linux/amd64,linux/arm64 -t fenbot .`.

## 🤝 Contributing

Contributions are welcome! Feel free to:

- 🐛 Report bugs
- 💡 Suggest features
- 🔧 Submit pull requests

Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`
before opening a PR.

---

<div align="center">
  <p>Made with Claude 4 Sonnet and 35 minutes of vibe coding, then ported to Rust</p>
  <p><em>"Fen responsibly!"</em> 😄</p>
</div>
