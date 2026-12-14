use std::{
    net::{Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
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
    spawn_cooldown_cleanup(Arc::clone(&state));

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
    let shard_manager = Arc::clone(&client.shard_manager);

    tokio::select! {
        result = client.start() => result?,
        () = shutdown_signal() => {
            tracing::info!("Shutdown signal received");
            shard_manager.shutdown_all().await;
        }
    }

    Ok(())
}

fn spawn_cooldown_cleanup(state: Arc<BotState>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(5 * 60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            ticker.tick().await;
            let now = std::time::Instant::now();
            let removed = state.prune_expired(now);
            let runs = state.prune_runs(now);
            if removed > 0 || runs > 0 {
                tracing::debug!("Pruned {removed} expired cooldowns and {runs} runs");
            }
        }
    });
}

async fn shutdown_signal() {
    let ctrl_c = async {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {}
            Err(err) => {
                tracing::error!("Failed to listen for Ctrl+C: {err:#}");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!("Failed to listen for SIGTERM: {err:#}");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

async fn health(State(state): State<Arc<BotState>>) -> impl IntoResponse {
    let body = format!("{{\"status\":\"OK\",\"bot\":{}}}", state.is_ready());
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body,
    )
}
