local damage = require("./damage")

return function(base)
    local amount = damage(base)
    add_score(amount)
    return amount
end
