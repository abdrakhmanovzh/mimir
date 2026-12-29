local MAX_TAGS = 8
local MAX_COLLECTIONS = 64
local MAX_READ_IMAGE_BYTES = 16 * 1024 * 1024
local MAX_IMAGE_BYTES = 6 * 1024 * 1024
local MAX_RESIZED_IMAGE_BYTES = 2 * 1024 * 1024
local MAX_IMAGE_EDGE = 1024
local MAX_ERROR_CHARS = 300
local REDACTED = "[redacted]"
local FEEDBACK_KEY = "feedback_v1"
local MAX_RECENT_FEEDBACK = 40

local VISUAL_KINDS = { image = true, screenshot = true }
local NON_WEB_KINDS = { screenshot = true, image = true, file = true, note = true }
local DIRECT_MEDIA_KINDS = {
	image = true,
	screenshot = true,
	file = true,
	pdf = true,
	video = true,
	audio = true,
	code = true,
}

local IMAGE_FORMATS = {
	["image/png"] = "png",
	["image/jpeg"] = "jpg",
	["image/webp"] = "webp",
	["image/gif"] = "gif",
}

local IMAGE_REJECTIONS = { [400] = true, [415] = true, [422] = true }

local KIND_DESCRIPTIONS = {
	article = "A long-form written piece to read, such as a blog post, essay, news story, or paper (not a product landing page or homepage)",
	snippet = "A short fragment of source code, a command, configuration or terminal output",
	note = "A thought, reminder or plain text written by the person who saved it",
	image = "A photo, illustration, diagram or other picture that is not a screen capture",
	screenshot = "A capture of a computer or phone screen showing an app, website or terminal",
	file = "A document, archive, recording or other file kept for its contents",
	bookmark = "A website, product landing page, tool, social post, gallery, or service saved to open later",
	reference = "Documentation, a specification, a manual or other material to look things up in",
}

local TAG_DESCRIPTIONS = {
	rust = {
		true_description = "The subject matter is the Rust programming language, its crates, tooling, or code written in Rust",
		false_description = "The item is about another language or topic and merely mentions Rust, or means rust in another sense",
	},
	ai = {
		true_description = "The subject matter is artificial intelligence, machine learning, language models, or building and using them",
		false_description = "The item merely mentions AI in passing, or was made or captured with an AI product but is about something else",
	},
	web = {
		true_description = "The subject matter is web development, HTML, CSS, JavaScript, browsers, or HTTP/web standards",
		false_description = "The item merely came from a website, social media post, or browser screenshot about an unrelated topic",
	},
	linux = {
		true_description = "The subject matter is Linux, its distributions, kernel, desktop environments, packaging, or administration",
		false_description = "The item merely shows or was captured on a Linux desktop or terminal while its subject is something else",
	},
	docs = {
		true_description = "Official documentation, API reference, specification, or technical manual",
		false_description = "A blog post, news announcement, social media post, or opinion piece",
	},
	tutorial = {
		true_description = "Step-by-step teaching material that shows the reader how to do or build something",
		false_description = "News, opinion, reference material, or a showcase that does not walk through the steps",
	},
	tool = {
		true_description = "A software tool, app, utility, library, or service worth remembering or using",
		false_description = "News, commentary, or a general post that merely mentions a product",
	},
	idea = {
		true_description = "An original idea, concept, or proposal for something to make, try, or explore later",
		false_description = "A finished product, factual report, reference, or task that does not propose anything new",
	},
	quote = {
		true_description = "A memorable saying or passage saved for its exact words, usually attributed to a person or work",
		false_description = "An ordinary post, article, or message, or text that merely contains a quotation",
	},
	bug = {
		true_description = "The content describes a software defect, error message, crash, or its investigation or fix",
		false_description = "The item is about software in general, or about insects, and reports no specific defect",
	},
	receipt = {
		true_description = "Proof of a purchase or payment, such as a receipt, invoice, or order confirmation",
		false_description = "A product page, price list, advertisement, or general discussion of money",
	},
	todo = {
		true_description = "A task, reminder, or checklist that the person who saved it still has to act on",
		false_description = "Informational content, or a post that merely describes work done or planned by others",
	},
	design = {
		true_description = "The content is about visual, product, graphic, or interface design, typography, color, or aesthetics",
		false_description = "The item merely happens to show a styled webpage or app whose topic is not design",
	},
	reading = {
		true_description = "A long-form article, essay, paper, or book chapter saved to read later",
		false_description = "A short post, screenshot, snippet, receipt, or quick reference",
	},
	security = {
		true_description = "The subject matter is computer security, vulnerabilities, attacks, cryptography, authentication, or privacy protection",
		false_description = "The item merely shows a login page, a permission prompt, or a passing mention of security",
	},
	database = {
		true_description = "The subject matter is databases, SQL, data modeling, queries, or storage engines",
		false_description = "The item merely shows a table or list of data, or mentions a product that uses a database",
	},
	cli = {
		true_description = "The subject matter is a command-line program, shell commands, scripting, or terminal workflows",
		false_description = "The item merely shows a terminal window, or mentions a command, while its subject is something else",
	},
	api = {
		true_description = "The subject matter is designing, documenting, or calling a programming interface, such as its endpoints or methods",
		false_description = "The item is about a product or service in general and merely mentions that it has an API",
	},
	ui = {
		true_description = "The content is specifically about user interfaces, UI components, layout, styling, or UX design",
		false_description = "The item is merely a screenshot of an app, browser, or social media post whose subject is something else",
	},
	video = {
		true_description = "The item itself is a video, film, or recording to watch, or its subject matter is making or editing video",
		false_description = "The item merely shows a video player, thumbnail, or embedded clip next to content about something else",
	},
}

