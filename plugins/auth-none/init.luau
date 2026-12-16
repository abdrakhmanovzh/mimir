return {
	["auth.resolve"] = function(_req)
		return {
			id = mimir.config.owner_id,
			role = "owner",
		}
	end,
}
