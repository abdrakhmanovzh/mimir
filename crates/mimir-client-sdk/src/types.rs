use bytes::Bytes;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadFile {
    pub filename: Option<String>,
    pub mime_type: String,
    pub bytes: Bytes,
}

impl UploadFile {
    #[must_use]
    pub fn new(mime_type: impl Into<String>, bytes: impl Into<Bytes>) -> Self {
        Self {
            filename: None,
            mime_type: mime_type.into(),
            bytes: bytes.into(),
        }
    }

    #[must_use]
    pub fn with_filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = Some(filename.into());
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListItemsParams {
    pub q: Option<String>,
    pub kind: Option<String>,
    pub tags: Vec<String>,
    pub collection: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub deleted: Option<bool>,
}

impl ListItemsParams {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_query(mut self, q: impl Into<String>) -> Self {
        self.q = Some(q.into());
        self
    }

    #[must_use]
    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    #[must_use]
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    #[must_use]
    pub fn with_tags<I, S>(mut self, tags: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tags.extend(tags.into_iter().map(Into::into));
        self
    }

    #[must_use]
    pub fn with_collection(mut self, collection: impl Into<String>) -> Self {
        self.collection = Some(collection.into());
        self
    }

    #[must_use]
    pub fn with_cursor(mut self, cursor: impl Into<String>) -> Self {
        self.cursor = Some(cursor.into());
        self
    }

    #[must_use]
    pub const fn with_limit(mut self, limit: u32) -> Self {
        self.limit = Some(limit);
        self
    }

    #[must_use]
    pub const fn with_deleted(mut self, deleted: bool) -> Self {
        self.deleted = Some(deleted);
        self
    }

    const fn is_empty(&self) -> bool {
        self.q.is_none()
            && self.kind.is_none()
            && self.tags.is_empty()
            && self.collection.is_none()
            && self.cursor.is_none()
            && self.limit.is_none()
            && !matches!(self.deleted, Some(true))
    }

    pub(crate) fn append_to(&self, url: &mut Url) {
        if self.is_empty() {
            return;
        }

        let mut pairs = url.query_pairs_mut();
        if let Some(q) = &self.q {
            pairs.append_pair("q", q);
        }
        if let Some(kind) = &self.kind {
            pairs.append_pair("kind", kind);
        }
        for tag in &self.tags {
            pairs.append_pair("tag", tag);
        }
        if let Some(collection) = &self.collection {
            pairs.append_pair("collection", collection);
        }
        if let Some(cursor) = &self.cursor {
            pairs.append_pair("cursor", cursor);
        }
        if let Some(limit) = self.limit {
            pairs.append_pair("limit", &limit.to_string());
        }
        if self.deleted == Some(true) {
            pairs.append_pair("deleted", "true");
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobDownload {
    pub bytes: Bytes,
    pub content_type: String,
    pub etag: Option<String>,
    pub filename: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobResponse {
    Found(BlobDownload),
    NotModified { etag: Option<String> },
}

pub(crate) fn filename_from_content_disposition(value: &str) -> Option<String> {
    value
        .split(';')
        .skip(1)
        .filter_map(|param| param.split_once('='))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case("filename"))
        .map(|(_, raw)| raw.trim())
        .map(|raw| {
            raw.strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
                .unwrap_or(raw)
        })
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::filename_from_content_disposition;

    #[test]
    fn content_disposition_yields_only_a_non_empty_filename() {
        let cases = [
            ("inline; filename=\"shot one.png\"", Some("shot one.png")),
            ("attachment; FileName=report.pdf", Some("report.pdf")),
            ("attachment; size=3; filename = a.txt ", Some("a.txt")),
            ("inline", None),
            ("filename=a.txt", None),
            ("inline; filename=\"\"", None),
        ];
        for (value, expected) in cases {
            assert_eq!(
                filename_from_content_disposition(value).as_deref(),
                expected,
                "{value:?}"
            );
        }
    }
}
