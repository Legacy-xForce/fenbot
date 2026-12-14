use color_eyre::eyre::{Result, WrapErr, bail};
use serenity::model::id::{ApplicationId, ChannelId, GuildId, RoleId};

#[derive(Clone, Debug)]
pub struct Config {
    pub token: String,
    pub guild_id: GuildId,
    pub role_id: RoleId,
    pub channel_id: Option<ChannelId>,
    pub port: u16,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            token: required("DISCORD_TOKEN")?,
            guild_id: GuildId::new(parse_id("GUILD_ID")?),
            role_id: RoleId::new(parse_id("ROLE_ID")?),
            channel_id: optional_id("CHANNEL_ID")?.map(ChannelId::new),
            port: parse_port()?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct DeployConfig {
    pub token: String,
    pub client_id: ApplicationId,
}

impl DeployConfig {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            token: required("DISCORD_TOKEN")?,
            client_id: ApplicationId::new(parse_id("CLIENT_ID")?),
        })
    }
}

fn required(name: &str) -> Result<String> {
    let value = std::env::var(name).wrap_err_with(|| format!("{name} is not set"))?;
    if value.trim().is_empty() {
        bail!("{name} is empty");
    }
    Ok(value)
}

fn parse_id(name: &str) -> Result<u64> {
    required(name)?
        .parse::<u64>()
        .wrap_err_with(|| format!("{name} must be a numeric Discord ID"))
}

fn optional_id(name: &str) -> Result<Option<u64>> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => value
            .parse::<u64>()
            .map(Some)
            .wrap_err_with(|| format!("{name} must be a numeric Discord ID")),
        _ => Ok(None),
    }
}

fn parse_port() -> Result<u16> {
    match std::env::var("PORT") {
        Ok(value) if !value.trim().is_empty() => value
            .parse::<u16>()
            .wrap_err("PORT must be a valid port number"),
        _ => Ok(3000),
    }
}
