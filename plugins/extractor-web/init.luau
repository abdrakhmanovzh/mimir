local HEAD_TIMEOUT_MS = 4000
local OG_IMAGE_TIMEOUT_MS = 4000
local OEMBED_TIMEOUT_MS = 4000
local MAX_FETCH_BYTES = 10 * 1024 * 1024
local MAX_BLOB_READ_BYTES = 24 * 1024 * 1024
local MAX_TITLE_CHARS = 80
local MAX_UTF8_BYTES_PER_CHAR = 4
local ARTICLE_MIN_LENGTH = 400

local GENERIC_MIME = "application/octet-stream"

local SOFT_BLOCK_STATUSES = {
	[401] = true,
	[403] = true,
	[429] = true,
}

local HTML_MIMES = {
	["text/html"] = true,
	["application/xhtml+xml"] = true,
}

local CODE_MIMES = {
	["application/json"] = true,
	["application/xml"] = true,
	["application/javascript"] = true,
	["application/x-javascript"] = true,
	["application/typescript"] = true,
	["application/x-sh"] = true,
	["application/yaml"] = true,
	["application/x-yaml"] = true,
	["application/toml"] = true,
	["application/sql"] = true,
	["text/css"] = true,
	["text/html"] = true,
	["text/javascript"] = true,
	["text/typescript"] = true,
	["text/xml"] = true,
	["text/yaml"] = true,
}

local CODE_EXTENSIONS = {}
for extension in
	string.gmatch(
		"bash c cc cpp cs css go h hpp html java js json jsx kt lua luau mjs php pl py rb rs scala sh sql swift toml ts tsx vue xml yaml yml zig zsh",
		"%a+"
	)
do
	CODE_EXTENSIONS[extension] = true
end

local SCREENSHOT_MARKERS = { "screenshot", "screen shot", "capture" }

