return function(base)
    local damage = require("./damage")
    local amount = damage(base)
    add_score(amount)
    return amount
end
