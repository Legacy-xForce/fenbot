use color_eyre::eyre::Result;
use fenbot::config::DeployConfig;
use serenity::all::{CommandOptionType, CreateCommand, CreateCommandOption, Http};

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;
    dotenvy::dotenv().ok();

    let config = DeployConfig::from_env()?;
    let http = Http::new(&config.token);

    let command = CreateCommand::new("fen")
        .description("fenna tutti gli utenti col ruolo")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "custom_message",
                "Custom message to send (default: \"fen\")",
            )
            .required(false),
        );

    println!("Registering slash commands...");

    http.create_global_command(&command).await?;

    println!("Slash commands registered successfully");
    println!("Client ID: {}", config.client_id);

    Ok(())
}
