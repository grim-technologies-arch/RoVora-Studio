-- Lays a temporary copy out inside a frame of the device's size and reads the engine's result.
local input = Http:JSONDecode(PAYLOAD)
assertPlace(input.place)
local root = findRoot(input.screenId)
if not root then error("RV_NOT_INSTALLED: the screen is not in StarterGui", 0) end
local CoreGui = game:GetService("CoreGui")
local devices = {}
local okAll, err = pcall(function()
	for _, device in ipairs(input.devices) do
		local host = Instance.new("ScreenGui")
		host.Name = "RoVoraMeasure"
		host.IgnoreGuiInset = true
		host.ResetOnSpawn = false
		host.Archivable = false
		local frame = Instance.new("Frame")
		frame.Size = UDim2.fromOffset(device.width, device.height)
		frame.BackgroundTransparency = 1
		frame.Parent = host
		for _, child in (root :: Instance):GetChildren() do
			if child:IsA("GuiObject") or child:IsA("UIBase") then child:Clone().Parent = frame end
		end
		for _, id in ipairs(input.show) do
			for _, d in frame:GetDescendants() do
				if d:GetAttribute("RoVoraId") == id then (d :: any).Visible = true end
			end
		end
		host.Parent = CoreGui
		task.wait()
		task.wait()
		local rows = {}
		for _, d in frame:GetDescendants() do
			local id = d:GetAttribute("RoVoraId")
			if id and d:IsA("GuiObject") then
				local p, s = d.AbsolutePosition - frame.AbsolutePosition, d.AbsoluteSize
				local row: any = { id = id, x = p.X, y = p.Y, w = s.X, h = s.Y }
				if d:IsA("TextLabel") or d:IsA("TextButton") then
					row.fits = d.TextFits
					row.textW, row.textH = d.TextBounds.X, d.TextBounds.Y
				end
				table.insert(rows, row)
			end
		end
		table.insert(devices, { name = device.name, rows = rows })
		host:Destroy()
	end
end)
for _, left in CoreGui:GetChildren() do
	if left.Name == "RoVoraMeasure" then left:Destroy() end
end
if not okAll then error(err, 0) end
return reply({ devices = devices })