local function non_empty(value)
	local start = value and string.find(value, "%S")
	return start and string.match(value, ".*%S", start)
end

local function truncate_chars(value, max_chars)
	local limit = math.max(1, math.floor(max_chars))
	local cut = utf8.offset(value, limit + 1)
	return if cut then string.sub(value, 1, cut - 1) else value
end

local function unique_labels(values)
	local labels = {}
	local seen = {}
	for _, value in values do
		local text = non_empty(value)
		local label = text and string.lower(text)
		if label and not seen[label] then
			seen[label] = true
			table.insert(labels, label)
		end
	end
	return labels
end

local function add_signal(signals, label, value)
	local text = non_empty(value)
	if text then
		table.insert(signals, `{label}: {text}`)
	end
end

local function usable_enrichments(enrichments)
	local usable = {}
	for _, enrichment in enrichments do
		if enrichment.error == nil then
			table.insert(usable, enrichment)
		end
	end
	return usable
end

local function add_attachments(signals, blobs)
	for _, blob in blobs do
		if blob.role ~= "preview" then
			add_signal(signals, "Attachment", `{blob.filename or "unnamed"} ({blob.mime_type})`)
		end
	end
end

local function build_state(ctx)
	local item = ctx.item
	local enrichments = usable_enrichments(ctx.enrichments)
	local signals = {}

	add_signal(signals, "URL", item.source_url)
	add_attachments(signals, ctx.blobs)
	for _, enrichment in enrichments do
		add_signal(signals, "Title", enrichment.title)
		add_signal(signals, "Description", enrichment.summary)
	end
	add_signal(signals, "User note", item.user_note)
	add_signal(signals, "Captured text", item.raw_text)
	for _, enrichment in enrichments do
		add_signal(signals, "Content", enrichment.extracted_text)
	end
	if #signals == 0 then
		return nil
	end

	if item.resolved_kind ~= "unknown" then
		table.insert(signals, 1, `Kind detected so far: {item.resolved_kind}`)
	end
	return truncate_chars(table.concat(signals, "\n"), mimir.config.max_prompt_chars)
end

local function has_text(ctx)
	local item = ctx.item
	if non_empty(item.source_url) or non_empty(item.user_note) or non_empty(item.raw_text) then
		return true
	end
	for _, enrichment in usable_enrichments(ctx.enrichments) do
		if non_empty(enrichment.summary) or non_empty(enrichment.extracted_text) then
			return true
		end
	end
	return false
end

