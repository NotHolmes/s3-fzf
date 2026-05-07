use clap::Parser;

#[derive(Debug, Parser)]
#[command(version, about, long_about = None)]
pub struct Cli {
    /// S3 bucket to search.
    #[arg(short, long)]
    pub bucket: String,

    /// Optional S3 key prefix to restrict listing.
    #[arg(short, long)]
    pub prefix: Option<String>,

    /// AWS region override. When omitted, the AWS SDK default chain is used.
    #[arg(short, long)]
    pub region: Option<String>,

    /// Optional maximum number of objects to load before opening the finder.
    #[arg(long)]
    pub max_keys: Option<usize>,
}

impl Cli {
    #[must_use]
    pub fn parse_args() -> Self {
        Self::parse()
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::Cli;

    #[test]
    fn parses_required_bucket() {
        let cli = Cli::parse_from(["s3-fzf", "--bucket", "logs"]);

        assert_eq!(cli.bucket, "logs");
        assert_eq!(cli.prefix, None);
        assert_eq!(cli.max_keys, None);
    }

    #[test]
    fn parses_optional_values() {
        let cli = Cli::parse_from([
            "s3-fzf",
            "--bucket",
            "logs",
            "--prefix",
            "2026/",
            "--region",
            "us-east-1",
            "--max-keys",
            "25",
        ]);

        assert_eq!(cli.bucket, "logs");
        assert_eq!(cli.prefix.as_deref(), Some("2026/"));
        assert_eq!(cli.region.as_deref(), Some("us-east-1"));
        assert_eq!(cli.max_keys, Some(25));
    }
}
