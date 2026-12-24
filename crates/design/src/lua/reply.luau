-- Studio cuts a tool result at 100,000 characters. A longer one waits in memory and is read in pieces.
local function reply(value: any): string
	local text = game:GetService("HttpService"):JSONEncode(value)
	if #text < 80000 then return "<<RV>>" .. text .. "<</RV>>" end
	local pieces, at = {}, 1
	while at <= #text do
		local stop = math.min(at + 79999, #text)
		-- Never split a character: its later bytes are 128 to 191.
		while stop < #text do
			local byte = string.byte(text, stop + 1)
			if byte < 128 or byte > 191 then break end
			stop -= 1
		end
		table.insert(pieces, string.sub(text, at, stop))
		at = stop + 1
	end
	local G = _G :: any
	G.RoVoraReply = { key = tostring(os.clock()), pieces = pieces }
	return "<<RVP>>" .. G.RoVoraReply.key .. "|" .. #pieces .. "<</RVP>>"
end