local function find_image(blobs, role, max_bytes)
	for _, blob in blobs do
		if blob.role == role and IMAGE_FORMATS[blob.mime_type] and blob.byte_size <= max_bytes then
			return blob
		end
	end
	return nil
end

local function prepare_image(blob)
	local ok, resized = pcall(mimir.image.thumbnail, blob.bytes, {
		max_width = MAX_IMAGE_EDGE,
		max_height = MAX_IMAGE_EDGE,
		format = "jpeg",
	})
	if ok and resized and #resized.bytes <= MAX_RESIZED_IMAGE_BYTES then
		return { mime_type = resized.mime_type, data = resized.bytes }
	end
	if #blob.bytes <= MAX_IMAGE_BYTES then
		return { mime_type = blob.mime_type, data = blob.bytes }
	end
	return nil
end

local function read_preview(blobs)
	local preview = find_image(blobs, "preview", MAX_IMAGE_BYTES)
	local blob = preview and mimir.blobs.read(preview.id)
	return blob and prepare_image(blob)
end

local function read_image(ctx)
	if has_text(ctx) and not VISUAL_KINDS[ctx.item.resolved_kind] then
		local sends_cover = mimir.config.send_url_preview_image == true and non_empty(ctx.item.source_url) ~= nil
		return if sends_cover then read_preview(ctx.blobs) else nil
	end
	local original = find_image(ctx.blobs, "original", MAX_READ_IMAGE_BYTES)
	if original then
		local blob = mimir.blobs.read(original.id)
		local prepared = blob and prepare_image(blob)
		if prepared then
			return prepared
		end
	end
	return read_preview(ctx.blobs)
end

local function choice_question(instructions, labels, descriptions, noun)
	if #labels == 0 then
		return nil
	end
	local criteria = {}
	for _, label in labels do
		criteria[label] = descriptions[label] or `The {noun} "{label}" fits the item best`
	end
	return { type = "choice", instructions = instructions, criteria = criteria }
end

local function description_field(descriptions, field)
	local value = type(descriptions) == "table" and descriptions[field]
	return if type(value) == "string" then non_empty(value) else nil
end

local function tag_criteria(tag)
	local custom = mimir.config.tag_descriptions[tag]
	local fallback = TAG_DESCRIPTIONS[tag]
		or {
			true_description = `The core topic or purpose of the saved content itself is about "{tag}"`,
			false_description = `"{tag}" is unrelated, only mentioned in passing, or only describes the container/platform (such as a browser or screenshot frame)`,
		}
	return {
		true_description = description_field(custom, "true_description") or fallback.true_description,
		false_description = description_field(custom, "false_description") or fallback.false_description,
	}
end

local function tag_question(tag)
	return {
		type = "noul",
		instructions = `Is "{tag}" a main subject of this saved item's content (ignoring the app, browser, or website UI it was captured from)?`,
		criteria = tag_criteria(tag),
	}
end

local function collection_question(name)
	return {
		type = "noul",
		instructions = `Does this saved item belong in the collection "{name}"?`,
		criteria = {
			true_description = `The item clearly fits the theme of "{name}"`,
			false_description = `The item does not fit "{name}", or the match is doubtful`,
		},
	}
end

local function manual_collections(collections)
	local manual = {}
	for _, collection in collections do
		if collection.kind == "manual" then
			table.insert(manual, collection)
			if #manual >= MAX_COLLECTIONS then
				break
			end
		end
	end
	return manual
end

local function has_original_blob(blobs)
	for _, blob in blobs do
		if blob.role ~= "preview" then
			return true
		end
	end
	return false
end

local function is_webpage_url(ctx)
	return non_empty(ctx.item.source_url) ~= nil
		and not has_original_blob(ctx.blobs)
		and not DIRECT_MEDIA_KINDS[ctx.item.resolved_kind]
end

local function taxonomy_for(ctx)
	local all = unique_labels(mimir.config.taxonomy)
	if not is_webpage_url(ctx) then
		return all
	end
	local filtered = {}
	for _, kind in all do
		if not NON_WEB_KINDS[kind] then
			table.insert(filtered, kind)
		end
	end
	return if #filtered > 0 then filtered else all
end

