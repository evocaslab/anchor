//! How a service wires anchor at start: `ANCHOR_EXAMPLE_URL=postgres://... cargo run --example wire`.

use std::time::Duration;

use anchor::{PoolConfig, SchemaError};
use sqlx::migrate::Migrator;

static MIGRATOR: Migrator = sqlx::migrate!("./tests/migrations");

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("ANCHOR_EXAMPLE_URL")?;
    let pool = anchor::connect(&url, &PoolConfig::new(10, Duration::from_secs(5))).await?;
    match anchor::check_schema(&pool, &MIGRATOR).await {
        Ok(()) => println!("schema at head {}", anchor::head_version(&MIGRATOR)),
        Err(SchemaError::Behind { applied, expected }) => {
            println!("behind: {applied} of {expected}");
        }
        Err(other) => return Err(other.into()),
    }
    println!(
        "ready: {}",
        anchor::is_up(&pool, Duration::from_secs(2)).await
    );
    Ok(())
}
