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
    user_title: string?,
    user_category: string?,
    user_tags: { string },
    removed_tags: { string },
    visibility: string,
    status: string,
    resolved_kind: string,
    resolved_title: string?,
    resolved_summary: string?,
    resolved_category: string?,
    resolved_tags: { string },
    preview_blob_id: string?,
    preview_width: number?,
    preview_height: number?,
    created_at: number,
    updated_at: number,
}

export type CollectionSummary = {
    id: string,
    owner_id: string,
    name: string,
    kind: "manual" | "smart",
    query: string?,
    visibility: "private" | "unlisted" | "public",
    created_at: number,
    updated_at: number,
}

export type HookContext = {
    item: ItemSummary,
    blobs: { BlobSummary },
    enrichments: { EnrichmentRecord },
    collections: { CollectionSummary },
}

export type ItemDetail = ItemSummary & {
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
    collection_ids: { string }?,
    confidence: number?,
    data: any?,
}

export type HttpOptions = {
    headers: { [string]: string }?,
    timeout_ms: number?,
    max_bytes: number?,
    follow_redirects: boolean?,
}

export type HttpRequestOptions = {
    url: string,
    method: string?,
    headers: { [string]: string }?,
    body: string?,
    timeout_ms: number?,
    max_bytes: number?,
    follow_redirects: boolean?,
}

export type HttpResponse = {
    status: number,
    url: string,
    headers: { [string]: string },
    body: string,
}

export type HtmlExtract = {
    title: string?,
    description: string?,
    canonical_url: string?,
    og_image: string?,
    site_name: string?,
    author: string?,
    text: string,
}

export type ImageInfo = {
    format: "png" | "jpeg" | "webp" | "gif",
    mime_type: string,
    width: number,
    height: number,
}

export type ThumbnailOptions = {
    max_width: number?,
    max_height: number?,
    format: ("png" | "jpeg" | "webp")?,
}

export type Thumbnail = {
    bytes: string,
    format: "png" | "jpeg" | "webp",
    mime_type: string,
    width: number,
    height: number,
}

export type BlobData = BlobSummary & {
    bytes: string,
}

export type BlobWriteOptions = {
    role: ("preview" | "archive" | "attachment")?,
    mime_type: string,
    bytes: string,
    filename: string?,
    width: number?,
    height: number?,
}

export type ItemsSearchOptions = {
    q: string?,
    limit: number?,
    cursor: string?,
}

export type ItemCreateOptions = {
    source_url: string?,
    raw_text: string?,
    user_note: string?,
    user_tags: { string }?,
    visibility: ("private" | "unlisted" | "public")?,
}

export type ItemUpdateOptions = {
    user_note: string?,
    user_title: string?,
    user_category: string?,
    user_tags: { string }?,
    removed_tags: { string }?,
}

export type ItemsPage = {
    items: { ItemSummary },
    next_cursor: string?,
}

export type DeletedPayload = {
    item_id: string,
    owner_id: string,
}

export type ItemUpdatedPrevious = {
    user_title: string?,
    user_note: string?,
    user_category: string?,
    user_tags: { string },
    removed_tags: { string },
    visibility: "private" | "unlisted" | "public",
}

export type ItemUpdatedContext = {
    item: ItemSummary,
    previous: ItemUpdatedPrevious,
    enrichments: { EnrichmentRecord },
}

export type PluginActionContext = {
    action: string,
    input: any?,
    collections: { CollectionSummary },
}

export type EnrichmentHook = (ctx: HookContext) -> EnrichmentOutput?
export type PluginActionHook = (ctx: PluginActionContext) -> any?

export type ServerHooks = {
    ["auth.resolve"]: ((request: AuthRequest) -> Actor?)?,
    ["item.ingest.before"]: ((draft: IngestDraft) -> IngestDraft?)?,
    ["item.extract"]: EnrichmentHook?,
    ["item.classify"]: EnrichmentHook?,
    ["item.post"]: EnrichmentHook?,
    ["item.updated"]: ((ctx: ItemUpdatedContext) -> ())?,
    ["item.deleted"]: ((payload: DeletedPayload) -> ())?,
    ["plugin.action"]: PluginActionHook?,
}

export type ClientCommandsContext = {
    query: string,
    selected_item: ItemDetail?,
}

export type ClientCommandAction =
    { type: "copy", text: string }
    | { type: "open_url", url: string }
    | { type: "set_query", query: string }
    | { type: "capture", text: string?, note: string?, tags: { string }? }
    | { type: "notify", message: string }

export type ClientCommand = {
    id: string,
    title: string,
    subtitle: string?,
    action: ClientCommandAction,
}

export type PreviewTone = "neutral" | "accent" | "success" | "warning" | "danger"

export type PreviewKeyValue = {
    key: string,
    value: string,
}

export type PreviewBlock =
    { type: "heading", text: string }
    | { type: "text", text: string }
    | { type: "code", text: string, language: string? }
    | { type: "key_value", pairs: { PreviewKeyValue } }
    | { type: "badge", label: string, tone: PreviewTone? }
    | { type: "divider" }

export type ClientPreviewOutput = {
    title: string?,
    blocks: { PreviewBlock },
}

export type UiCommandsHook = (ctx: ClientCommandsContext) -> { ClientCommand }?
export type UiPreviewHook = (item: ItemDetail) -> ClientPreviewOutput?

export type ClientHooks = {
    ["ui.commands"]: UiCommandsHook?,
    ["ui.preview"]: UiPreviewHook?,
}

export type MimirSdk = {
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
        get: (key: string) -> any?,
        set: (key: string, value: any) -> (),
        delete: (key: string) -> (),
    },
    http: {
        get: (url: string, options: HttpOptions?) -> HttpResponse,
        head: (url: string, options: HttpOptions?) -> HttpResponse,
        request: (options: HttpRequestOptions) -> HttpResponse,
    },
    json: {
        encode: (value: any) -> string,
        decode: (text: string) -> any,
    },
    base64: {
        encode: (bytes: string) -> string,
        decode: (text: string) -> string,
    },
    html: {
        extract: (html: string, base_url: string?) -> HtmlExtract,
    },
    image: {
        inspect: (bytes: string) -> ImageInfo,
        thumbnail: (bytes: string, options: ThumbnailOptions?) -> Thumbnail,
    },
    blobs: {
        read: (blob_id: string) -> BlobData?,
        write: (options: BlobWriteOptions) -> BlobSummary,
    },
    items: {
        search: (options: ItemsSearchOptions?) -> ItemsPage,
        get: (id: string) -> ItemDetail?,
        create: (options: ItemCreateOptions) -> ItemSummary,
        update: (id: string, patch: ItemUpdateOptions) -> ItemSummary,
        reprocess: (id: string, plugin_id: string?) -> ItemSummary,
    },
    plugins: {
        action: (plugin_id: string, action: string, input: any?) -> any?,
    },
}

local mimir: MimirSdk = (nil :: any)

return mimir
"#;

#[must_use]
pub const fn generate_luau_sdk() -> &'static str {
    LUAU_SDK_SOURCE
}