local function kind_descriptions()
	local merged = {}
	for kind, description in KIND_DESCRIPTIONS do
		merged[kind] = description
	end
	local custom = mimir.config.kind_descriptions
	if type(custom) ~= "table" then
		return merged
	end
	for kind, description in custom do
		local label = type(kind) == "string" and non_empty(kind)
		local text = type(description) == "string" and non_empty(description)
		if label and text then
			merged[string.lower(label)] = text
		end
	end
	return merged
end

local function build_questions(ctx, tags, collections)
	local questions = {
		detected_kind = choice_question(
			"What kind of item is this?",
			taxonomy_for(ctx),
			kind_descriptions(),
			"kind"
		),
		category = choice_question(
			"Which category fits the subject matter of this item's content best, ignoring the app, browser, or website it was captured from?",
			unique_labels(mimir.config.categories),
			{},
			"category"
		),
	}
	for _, tag in tags do
		questions[`tag:{tag}`] = tag_question(tag)
	end
	for _, collection in collections do
		questions[`collection:{collection.id}`] = collection_question(collection.name)
	end
	return questions
end

local function bearer_auth(api_key)
	return "Authorization", `Bearer {api_key}`
end

local function google_auth(api_key)
	return "x-goog-api-key", api_key
end

local function systemone_body(state, image)
	if image == nil then
		return { state = state }
	end
	local asset = {
		type = "image",
		format = IMAGE_FORMATS[image.mime_type],
		data_base64 = mimir.base64.encode(image.data),
	}
	return {
		state = { text = state, images = { "image-1" } },
		assets = { ["image-1"] = asset },
	}, { ["TypeSafe-Danger-Zone-Images"] = "true" }
end

local function gemini_body(state, image)
	if image == nil then
		return { input = state }
	end
	return {
		input = {
			{ type = "text", text = state },
			{ type = "image", mime_type = image.mime_type, data = mimir.base64.encode(image.data) },
		},
	}
end

local function openai_body(state, image)
	if image == nil then
		return { input = state }
	end
	local url = `data:{image.mime_type};base64,{mimir.base64.encode(image.data)}`
	local content = {
		{ type = "input_text", text = state },
		{ type = "input_image", image_url = { url = url } },
	}
	return { input = { { role = "user", content = content } } }
end

local PROTOCOLS = {
	systemone = { path = "/systemone", auth = bearer_auth, body = systemone_body },
	gemini = { path = "/decisions", auth = google_auth, body = gemini_body },
	openai = { path = "/decisions", auth = bearer_auth, body = openai_body },
}

local function select_protocol(name)
	local protocol = PROTOCOLS[name]
	if protocol == nil then
		error(`unknown decision protocol "{name}", expected systemone, gemini, or openai`, 0)
	end
	return protocol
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
	local failure = reply and reply.error
	local message = if type(failure) == "table" then failure.message else failure
	if type(message) == "string" then
		return non_empty(message)
	end
	return utf8.len(body) and non_empty(body)
end

local function describe_failure(response, api_key)
	local summary = `decision endpoint returned HTTP {response.status}`
	local detail = failure_detail(response.body)
	return if detail then `{summary}: {safe_text(detail, api_key)}` else summary
end

local function unit_field(answer, name)
	local value = answer[name]
	if value == nil or type(value) == "userdata" then
		return nil
	end
	if type(value) ~= "number" or not (value >= 0 and value <= 1) then
		error(`{name} must be a number between 0 and 1, got {tostring(value)}`, 0)
	end
	return value
end

local function selected_option(answer, criteria)
	for _, name in { "choice", "selected" } do
		local option = answer[name]
		if type(option) == "string" then
			return if criteria[option] then option else error(`"{option}" is not one of the options`, 0)
		end
	end
	error("it has no choice", 0)
end

local function option_probabilities(answer)
	local probabilities = {}
	if type(answer.probabilities) == "table" then
		for option in answer.probabilities do
			probabilities[option] = unit_field(answer.probabilities, option)
		end
	end
	return probabilities
end

local function normalize_noul(answer)
	local probability = unit_field(answer, "noul") or unit_field(answer, "probability")
	return { probability = probability or error("it has no probability", 0) }
end

