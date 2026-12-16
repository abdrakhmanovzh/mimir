use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;
use url::Url;

use crate::error::{PluginError, PluginResult};
use crate::http::{HttpError, USER_AGENT, ensure_allowed_url, read_body};

const COMPLETIONS_PATH: &str = "/chat/completions";
const SCHEMA_NAME: &str = "sinus_structured";
const CODE_FENCE: &str = "```";
const MAX_ERROR_CHARS: usize = 300;
const REDACTED: &str = "[redacted]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaSpec {
    String,
    Number,
    Integer,
    Boolean,
    Array(Box<SchemaSpec>),
    Object(BTreeMap<String, SchemaField>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaField {
    pub spec: SchemaSpec,
    pub optional: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AiImage {
    pub mime_type: String,
    pub data: Vec<u8>,
}

impl AiImage {
    fn data_uri(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.mime_type,
            STANDARD.encode(&self.data)
        )
    }
}

impl fmt::Debug for AiImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiImage")
            .field("mime_type", &self.mime_type)
            .field("data", &format_args!("{} bytes", self.data.len()))
            .finish()
    }
}

#[derive(Clone, PartialEq)]
pub struct AiStructuredRequest {
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub system: Option<String>,
    pub prompt: String,
    pub images: Vec<AiImage>,
    pub schema: SchemaSpec,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub timeout: Duration,
}

impl fmt::Debug for AiStructuredRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiStructuredRequest")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| REDACTED))
            .field("images", &self.images)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiPolicy {
    pub allowed_hosts: Vec<String>,
    pub max_response_bytes: usize,
}

#[derive(Debug, Error)]
enum AiError {
    #[error("invalid schema at {path}: {message}")]
    InvalidSchema { path: String, message: String },
    #[error("invalid ai base_url: {0}")]
    InvalidBaseUrl(#[from] url::ParseError),
    #[error("api key contains characters that are not valid in a header")]
    InvalidApiKey,
    #[error(transparent)]
    Http(#[from] HttpError),
    #[error("ai request timed out after {} ms", .0.as_millis())]
    Timeout(Duration),
    #[error("ai endpoint returned HTTP {}: {message}", .status.as_u16())]
    Status { status: StatusCode, message: String },
    #[error("ai endpoint returned a malformed completion: {0}")]
    MalformedCompletion(serde_json::Error),
    #[error("ai completion has no text content")]
    MissingContent,
    #[error("ai completion is not valid json: {0}")]
    InvalidJson(serde_json::Error),
    #[error("ai output does not match schema at {path}: {message}")]
    SchemaMismatch { path: String, message: String },
}

impl From<reqwest::Error> for AiError {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err.into())
    }
}

impl From<AiError> for PluginError {
    fn from(err: AiError) -> Self {
        Self::Host(err.to_string())
    }
}

impl SchemaSpec {
    pub fn parse(raw: &Value) -> PluginResult<Self> {
        let spec = parse_spec(raw, "$")?;
        if matches!(spec, Self::Object(_)) {
            Ok(spec)
        } else {
            Err(invalid_schema("$", "the top level must be an object").into())
        }
    }

    const fn type_name(&self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Integer => "integer",
            Self::Boolean => "boolean",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        }
    }
}

fn invalid_schema(path: &str, message: impl Into<String>) -> AiError {
    AiError::InvalidSchema {
        path: path.to_string(),
        message: message.into(),
    }
}

fn parse_spec(raw: &Value, path: &str) -> Result<SchemaSpec, AiError> {
    match raw {
        Value::String(name) => match name.as_str() {
            "string" => Ok(SchemaSpec::String),
            "number" => Ok(SchemaSpec::Number),
            "integer" => Ok(SchemaSpec::Integer),
            "boolean" => Ok(SchemaSpec::Boolean),
            _ => Err(invalid_schema(path, format!("unsupported type `{name}`"))),
        },
        Value::Array(items) => match items.as_slice() {
            [item] => {
                let item = parse_spec(item, &format!("{path}[]"))?;
                Ok(SchemaSpec::Array(Box::new(item)))
            }
            _ => Err(invalid_schema(
                path,
                "arrays must declare exactly one item type",
            )),
        },
        Value::Object(fields) if fields.is_empty() => {
            Err(invalid_schema(path, "schema must not be empty"))
        }
        Value::Object(fields) => fields
            .iter()
            .map(|(name, raw)| Ok((name.clone(), parse_field(name, raw, path)?)))
            .collect::<Result<_, _>>()
            .map(SchemaSpec::Object),
        _ => Err(invalid_schema(
            path,
            "expected a type name, an array, or an object",
        )),
    }
}

