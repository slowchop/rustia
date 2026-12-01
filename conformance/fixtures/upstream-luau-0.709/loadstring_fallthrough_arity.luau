local function compile(source)
    return assert(loadstring(source))
end

assert(select("#", (function() end)()) == 0)
assert(select("#", compile("")()) == 0)

local calls = 0
function noteChunkEffect()
    calls += 1
end
assert(select("#", compile("noteChunkEffect()")()) == 0)
assert(calls == 1)
assert(select("#", compile("return")()) == 0)
local nilResult = table.pack(compile("return nil")())
assert(nilResult.n == 1 and nilResult[1] == nil)
local many = table.pack(compile("return 1, nil, 3, nil")())
assert(many.n == 4 and many[1] == 1 and many[2] == nil and many[3] == 3 and many[4] == nil)
return "OK"
