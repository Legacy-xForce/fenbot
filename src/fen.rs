use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use color_eyre::eyre::{Result, WrapErr};
use futures::{StreamExt, TryStreamExt, stream};
use serenity::all::{
    ButtonStyle, Channel, ChannelType, CommandInteraction, ComponentInteractionCollector, Context,
    CreateActionRow, CreateAllowedMentions, CreateButton, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, EditInteractionResponse, EditMember, Member,
    Timestamp, UserId,
};
use tracing::{error, info, warn};

use crate::{
    config::Config,
    messages,
    state::{BotState, Cooldown, SPAM_TIMEOUT, lock},
};

const COLLECTOR_TIME: Duration = Duration::from_secs(5 * 60);
const DM_CONCURRENCY: usize = 10;
/// Leaves room under Discord's 2000 character message limit for the
/// `[username] ` prefix added to every DM.
pub const MAX_CUSTOM_MESSAGE_CHARS: u16 = 1800;

#[tracing::instrument(name = "fen_command", skip_all, fields(user_id = %command.user.id))]
pub async fn handle(
    ctx: &Context,
    command: &CommandInteraction,
    config: &Config,
    state: &BotState,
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

    let now = Instant::now();
    match state.check_cooldown(user_id, now) {
        Cooldown::Ready => {}
        Cooldown::Wait { minutes } => {
            let content = messages::cooldown(minutes);
            if let Err(err) = reply(ctx, command, &content).await {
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
        if let Err(err) = reply(ctx, command, messages::ALREADY_RUNNING).await {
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
        let content = messages::error(&format!("{err:#}"));
        if let Err(send_err) = command
            .edit_response(&ctx.http, EditInteractionResponse::new().content(content))
            .await
        {
            error!("Failed to send error response: {send_err:#}");
        }
    }
}

async fn run(
    ctx: &Context,
    command: &CommandInteraction,
    config: &Config,
    state: &BotState,
    custom_message: &str,
) -> Result<()> {
    let user_id = command.user.id;
    let guild_id = config.guild_id;

    let role = match ctx
        .cache
        .guild(guild_id)
        .and_then(|guild| guild.roles.get(&config.role_id).cloned())
    {
        Some(role) => role,
        None => {
            let roles = guild_id
                .roles(&ctx.http)
                .await
                .wrap_err("Failed to fetch guild roles")?;
            let Some(role) = roles.get(&config.role_id).cloned() else {
                command
                    .edit_response(
                        &ctx.http,
                        EditInteractionResponse::new().content(messages::ROLE_NOT_FOUND),
                    )
                    .await?;
                return Ok(());
            };
            role
        }
    };

    let all_members = guild_id
        .members_iter(&ctx.http)
        .try_collect::<Vec<Member>>()
        .await
        .wrap_err("Failed to fetch guild members")?;

    let voice_member_ids = voice_channel_members(ctx, config).await;

    let members_with_role: Vec<Member> = all_members
        .iter()
        .filter(|member| {
            member.roles.contains(&config.role_id)
                && member.user.id != user_id
                && !voice_member_ids.contains(&member.user.id)
        })
        .cloned()
        .collect();

    let total = members_with_role.len();

    state.start_cooldown(user_id, Instant::now());

    let dm_prefix = messages::dm_content(&command.user.name, custom_message);
    let succeeded = Arc::new(Mutex::new(Vec::<String>::new()));

    stream::iter(members_with_role.into_iter().map(|member| {
        let http = Arc::clone(&ctx.http);
        let content = dm_prefix.clone();
        let succeeded = Arc::clone(&succeeded);
        async move {
            let message = CreateMessage::new()
                .content(content)
                .allowed_mentions(CreateAllowedMentions::new());
            match member.user.dm(&http, message).await {
                Ok(_) => lock(&succeeded).push(member.user.tag()),
                Err(err) => {
                    error!("Non riesco a fennare {}: {err:#}", member.user.tag());
                }
            }
        }
    }))
    .buffer_unordered(DM_CONCURRENCY)
    .collect::<Vec<()>>()
    .await;

    let called_members = lock(&succeeded).clone();
    let role_name = role.name.clone();
    let summary = messages::summary(total, &role_name);

    let row = CreateActionRow::Buttons(vec![show_members_button(false)]);
    let response = command
        .edit_response(
            &ctx.http,
            EditInteractionResponse::new()
                .content(summary.clone())
                .components(vec![row]),
        )
        .await?;

    let http = Arc::clone(&ctx.http);
    let shard = ctx.shard.clone();
    let interaction = command.clone();
    tokio::spawn(async move {
        let mut interactions = ComponentInteractionCollector::new(&shard)
            .message_id(response.id)
            .custom_ids(vec![messages::BUTTON_ID.to_owned()])
            .timeout(COLLECTOR_TIME)
            .stream();

        while let Some(button) = interactions.next().await {
            let content = if called_members.is_empty() {
                messages::NO_MEMBERS.to_owned()
            } else {
                messages::member_list(&called_members.join("\n"))
            };

            if let Err(err) = button
                .create_response(
                    &http,
                    CreateInteractionResponse::Message(
                        CreateInteractionResponseMessage::new()
                            .content(content)
                            .ephemeral(true),
                    ),
                )
                .await
            {
                error!("Failed to reply to button interaction: {err:#}");
            }
        }

        let row = CreateActionRow::Buttons(vec![show_members_button(true)]);
        if let Err(err) = interaction
            .edit_response(
                &http,
                EditInteractionResponse::new()
                    .content(summary)
                    .components(vec![row]),
            )
            .await
        {
            error!("Failed to disable button: {err:#}");
        }
    });

    Ok(())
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

    let content = match timeout_member(ctx, config, user_id).await {
        Ok(()) => {
            state.apply_spam_timeout(user_id, now);
            messages::spam_timeout().to_owned()
        }
        Err(err) => messages::timeout_failed(&format!("{err:#}")),
    };

    if let Err(err) = command
        .edit_response(&ctx.http, EditInteractionResponse::new().content(content))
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

async fn voice_channel_members(ctx: &Context, config: &Config) -> HashSet<UserId> {
    let Some(channel_id) = config.channel_id else {
        return HashSet::new();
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
                return HashSet::new();
            }
            Err(err) => {
                error!("Failed to fetch channel {channel_id}: {err:#}");
                return HashSet::new();
            }
        },
    };

    if !matches!(kind, ChannelType::Voice | ChannelType::Stage) {
        warn!("Channel {channel_id} is not a voice channel, no members will be excluded");
        return HashSet::new();
    }

    let Some(guild) = ctx.cache.guild(config.guild_id) else {
        warn!(
            "Guild {} is not cached, no members will be excluded",
            config.guild_id
        );
        return HashSet::new();
    };

    let ids: HashSet<UserId> = guild
        .voice_states
        .values()
        .filter(|state| state.channel_id == Some(channel_id))
        .map(|state| state.user_id)
        .collect();

    info!(
        "Excluding {} members currently in voice channel (cached voice states)",
        ids.len()
    );

    ids
}

fn show_members_button(disabled: bool) -> CreateButton {
    CreateButton::new(messages::BUTTON_ID)
        .label(messages::BUTTON_LABEL)
        .style(ButtonStyle::Secondary)
        .disabled(disabled)
}

async fn reply(ctx: &Context, command: &CommandInteraction, content: &str) -> Result<()> {
    command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new().content(content),
            ),
        )
        .await?;
    Ok(())
}
