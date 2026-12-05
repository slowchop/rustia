local damage = require("./damage")

return function(base)
    if base < 0 then
        coroutine.yield("winding up")
        base = -base
    end

    local amount = damage(base)
    apply_damage(7, amount)
    return amount
end
