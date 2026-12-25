--!strict
local Shop = {}

export type Item = { id: string, price: number }

function Shop.open(self, player: Player)
	-- show the panel
	print("open", player.Name)
end

return Shop
