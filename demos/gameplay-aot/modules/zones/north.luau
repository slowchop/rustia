local function points(use_bonus)
    if use_bonus then
        local bonus = require("./north_bonus")
        return bonus
    end
    return 0
end
visits += 10
local value = points(true)
return value
