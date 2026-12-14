use std::sync::Arc;

use serenity::{
    all::{
        Context, CreateInteractionResponse, CreateInteractionResponseMessage, EventHandler,
        Interaction, Ready, ResumedEvent, ShardStageUpdateEvent,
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
        let Interaction::Command(command) = interaction else {
            return;
        };

        if command.data.name != "fen" {
            return;
        }

        // The command is registered globally, so it also shows up in every
        // other guild the bot has been invited to. Only the configured guild
        // may trigger the mass DM.
        if command.guild_id != Some(self.config.guild_id) {
            tracing::warn!(
                guild_id = ?command.guild_id,
                "Ignoring /fen outside the configured guild"
            );
            let response = CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .content(messages::WRONG_GUILD)
                    .ephemeral(true),
            );
            if let Err(err) = command.create_response(&ctx.http, response).await {
                tracing::error!("Failed to reject /fen from another guild: {err:#}");
            }
            return;
        }

        fen::handle(&ctx, &command, &self.config, &self.state).await;
    }
}
