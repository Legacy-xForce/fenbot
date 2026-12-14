use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use color_eyre::eyre::{Result, WrapErr};
use futures::{StreamExt, TryStreamExt, stream};
use serenity::all::{
    ButtonStyle, Channel, ChannelType, CommandInteraction, Context, CreateActionRow,
    CreateAllowedMentions, CreateButton, CreateEmbed, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, EditInteractionResponse, EditMember, Http,
    Member, MessageId, Timestamp, UserId, VoiceState,
};
use tracing::{error, info, warn};

use crate::{
    config::Config,
    messages,
    state::{BotState, Cooldown, SPAM_TIMEOUT, lock},
};

/// The interaction token (and with it the summary buttons) lives 15 minutes.
const BUTTON_TTL: Duration = Duration::from_secs(14 * 60);
const DM_CONCURRENCY: usize = 10;
const PROGRESS_INTERVAL: Duration = Duration::from_secs(2);
/// Leaves room under Discord's 2000 character message limit for the
/// `[username] ` prefix added to every DM.
pub const MAX_CUSTOM_MESSAGE_CHARS: u16 = 1800;

struct VoiceMember {
    user_id: UserId,
    tag: String,
    icons: String,
}

struct Targets {
    role_name: String,
    recipients: Vec<Member>,
    voice: Vec<VoiceMember>,
}

