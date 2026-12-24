local TweenService = game:GetService("TweenService")
local GuiService = game:GetService("GuiService")

local gui = script.Parent
local nodes: { [string]: any } = {}
for _, inst in gui:GetDescendants() do
	local id = inst:GetAttribute("RoVoraId")
	if id then nodes[id] = inst end
end

local events = Instance.new("Folder")
events.Name = "RoVoraEvents"
events.Parent = gui

local TWEENS = { Color3 = true, number = true, UDim2 = true, UDim = true, Vector2 = true }
local function animate(inst: any, prop: string, value: any, seconds: number)
	if GuiService.ReducedMotionEnabled or not TWEENS[typeof(value)] then
		inst[prop] = value
		return
	end
	TweenService:Create(inst, TweenInfo.new(seconds, Enum.EasingStyle.Quad, Enum.EasingDirection.Out), { [prop] = value }):Play()
end

-- `base` holds each property's resting value; interaction states are layered on top of it.
local base: { [string]: { [string]: any } } = {}
local active: { [string]: { [string]: boolean } } = {}
local ORDER = { "selected", "hover", "pressed", "disabled" }

local function render(id: string)
	local inst = nodes[id]
	if not inst then return end
	for prop, value in base[id] or {} do
		local shown = value
		for _, state in ORDER do
			local props = STATES[id] and STATES[id][state]
			if props and active[id] and active[id][state] and props[prop] ~= nil then shown = props[prop] end
		end
		if inst[prop] ~= shown then animate(inst, prop, shown, PRESS) end
	end
end
local function remember(id: string, props: { [string]: any })
	base[id] = base[id] or {}
	for prop in props do
		if base[id][prop] == nil and nodes[id] then base[id][prop] = nodes[id][prop] end
	end
end
local function patch(list: { any })
	for _, item in list do
		remember(item.node, item.props)
		for prop, value in item.props do base[item.node][prop] = value end
		render(item.node)
	end
end

for id, states in STATES do
	local button = nodes[id]
	if not button then continue end
	active[id] = {}
	for _, props in states do remember(id, props) end
	local function on(state: string, value: boolean)
		return function()
			active[id][state] = value
			render(id)
		end
	end
	button.MouseEnter:Connect(on("hover", true))
	button.MouseLeave:Connect(function()
		active[id].hover, active[id].pressed = false, false
		render(id)
	end)
	button.SelectionGained:Connect(on("hover", true))
	button.SelectionLost:Connect(on("hover", false))
	button.MouseButton1Down:Connect(on("pressed", true))
	button.MouseButton1Up:Connect(on("pressed", false))
	-- Game code drives these two by setting the button's attributes.
	for state, attribute in { selected = "Selected", disabled = "Disabled" } do
		local function sync()
			active[id][state] = button:GetAttribute(attribute) == true
			render(id)
		end
		button:GetAttributeChangedSignal(attribute):Connect(sync)
		sync()
	end
end

local turn: { [string]: number } = {}
local function setVisible(id: string, visible: boolean)
	local target = nodes[id]
	if not target then return end
	turn[id] = (turn[id] or 0) + 1
	local mine = turn[id]
	local scale = target:FindFirstChildOfClass("UIScale")
	if not scale then
		scale = Instance.new("UIScale")
		scale.Parent = target
	end
	if target:GetAttribute("RoVoraRestScale") == nil then target:SetAttribute("RoVoraRestScale", scale.Scale) end
	local rest = target:GetAttribute("RoVoraRestScale")
	if GuiService.ReducedMotionEnabled then
		scale.Scale = rest
		target.Visible = visible
		return
	end
	if visible then
		if not target.Visible then scale.Scale = rest * 0.9 end
		target.Visible = true
		TweenService:Create(scale, TweenInfo.new(OPEN, EASING, Enum.EasingDirection.Out), { Scale = rest }):Play()
	else
		local tween = TweenService:Create(scale, TweenInfo.new(OPEN * 0.6, Enum.EasingStyle.Quad, Enum.EasingDirection.In), { Scale = rest * 0.9 })
		tween.Completed:Connect(function()
			if turn[id] == mine then target.Visible = false end
		end)
		tween:Play()
	end
	target:SetAttribute("RoVoraOpen", visible)
end
local function isOpen(id: string): boolean
	local target = nodes[id]
	local open = target and target:GetAttribute("RoVoraOpen")
	if open == nil then return target ~= nil and target.Visible end
	return open
