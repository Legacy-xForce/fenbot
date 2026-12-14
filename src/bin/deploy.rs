use color_eyre::eyre::Result;
use fenbot::{config::DeployConfig, fen::MAX_CUSTOM_MESSAGE_CHARS};
use serenity::all::{CommandOptionType, CreateCommand, CreateCommandOption, Http};

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;
    dotenvy::dotenv().ok();

    let config = DeployConfig::from_env()?;
    let http = Http::new(&config.token);
    http.set_application_id(config.client_id);

    let command = CreateCommand::new("fen")
        .description("fenna tutti gli utenti col ruolo")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "custom_message",
                "Custom message to send (default: \"fen\")",
            )
            .max_length(MAX_CUSTOM_MESSAGE_CHARS)
            .required(false),
        )
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::Boolean,
                "dry_run",
                "Mostra chi riceverebbe il DM senza inviarlo",
            )
            .required(false),
        );

    println!("Registering slash commands...");

    // Bulk overwrite matches the old deploy script: re-running it replaces the
    // registered command set instead of failing on the existing `/fen` entry.
    http.create_global_commands(&[command]).await?;

    println!("Slash commands registered successfully");
    println!("Client ID: {}", config.client_id);

    Ok(())
}