fn parse_field(name: &str, raw: &Value, parent: &str) -> Result<SchemaField, AiError> {
    if name.trim().is_empty() {
        return Err(invalid_schema(parent, "field names must not be blank"));
    }
    let path = format!("{parent}.{name}");
    let optional_type = raw.as_str().and_then(|raw| raw.strip_suffix('?'));
    let spec = match optional_type {
        Some(type_name) => parse_spec(&Value::from(type_name), &path)?,
        None => parse_spec(raw, &path)?,
    };
    Ok(SchemaField {
        spec,
        optional: optional_type.is_some(),
    })
}

#[must_use]
pub fn schema_to_json_schema(spec: &SchemaSpec) -> Value {
    match spec {
        SchemaSpec::Array(item) => json!({
            "type": "array",
            "items": schema_to_json_schema(item),
        }),
        SchemaSpec::Object(fields) => {
            let properties: Map<String, Value> = fields
                .iter()
                .map(|(name, field)| (name.clone(), field_to_json_schema(field)))
                .collect();
            json!({
                "type": "object",
                "properties": properties,
                "required": fields.keys().collect::<Vec<_>>(),
                "additionalProperties": false,
            })
        }
        primitive => json!({ "type": primitive.type_name() }),
    }
}

fn field_to_json_schema(field: &SchemaField) -> Value {
    if field.optional {
        json!({ "type": [field.spec.type_name(), "null"] })
    } else {
        schema_to_json_schema(&field.spec)
    }
}

pub fn validate_against_schema(value: Value, spec: &SchemaSpec) -> PluginResult<Value> {
    Ok(validate(value, spec, "$")?)
}

fn mismatch(path: &str, message: impl Into<String>) -> AiError {
    AiError::SchemaMismatch {
        path: path.to_string(),
        message: message.into(),
    }
}

fn validate(value: Value, spec: &SchemaSpec, path: &str) -> Result<Value, AiError> {
    match (spec, value) {
        (SchemaSpec::Array(item), Value::Array(values)) => values
            .into_iter()
            .enumerate()
            .map(|(index, value)| validate(value, item, &format!("{path}[{index}]")))
            .collect::<Result<_, _>>()
            .map(Value::Array),
        (SchemaSpec::Object(fields), Value::Object(values)) => {
            validate_object(values, fields, path).map(Value::Object)
        }
        (_, value) if matches_primitive(&value, spec) => Ok(value),
        (_, value) => Err(mismatch(
            path,
            format!(
                "expected {}, got {}",
                spec.type_name(),
                json_type_name(&value)
            ),
        )),
    }
}

fn validate_object(
    mut values: Map<String, Value>,
    fields: &BTreeMap<String, SchemaField>,
    path: &str,
) -> Result<Map<String, Value>, AiError> {
    let mut validated = Map::with_capacity(fields.len());
    for (name, field) in fields {
        match values.remove(name) {
            None | Some(Value::Null) if field.optional => {}
            None => return Err(mismatch(path, format!("missing required field `{name}`"))),
            Some(value) => {
                let value = validate(value, &field.spec, &format!("{path}.{name}"))?;
                validated.insert(name.clone(), value);
            }
        }
    }
    match values.keys().next() {
        Some(unexpected) => Err(mismatch(path, format!("unexpected field `{unexpected}`"))),
        None => Ok(validated),
    }
}

fn matches_primitive(value: &Value, spec: &SchemaSpec) -> bool {
    let finite = value.as_f64().filter(|number| number.is_finite());
    match spec {
        SchemaSpec::String => value.is_string(),
        SchemaSpec::Boolean => value.is_boolean(),
        SchemaSpec::Number => finite.is_some(),
        SchemaSpec::Integer => finite.is_some_and(|number| number.fract() == 0.0),
        SchemaSpec::Array(_) | SchemaSpec::Object(_) => false,
    }
}

const fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    response_format: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'static str,
    content: ChatContent<'a>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(untagged)]
enum ChatContent<'a> {
    Text(&'a str),
    Parts(&'a [ContentPart<'a>]),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentPart<'a> {
    Text { text: &'a str },
    ImageUrl { image_url: ImageUrl },
}

#[derive(Serialize)]
struct ImageUrl {
    url: String,
}

#[derive(Deserialize)]
struct ChatCompletion {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatReply,
}

