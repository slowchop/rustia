if behavior == "fail" then
    error("initialization refused")
elseif behavior == "cycle" then
    local nested = require(retry_path)
elseif behavior == "wait" then
    coroutine.yield("loading")
end
return { read = function() return 42 end }
