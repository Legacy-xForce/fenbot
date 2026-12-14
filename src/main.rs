use std::{
    net::{Ipv4Addr, Ipv6Addr},
    sync::Arc,
};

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

    let app = Router::new()
        .route("/", get(health))
        .with_state(Arc::clone(&state));

    // Coolify's healthcheck resolves `localhost`, and BusyBox wget in Alpine
    // tries `::1` before IPv4 without falling back. Listen on both stacks so
    // either address answers. A dual-stack `[::]` socket may already accept
    // IPv4, in which case the second bind fails with `AddrInUse`; that is fine.
    let mut listeners = Vec::new();
    match TcpListener::bind((Ipv6Addr::UNSPECIFIED, config.port)).await {
        Ok(listener) => listeners.push(listener),
        Err(err) => tracing::debug!("Health server could not bind [::]:{}: {err:#}", config.port),
    }
    match TcpListener::bind((Ipv4Addr::UNSPECIFIED, config.port)).await {
        Ok(listener) => listeners.push(listener),
        Err(err) if listeners.is_empty() => return Err(err.into()),
        Err(err) => tracing::debug!(
            "Health server could not bind 0.0.0.0:{}: {err:#}",
            config.port
        ),
    }

    let port = listeners
        .first()
        .and_then(|listener| listener.local_addr().ok())
        .map_or(config.port, |addr| addr.port());
    tracing::info!("Health server running on port {port}");

    for listener in listeners {
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, app).await {
                tracing::error!("Health server failed: {err:#}");
            }
        });
    }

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
