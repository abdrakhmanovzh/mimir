return {
	["auth.resolve"] = function(_req)
		return {
			id = sinus.config.owner_id,
			role = "owner",
		}
	end,
}
