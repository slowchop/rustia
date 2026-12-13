-- Derived from Luau 0.709 tests/conformance/sort.luau table value iteration checks.
local t = {1, 2, 3, nil, 5, a = 1, b = 2, c = 3}
local sum = 0

for _, value in t do
    sum += value
end

-- The same loop can receive a table or iterator triple directly from a call.
local calls = 0

local function factory(...)
    calls += 1
    return ...
end

local total = 0
for _, value in factory({2, 5}, "unused", "unused") do
    total += value
end
assert(calls == 1 and total == 7)

local function step(limit, control)
    if control < limit then
        return control + 1
    end
end

local function collect(...)
    local digits = ""
    for digit in ... do
        digits ..= digit
    end
    return digits
end

local digits = ""
for digit in factory(step, 4, 2, "discarded") do
    digits ..= digit
end
assert(calls == 2 and digits == "34")
assert(collect(step, 3, 1) == "23")

local callable = setmetatable({}, {
    __call = function(_, limit, control)
        return step(limit, control)
    end,
})
assert(collect(callable, 2, 1) == "2")

local object = setmetatable({}, {
    __iter = function() return step, 4, 2 end,
    __call = function() error("__iter should win") end,
})
local source = {get = function() return object end}
digits = ""
for digit in source:get() do
    digits ..= digit
end
assert(digits == "34")

return sum
