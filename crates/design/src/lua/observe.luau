local input = Http:JSONDecode(PAYLOAD)
if input.place then assertPlace(input.place) end
local root = findRoot(input.screenId)
local byId, duplicates = managed(root)

local instances, foreign, defaults = {}, {}, {}
for id, inst in pairs(byId) do
	local props = {}
	for _, prop in ipairs(input.schema[inst.ClassName] or {}) do
		props[prop] = enc((inst :: any)[prop])
	end
	local extra = 0
	for _, child in inst:GetChildren() do
		if not child:GetAttribute("RoVoraId") then extra += 1 end
	end
	foreign[id] = extra
	instances[id] = { class = inst.ClassName, name = inst.Name, parent = parentId(root :: Instance, inst), props = props }
end
for class, props in pairs(input.schema) do
	local sample = Instance.new(class)
	local values = {}
	for _, prop in ipairs(props) do values[prop] = enc((sample :: any)[prop]) end
	defaults[class] = values
	sample:Destroy()
end
local taken = false
if not root then
	local other = StarterGui:FindFirstChild(input.rootName)
	taken = other ~= nil
end
-- An empty Luau table encodes as [], so mark maps that may be empty.
return reply({
	empty = next(instances) == nil,
	instances = instances,
	foreign = foreign,
	defaults = defaults,
	nameTaken = taken,
	duplicates = duplicates,
})
