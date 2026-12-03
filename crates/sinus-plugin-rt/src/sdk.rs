const LUAU_SDK_SOURCE: &str = r#"export type Actor = {
    id: string,
    role: "owner" | "member",
}

export type AuthRequest = {
    method: string,
    path: string,
    headers: { [string]: string },
}

export type IngestDraft = {
    owner_id: string,
    source_url: string?,
    raw_text: string?,
    user_note: string?,
    user_tags: { string },
    visibility: "private" | "unlisted" | "public",
}

export type BlobSummary = {
    id: string,
    item_id: string,
    role: "original" | "preview" | "archive" | "attachment",
    mime_type: string,
    byte_size: number,
    sha256: string,
    filename: string?,
    width: number?,
    height: number?,
    created_at: number,
}

export type EnrichmentRecord = {
    item_id: string,
    plugin_id: string,
    stage: "extract" | "classify" | "post",
    detected_kind: string?,
    title: string?,
    summary: string?,
    extracted_text: string?,
    category: string?,
    auto_tags: { string },
    confidence: number?,
    data: any,
    error: string?,
    updated_at: number,
}

export type ItemSummary = {
    id: string,
    owner_id: string,
    source_url: string?,
    raw_text: string?,
    user_note: string?,
    user_tags: { string },
    visibility: string,
    status: string,
    resolved_kind: string,
    resolved_title: string?,
    resolved_summary: string?,
    resolved_category: string?,
    resolved_tags: { string },
    preview_blob_id: string?,
    created_at: number,
    updated_at: number,
}

export type HookContext = {
    item: ItemSummary,
    blobs: { BlobSummary },
    enrichments: { EnrichmentRecord },
}

export type EnrichmentOutput = {
    detected_kind: string?,
    title: string?,
    summary: string?,
    extracted_text: string?,
    category: string?,
    auto_tags: { string }?,
    confidence: number?,
    data: any?,
}

export type SinusSdk = {
    plugin_id: string,
    config: { [string]: any },
    log: {
        debug: (message: string) -> (),
        info: (message: string) -> (),
        warn: (message: string) -> (),
        error: (message: string) -> (),
    },
    env: {
        get: (name: string) -> string?,
    },
    crypto: {
        constant_time_eq: (a: string, b: string) -> boolean,
    },
    kv: {
        get: (owner_id: string, key: string) -> any?,
        set: (owner_id: string, key: string, value: any) -> (),
        delete: (owner_id: string, key: string) -> (),
    },
}

declare sinus: SinusSdk

return sinus
"#;

#[must_use]
pub const fn generate_luau_sdk() -> &'static str {
    LUAU_SDK_SOURCE
}
