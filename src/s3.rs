use aws_config::BehaviorVersion;
use aws_sdk_s3::Client;
use aws_types::region::Region;
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    error::{AppError, AppResult},
    model::{BrowserEntry, DirectoryListing, S3Object},
};

pub async fn build_client(region: Option<&str>) -> AppResult<Client> {
    let mut config = aws_config::defaults(BehaviorVersion::latest());

    if let Some(region) = region {
        config = config.region(Region::new(region.to_owned()));
    }

    let config = config.load().await;
    Ok(Client::new(&config))
}

pub async fn list_objects(
    client: &Client,
    bucket: &str,
    prefix: Option<&str>,
    max_keys: Option<usize>,
) -> AppResult<Vec<S3Object>> {
    if max_keys == Some(0) {
        return Ok(Vec::new());
    }

    let mut objects = Vec::new();
    let mut continuation_token = None;

    loop {
        let page_size = max_keys
            .map(|max_keys| max_keys - objects.len())
            .unwrap_or(1_000)
            .min(1_000) as i32;
        let mut request = client
            .list_objects_v2()
            .bucket(bucket)
            .max_keys(page_size)
            .set_continuation_token(continuation_token);

        if let Some(prefix) = prefix {
            request = request.prefix(prefix);
        }

        let response = request
            .send()
            .await
            .map_err(|error| AppError::S3(error.to_string()))?;

        for object in response.contents() {
            let Some(key) = object.key() else {
                continue;
            };

            objects.push(S3Object::new(
                key,
                object.size().unwrap_or_default(),
                object.last_modified().map(ToString::to_string),
            ));

            if has_reached_max_keys(objects.len(), max_keys) {
                break;
            }
        }

        if has_reached_max_keys(objects.len(), max_keys)
            || response.next_continuation_token().is_none()
        {
            break;
        }

        continuation_token = response.next_continuation_token().map(ToOwned::to_owned);
    }

    Ok(objects)
}

pub async fn list_objects_chunked(
    client: &Client,
    bucket: &str,
    prefix: Option<&str>,
    max_keys: Option<usize>,
    chunks: UnboundedSender<Vec<S3Object>>,
) -> AppResult<usize> {
    if max_keys == Some(0) {
        return Ok(0);
    }

    let mut loaded = 0;
    let mut continuation_token = None;

    loop {
        let page_size = max_keys
            .map(|max_keys| max_keys - loaded)
            .unwrap_or(1_000)
            .min(1_000) as i32;
        let mut request = client
            .list_objects_v2()
            .bucket(bucket)
            .max_keys(page_size)
            .set_continuation_token(continuation_token);

        if let Some(prefix) = prefix {
            request = request.prefix(prefix);
        }

        let response = request
            .send()
            .await
            .map_err(|error| AppError::S3(error.to_string()))?;

        let mut page = Vec::new();
        for object in response.contents() {
            let Some(key) = object.key() else {
                continue;
            };

            page.push(S3Object::new(
                key,
                object.size().unwrap_or_default(),
                object.last_modified().map(ToString::to_string),
            ));

            loaded += 1;
            if has_reached_max_keys(loaded, max_keys) {
                break;
            }
        }

        if !page.is_empty() && chunks.send(page).is_err() {
            break;
        }

        if has_reached_max_keys(loaded, max_keys) || response.next_continuation_token().is_none() {
            break;
        }

        continuation_token = response.next_continuation_token().map(ToOwned::to_owned);
    }

    Ok(loaded)
}

pub async fn list_directory(
    client: &Client,
    bucket: &str,
    prefix: Option<&str>,
    max_keys: Option<usize>,
) -> AppResult<DirectoryListing> {
    if max_keys == Some(0) {
        return Ok(DirectoryListing::new(
            prefix.unwrap_or_default(),
            Vec::new(),
        ));
    }

    let current_prefix = prefix.unwrap_or_default();
    let mut entries = Vec::new();
    let mut continuation_token = None;

    loop {
        let page_size = max_keys
            .map(|max_keys| max_keys - entries.len())
            .unwrap_or(1_000)
            .min(1_000) as i32;
        let response = client
            .list_objects_v2()
            .bucket(bucket)
            .prefix(current_prefix)
            .delimiter("/")
            .max_keys(page_size)
            .set_continuation_token(continuation_token)
            .send()
            .await
            .map_err(|error| AppError::S3(error.to_string()))?;

        for common_prefix in response.common_prefixes() {
            let Some(prefix) = common_prefix.prefix() else {
                continue;
            };

            entries.push(BrowserEntry::directory(
                prefix,
                display_name_for_prefix(current_prefix, prefix),
            ));

            if has_reached_max_keys(entries.len(), max_keys) {
                break;
            }
        }

        if !has_reached_max_keys(entries.len(), max_keys) {
            for object in response.contents() {
                let Some(key) = object.key() else {
                    continue;
                };

                if key == current_prefix {
                    continue;
                }

                entries.push(BrowserEntry::Object(S3Object::new(
                    key,
                    object.size().unwrap_or_default(),
                    object.last_modified().map(ToString::to_string),
                )));

                if has_reached_max_keys(entries.len(), max_keys) {
                    break;
                }
            }
        }

        if has_reached_max_keys(entries.len(), max_keys)
            || response.next_continuation_token().is_none()
        {
            break;
        }

        continuation_token = response.next_continuation_token().map(ToOwned::to_owned);
    }

    entries.sort_by(|left, right| {
        right
            .is_directory()
            .cmp(&left.is_directory())
            .then_with(|| left.sort_label().cmp(right.sort_label()))
    });

    Ok(DirectoryListing::new(current_prefix, entries))
}

#[must_use]
pub fn apply_max_keys<T>(items: impl IntoIterator<Item = T>, max_keys: Option<usize>) -> Vec<T> {
    match max_keys {
        Some(max_keys) => items.into_iter().take(max_keys).collect(),
        None => items.into_iter().collect(),
    }
}

fn has_reached_max_keys(current_len: usize, max_keys: Option<usize>) -> bool {
    max_keys.is_some_and(|max_keys| current_len >= max_keys)
}

fn display_name_for_prefix(current_prefix: &str, prefix: &str) -> String {
    prefix
        .strip_prefix(current_prefix)
        .unwrap_or(prefix)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::{apply_max_keys, display_name_for_prefix};

    #[test]
    fn limits_items_to_max_keys() {
        let limited = apply_max_keys([1, 2, 3, 4], Some(2));

        assert_eq!(limited, vec![1, 2]);
    }

    #[test]
    fn zero_max_keys_returns_empty() {
        let limited = apply_max_keys([1, 2, 3], Some(0));

        assert!(limited.is_empty());
    }

    #[test]
    fn absent_max_keys_returns_everything() {
        let limited = apply_max_keys([1, 2, 3], None);

        assert_eq!(limited, vec![1, 2, 3]);
    }

    #[test]
    fn formats_child_prefix_name_relative_to_current_prefix() {
        let name = display_name_for_prefix("root/path/", "root/path/child/");

        assert_eq!(name, "child/");
    }
}
