use thiserror::Error;

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("failed to configure AWS SDK: {0}")]
    AwsConfig(String),

    #[error("failed to list S3 objects: {0}")]
    S3(String),

    #[error("terminal error: {0}")]
    Terminal(#[from] std::io::Error),
}
