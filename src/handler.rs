use std::sync::Arc;

use serenity::{
    all::{Context, EventHandler, Interaction, Ready},
    async_trait,
};

use crate::{config::Config, fen, state::BotState};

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

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else {
            return;
        };

        if command.data.name != "fen" {
            return;
        }

        fen::handle(&ctx, &command, &self.config, &self.state).await;
    }
}