local function normalize_choice(answer, question)
	local choice = selected_option(answer, question.criteria)
	local probabilities = option_probabilities(answer)
	return {
		choice = choice,
		confidence = unit_field(answer, "confidence") or probabilities[choice] or unit_field(answer, "probability"),
	}
end

local NORMALIZERS = { noul = normalize_noul, choice = normalize_choice }

local function answers_by_id(answers)
	if answers[1] == nil then
		return answers
	end
	local by_id = {}
	for _, answer in answers do
		if type(answer) == "table" and type(answer.name) == "string" then
			by_id[answer.name] = answer
		end
	end
	return by_id
end

local function parse_answers(body, questions)
	local reply = decode_json(body)
	if reply == nil or type(reply.answers) ~= "table" then
		error("decision endpoint returned a reply without answers", 0)
	end
	local replied = answers_by_id(reply.answers)
	local answers = {}
	for id, question in questions do
		local answer = replied[id]
		if type(answer) ~= "table" then
			error(`decision endpoint did not answer question "{id}"`, 0)
		end
		local ok, normalized = pcall(NORMALIZERS[question.type], answer, question)
		if not ok then
			error(`decision endpoint returned an invalid answer to question "{id}": {tostring(normalized)}`, 0)
		end
		answers[id] = normalized
	end
	return answers
end

local function request_decision(protocol, api_key, state, questions, image)
	local body, headers = protocol.body(state, image)
	body.model = mimir.config.model
	body.questions = questions
	headers = headers or {}
	headers["Content-Type"] = "application/json"
	if api_key then
		local name, value = protocol.auth(api_key)
		headers[name] = value
	end
	return mimir.http.request({
		method = "POST",
		url = endpoint(mimir.config.base_url, protocol.path),
		headers = headers,
		body = mimir.json.encode(body),
		timeout_ms = mimir.config.timeout_ms,
		follow_redirects = false,
	})
end

local function decide(state, questions, image)
	local protocol = select_protocol(mimir.config.protocol)
	local api_key = resolve_api_key()
	local response = request_decision(protocol, api_key, state, questions, image)
	local image_fallback = nil
	if image and IMAGE_REJECTIONS[response.status] then
		local reason = describe_failure(response, api_key)
		image_fallback = reason
		mimir.log.warn(`model {mimir.config.model} rejected the image, classifying from text only: {reason}`)
		response = request_decision(protocol, api_key, state, questions)
	end
	if response.status < 200 or response.status >= 300 then
		error(describe_failure(response, api_key), 0)
	end
	local ok, answers = pcall(parse_answers, response.body, questions)
	if ok then
		return answers, image_fallback
	end
	return error(safe_text(tostring(answers), api_key), 0)
end

local function unit_number(value)
	return if type(value) == "number" and value >= 0 and value <= 1 then value else nil
end

local function lookup_label(map, label)
	if type(map) ~= "table" then
		return nil
	end
	local exact = map[label]
	if exact ~= nil then
		return exact
	end
	for key, value in map do
		if type(key) == "string" and string.lower(non_empty(key) or "") == label then
			return value
		end
	end
	return nil
end

local function threshold_for(tag, learned)
	local manual = unit_number(lookup_label(mimir.config.tag_thresholds, tag))
	if manual then
		return manual
	end
	if mimir.config.learn_from_feedback and type(learned) == "table" then
		local learned_threshold = unit_number(lookup_label(learned.thresholds, tag))
		if learned_threshold then
			return learned_threshold
		end
	end
	return mimir.config.tag_threshold
end

