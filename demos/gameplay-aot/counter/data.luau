if run_yields then
    return function(iter, sequence, append)
        local sum = 0
        for _, v in iter, 1, 0 do
            sum = sum + v
        end
        for _, v in sequence do
            sum = sum + v
        end
        local items = {2, append()}
        return sum + items[1] + items[2] + items[3]
    end
end

if sample_budget then
    local t = {a = 1}
    t.a = t.a + 1
    t[index_key] = 7
    return t.a + t[index_key], os.clock()
end

if frozen_data then
    frozen_data.not_writable = 9
end

reads = 0
writes = 0
prepares = 0
iterations = 0
local function step_iterator(n, k)
    iterations = iterations + 1
    if k == n then return end
    return k + 1, 2 * (k + 1)
end
local meta_iterator = setmetatable({}, {__iter = function()
    prepares = prepares + 1
    return step_function, 2, 0
end})
step_function = step_iterator
local function two_values() return 7, 11 end
stored_data = {}
local proxy = setmetatable({}, {
    __index = function(_, k)
        reads = reads + 1
        return stored_data[k]
    end,
    __newindex = function(_, k, v)
        writes = writes + 1
        stored_data[k] = v + 1
    end,
    __unm = function() return -3 end,
    __len = function() return 40 end,
    __concat = function(_, rhs) return "metamethod" .. rhs end,
})

local function trailing(...)
    return {3, ...}
end
local function collect_varargs(pass, ...)
    return {4, pass(7, ...)}
end
local function pass(first, second)
    return first, second
end

local initial = {9, -5, 3}
local cells = {score = initial[1]}
local key = index_key
cells[key] = -initial[2]
cells.score = cells.score + cells[key]
local sum = 0
local order = ""
for i, v in ipairs(initial) do
    sum = sum + i + v
end
for k, v in pairs(cells) do
    order = order .. k
    sum = sum + #k + v
end
for _, v in initial do
    sum = sum + v
end
for k, v in step_iterator, 4, 0 do
    sum = sum + k + v
end
for k, v in meta_iterator do
    sum = sum + k + v
end
local extra = {1, two_values()}
local args = trailing(extra[2], extra[3])
proxy.field = args[2]
proxy[key] = args[3]
local appended = collect_varargs(pass, 29)
local expanded = {3, pass(two_values())}
return sum, proxy.field, proxy[key], -proxy, #proxy, proxy .. "\0!", #args, #extra, reads, writes, prepares, iterations, order, cells, cells, initial, appended[3], expanded[2], expanded[3]
