-- A small stand-in for the parts of Roblox the generated Luau touches.
local function typed(kind, fields) fields.__kind = kind return table.freeze(fields) end
local real = typeof
function typeof(v)
	if type(v) == "table" and rawget(v, "__kind") then return v.__kind end
	return real(v)
end
UDim = { new = function(s, o) return typed("UDim", { Scale = s, Offset = o }) end }
UDim2 = { new = function(a, b, c, d) return typed("UDim2", { X = { Scale = a, Offset = b }, Y = { Scale = c, Offset = d } }) end }
Vector2 = { new = function(x, y) return typed("Vector2", { X = x, Y = y }) end }
Rect = { new = function(a, b, c, d) return typed("Rect", { Min = Vector2.new(a, b), Max = Vector2.new(c, d) }) end }
Color3 = { fromRGB = function(r, g, b) return typed("Color3", { R = r / 255, G = g / 255, B = b / 255 }) end }
ColorSequenceKeypoint = { new = function(t, c) return { Time = t, Value = c } end }
NumberSequenceKeypoint = { new = function(t, v) return { Time = t, Value = v } end }
ColorSequence = { new = function(k) return typed("ColorSequence", { Keypoints = k }) end }
NumberSequence = { new = function(k) return typed("NumberSequence", { Keypoints = k }) end }
TweenInfo = { new = function() return {} end }
Enum = setmetatable({}, { __index = function(t, kind)
	local items = setmetatable({}, { __index = function(i, name)
		local item = setmetatable({ __kind = "EnumItem", Name = name }, { __tostring = function() return "Enum." .. kind .. "." .. name end })
		rawset(i, name, item)
		return item
	end })
	rawset(t, kind, items)
	return items
end })

local function signal()
	local list = {}
	return { Connect = function(_, f) table.insert(list, f) end, Fire = function(_, ...) for _, f in list do f(...) end end }
end
local SIGNALS = { "MouseEnter", "MouseLeave", "SelectionGained", "SelectionLost", "MouseButton1Down", "MouseButton1Up", "Activated", "Event" }
local methods = {}
function methods:GetChildren() return table.clone(self.__children) end
function methods:GetDescendants()
	local out = {}
	local function go(i) for _, c in i.__children do table.insert(out, c) go(c) end end
	go(self)
	return out
end
function methods:GetAttribute(n) return self.__attrs[n] end
function methods:SetAttribute(n, v)
	if self.__attrs[n] == v then return end
	self.__attrs[n] = v
	if self.__changed[n] then self.__changed[n]:Fire() end
end
function methods:GetAttributeChangedSignal(n) self.__changed[n] = self.__changed[n] or signal() return self.__changed[n] end
function methods:FindFirstChild(n) for _, c in self.__children do if c.Name == n then return c end end return nil end
function methods:FindFirstChildOfClass(n) for _, c in self.__children do if c.ClassName == n then return c end end return nil end
function methods:Destroy() self.Parent = nil end
function methods:Fire(...) self.Event:Fire(...) end

Instance = { new = function(class)
	local data = { ClassName = class, Name = class, __children = {}, __attrs = {}, __changed = {} }
	for prop, value in DEFAULTS(class) do data[prop] = value end
	for _, s in SIGNALS do data[s] = signal() end
	return setmetatable({}, {
		__index = function(_, k)
			if methods[k] then return methods[k] end
			local v = data[k]
			if v == nil and k ~= "Parent" then error(k .. " is not a member of " .. class) end
			return v
		end,
		__newindex = function(self, k, v)
			if k == "Parent" then
				local old = data.Parent
				if old then table.remove(old.__children, table.find(old.__children, self)) end
				if v then table.insert(v.__children, self) end
			elseif data[k] == nil then error(k .. " is not a member of " .. class)
			elseif typeof(data[k]) ~= typeof(v) then error(k .. " expects " .. typeof(data[k]) .. ", got " .. typeof(v)) end
			data[k] = v
		end,
	})
end }

local services = {
	HttpService = { JSONEncode = function(_, v) return ENCODE(v) end, JSONDecode = function(_, s) return DECODE(s) end },
	StarterGui = Instance.new("Folder"),
	RunService = { IsRunning = function() return false end },
	ChangeHistoryService = { TryBeginRecording = function() return "rec" end, FinishRecording = function() end },
	GuiService = { ReducedMotionEnabled = false },
	TweenService = { Create = function(_, inst, _, goal)
		local done = signal()
		return { Completed = done, Play = function() for k, v in goal do inst[k] = v end done:Fire() end }
	end },
}
game = { PlaceId = 7, GameId = 9, Name = "Test", GetService = function(_, n) return services[n] end }
STARTER = services.StarterGui
function byId(id)
	for _, d in STARTER:GetDescendants() do if d:GetAttribute("RoVoraId") == id then return d end end
	return nil
end