end

for _, binding in BINDINGS do
	local button = nodes[binding.node]
	if not button then continue end
	local event = Instance.new("BindableEvent")
	event.Name = binding.name
	event.Parent = events
	local kind = binding.kind
	if kind == "toggleValue" then
		if gui:GetAttribute(binding.key) == nil then gui:SetAttribute(binding.key, binding.default) end
		local function sync() patch(if gui:GetAttribute(binding.key) then binding.on else binding.off) end
		gui:GetAttributeChangedSignal(binding.key):Connect(sync)
		sync()
	end
	button.Activated:Connect(function()
		if button:GetAttribute("Disabled") == true then return end
		if kind == "show" then setVisible(binding.target, true)
		elseif kind == "hide" then setVisible(binding.target, false)
		elseif kind == "toggleVisible" then setVisible(binding.target, not isOpen(binding.target))
		elseif kind == "toggleValue" then gui:SetAttribute(binding.key, not gui:GetAttribute(binding.key))
		end
		event:Fire(if kind == "toggleValue" then gui:GetAttribute(binding.key) else nil)
	end)
end

for _, id in GROW do
	local button = nodes[id]
	local scale = button and button:FindFirstChildOfClass("UIScale")
	if not scale then continue end
	local rest, over, down = scale.Scale, false, false
	local function sync()
		local off = button:GetAttribute("Disabled") == true
		animate(scale, "Scale", rest * (if off then 1 elseif down then 0.95 elseif over then 1.05 else 1), PRESS)
	end
	button.MouseEnter:Connect(function() over = true sync() end)
	button.MouseLeave:Connect(function() over, down = false, false sync() end)
	button.SelectionGained:Connect(function() over = true sync() end)
	button.SelectionLost:Connect(function() over = false sync() end)
	button.MouseButton1Down:Connect(function() down = true sync() end)
	button.MouseButton1Up:Connect(function() down = false sync() end)
end

-- Loops are a function of time alone, so they never drift away from the resting values.
local moving: { [string]: any } = {}
for _, m in MOTIONS do
	local inst = nodes[m.node]
	if not inst then continue end
	local entry = moving[m.node]
	if not entry then
		entry = { inst = inst, list = {}, gradient = inst:IsA("UIGradient"), rotation = inst.Rotation }
		if entry.gradient then
			entry.offset = inst.Offset
		else
			entry.position = inst.Position
			entry.scale = inst:FindFirstChildOfClass("UIScale")
		end
		moving[m.node] = entry
	end
	if m.kind == "pulse" and not entry.scale then
		entry.scale = Instance.new("UIScale")
		entry.scale.Parent = inst
	end
	if entry.scale then entry.rest = entry.scale.Scale end
	table.insert(entry.list, m)
end
local function shown(inst: any): boolean
	while inst and inst ~= gui do
		if inst:IsA("GuiObject") and not inst.Visible then return false end
		inst = inst.Parent
	end
	return gui.Enabled
end
local function pose(entry: any, now: number)
	local turnBy, x, y, grow, sweep = 0, 0, 0, 1, nil
	for _, m in entry.list do
		local at = (now + m.delay) / m.seconds
		local part, wave = at % 1, math.sin(at * math.pi * 2)
		if m.kind == "spin" or m.kind == "turn" then turnBy += m.amount * part
		elseif m.kind == "wiggle" then turnBy += m.amount * wave
		elseif m.kind == "float" then y += m.amount * wave
		elseif m.kind == "drift" then x += m.x * part y += m.y * part
		elseif m.kind == "pulse" then grow *= 1 + m.amount * wave
		elseif m.kind == "shine" then sweep = math.min(part * 1.6, 1) * 2 - 1
		end
	end
	entry.inst.Rotation = entry.rotation + turnBy
	if entry.gradient then
		entry.inst.Offset = if sweep then Vector2.new(sweep, 0) else entry.offset
	else
		if x ~= 0 or y ~= 0 then entry.inst.Position = entry.position + UDim2.fromOffset(x, y) end
		if grow ~= 1 then entry.scale.Scale = entry.rest * grow end
	end
end
if next(moving) then
	local start = os.clock()
	game:GetService("RunService").RenderStepped:Connect(function()
		if GuiService.ReducedMotionEnabled then return end
		for _, entry in moving do
			if shown(entry.inst) then pose(entry, os.clock() - start) end
		end
	end)
end
