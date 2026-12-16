use std::sync::Arc;

use serenity::{
    all::{
        ActionRowComponent, ButtonStyle, ChannelId, CommandInteraction, ComponentInteraction,
        Context, CreateActionRow, CreateAllowedMentions, CreateButton, CreateEmbed,
        CreateInputText, CreateInteractionResponse, CreateInteractionResponseMessage,
        CreateMessage, CreateModal, EditInteractionResponse, EventHandler, GuildId, InputTextStyle,
        Interaction, MessageId, ModalInteraction, Ready, ResumedEvent, ShardStageUpdateEvent,
        UserId,
    },
    async_trait,
    gateway::ConnectionStage,
};

use crate::{config::Config, fen, messages, state::BotState};

pub struct Handler {
    pub config: Arc<Config>,
    pub state: Arc<BotState>,
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, _ctx: Context, ready: Ready) {
        self.state.set_ready(true);
        tracing::info!("fenbot is ready as {}", ready.user.tag());
    }

    async fn resume(&self, _ctx: Context, _event: ResumedEvent) {
        self.state.set_ready(true);
        tracing::info!("Gateway session resumed");
    }

    async fn shard_stage_update(&self, _ctx: Context, event: ShardStageUpdateEvent) {
        if event.new == ConnectionStage::Disconnected {
            self.state.set_ready(false);
            tracing::warn!("Shard {} disconnected", event.shard_id);
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        match interaction {
            Interaction::Command(command) => self.handle_command(&ctx, &command).await,
            Interaction::Component(component) => self.handle_component(&ctx, &component).await,
            Interaction::Modal(modal) => self.handle_modal(&ctx, &modal).await,
            _ => {}
        }
    }
}

impl Handler {
    async fn handle_command(&self, ctx: &Context, command: &CommandInteraction) {
        if command.data.name != "fen" {
            return;
        }

        // The command is registered globally, so it also shows up in every
        // other guild the bot has been invited to and in DMs. Only the
        // configured guild, or a DM from one of its members, may trigger the
        // mass DM.
        let allowed = match command.guild_id {
            Some(guild_id) => guild_id == self.config.guild_id,
            None => is_guild_member(ctx, self.config.guild_id, command.user.id).await,
        };
        if !allowed {
            tracing::warn!(
                guild_id = ?command.guild_id,
                user_id = %command.user.id,
                "Ignoring /fen outside the configured guild"
            );
            let embed = if command.guild_id.is_none() {
                messages::not_in_guild()
            } else {
                messages::wrong_guild()
            };
            let response = CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .embed(embed)
                    .ephemeral(true),
            );
            if let Err(err) = command.create_response(&ctx.http, response).await {
                tracing::error!("Failed to reject /fen from another guild or DM: {err:#}");
            }
            return;
        }