local function starts_with(value, prefix)
	return string.sub(value, 1, #prefix) == prefix
end

local function ends_with(value, suffix)
	return #value >= #suffix and string.sub(value, -#suffix) == suffix
end

local function is_continuation_byte(byte)
	return byte ~= nil and byte >= 0x80 and byte < 0xC0
end

local function truncate_bytes(value, max_bytes)
	if #value <= max_bytes then
		return value
	end
	local cut = max_bytes
	while cut > 0 and max_bytes - cut < MAX_UTF8_BYTES_PER_CHAR and is_continuation_byte(string.byte(value, cut + 1)) do
		cut -= 1
	end
	return string.sub(value, 1, cut)
end

local function byte_to_char(byte)
	return utf8.char(string.byte(byte))
end

local function repair_run(run)
	if utf8.len(run) then
		return run
	end
	return (string.gsub(run, ".", byte_to_char))
end

local function to_utf8(value)
	if utf8.len(value) then
		return value
	end
	return (string.gsub(value, "[\128-\255]+", repair_run))
end

local function truncate_chars(value, max_chars)
	local limit = math.max(0, math.floor(max_chars))
	local text = to_utf8(truncate_bytes(value, limit * MAX_UTF8_BYTES_PER_CHAR))
	local cut = utf8.offset(text, limit + 1)
	return if cut then string.sub(text, 1, cut - 1) else text
end

local function bounded_text(value)
	return truncate_chars(value, mimir.config.max_extracted_chars)
end

local function first_line(text)
	for line in string.gmatch(text, "[^\r\n]+") do
		local start = string.find(line, "%S")
		if start then
			local title = truncate_chars(string.sub(line, start), MAX_TITLE_CHARS)
			return (string.gsub(title, "%s+$", ""))
		end
	end
	return nil
end

local function normalize_mime(content_type)
	local mime = content_type and string.match(content_type, "^%s*([^;,%s]+)")
	return mime and string.lower(mime)
end

local function is_html(mime)
	return mime == nil or HTML_MIMES[mime] == true
end

local function is_code_mime(mime)
	return CODE_MIMES[mime] == true
		or starts_with(mime, "text/x-")
		or ends_with(mime, "+json")
		or ends_with(mime, "+xml")
end

local function is_text(mime)
	return starts_with(mime, "text/") or is_code_mime(mime)
end

local function text_kind(mime, filename)
	local extension = string.match(filename or "", "%.(%w+)$")
	if is_code_mime(mime) or (extension and CODE_EXTENSIONS[string.lower(extension)]) then
		return "code"
	end
	return "note"
end

local function binary_kind(mime)
	if mime == "application/pdf" then
		return "pdf"
	elseif starts_with(mime, "video/") then
		return "video"
	elseif starts_with(mime, "audio/") then
		return "audio"
	end
	return "file"
end

local function uploaded_image_kind(filename)
	local name = string.lower(filename or "")
	for _, marker in SCREENSHOT_MARKERS do
		if string.find(name, marker, 1, true) then
			return "screenshot"
		end
	end
	return "image"
end

local function percent_decode(value)
	return (string.gsub(value, "%%(%x%x)", function(hex)
		return string.char(tonumber(hex, 16))
	end))
end

local function percent_encode(value)
	return (string.gsub(value, "[^%w%-._~]", function(byte)
		return string.format("%%%02X", string.byte(byte))
	end))
end

local function title_from_url(url)
	local location = string.match(url, "^[^?#]*")
	local host, path = string.match(location, "^%a[%w+.-]*://([^/]*)(.*)$")
	local clean_host = host and string.gsub(host, "^[Ww][Ww][Ww]%.", "")
	local last_segment = nil
	for segment in string.gmatch(path or "", "[^/]+") do
		last_segment = segment
	end
	local filename = last_segment and first_line(to_utf8(percent_decode(last_segment)))
	return filename or clean_host or url
end

local function preview_filename(source_name, format)
	local stem = string.gsub(source_name or "", "%.%w+$", "")
	return `{if stem == "" then "image" else stem}-preview.{format}`
end

local function write_preview(bytes, source_name)
	local thumbnail = mimir.image.thumbnail(bytes, {
		max_width = mimir.config.thumbnail_max_width,
		max_height = mimir.config.thumbnail_max_height,
		format = mimir.config.thumbnail_format,
	})
	local preview = mimir.blobs.write({
		role = "preview",
		mime_type = thumbnail.mime_type,
		bytes = thumbnail.bytes,
		width = thumbnail.width,
		height = thumbnail.height,
		filename = preview_filename(source_name, thumbnail.format),
	})
	return preview.id
end

local function best_effort(label, action, ...)
	local ok, result = pcall(action, ...)
	if ok then
		return result
	end
	mimir.log.warn(`{label}: {string.match(tostring(result), "^[^\r\n]*")}`)
	return nil
end

local function describe_image(bytes, source_name)
	local info = best_effort("image inspection failed", mimir.image.inspect, bytes)
	if info == nil then
		return nil
	end
	return {
		mime_type = info.mime_type,
		width = info.width,
		height = info.height,
		format = info.format,
		preview_blob_id = best_effort("preview generation failed", write_preview, bytes, source_name),
	}
end

local function read_blob_bytes(blob)
	if blob.byte_size > MAX_BLOB_READ_BYTES then
		mimir.log.warn(`blob {blob.id} is too large to inspect`)
		return nil
	end
	local stored = mimir.blobs.read(blob.id)
	if stored == nil then
		error(`blob {blob.id} is missing from storage`, 0)
	end
	return stored.bytes
end

local function extract_blob(item, blob)
	local mime = normalize_mime(blob.mime_type) or GENERIC_MIME
	local title = blob.filename or first_line(item.raw_text or "")
	local is_image = starts_with(mime, "image/")

	if is_image or mime == GENERIC_MIME then
		local bytes = read_blob_bytes(blob)
		local image = bytes and describe_image(bytes, blob.filename)
		if is_image or image then
			return {
				detected_kind = uploaded_image_kind(blob.filename),
				title = title,
				data = image or { mime_type = mime },
			}
		end
	end

	if is_text(mime) then
		local bytes = read_blob_bytes(blob)
		return {
			detected_kind = text_kind(mime, blob.filename),
			title = title,
			extracted_text = bytes and bounded_text(bytes),
			data = { mime_type = mime },
		}
	end

	return {
		detected_kind = binary_kind(mime),
		title = title,
		data = { mime_type = mime, byte_size = blob.byte_size },
	}
end

local function is_success(response)
	return response.status >= 200 and response.status < 300
end

local function fetch_raw(url, timeout_ms)
	return mimir.http.get(url, { timeout_ms = timeout_ms, max_bytes = MAX_FETCH_BYTES })
end

local function fetch(url, timeout_ms)
	local response = fetch_raw(url, timeout_ms)
	if not is_success(response) then
		error(`source returned HTTP {response.status}`, 0)
	end
	return response
end

local function content_length_of(response)
	return tonumber(response.headers["content-length"])
end

local function needs_body(mime, content_length)
	if is_html(mime) then
		return true
	end
	local is_readable = starts_with(mime, "image/") or is_text(mime)
	return is_readable and (content_length or 0) <= MAX_FETCH_BYTES
end

local function probe(url)
	local ok, head = pcall(mimir.http.head, url, { timeout_ms = HEAD_TIMEOUT_MS })
	if ok and is_success(head) then
		local mime = normalize_mime(head.headers["content-type"])
		if not needs_body(mime, content_length_of(head)) then
			return head, nil
		end
	end
	local response = fetch_raw(url)
	if not is_success(response) then
		if SOFT_BLOCK_STATUSES[response.status] then
			return response, nil
		end
		error(`source returned HTTP {response.status}`, 0)
	end
	return response, response.body
end

local function fetch_og_preview(og_image)
	local response = fetch(og_image, OG_IMAGE_TIMEOUT_MS)
	return write_preview(response.body, title_from_url(response.url))
end

local function page_kind(text)
	return if #text >= ARTICLE_MIN_LENGTH then "article" else "webpage"
end

local function extract_html(response, body, mime)
	local page = mimir.html.extract(body, response.url)
	local preview_blob_id = nil
	if mimir.config.fetch_og_image and page.og_image then
		preview_blob_id = best_effort("og:image preview failed", fetch_og_preview, page.og_image)
	end

	return {
		detected_kind = page_kind(page.text),
		title = page.title or title_from_url(response.url),
		summary = page.description,
		extracted_text = bounded_text(page.text),
		data = {
			final_url = response.url,
			canonical_url = page.canonical_url,
			site_name = page.site_name,
			author = page.author,
			og_image = page.og_image,
			preview_blob_id = preview_blob_id,
			content_type = mime,
		},
	}
end

local function embed_field(embed, key)
	local value = embed[key]
	if type(value) == "string" and string.find(value, "%S") then
		return value
	end
	return nil
end

local function require_embed_field(embed, key)
	return embed_field(embed, key) or error(`oEmbed answer has no {key}`, 0)
end

local function clean_tweet_html(raw)
	local cleaned = string.gsub(raw, "<a[^>]*>%s*https?://t%.co/[^<]*</a>", "")
	cleaned = string.gsub(cleaned, "<a[^>]*>%s*pic%.twitter%.com/[^<]*</a>", "")
	cleaned = string.gsub(cleaned, "([^%s>])(<a[%s>])", "%1 %2")
	return cleaned
end

local function clean_tweet_text(raw)
	local cleaned = string.gsub(raw, "https?://t%.co/[%w]+", "")
	cleaned = string.gsub(cleaned, "pic%.twitter%.com/[%w]+", "")
	local lines = {}
	for line in string.gmatch(cleaned, "[^\r\n]+") do
		local trimmed = string.gsub(string.gsub(line, "^%s+", ""), "%s+$", "")
		trimmed = string.gsub(trimmed, "  +", " ")
		if trimmed ~= "" then
			table.insert(lines, trimmed)
		end
	end
	return table.concat(lines, "\n")
end

local function describe_tweet(embed)
	local html = require_embed_field(embed, "html")
	local inner = clean_tweet_html(string.match(html, "<p[^>]*>(.-)</p>") or html)
	local text = clean_tweet_text(mimir.html.extract(inner).text)
	local author = embed_field(embed, "author_name")
	local headline = first_line(text)
	if author then
		headline = first_line(if headline then `{author} on X: {headline}` else `{author} on X`)
	end
	local summary = if text ~= "" then truncate_chars(text, 400) else nil
	return {
		detected_kind = page_kind(text),
		title = headline or error("oEmbed answer has no text", 0),
		summary = summary,
		extracted_text = bounded_text(text),
	}
end

local function describe_video(embed)
	local author = embed_field(embed, "author_name")
	return {
		detected_kind = "video",
		title = require_embed_field(embed, "title"),
		summary = author and `Video by {author} on YouTube`,
	}
end

local function describe_reddit_post(embed)
	local html = embed_field(embed, "html")
	local text = html and mimir.html.extract(html).text or ""
	return {
		detected_kind = page_kind(text),
		title = require_embed_field(embed, "title"),
		extracted_text = bounded_text(text),
	}
end

local TWEET_PATHS = { "/status/%d+" }
local VIDEO_PATHS = { "^/watch$", "^/shorts/[%w_-]+", "^/live/[%w_-]+" }
local REDDIT_PATHS = { "^/r/[^/]+/comments/%w+" }

local OEMBED_PROVIDERS = {
	{
		id = "twitter",
		site_name = "X",
		base_url = "https://publish.x.com/oembed",
		parameters = "&omit_script=true",
		describe = describe_tweet,
		paths_by_host = {
			["x.com"] = TWEET_PATHS,
			["mobile.x.com"] = TWEET_PATHS,
			["twitter.com"] = TWEET_PATHS,
			["mobile.twitter.com"] = TWEET_PATHS,
		},
	},
	{
		id = "youtube",
		site_name = "YouTube",
		base_url = "https://www.youtube.com/oembed",
		parameters = "&format=json",
		describe = describe_video,
		paths_by_host = {
			["youtube.com"] = VIDEO_PATHS,
			["m.youtube.com"] = VIDEO_PATHS,
			["music.youtube.com"] = VIDEO_PATHS,
			["youtu.be"] = { "^/[%w_-]+" },
		},
	},
	{
		id = "reddit",
		site_name = "Reddit",
		base_url = "https://www.reddit.com/oembed",
		parameters = "",
		describe = describe_reddit_post,
		paths_by_host = {
			["reddit.com"] = REDDIT_PATHS,
			["old.reddit.com"] = REDDIT_PATHS,
			["new.reddit.com"] = REDDIT_PATHS,
		},
	},
}

local function oembed_provider_for(url)
	local authority, path = string.match(url, "^[Hh][Tt][Tt][Pp][Ss]?://([^/?#]+)([^?#]*)")
	if authority == nil then
		return nil
	end
	local host = string.gsub(string.lower(authority), "^www%.", "")
	for _, provider in OEMBED_PROVIDERS do
		for _, pattern in provider.paths_by_host[host] or {} do
			if string.find(path, pattern) then
				return provider
			end
		end
	end
	return nil
end

local function extract_oembed(provider, url)
	local base_url = mimir.config.oembed_base_urls[provider.id] or provider.base_url
	local response = fetch(`{base_url}?url={percent_encode(url)}{provider.parameters}`, OEMBED_TIMEOUT_MS)
	local embed = mimir.json.decode(response.body)
	local extracted = provider.describe(embed)

	local thumbnail_url = embed_field(embed, "thumbnail_url")
	local preview_blob_id = nil
	if mimir.config.fetch_og_image and thumbnail_url then
		preview_blob_id = best_effort("oEmbed thumbnail failed", fetch_og_preview, thumbnail_url)
	end
	extracted.data = {
		final_url = url,
		site_name = provider.site_name,
		author = embed_field(embed, "author_name"),
		og_image = thumbnail_url,
		preview_blob_id = preview_blob_id,
	}
	return extracted
end

local function extract_url(url)
	local provider = oembed_provider_for(url)
	local embedded = provider and best_effort(`{provider.id} oEmbed failed`, extract_oembed, provider, url)
	if embedded then
		return embedded
	end

	local response, body = probe(url)
	if not is_success(response) then
		return {
			detected_kind = "bookmark",
			title = title_from_url(response.url),
			data = { final_url = response.url, fetch_status = response.status },
		}
	end
	local mime = normalize_mime(response.headers["content-type"])
	if is_html(mime) then
		return extract_html(response, body, mime)
	end

	local title = title_from_url(response.url)
	if starts_with(mime, "image/") then
		local data = body and describe_image(body, title) or { mime_type = mime }
		data.final_url = response.url
		return { detected_kind = "image", title = title, data = data }
	end

	if is_text(mime) then
		return {
			detected_kind = text_kind(mime, title),
			title = title,
			extracted_text = body and bounded_text(body),
			data = { final_url = response.url, content_type = mime },
		}
	end

	return {
		detected_kind = binary_kind(mime),
		title = title,
		data = {
			final_url = response.url,
			content_type = mime,
			content_length = content_length_of(response),
		},
	}
end

local function find_original(blobs)
	for _, blob in blobs do
		if blob.role == "original" then
			return blob
		end
	end
	return nil
end

return {
	["item.extract"] = function(ctx)
		local item = ctx.item
		if item.source_url ~= nil then
			return extract_url(item.source_url)
		end

		local original = find_original(ctx.blobs)
		if original ~= nil then
			return extract_blob(item, original)
		end

		if item.raw_text ~= nil then
			return { detected_kind = "note", title = first_line(item.raw_text) }
		end
		return nil
	end,
}
