local ACTIONS = {}
local MAX_ERROR_CHARS = 300
local REDACTED = "[redacted]"
local COMPLETIONS_PATH = "/chat/completions"

local function non_empty(value)
	local start = type(value) == "string" and string.find(value, "%S")
	return if start then string.match(value, ".*%S", start) else nil
end

local function truncate_chars(value, max_chars)
	local cut = utf8.offset(value, max_chars + 1)
	return if cut and cut <= #value then string.sub(value, 1, cut - 1) .. "…" else value
end

local function entries(value)
	return if type(value) == "table" then value else {}
end

local function resolve_api_key()
	local api_key = non_empty(mimir.config.api_key)
	local env_name = non_empty(mimir.config.api_key_env)
	if api_key or env_name == nil then
		return api_key
	end
	return non_empty(mimir.env.get(env_name)) or error(`missing api key in environment variable {env_name}`, 0)
end

local function endpoint(base_url, path)
	local base, query = string.match(base_url, "^%s*([^?#%s]*)(%S*)")
	base = string.gsub(base, "/+$", "")
	if string.sub(base, -#path) ~= path then
		base ..= path
	end
	return base .. query
end

local function safe_text(text, api_key)
	local redacted = if api_key then table.concat(string.split(text, api_key), REDACTED) else text
	return truncate_chars(redacted, MAX_ERROR_CHARS)
end

local function decode_json(text)
	local ok, value = pcall(mimir.json.decode, text)
	return if ok and type(value) == "table" then value else nil
end

local function failure_detail(body)
	local reply = decode_json(body)
	local failure = reply and (reply.error or entries(reply[1]).error)
	local message = if type(failure) == "table" then failure.message else failure
	if type(message) == "string" then
		return non_empty(message)
	end
	return if utf8.len(body) then non_empty(body) else nil
end

local function describe_failure(response, api_key)
	local summary = `the model returned HTTP {response.status}`
	local detail = failure_detail(response.body)
	return if detail then `{summary}: {safe_text(detail, api_key)}` else summary
end

local function read_request(input)
	local request = entries(input)
	if non_empty(request.prompt) == nil then
		error("complete needs a non-empty prompt", 0)
	end
	local messages = {}
	if non_empty(request.system) then
		table.insert(messages, { role = "system", content = request.system })
	end
	table.insert(messages, { role = "user", content = request.prompt })
	return {
		model = non_empty(request.model) or mimir.config.model,
		messages = messages,
		temperature = if type(request.temperature) == "number" then request.temperature else nil,
		response_format = if request.json == true then { type = "json_object" } else nil,
	}
end

local function send(request, api_key)
	local headers = { ["Content-Type"] = "application/json" }
	if api_key then
		headers["Authorization"] = `Bearer {api_key}`
	end
	local ok, response = pcall(mimir.http.request, {
		method = "POST",
		url = endpoint(mimir.config.base_url, COMPLETIONS_PATH),
		headers = headers,
		body = mimir.json.encode(request),
		follow_redirects = false,
		timeout_ms = mimir.config.timeout_ms,
	})
	if not ok then
		error(`the model request failed: {safe_text(tostring(response), api_key)}`, 0)
	end
	if response.status < 200 or response.status >= 300 then
		error(describe_failure(response, api_key), 0)
	end
	return entries(decode_json(response.body))
end

function ACTIONS.complete(ctx)
	local request = read_request(ctx.input)
	local reply = send(request, resolve_api_key())
	local text = entries(entries(entries(reply.choices)[1]).message).content
	if non_empty(text) == nil then
		error("the model returned no message content", 0)
	end
	return { text = text, model = non_empty(reply.model) or request.model }
end

return {
	["plugin.action"] = function(ctx)
		local action = ACTIONS[ctx.action] or error(`unknown llm action "{ctx.action}"`, 0)
		return action(ctx)
	end,
}
