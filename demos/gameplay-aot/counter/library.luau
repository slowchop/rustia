local count = math.clamp(math.floor(7.8), 0, 5)
local slots = table.create(2, "a")
table.insert(slots, 2, "b")
local middle = table.remove(slots, 2)
rawset(slots, 2, "z")
local bytes = string.reverse(string.lower(string.rep("A\0B", 2)))
local marker = buffer.create(3)
buffer.writeu8(marker, 0, string.byte(bytes, 1))
local length = vector.magnitude(vector.create(3, 4, 0))
local comparisons = 0
local order = {4, 1, 3, 2}
table.sort(order, function(a, b)
    comparisons += 1
    return a < b
end)

local receiver = newproxy(true)
local mt = getmetatable(receiver)
local reads, writes = 0, 0
mt.__newindex = function(self, key, value)
    writes += 1
    getmetatable(self)[key] = value
end
mt.__index = function(self, key)
    reads += 1
    return getmetatable(self)[key]
end
receiver.score = 9
local score = receiver.score
return count + length, table.concat(slots, ":") .. middle, bytes, rawget(slots, 2), buffer.readu8(marker, 0), table.concat(order, ","), comparisons, score, reads, writes