#[derive(Deserialize)]
struct ChatReply {
    content: Option<ReplyContent>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReplyContent {
    Text(String),
    Parts(Vec<ReplyPart>),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ReplyPart {
    #[serde(alias = "output_text")]
    Text { text: String },
    #[serde(other)]
    Other,
}

impl ReplyContent {
    fn into_text(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::Parts(parts) => parts
                .into_iter()
                .filter_map(|part| match part {
                    ReplyPart::Text { text } => Some(text),
                    ReplyPart::Other => None,
                })
                .collect(),
        }
    }
}

pub async fn execute(request: AiStructuredRequest, policy: &AiPolicy) -> PluginResult<Value> {
    let timeout = request.timeout;
    let value = tokio::time::timeout(timeout, complete(&request, policy))
        .await
        .map_err(|_| AiError::Timeout(timeout))??;
    Ok(value)
}

async fn complete(request: &AiStructuredRequest, policy: &AiPolicy) -> Result<Value, AiError> {
    let endpoint = Endpoint::resolve(request, policy)?;
    let json_schema = schema_to_json_schema(&request.schema);
    let parts = image_parts(request);
    let content = if parts.is_empty() {
        ChatContent::Text(&request.prompt)
    } else {
        ChatContent::Parts(&parts)
    };

    let strict_format = json!({
        "type": "json_schema",
        "json_schema": { "name": SCHEMA_NAME, "strict": true, "schema": json_schema },
    });
    let mut response = endpoint
        .send(request, request.system.as_deref(), content, strict_format)
        .await?;

    if matches!(
        response.status(),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
    ) {
        let system = json_only_system(request.system.as_deref(), &json_schema);
        let loose_format = json!({ "type": "json_object" });
        response = endpoint
            .send(request, Some(&system), content, loose_format)
            .await?;
    }

    let status = response.status();
    let body = read_body(response, policy.max_response_bytes).await?;
    if !status.is_success() {
        return Err(AiError::Status {
            status,
            message: describe_failure(&body, request.api_key.as_deref()),
        });
    }
    validate(parse_completion(&body)?, &request.schema, "$")
}

fn image_parts(request: &AiStructuredRequest) -> Vec<ContentPart<'_>> {
    if request.images.is_empty() {
        return Vec::new();
    }
    let text = ContentPart::Text {
        text: &request.prompt,
    };
    let images = request.images.iter().map(|image| ContentPart::ImageUrl {
        image_url: ImageUrl {
            url: image.data_uri(),
        },
    });
    [text].into_iter().chain(images).collect()
}

struct Endpoint {
    client: Client,
    url: Url,
    authorization: Option<HeaderValue>,
}

impl Endpoint {
    fn resolve(request: &AiStructuredRequest, policy: &AiPolicy) -> Result<Self, AiError> {
        let mut url = Url::parse(request.base_url.trim())?;
        ensure_allowed_url(&url, &policy.allowed_hosts)?;
        let path = format!("{}{COMPLETIONS_PATH}", url.path().trim_end_matches('/'));
        url.set_path(&path);

        Ok(Self {
            client: Client::builder()
                .redirect(Policy::none())
                .no_proxy()
                .user_agent(USER_AGENT)
                .build()?,
            url,
            authorization: request.api_key.as_deref().map(bearer).transpose()?,
        })
    }

    async fn send(
        &self,
        request: &AiStructuredRequest,
        system: Option<&str>,
        content: ChatContent<'_>,
        response_format: Value,
    ) -> Result<Response, AiError> {
        let system = system.map(|text| ChatMessage {
            role: "system",
            content: ChatContent::Text(text),
        });
        let user = ChatMessage {
            role: "user",
            content,
        };
        let mut builder = self.client.post(self.url.clone()).json(&ChatRequest {
            model: &request.model,
            messages: system.into_iter().chain([user]).collect(),
            response_format,
            temperature: request.temperature,
            max_tokens: request.max_tokens,
        });
        if let Some(authorization) = &self.authorization {
            builder = builder.header(AUTHORIZATION, authorization.clone());
        }
        Ok(builder.send().await?)
    }
}

fn bearer(api_key: &str) -> Result<HeaderValue, AiError> {
    let mut value =
        HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|_| AiError::InvalidApiKey)?;
    value.set_sensitive(true);
    Ok(value)
}

fn json_only_system(system: Option<&str>, json_schema: &Value) -> String {
    let instruction = format!(
        "Respond with a single JSON object matching this JSON Schema, without prose or markdown: {json_schema}"
    );
    match system {
        Some(system) => format!("{system}\n\n{instruction}"),
        None => instruction,
    }
}

fn describe_failure(body: &[u8], api_key: Option<&str>) -> String {
    let parsed: Value = serde_json::from_slice(body).unwrap_or_default();
    let message = parsed["error"]["message"]
        .as_str()
        .or_else(|| parsed["error"].as_str())
        .map_or_else(|| String::from_utf8_lossy(body), Into::into);
    let redacted = match api_key {
        Some(api_key) => message.replace(api_key, REDACTED),
        None => message.into_owned(),
    };
    redacted.trim().chars().take(MAX_ERROR_CHARS).collect()
}