        fen::handle(ctx, command, &self.config, &self.state).await;
    }

    async fn handle_component(&self, ctx: &Context, component: &ComponentInteraction) {
        let custom_id = component.data.custom_id.as_str();

        if let Some(run_id) = messages::parse_id(custom_id, messages::COMING_BUTTON_PREFIX) {
            self.open_coming_modal(ctx, component, run_id).await;
        } else if let Some((run_id, page)) =
            messages::parse_id_with_page(custom_id, messages::MEMBERS_PAGE_PREFIX)
        {
            self.show_members(ctx, component, run_id, page).await;
        } else if let Some(run_id) = messages::parse_id(custom_id, messages::COMING_LIST_PREFIX) {
            self.show_coming(ctx, component, run_id).await;
        }
    }

    async fn open_coming_modal(
        &self,
        ctx: &Context,
        component: &ComponentInteraction,
        run_id: MessageId,
    ) {
        match self.state.run(run_id).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                respond_ephemeral(ctx, component, messages::expired()).await;
                return;
            }
            Err(err) => {
                tracing::error!("Failed to load run {run_id}: {err:#}");
                respond_ephemeral(ctx, component, messages::error(&format!("{err:#}"))).await;
                return;
            }
        }

        let modal = CreateModal::new(
            messages::coming_modal_id(run_id),
            messages::COMING_MODAL_TITLE,
        )
        .components(vec![CreateActionRow::InputText(
            CreateInputText::new(
                InputTextStyle::Short,
                messages::COMING_INPUT_LABEL,
                messages::COMING_INPUT_ID,
            )
            .placeholder(messages::COMING_INPUT_PLACEHOLDER)
            .max_length(100)
            .required(false),
        )]);

        if let Err(err) = component
            .create_response(&ctx.http, CreateInteractionResponse::Modal(modal))
            .await
        {
            tracing::error!("Failed to open coming modal: {err:#}");
        }
    }

    async fn show_members(
        &self,
        ctx: &Context,
        component: &ComponentInteraction,
        run_id: MessageId,
        page: usize,
    ) {
        let run = match self.state.run(run_id).await {
            Ok(Some(run)) => run,
            Ok(None) => {
                respond_ephemeral(ctx, component, messages::expired()).await;
                return;
            }
            Err(err) => {
                tracing::error!("Failed to load run {run_id}: {err:#}");
                respond_ephemeral(ctx, component, messages::error(&format!("{err:#}"))).await;
                return;
            }
        };

        let pages = messages::member_page_count(&run);
        let page = page.min(pages - 1);
        let embed = messages::member_list_page(&run, page);
        let row = CreateActionRow::Buttons(vec![
            CreateButton::new(messages::members_page_id(run_id, page.saturating_sub(1)))
                .label("◀")
                .style(ButtonStyle::Secondary)
                .disabled(page == 0),
            CreateButton::new(messages::members_page_id(run_id, page + 1))
                .label("▶")
                .style(ButtonStyle::Secondary)
                .disabled(page + 1 >= pages),
        ]);

        let message = CreateInteractionResponseMessage::new()
            .embed(embed)
            .components(vec![row]);
        // Pressing the button on the summary message must not edit it, but the
        // pagination buttons live on our own ephemeral reply and can be.
        let response = if component.message.id == run_id {
            CreateInteractionResponse::Message(message.ephemeral(true))
        } else {
            CreateInteractionResponse::UpdateMessage(message)
        };

        if let Err(err) = component.create_response(&ctx.http, response).await {
            tracing::error!("Failed to show member list: {err:#}");
        }
    }

    async fn show_coming(
        &self,
        ctx: &Context,
        component: &ComponentInteraction,
        run_id: MessageId,
    ) {
        let run = match self.state.run(run_id).await {
            Ok(Some(run)) => run,
            Ok(None) => {
                respond_ephemeral(ctx, component, messages::expired()).await;
                return;
            }
            Err(err) => {
                tracing::error!("Failed to load run {run_id}: {err:#}");
                respond_ephemeral(ctx, component, messages::error(&format!("{err:#}"))).await;
                return;
            }
        };

        respond_ephemeral(ctx, component, messages::coming_list(&run.coming)).await;
    }

    async fn handle_modal(&self, ctx: &Context, modal: &ModalInteraction) {
        let Some(run_id) = messages::parse_id(&modal.data.custom_id, messages::COMING_MODAL_PREFIX)
        else {
            return;
        };

        let when = modal
            .data
            .components
            .iter()
            .flat_map(|row| row.components.iter())
            .find_map(|component| match component {
                ActionRowComponent::InputText(input)
                    if input.custom_id == messages::COMING_INPUT_ID =>
                {
                    input.value.clone()
                }
                _ => None,
            })
            .map(|value| value.trim().chars().take(100).collect::<String>())
            .filter(|value| !value.is_empty());

        if let Err(err) = modal.defer_ephemeral(&ctx.http).await {
            tracing::error!("Failed to defer coming modal: {err:#}");
            return;
        }

        let run = match self.state.run(run_id).await {
            Ok(Some(run)) => run,
            Ok(None) => {
                edit_modal_response(ctx, modal, messages::expired()).await;
                return;
            }
            Err(err) => {
                tracing::error!("Failed to load run {run_id}: {err:#}");
                edit_modal_response(ctx, modal, messages::error(&format!("{err:#}"))).await;
                return;
            }
        };

        let tag = modal.user.tag();
        match self
            .state
            .add_coming(run_id, modal.user.id, tag.clone(), when.clone())
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                edit_modal_response(ctx, modal, messages::expired()).await;
                return;
            }
            Err(err) => {
                tracing::error!("Failed to save coming for run {run_id}: {err:#}");
                edit_modal_response(ctx, modal, messages::error(&format!("{err:#}"))).await;
                return;
            }
        }

        let announcement = messages::coming(&tag, when.as_deref());
        let primary = self.config.channel_id.unwrap_or(run.channel_id);
        let mut announced = send_announcement(ctx, primary, &announcement).await;
        if !announced && primary != run.channel_id {
            announced = send_announcement(ctx, run.channel_id, &announcement).await;
        }

        let embed = if announced {
            messages::coming_saved(when.as_deref())
        } else {
            messages::coming_announce_failed()
        };

        edit_modal_response(ctx, modal, embed).await;
    }
}

async fn is_guild_member(ctx: &Context, guild_id: GuildId, user_id: UserId) -> bool {
    if ctx
        .cache
        .guild(guild_id)
        .is_some_and(|guild| guild.members.contains_key(&user_id))
    {
        return true;
    }

    match guild_id.member(&ctx.http, user_id).await {
        Ok(_) => true,
        Err(err) => {
            tracing::debug!(
                guild_id = %guild_id,
                user_id = %user_id,
                "User is not a member of the configured guild: {err:#}"
            );
            false
        }
    }
}

async fn send_announcement(ctx: &Context, channel_id: ChannelId, embed: &CreateEmbed) -> bool {
    channel_id
        .send_message(
            &ctx.http,
            CreateMessage::new()
                .embed(embed.clone())
                .allowed_mentions(CreateAllowedMentions::new()),
        )
        .await
        .map(|_| true)
        .unwrap_or_else(|err| {
            tracing::warn!("Failed to announce coming in {channel_id}: {err:#}");
            false
        })
}

async fn respond_ephemeral(ctx: &Context, component: &ComponentInteraction, embed: CreateEmbed) {
    let response = CreateInteractionResponse::Message(
        CreateInteractionResponseMessage::new()
            .embed(embed)
            .ephemeral(true),
    );
    if let Err(err) = component.create_response(&ctx.http, response).await {
        tracing::error!("Failed to respond to component interaction: {err:#}");
    }
}

async fn edit_modal_response(ctx: &Context, modal: &ModalInteraction, embed: CreateEmbed) {
    if let Err(err) = modal
        .edit_response(&ctx.http, EditInteractionResponse::new().embed(embed))
        .await
    {
        tracing::error!("Failed to respond to modal interaction: {err:#}");
    }
}