local function accepted_tags(answers, tags, learned)
	local accepted = {}
	for order, tag in tags do
		local probability = answers[`tag:{tag}`].probability
		if probability >= threshold_for(tag, learned) then
			table.insert(accepted, { tag = tag, probability = probability, order = order })
		end
	end
	table.sort(accepted, function(a, b)
		if a.probability == b.probability then
			return a.order < b.order
		end
		return a.probability > b.probability
	end)

	local names = {}
	for index = 1, math.min(#accepted, MAX_TAGS) do
		names[index] = accepted[index].tag
	end
	return names
end

local function accepted_collections(answers, collections)
	local ids = {}
	for _, collection in collections do
		if answers[`collection:{collection.id}`].probability >= mimir.config.collection_threshold then
			table.insert(ids, collection.id)
		end
	end
	return ids
end

local function collect_scores(answers)
	local scores = {}
	for id, answer in answers do
		scores[id] = answer.probability or answer.confidence
	end
	return scores
end

local function round4(value)
	return math.floor(value * 10000 + 0.5) / 10000
end

local function empty_array()
	return mimir.json.decode("[]")
end

local function empty_feedback()
	return { thresholds = {}, stats = {}, recent = empty_array() }
end

local function as_table(value)
	return if type(value) == "table" then value else {}
end

local function as_array(value)
	if type(value) ~= "table" or #value == 0 then
		return empty_array()
	end
	return value
end

local function read_feedback()
	local stored = mimir.kv.get(FEEDBACK_KEY)
	if type(stored) ~= "table" then
		return empty_feedback()
	end
	return {
		thresholds = as_table(stored.thresholds),
		stats = as_table(stored.stats),
		recent = as_array(stored.recent),
	}
end

local function learned_feedback()
	if not mimir.config.learn_from_feedback then
		return nil
	end
	local ok, state = pcall(read_feedback)
	if ok then
		return state
	end
	mimir.log.warn(`could not read learned thresholds, using configured ones: {tostring(state)}`)
	return nil
end

local function as_set(values)
	local set = {}
	if type(values) == "table" then
		for _, value in values do
			if type(value) == "string" then
				set[value] = true
			end
		end
	end
	return set
end

local function newly_present(current, previous)
	local before = as_set(previous)
	local added = {}
	if type(current) == "table" then
		for _, value in current do
			if type(value) == "string" and not before[value] then
				table.insert(added, value)
			end
		end
	end
	return added
end

local function own_enrichment(enrichments)
	local latest = nil
	for _, enrichment in enrichments do
		local usable = enrichment.plugin_id == mimir.plugin_id
			and enrichment.error == nil
			and type(enrichment.data) == "table"
			and type(enrichment.data.scores) == "table"
		if usable and (latest == nil or enrichment.updated_at >= latest.updated_at) then
			latest = enrichment
		end
	end
	return latest
end

local function learning_bounds()
	local min_t = math.clamp(tonumber(mimir.config.min_learned_threshold) or 0.45, 0.05, 0.95)
	local max_t = math.clamp(tonumber(mimir.config.max_learned_threshold) or 0.95, min_t, 0.99)
	local lr = math.clamp(tonumber(mimir.config.learning_rate) or 0.06, 0.005, 0.25)
	return min_t, max_t, lr
end

local function tag_stats(state, tag)
	local stats = state.stats[tag]
	if type(stats) ~= "table" then
		stats = {}
		state.stats[tag] = stats
	end
	for _, field in { "tp", "fp", "fn" } do
		if type(stats[field]) ~= "number" then
			stats[field] = 0
		end
	end
	return stats
end

local function remember(state, entry)
	table.insert(state.recent, entry)
	while #state.recent > MAX_RECENT_FEEDBACK do
		table.remove(state.recent, 1)
	end
end

local function base_threshold(state, tag)
	return unit_number(state.thresholds[tag]) or mimir.config.tag_threshold
end

local function learn_rejection(state, item_id, tag, score, bounds)
	local min_t, max_t, lr = table.unpack(bounds)
	local base = base_threshold(state, tag)
	local raised = if score then math.max(base, score) + lr else base + lr
	local next_t = round4(math.clamp(raised, min_t, max_t))
	tag_stats(state, tag).fp += 1
	state.thresholds[tag] = next_t
	remember(state, { item_id = item_id, tag = tag, outcome = "fp", score = score, threshold = next_t })
end

local function learn_confirmation(state, item_id, tag, score, bounds)
	local min_t, max_t, lr = table.unpack(bounds)
	tag_stats(state, tag).tp += 1
	local current = unit_number(state.thresholds[tag])
	if score and current and current > score then
		state.thresholds[tag] = round4(math.clamp(math.max(score, current - lr * 0.5), min_t, max_t))
	end
	remember(state, {
		item_id = item_id,
		tag = tag,
		outcome = "tp",
		score = score,
		threshold = state.thresholds[tag],
	})
end

local function learn_miss(state, item_id, tag, score, bounds)
	local min_t, max_t, lr = table.unpack(bounds)
	local base = base_threshold(state, tag)
	local next_t = round4(math.clamp(math.min(base, score) - lr, min_t, max_t))
	tag_stats(state, tag).fn += 1
	state.thresholds[tag] = next_t
	remember(state, { item_id = item_id, tag = tag, outcome = "fn", score = score, threshold = next_t })
end

local function learn_from_update(ctx)
	if not mimir.config.learn_from_feedback then
		return nil
	end
	local enrichment = own_enrichment(ctx.enrichments)
	if enrichment == nil then
		return nil
	end
	local removed = newly_present(ctx.item.removed_tags, ctx.previous.removed_tags)
	local added = newly_present(ctx.item.user_tags, ctx.previous.user_tags)
	if #removed == 0 and #added == 0 then
		return nil
	end

	local scores = enrichment.data.scores
	local auto_tags = as_set(enrichment.auto_tags)
	local bounds = { learning_bounds() }
	local state = read_feedback()
	local changed = false
	local item_id = ctx.item.id

	for _, tag in removed do
		local score = unit_number(scores[`tag:{tag}`])
		if score or auto_tags[tag] then
			learn_rejection(state, item_id, tag, score, bounds)
			changed = true
		end
	end
	for _, tag in added do
		local score = unit_number(scores[`tag:{tag}`])
		if auto_tags[tag] then
			learn_confirmation(state, item_id, tag, score, bounds)
			changed = true
		elseif score then
			learn_miss(state, item_id, tag, score, bounds)
			changed = true
		end
	end

	if changed then
		mimir.kv.set(FEEDBACK_KEY, state)
	end
	return nil
end

local function feedback_status()
	local state = read_feedback()
	return {
		learn_from_feedback = mimir.config.learn_from_feedback,
		default_threshold = mimir.config.tag_threshold,
		manual_thresholds = mimir.config.tag_thresholds,
		learned_thresholds = state.thresholds,
		stats = state.stats,
		recent = state.recent,
	}
end

local function reset_feedback(input)
	local tag = type(input) == "table" and type(input.tag) == "string" and non_empty(input.tag)
	if not tag then
		mimir.kv.delete(FEEDBACK_KEY)
		return { reset = "all" }
	end
	tag = string.lower(tag)
	local state = read_feedback()
	state.thresholds[tag] = nil
	state.stats[tag] = nil
	local kept = empty_array()
	for _, entry in state.recent do
		if type(entry) ~= "table" or entry.tag ~= tag then
			table.insert(kept, entry)
		end
	end
	state.recent = kept
	mimir.kv.set(FEEDBACK_KEY, state)
	return { reset = tag }
end

local ACTIONS = {
	feedback_status = function()
		return feedback_status()
	end,
	reset_feedback = reset_feedback,
}

return {
	["item.updated"] = learn_from_update,
	["plugin.action"] = function(ctx)
		local action = ACTIONS[ctx.action]
		if action == nil then
			error(`unknown action "{ctx.action}", expected feedback_status or reset_feedback`, 0)
		end
		return action(ctx.input)
	end,
	["item.classify"] = function(ctx)
		local state = build_state(ctx)
		if state == nil then
			return nil
		end

		local tags = unique_labels(mimir.config.tags)
		local collections = manual_collections(ctx.collections)
		local questions = build_questions(ctx, tags, collections)
		if next(questions) == nil then
			return nil
		end

		local learned = learned_feedback()
		local answers, image_fallback = decide(state, questions, read_image(ctx))
		local kind = answers.detected_kind or {}
		local category = answers.category or {}

		return {
			detected_kind = kind.choice,
			category = category.choice,
			auto_tags = accepted_tags(answers, tags, learned),
			collection_ids = accepted_collections(answers, collections),
			confidence = kind.confidence or category.confidence,
			data = {
				model = mimir.config.model,
				protocol = mimir.config.protocol,
				scores = collect_scores(answers),
				image_fallback = image_fallback,
			},
		}
	end,
}
