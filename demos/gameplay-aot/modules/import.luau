return function(path, selected)
    local result = require(path)
    if selected then
        local points = result(selected)
        return points + 1
    end
    return result
end
