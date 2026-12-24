local input = Http:JSONDecode(PAYLOAD)
assertPlace(input.place)
if game:GetService("RunService"):IsRunning() then error("RV_PLAYING: stop the playtest before changing the place", 0) end

local root = findRoot(input.screenId)
local byId, duplicates = managed(root)
if #duplicates > 0 then error("RV_DUPLICATES: " .. table.concat(duplicates, ", "), 0) end

local created, deleting = {}, {}
for _, op in ipairs(input.ops) do
	if op.op == "create" then created[op.id] = true elseif op.op == "delete" then deleting[op.id] = true end
end

-- Returns why an operation no longer matches Studio, or nil when it is safe.
local function blocked(op: any): string?
	local inst = byId[op.id]
	if op.op == "create" then
		if inst then return "already exists" end
		if op.parent and not byId[op.parent] and not created[op.parent] then return "its parent no longer exists" end
		if not op.parent and StarterGui:FindFirstChild(op.name) then return "StarterGui already has " .. op.name end
		return nil
	end
	if not inst then return "no longer exists" end
	if op.op == "set" then
		if not same(enc((inst :: any)[op.prop]), op.before) then return op.prop .. " was changed in Studio" end
	elseif op.op == "rename" then
		if inst.Name ~= op.before then return "was renamed in Studio" end
	elseif op.op == "move" then
		if parentId(root :: Instance, inst) ~= op.before then return "was moved in Studio" end
	elseif op.op == "delete" then
		if inst.ClassName ~= op.class or inst.Name ~= op.name then return "was replaced or renamed in Studio" end
		if parentId(root :: Instance, inst) ~= op.parent then return "was moved in Studio" end
		for prop, value in pairs(op.props) do
			if not same(enc((inst :: any)[prop]), value) then return prop .. " was changed in Studio" end
		end
		for _, child in inst:GetChildren() do
			local id = child:GetAttribute("RoVoraId")
			if not id or not deleting[id] then return "contains " .. child.Name .. ", which RoVora must keep" end
		end
	end
	return nil
end

local skipped = {}
if not input.soft then
	for _, op in ipairs(input.ops) do
		local why = blocked(op)
		if why then table.insert(skipped, { id = op.id, reason = why }) end
	end
	if #skipped > 0 then return reply({ ok = false, applied = 0, skipped = skipped, recorded = false }) end
end

local rollback = {}
local applied = 0
local function run(op: any)
	local inst: any = byId[op.id]
	if op.op == "create" then
		local parent: any = if op.parent then byId[op.parent] else StarterGui
		inst = Instance.new(op.class)
		inst.Name = op.name
		inst:SetAttribute("RoVoraId", op.id)
		if not op.parent then inst:SetAttribute("RoVoraScreen", input.screenId) end
		for prop, value in pairs(op.props) do inst[prop] = dec(value) end
		inst.Parent = parent
		byId[op.id] = inst
		if not op.parent then root = inst end
		table.insert(rollback, function() inst.Parent = nil end)
	elseif op.op == "set" then
		local old = inst[op.prop]
		inst[op.prop] = dec(op.after)
		table.insert(rollback, function() inst[op.prop] = old end)
	elseif op.op == "rename" then
		inst.Name = op.after
		table.insert(rollback, function() inst.Name = op.before end)
	elseif op.op == "move" then
		local old = inst.Parent
		inst.Parent = if op.after then byId[op.after] else StarterGui
		table.insert(rollback, function() inst.Parent = old end)
	elseif op.op == "delete" then
		local old = inst.Parent
		inst.Parent = nil
		byId[op.id] = nil
		table.insert(rollback, function() inst.Parent = old end)
	end
end

local History = game:GetService("ChangeHistoryService")
local recording = History:TryBeginRecording("RoVora", input.label)
local ok, err = pcall(function()
	for _, op in ipairs(input.ops) do
		local why = nil
		if input.soft then
			why = blocked(op)
			-- In soft mode a kept child must also keep its ancestors.
			if not why and op.op == "delete" and #byId[op.id]:GetChildren() > 0 then why = "contains objects that were kept" end
			if not why and op.op == "create" and op.parent and not byId[op.parent] then why = "its parent was not restored" end
		end
		if why then
			table.insert(skipped, { id = op.id, reason = why })
		else
			run(op)
			applied += 1
		end
	end
end)
if not ok then
	for i = #rollback, 1, -1 do pcall(rollback[i]) end
	if recording then History:FinishRecording(recording, Enum.FinishRecordingOperation.Cancel) end
	error("RV_ROLLED_BACK: " .. tostring(err), 0)
end
if recording then History:FinishRecording(recording, Enum.FinishRecordingOperation.Commit) end
return reply({ ok = true, applied = applied, skipped = skipped, recorded = recording ~= nil })