fn parse_completion(body: &[u8]) -> Result<Value, AiError> {
    let completion: ChatCompletion =
        serde_json::from_slice(body).map_err(AiError::MalformedCompletion)?;
    let text = completion
        .choices
        .into_iter()
        .next()
        .and_then(|choice| choice.message.content)
        .map(ReplyContent::into_text)
        .filter(|text| !text.trim().is_empty())
        .ok_or(AiError::MissingContent)?;
    serde_json::from_str(strip_code_fence(&text)).map_err(AiError::InvalidJson)
}

fn strip_code_fence(content: &str) -> &str {
    let content = content.trim();
    if content.starts_with('{') {
        return content;
    }
    let Some((_, fenced)) = content.split_once(CODE_FENCE) else {
        return content;
    };
    fenced
        .rsplit_once(CODE_FENCE)
        .map_or(fenced, |(body, _)| body)
        .trim_start_matches(|c: char| c.is_ascii_alphanumeric())
        .trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_dsl_converts_to_json_schema_and_validates_output_strictly() {
        let spec = SchemaSpec::parse(&json!({
            "name": "string",
            "count": "integer",
            "score": "number?",
            "tags": ["string"],
            "authors": [{ "verified": "boolean" }],
        }))
        .unwrap();
        assert_eq!(
            schema_to_json_schema(&spec),
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "count": { "type": "integer" },
                    "score": { "type": ["number", "null"] },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "authors": { "type": "array", "items": {
                        "type": "object",
                        "properties": { "verified": { "type": "boolean" } },
                        "required": ["verified"],
                        "additionalProperties": false,
                    } },
                },
                "required": ["authors", "count", "name", "score", "tags"],
                "additionalProperties": false,
            })
        );

        let base = json!({
            "name": "a", "count": 2, "tags": ["x"], "authors": [{ "verified": true }],
        });
        let with = |field: &str, value: Value| {
            let mut output = base.clone();
            output[field] = value;
            output
        };
        assert_eq!(validate_against_schema(base.clone(), &spec).unwrap(), base);
        assert_eq!(
            validate_against_schema(with("score", Value::Null), &spec).unwrap(),
            base
        );
        assert!(validate_against_schema(with("score", json!(0.5)), &spec).is_ok());

        let mut missing = base.clone();
        missing.as_object_mut().unwrap().remove("name");
        let rejected = [
            (missing, "at $: missing required field `name`"),
            (with("extra", json!(1)), "at $: unexpected field `extra`"),
            (
                with("name", Value::Null),
                "at $.name: expected string, got null",
            ),
            (
                with("count", json!(1.5)),
                "at $.count: expected integer, got number",
            ),
            (
                with("score", json!("0.5")),
                "at $.score: expected number, got string",
            ),
            (
                with("tags", json!(["x", 1])),
                "at $.tags[1]: expected string, got number",
            ),
            (
                with("authors", json!([{ "verified": 1 }])),
                "at $.authors[0].verified: expected boolean, got number",
            ),
            (json!([]), "at $: expected object, got array"),
        ];
        for (output, expected) in rejected {
            let error = validate_against_schema(output, &spec)
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{error} vs {expected}");
        }

        let malformed = [
            json!({}),
            json!("string"),
            json!(["string"]),
            json!({ "a": "text" }),
            json!({ "a": "string??" }),
            json!({ "a": 1 }),
            json!({ "a": [] }),
            json!({ "a": ["string", "number"] }),
            json!({ "a": ["string?"] }),
            json!({ "a": {} }),
            json!({ " ": "string" }),
        ];
        for raw in malformed {
            let error = SchemaSpec::parse(&raw).unwrap_err().to_string();
            assert!(error.contains("invalid schema at $"), "{raw}: {error}");
        }
    }

    #[test]
    fn completion_content_is_decoded_from_fences_and_text_parts() {
        let decode = |content: Value| {
            let body = json!({ "choices": [{ "message": { "content": content } }] });
            parse_completion(body.to_string().as_bytes())
        };
        let expected = json!({ "code": "```x```" });
        let raw = expected.to_string();

        let accepted = [
            json!(raw),
            json!(format!("```json\n{raw}\n```")),
            json!(format!("```{raw}```")),
            json!(format!("Here you go:\n```JSON\r\n{raw}\r\n```\nDone.")),
            json!([
                { "type": "reasoning", "text": "hmm" },
                { "type": "text", "text": &raw[..5] },
                { "type": "output_text", "text": &raw[5..] },
            ]),
        ];
        for content in accepted {
            assert_eq!(decode(content.clone()).unwrap(), expected, "{content}");
        }

        for content in [Value::Null, json!("  "), json!([{ "type": "refusal" }])] {
            assert!(matches!(decode(content), Err(AiError::MissingContent)));
        }
        assert!(matches!(
            decode(json!("```json\n{\"a\":\n```")),
            Err(AiError::InvalidJson(_))
        ));
    }
}
