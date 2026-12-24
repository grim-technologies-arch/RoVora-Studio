-- Puts one uploaded picture, sound, video or animation in the place. WHAT, NAME, ID, WIDTH and HEIGHT are set above.
local Selection = game:GetService("Selection")
local picked = Selection:Get()[1]
local link = "rbxassetid://" .. ID

local function board()
	if picked and picked:IsA("BasePart") then
		return picked
	end
	local wide, high = math.max(WIDTH, 1), math.max(HEIGHT, 1)
	local scale = 6 / math.max(wide, high)
	local part = Instance.new("Part")
	part.Name = NAME
	part.Anchored, part.CanCollide, part.Transparency = true, false, 1
	part.Size = Vector3.new(wide * scale, high * scale, 0.1)
	local camera = workspace.CurrentCamera
	if camera then
		local at = (camera.CFrame * CFrame.new(0, 0, -14)).Position
		local from = Vector3.new(camera.CFrame.X, at.Y, camera.CFrame.Z)
		part.CFrame = if (from - at).Magnitude > 0.1 then CFrame.lookAt(at, from) else CFrame.new(at)
	end
	-- Not inside something that is already there.
	for _ = 1, 12 do
		if #workspace:GetPartBoundsInBox(part.CFrame, part.Size) == 0 then
			break
		end
		part.CFrame *= CFrame.new(part.Size.X + 1, 0, 0)
	end
	part.Parent = workspace
	return part
end

local made
if WHAT == "picture" then
	made = Instance.new("Decal")
	made.Texture = link
	made.Parent = board()
elseif WHAT == "sound" then
	made = Instance.new("Sound")
	made.SoundId = link
	made.Parent = if picked and picked:IsA("BasePart") then picked else game:GetService("SoundService")
elseif WHAT == "video" then
	local screen = Instance.new("SurfaceGui")
	screen.Name = NAME
	screen.Face = Enum.NormalId.Front
	made = Instance.new("VideoFrame")
	made.Size = UDim2.fromScale(1, 1)
	made.BackgroundColor3 = Color3.new()
	made.Video = link
	made.Looped, made.Playing = true, true
	made.Parent = screen
	screen.Parent = board()
else
	made = Instance.new("Animation")
	made.AnimationId = link
	local model = picked and (if picked:IsA("Model") then picked else picked:FindFirstAncestorWhichIsA("Model"))
	if model == workspace then
		model = nil
	end
	local moves = model and (model:FindFirstChildWhichIsA("Humanoid", true) or model:FindFirstChildWhichIsA("AnimationController", true))
	local home = if moves then model else game:GetService("ReplicatedStorage")
	local folder = home:FindFirstChild("Animations")
	if not folder then
		folder = Instance.new("Folder")
		folder.Name = "Animations"
		folder.Parent = home
	end
	made.Parent = folder
end
made.Name = NAME
Selection:Set({ made })
return "<<RV>>" .. game:GetService("HttpService"):JSONEncode({ name = made:GetFullName(), kind = made.ClassName }) .. "<</RV>>"
