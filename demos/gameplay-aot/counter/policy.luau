-- The importing host deliberately fails one installation under its memory quota.
if setup_size then
    shared.value = shared.value + 1
    observe(shared.value)
    shared.allocation = string.rep("q", setup_size)
end

local calls = 0
local function compute(size)
    calls += 1
    observe(calls)
    local data = string.rep("q", size)
    return #data, calls
end

local function environment()
    return type(os), os and os.clock(), os and os.time(),
        type(collectgarbage), type(loadstring), math.random()
end

local function bits(lo, hi)
    local raw = buffer.create(8)
    buffer.writeu32(raw, 0, lo)
    buffer.writeu32(raw, 4, hi)
    local x = buffer.readf64(raw, 0)
    buffer.writef64(raw, 0, x)
    local copied_low, copied_high = buffer.readu32(raw, 0), buffer.readu32(raw, 4)
    buffer.writef64(raw, 0, x + 0)
    return copied_low, copied_high, buffer.readu32(raw, 0), buffer.readu32(raw, 4)
end

local function populate(weak)
    weak.gone = { tag = "ephemeral" }
end

local function sweep(weak, key)
    for i = 1, 20000 do
        if weak[key] == nil then return i end
    end
    error("automatic collection did not clear the weak value")
end

local function held_value(weak)
    return weak.held.value
end

local function survive(weak)
    local held = { value = 41 }
    weak.held = held
    local proxy = setmetatable({}, { __add = function(_, value)
        populate(weak)
        local before = sweep(weak, "gone")
        assert(weak.held == held)
        observe(before)
        return held.value + value
    end })
    local score = proxy + 1
    coroutine.yield(score)
    assert(weak.held == held)
    return held.value + 2
end

local function resumed_work()
    local held = { value = 6 }
    observe(11)
    coroutine.yield(held.value)
    observe(12)
    local total = 0
    for i = 1, 1000 do
        total += i
    end
    observe(13)
    return total + held.value
end

return { resumed_work = resumed_work, compute = compute, environment = environment, bits = bits, populate = populate,
         sweep = sweep, survive = survive, held_value = held_value }
