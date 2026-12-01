local damage = require("./damage")
local score = 0

return function(base)
    local points = damage(base)
    score += apply_damage(7, points)
    return score
end
