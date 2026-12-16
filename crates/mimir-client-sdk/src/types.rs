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
    use super::*;

    mod upload_file {
        use super::*;

        #[test]
        fn new_has_no_filename() {
            let file = UploadFile::new("text/plain", b"hi".as_slice());

            assert_eq!(file.filename, None);
        }

        #[test]
        fn with_filename_sets_filename() {
            let file = UploadFile::new("image/png", vec![1, 2, 3]).with_filename("shot.png");

            assert_eq!(file.filename.as_deref(), Some("shot.png"));
        }
    }

    mod list_items_params {
        use super::*;

        fn base_url() -> Url {
            Url::parse("http://localhost/v1/items").unwrap()
        }

        #[test]
        fn empty_params_leave_url_without_query() {
            let mut url = base_url();

            ListItemsParams::new()
                .with_deleted(false)
                .append_to(&mut url);

            assert_eq!(url.as_str(), "http://localhost/v1/items");
        }

        #[test]
        fn repeated_tags_are_sent_as_separate_pairs() {
            let mut url = base_url();

            ListItemsParams::new()
                .with_tags(["rust", "gpui"])
                .append_to(&mut url);

            assert_eq!(url.query(), Some("tag=rust&tag=gpui"));
        }

        #[test]
        fn all_params_are_encoded_in_a_stable_order() {
            let mut url = base_url();

            ListItemsParams::new()
                .with_query("kind:image cats & dogs")
                .with_kind("image")
                .with_tag("pets")
                .with_collection("col 1")
                .with_cursor("abc=")
                .with_limit(25)
                .with_deleted(true)
                .append_to(&mut url);

            assert_eq!(
                url.query(),
                Some(
                    "q=kind%3Aimage+cats+%26+dogs&kind=image&tag=pets&collection=col+1&cursor=abc%3D&limit=25&deleted=true"
                )
            );
        }
    }

    mod content_disposition {
        use super::*;

        #[test]
        fn extracts_quoted_filename() {
            assert_eq!(
                filename_from_content_disposition("inline; filename=\"shot one.png\""),
                Some("shot one.png".to_string())
            );
        }

        #[test]
        fn extracts_unquoted_filename() {
            assert_eq!(
                filename_from_content_disposition("attachment; FileName=report.pdf"),
                Some("report.pdf".to_string())
            );
        }

        #[test]
        fn returns_none_without_filename_parameter() {
            assert_eq!(filename_from_content_disposition("inline"), None);
        }

        #[test]
        fn returns_none_for_empty_filename() {
            assert_eq!(
                filename_from_content_disposition("inline; filename=\"\""),
                None
            );
        }
    }

    #[test]
    fn blob_response_variants_stay_small() {
        assert!(
            std::mem::size_of::<BlobResponse>() <= 128,
            "BlobResponse is {} bytes",
            std::mem::size_of::<BlobResponse>()
        );
    }
}
