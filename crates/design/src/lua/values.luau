local Http = game:GetService("HttpService")
local HUGE = 1e9

local function num(n: number): number
	if n ~= n then return 0 end
	return math.clamp(n, -HUGE, HUGE)
end
local function big(n: number): number
	if n >= HUGE then return math.huge elseif n <= -HUGE then return -math.huge end
	return n
end
local function byte(n: number): number
	return math.floor(math.clamp(n, 0, 1) * 255 + 0.5)
end

local function enc(v: any): any
	local t = typeof(v)
	if t == "boolean" then return { t = "Bool", v = v }
	elseif t == "number" then return { t = "Number", v = num(v) }
	elseif t == "string" then return { t = "Text", v = v }
	elseif t == "UDim" then return { t = "UDim", v = { num(v.Scale), num(v.Offset) } }
	elseif t == "UDim2" then return { t = "UDim2", v = { num(v.X.Scale), num(v.X.Offset), num(v.Y.Scale), num(v.Y.Offset) } }
	elseif t == "Vector2" then return { t = "Vector2", v = { num(v.X), num(v.Y) } }
	elseif t == "Color3" then return { t = "Color", v = { byte(v.R), byte(v.G), byte(v.B) } }
	elseif t == "EnumItem" then return { t = "Enum", v = (string.gsub(tostring(v), "^Enum%.", "")) }
	elseif t == "Rect" then return { t = "Rect", v = { num(v.Min.X), num(v.Min.Y), num(v.Max.X), num(v.Max.Y) } }
	elseif t == "ColorSequence" then
		local out = {}
		for i, k in ipairs(v.Keypoints) do out[i] = { k.Time, byte(k.Value.R), byte(k.Value.G), byte(k.Value.B) } end
		return { t = "Colors", v = out }
	elseif t == "NumberSequence" then
		local out = {}
		for i, k in ipairs(v.Keypoints) do out[i] = { k.Time, k.Value } end
		return { t = "Numbers", v = out }
	end
	error("unsupported value type " .. t)
end

local function dec(e: any): any
	local t, v = e.t, e.v
	if t == "Bool" or t == "Text" then return v
	elseif t == "Number" then return big(v)
	elseif t == "UDim" then return UDim.new(v[1], v[2])
	elseif t == "UDim2" then return UDim2.new(v[1], v[2], v[3], v[4])
	elseif t == "Vector2" then return Vector2.new(big(v[1]), big(v[2]))
	elseif t == "Color" then return Color3.fromRGB(v[1], v[2], v[3])
	elseif t == "Enum" then
		local kind, item = string.match(v, "^(%w+)%.(%w+)$")
		return (Enum :: any)[kind][item]
	elseif t == "Rect" then return Rect.new(v[1], v[2], v[3], v[4])
	elseif t == "Colors" then
		local keys = {}
		for i, k in ipairs(v) do keys[i] = ColorSequenceKeypoint.new(k[1], Color3.fromRGB(k[2], k[3], k[4])) end
		return ColorSequence.new(keys)
	elseif t == "Numbers" then
		local keys = {}
		for i, k in ipairs(v) do keys[i] = NumberSequenceKeypoint.new(k[1], k[2]) end
		return NumberSequence.new(keys)
	end
	error("unsupported wire type " .. tostring(t))
end

local function same(a: any, b: any): boolean
	if type(a) ~= type(b) then return false end
	if type(a) == "table" then
		for k, v in pairs(a) do if not same(v, b[k]) then return false end end
		for k in pairs(b) do if a[k] == nil then return false end end
		return true
	elseif type(a) == "number" then
		return math.abs(a - b) <= 2e-4
	elseif type(a) == "string" then
		return string.gsub(a, "\r\n", "\n") == string.gsub(b, "\r\n", "\n")
	end
	return a == b
end

local StarterGui = game:GetService("StarterGui")
local function findRoot(screenId: string): Instance?
	for _, child in StarterGui:GetChildren() do
		if child:GetAttribute("RoVoraScreen") == screenId then return child end
	end
	return nil
end
local function managed(root: Instance?): ({ [string]: Instance }, { string })
	local byId, duplicates = {}, {}
	if not root then return byId, duplicates end
	local all = root:GetDescendants()
	table.insert(all, 1, root)
	for _, inst in ipairs(all) do
		local id = inst:GetAttribute("RoVoraId")
		if id then
			if byId[id] then table.insert(duplicates, id) else byId[id] = inst end
		end
	end
	return byId, duplicates
end
local function parentId(root: Instance, inst: Instance): string?
	if inst == root then return nil end
	return (inst.Parent :: Instance):GetAttribute("RoVoraId") or "?"
end
local function assertPlace(place: any)
	if game.PlaceId ~= place.placeId or game.GameId ~= place.gameId or game.Name ~= place.placeName then
		error("RV_WRONG_PLACE: this Studio now has " .. game.Name .. " (" .. game.PlaceId .. ") open", 0)
	end
end
