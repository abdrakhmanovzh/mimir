return {
	["auth.resolve"] = function(req)
		local expected = sinus.env.get(sinus.config.token_env)
		if expected == nil or expected == "" then
			return nil
		end

		local header = req.headers["authorization"]
		if header == nil then
			return nil
		end

		local prefix = "Bearer "
		if string.sub(header, 1, #prefix) ~= prefix then
			return nil
		end

		local token = string.sub(header, #prefix + 1)
		if sinus.crypto.constant_time_eq(token, expected) then
			return {
				id = sinus.config.owner_id,
				role = "owner",
			}
		end

		return nil
	end,
}
