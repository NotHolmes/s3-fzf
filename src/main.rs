use s3_fzf::{cli::Cli, model::S3Uri, s3::build_client, tui::run_browser, AppResult};

#[tokio::main]
async fn main() -> AppResult<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse_args();
    let client = build_client(cli.region.as_deref()).await?;

    if let Some(object) =
        run_browser(&client, &cli.bucket, cli.prefix.as_deref(), cli.max_keys).await?
    {
        println!("{}", S3Uri::new(cli.bucket, object.key));
    }

    Ok(())
}
