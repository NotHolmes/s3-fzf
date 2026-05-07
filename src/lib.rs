//! Core library for the `s3-fzf` command line application.

pub mod cli;
pub mod error;
pub mod model;
pub mod s3;
pub mod tui;

pub use error::{AppError, AppResult};
