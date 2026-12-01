assert(os == nil and coroutine == nil and rawset == nil and math.random == nil)
local n = decision.input()
decision.emit(n)
local payload = string.rep("u", n)
decision.emit(#payload + 1)
return #payload
