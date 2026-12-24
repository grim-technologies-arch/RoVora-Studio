
-- Stands the model on free ground in front of the camera, with its front (+Z) to the camera.
local camera = workspace.CurrentCamera
local look = if camera then camera.CFrame else CFrame.new(0, 10, 20)
local ahead = (look * CFrame.new(0, 0, -20)).Position
local toward = look.Position - ahead
local quarter = math.pi / 2
local turn = CFrame.Angles(0, math.round(math.atan2(toward.X, toward.Z) / quarter) * quarter, 0)
model:PivotTo(CFrame.new(ahead) * turn)
local function bounds()
	if model:IsA("Model") then
		return model:GetBoundingBox()
	end
	return model.CFrame, model.Size
end
local at, size = bounds()
local side = turn.RightVector
local wide = math.max(size.X, size.Z)
local skip = RaycastParams.new()
skip.FilterType = Enum.RaycastFilterType.Exclude
skip.FilterDescendantsInstances = { model }
local around = OverlapParams.new()
around.FilterType = Enum.RaycastFilterType.Exclude
around.FilterDescendantsInstances = { model }
local first
for i = 0, 24 do
	-- 0, 1, -1, 2, -2 and so on to the sides.
	local step = if i % 2 == 0 then -i / 2 else (i + 1) / 2
	local shift = side * step * (wide + 2)
	local hit = workspace:Raycast(at.Position + shift + Vector3.new(0, 30, 0), Vector3.new(0, -500, 0), skip)
	if hit then
		shift += Vector3.new(0, hit.Position.Y + size.Y / 2 - at.Position.Y, 0)
		first = first or shift
		local floor = hit.Instance
		local ground = floor:IsA("Terrain") or (floor.Size.X > wide and floor.Size.Z > wide)
		local room = Vector3.new(wide, math.max(size.Y - 0.4, 0.1), wide)
		if ground and #workspace:GetPartBoundsInBox(CFrame.new(at.Position + shift + Vector3.new(0, 0.2, 0)), room, around) == 0 then
			first = shift
			break
		end
	end
end
if first then
	model:PivotTo(model:GetPivot() + first)
end
