use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct S3Object {
    pub key: String,
    pub size: i64,
    pub last_modified: Option<String>,
}

impl S3Object {
    #[must_use]
    pub fn new(key: impl Into<String>, size: i64, last_modified: Option<String>) -> Self {
        Self {
            key: key.into(),
            size,
            last_modified,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BrowserEntry {
    Directory { prefix: String, name: String },
    Object(S3Object),
}

impl BrowserEntry {
    #[must_use]
    pub fn directory(prefix: impl Into<String>, name: impl Into<String>) -> Self {
        Self::Directory {
            prefix: prefix.into(),
            name: name.into(),
        }
    }

    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Directory { name, .. } => name,
            Self::Object(object) => &object.key,
        }
    }

    #[must_use]
    pub fn sort_label(&self) -> &str {
        match self {
            Self::Directory { name, .. } => name,
            Self::Object(object) => &object.key,
        }
    }

    #[must_use]
    pub fn is_directory(&self) -> bool {
        matches!(self, Self::Directory { .. })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryListing {
    pub prefix: String,
    pub entries: Vec<BrowserEntry>,
}

impl DirectoryListing {
    #[must_use]
    pub fn new(prefix: impl Into<String>, entries: Vec<BrowserEntry>) -> Self {
        Self {
            prefix: prefix.into(),
            entries,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct S3Uri {
    bucket: String,
    key: String,
}

impl S3Uri {
    #[must_use]
    pub fn new(bucket: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            bucket: bucket.into(),
            key: key.into(),
        }
    }
}

impl fmt::Display for S3Uri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s3://{}/{}", self.bucket, self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::{BrowserEntry, S3Object, S3Uri};

    #[test]
    fn formats_s3_uri() {
        let uri = S3Uri::new("my-bucket", "path/to/file.txt");

        assert_eq!(uri.to_string(), "s3://my-bucket/path/to/file.txt");
    }

    #[test]
    fn labels_browser_entries() {
        let directory = BrowserEntry::directory("reports/", "reports/");
        let object = BrowserEntry::Object(S3Object::new("reports/summary.csv", 10, None));

        assert_eq!(directory.label(), "reports/");
        assert_eq!(object.label(), "reports/summary.csv");
        assert!(directory.is_directory());
        assert!(!object.is_directory());
    }
}