#[tracing::instrument(name = "fen_command", skip_all, fields(user_id = %command.user.id))]
pub async fn handle(
    ctx: &Context,
    command: &CommandInteraction,
    config: &Config,
    state: &Arc<BotState>,
) {
    let user_id = command.user.id;
    let custom_message = command
        .data
        .options
        .iter()
        .find(|option| option.name == "custom_message")
        .and_then(|option| option.value.as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("fen")
        .chars()
        .take(usize::from(MAX_CUSTOM_MESSAGE_CHARS))
        .collect::<String>();

    if option_bool(command, "dry_run") {
        if let Err(err) = handle_dry_run(ctx, command, config).await {
            error!("Failed to run dry /fen: {err:#}");
            let embed = messages::error(&format!("{err:#}"));
            if let Err(send_err) = command
                .edit_response(&ctx.http, EditInteractionResponse::new().embed(embed))
                .await
            {
                error!("Failed to send dry run error: {send_err:#}");
            }
        }
        return;
    }

    let now = Instant::now();
    match state.check_cooldown(user_id, now) {
        Cooldown::Ready => {}
        Cooldown::Wait { minutes } => {
            if let Err(err) = reply(ctx, command, messages::cooldown(minutes)).await {
                error!("Failed to send cooldown message: {err:#}");
            }
            return;
        }
        Cooldown::SpamLimit => {
            apply_spam_timeout(ctx, command, config, state, now).await;
            return;
        }
    }

    let Some(_run) = state.try_begin_run(user_id) else {
        if let Err(err) = reply(ctx, command, messages::already_running()).await {
            error!("Failed to send already-running message: {err:#}");
        }
        return;
    };

    if let Err(err) = command.defer(&ctx.http).await {
        error!("Failed to defer /fen interaction: {err:#}");
        return;
    }

    if let Err(err) = run(ctx, command, config, state, &custom_message).await {
        error!("Failed to run /fen: {err:#}");
        let embed = messages::error(&format!("{err:#}"));
        if let Err(send_err) = command
            .edit_response(&ctx.http, EditInteractionResponse::new().embed(embed))
            .await
        {
            error!("Failed to send error response: {send_err:#}");
        }
    }
}

fn option_bool(command: &CommandInteraction, name: &str) -> bool {
    command
        .data
        .options
        .iter()
        .find(|option| option.name == name)
        .and_then(|option| option.value.as_bool())
        .unwrap_or(false)
}

async fn handle_dry_run(
    ctx: &Context,
    command: &CommandInteraction,
    config: &Config,
) -> Result<()> {
    command
        .defer_ephemeral(&ctx.http)
        .await
        .wrap_err("Failed to defer /fen dry run")?;

    let Some(targets) = collect_targets(ctx, config, command.user.id).await? else {
        command
            .edit_response(
                &ctx.http,
                EditInteractionResponse::new().embed(messages::role_not_found()),
            )
            .await?;
        return Ok(());
    };

    let recipients = targets
        .recipients
        .iter()
        .map(|member| member.user.tag())
        .collect::<Vec<_>>();
    let voice = voice_lines(config, &targets.voice);

    command
        .edit_response(
            &ctx.http,
            EditInteractionResponse::new().embed(messages::dry_run(&recipients, voice.as_deref())),
        )
        .await?;

    Ok(())
}

async fn run(
    ctx: &Context,
    command: &CommandInteraction,
    config: &Config,
    state: &Arc<BotState>,
    custom_message: &str,
) -> Result<()> {
    let user_id = command.user.id;
    let started = Instant::now();

    let Some(targets) = collect_targets(ctx, config, user_id).await? else {
        command
            .edit_response(
                &ctx.http,
                EditInteractionResponse::new().embed(messages::role_not_found()),
            )
            .await?;
        return Ok(());
    };

    let total = targets.recipients.len();
    let planned = targets
        .recipients
        .iter()
        .map(|member| member.user.tag())
        .collect::<Vec<_>>();

    // Reserve the summary message before sending anything: its id keys the
    // run state and the buttons carried by every DM.
    let progress = command
        .edit_response(
            &ctx.http,
            EditInteractionResponse::new().embed(messages::progress(0, total)),
        )
        .await?;
    state.open_run(progress.id, command.channel_id, planned);
    state.start_cooldown(user_id, Instant::now());

    let dm_prefix = messages::dm_content(&command.user.name, custom_message);
    let succeeded = Arc::new(Mutex::new(Vec::<String>::new()));
    let failed = Arc::new(Mutex::new(Vec::<String>::new()));
    let progress_state = Arc::new(Mutex::new((0usize, Instant::now())));
    let coming_id = messages::coming_button_id(progress.id);

    stream::iter(targets.recipients.into_iter().map(|member| {
        let http = Arc::clone(&ctx.http);
        let content = dm_prefix.clone();
        let succeeded = Arc::clone(&succeeded);
        let failed = Arc::clone(&failed);
        let progress_state = Arc::clone(&progress_state);
        let coming_id = coming_id.clone();
        let interaction = command.clone();

        async move {
            let tag = member.user.tag();
            let message = CreateMessage::new()
                .content(content)
                .allowed_mentions(CreateAllowedMentions::new())
                .components(vec![coming_row(&coming_id)]);

            match member.user.dm(&http, message).await {
                Ok(_) => lock(&succeeded).push(tag),
                Err(err) => {
                    error!("Non riesco a fennare {tag}: {err:#}");
                    lock(&failed).push(tag);
                }
            }

            let update = {
                let mut progress = lock(&progress_state);
                progress.0 += 1;
                if progress.1.elapsed() >= PROGRESS_INTERVAL {
                    progress.1 = Instant::now();
                    Some(progress.0)
                } else {
                    None
                }
            };

            if let Some(done) = update
                && let Err(err) = interaction
                    .edit_response(
                        &http,
                        EditInteractionResponse::new().embed(messages::progress(done, total)),
                    )
                    .await
            {
                error!("Failed to update progress: {err:#}");
            }
        }
    }))
    .buffer_unordered(DM_CONCURRENCY)
    .collect::<Vec<()>>()
    .await;

    let sent = lock(&succeeded).clone();
    let failed_list = lock(&failed).clone();
    state.finish_run(progress.id, sent.clone(), failed_list.clone());

    let voice = voice_lines(config, &targets.voice);
    let summary = messages::summary(
        sent.len(),
        total,
        &targets.role_name,
        failed_list.len(),
        started.elapsed(),
        voice.as_deref(),
    );

    command
        .edit_response(
            &ctx.http,
            EditInteractionResponse::new()
                .embed(summary.clone())
                .components(vec![summary_row(progress.id, false)]),
        )
        .await?;

    spawn_expiry(
        command.clone(),
        Arc::clone(&ctx.http),
        Arc::clone(state),
        progress.id,
        summary,
    );

    Ok(())
}

fn spawn_expiry(
    command: CommandInteraction,
    http: Arc<Http>,
    state: Arc<BotState>,
    run_id: MessageId,
    summary: CreateEmbed,
) {
    tokio::spawn(async move {
        tokio::time::sleep(BUTTON_TTL).await;
        state.remove_run(run_id);

        if let Err(err) = command
            .edit_response(
                &http,
                EditInteractionResponse::new()
                    .embed(summary)
                    .components(vec![summary_row(run_id, true)]),
            )
            .await
        {
            error!("Failed to disable summary buttons: {err:#}");
        }
    });
}

fn summary_row(run_id: MessageId, disabled: bool) -> CreateActionRow {
    CreateActionRow::Buttons(vec![
        CreateButton::new(messages::members_page_id(run_id, 0))
            .label(messages::BUTTON_LABEL)
            .style(ButtonStyle::Secondary)
            .disabled(disabled),
        CreateButton::new(messages::coming_list_id(run_id))
            .label(messages::COMING_LIST_LABEL)
            .style(ButtonStyle::Secondary)
            .disabled(disabled),
    ])
}

fn coming_row(custom_id: &str) -> CreateActionRow {
    CreateActionRow::Buttons(vec![
        CreateButton::new(custom_id)
            .label(messages::COMING_LABEL)
            .style(ButtonStyle::Primary),
    ])
}

async fn collect_targets(
    ctx: &Context,
    config: &Config,
    exclude: UserId,
) -> Result<Option<Targets>> {
    let guild_id = config.guild_id;

    let role_name = match ctx.cache.guild(guild_id).and_then(|guild| {
        guild
            .roles
            .get(&config.role_id)
            .map(|role| role.name.clone())
    }) {
        Some(name) => name,
        None => {
            let roles = guild_id
                .roles(&ctx.http)
                .await
                .wrap_err("Failed to fetch guild roles")?;
            let Some(role) = roles.get(&config.role_id) else {
                return Ok(None);
            };
            role.name.clone()
        }
    };

    let all_members = guild_id
        .members_iter(&ctx.http)
        .try_collect::<Vec<Member>>()
        .await
        .wrap_err("Failed to fetch guild members")?;

    let voice = voice_channel_members(ctx, config, exclude).await;
    let voice_ids: HashSet<UserId> = voice.iter().map(|member| member.user_id).collect();

    let recipients = all_members
        .into_iter()
        .filter(|member| {
            member.roles.contains(&config.role_id)
                && member.user.id != exclude
                && !voice_ids.contains(&member.user.id)
                && !member.user.bot
        })
        .collect();

    Ok(Some(Targets {
        role_name,
        recipients,
        voice,
    }))
}

fn voice_lines(config: &Config, voice: &[VoiceMember]) -> Option<Vec<String>> {
    config.channel_id?;
    Some(
        voice
            .iter()
            .map(|member| messages::voice_line(&member.tag, &member.icons))
            .collect(),
    )
}

async fn voice_channel_members(
    ctx: &Context,
    config: &Config,
    exclude: UserId,
) -> Vec<VoiceMember> {
    let Some(channel_id) = config.channel_id else {
        return Vec::new();
    };

    let cached_kind = ctx
        .cache
        .guild(config.guild_id)
        .and_then(|guild| guild.channels.get(&channel_id).map(|channel| channel.kind));

    let kind = match cached_kind {
        Some(kind) => kind,
        None => match ctx.http.get_channel(channel_id).await {
            Ok(Channel::Guild(channel)) => channel.kind,
            Ok(_) => {
                warn!("Channel {channel_id} is not a guild channel, no members will be excluded");
                return Vec::new();
            }
            Err(err) => {
                error!("Failed to fetch channel {channel_id}: {err:#}");
                return Vec::new();
            }
        },
    };

    if !matches!(kind, ChannelType::Voice | ChannelType::Stage) {
        warn!("Channel {channel_id} is not a voice channel, no members will be excluded");
        return Vec::new();
    }

    let entries: Vec<(UserId, Option<serenity::all::User>, String)> = {
        let Some(guild) = ctx.cache.guild(config.guild_id) else {
            warn!(
                "Guild {} is not cached, no members will be excluded",
                config.guild_id
            );
            return Vec::new();
        };

        guild
            .voice_states
            .values()
            .filter(|state| state.channel_id == Some(channel_id) && state.user_id != exclude)
            .map(|state| {
                (
                    state.user_id,
                    guild
                        .members
                        .get(&state.user_id)
                        .map(|member| member.user.clone()),
                    voice_icons(state),
                )
            })
            .collect()
    };

    let members = entries
        .into_iter()
        .filter_map(|(user_id, user, icons)| {
            let user = user.or_else(|| ctx.cache.user(user_id).map(|user| (*user).clone()));
            let tag = user
                .as_ref()
                .map_or_else(|| user_id.to_string(), serenity::all::User::tag);
            if user.as_ref().is_some_and(|user| user.bot) {
                return None;
            }
            Some(VoiceMember {
                user_id,
                tag,
                icons,
            })
        })
        .collect::<Vec<_>>();

    info!(
        "Excluding {} members currently in voice channel (cached voice states)",
        members.len()
    );

    members
}

fn voice_icons(state: &VoiceState) -> String {
    let mut icons = String::from(if state.mute || state.self_mute {
        "🎤❌"
    } else {
        "🎤"
    });
    if state.deaf || state.self_deaf {
        icons.push_str(" 🔇");
    }
    if state.self_stream == Some(true) {
        icons.push_str(" 📺");
    }
    if state.self_video {
        icons.push_str(" 📹");
    }
    icons
}

async fn apply_spam_timeout(
    ctx: &Context,
    command: &CommandInteraction,
    config: &Config,
    state: &BotState,
    now: Instant,
) {
    let user_id = command.user.id;

    // Acknowledge first: `member.edit` can be rate limited, and the initial
    // interaction response has to arrive within three seconds.
    if let Err(err) = command.defer(&ctx.http).await {
        error!("Failed to defer spam timeout interaction: {err:#}");
        return;
    }

    let embed = match timeout_member(ctx, config, user_id).await {
        Ok(()) => {
            state.apply_spam_timeout(user_id, now);
            messages::spam_timeout()
        }
        Err(err) => messages::timeout_failed(&format!("{err:#}")),
    };

    if let Err(err) = command
        .edit_response(&ctx.http, EditInteractionResponse::new().embed(embed))
        .await
    {
        error!("Failed to send spam timeout message: {err:#}");
    }
}

async fn timeout_member(ctx: &Context, config: &Config, user_id: UserId) -> Result<()> {
    let mut member = config
        .guild_id
        .member(&ctx.http, user_id)
        .await
        .wrap_err("Failed to fetch member for timeout")?;

    let until = timeout_timestamp()?;
    let builder = EditMember::new()
        .disable_communication_until_datetime(until)
        .audit_log_reason(messages::TIMEOUT_REASON);

    member
        .edit(&ctx.http, builder)
        .await
        .wrap_err("Failed to apply timeout")?;

    Ok(())
}

fn timeout_timestamp() -> Result<Timestamp> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .wrap_err("System clock is before the Unix epoch")?
        .as_secs();
    let until = now + SPAM_TIMEOUT.as_secs();
    Timestamp::from_unix_timestamp(until as i64).wrap_err("Failed to build timeout timestamp")
}

async fn reply(ctx: &Context, command: &CommandInteraction, embed: CreateEmbed) -> Result<()> {
    command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new().embed(embed),
            ),
        )
        .await?;
    Ok(())
}
