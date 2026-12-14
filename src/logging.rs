use color_eyre::eyre::Result;
use tracing_error::ErrorLayer;
use tracing_subscriber::{EnvFilter, prelude::*};

pub fn init() -> Result<()> {
    let level = std::env::var("LOG_LEVEL").unwrap_or_else(|_| "info".to_owned());
    let filter = match EnvFilter::try_new(&level) {
        Ok(filter) => filter,
        Err(err) => {
            eprintln!("Invalid LOG_LEVEL {level:?} ({err}), falling back to \"info\"");
            EnvFilter::new("info")
        }
    };

    tracing_subscriber::registry()
        .with(ErrorLayer::default())
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .try_init()?;

    Ok(())
}
