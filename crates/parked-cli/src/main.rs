fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::try_init().ok();
    Ok(())
}
