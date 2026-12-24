-- Plays the clip named in this model's Animation attribute. Set the attribute to change the clip.
local model = script.Parent
local animator = model:FindFirstChildWhichIsA("Animator", true)
local tracks = {}
local playing: AnimationTrack? = nil

for _, animation in model:WaitForChild("Animations"):GetChildren() do
	if animation:IsA("Animation") then
		tracks[animation.Name] = animator:LoadAnimation(animation)
	end
end

local function play()
	local wanted = tracks[model:GetAttribute("Animation")]
	if wanted == playing then
		return
	end
	if playing then
		playing:Stop(0.2)
	end
	playing = wanted
	if playing then
		playing:Play(0.2)
	end
end

model:GetAttributeChangedSignal("Animation"):Connect(play)
play()
