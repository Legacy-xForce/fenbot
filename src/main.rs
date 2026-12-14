use std::sync::Arc;

use axum::{
    Router,
    extract::State,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use color_eyre::eyre::Result;
use fenbot::{config::Config, handler::Handler, logging, state::BotState};
use serenity::all::{Client, GatewayIntents};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;
    dotenvy::dotenv().ok();
    logging::init()?;

    let config = Arc::new(Config::from_env()?);
    let state = Arc::new(BotState::default());

    let listener = TcpListener::bind(("0.0.0.0", config.port)).await?;
    let port = listener.local_addr()?.port();
    tracing::info!("Health server running on port {port}");

    let app = Router::new()
        .route("/", get(health))
        .with_state(Arc::clone(&state));
    tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, app).await {
            tracing::error!("Health server failed: {err:#}");
        }
    });

    let intents =
        GatewayIntents::GUILDS | GatewayIntents::GUILD_MEMBERS | GatewayIntents::GUILD_VOICE_STATES;

    let handler = Handler {
        config: Arc::clone(&config),
        state,
    };

    let mut client = Client::builder(&config.token, intents)
        .event_handler(handler)
        .await?;
    client.start().await?;

    Ok(())
}

async fn health(State(state): State<Arc<BotState>>) -> impl IntoResponse {
    let body = format!("{{\"status\":\"OK\",\"bot\":{}}}", state.is_ready());
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body,
    )
}
