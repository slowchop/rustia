local function stages(seed)
    local total = seed
    local function advance(delta)
        total += delta
        changed(total)
        local second, tag = coroutine.yield(total, nil)
        total += second
        changed(total)
        local third = coroutine.yield(total, tag)
        total += third
        changed(total)
        return total, nil
    end
    return advance
end

local function dynamic(source, target, payload)
    local supplied = assert(loadstring(source, "runtime-edit.luau"))
    return supplied(target, payload)
end

local function fail(payload)
    changed(-5)
    error(payload)
end

local function trace()
    return debug.traceback("cross")
end

local function protect(target, handler, ...)
    return xpcall(target, handler, ...)
end

local function wrap_failure(payload)
    coroutine.yield("waiting")
    fail(payload)
end

local function wrapped_chain(stop)
    local count = 0
    local function worker()
        count += 1
        if count == stop then return end
        pcall(1)
        coroutine.wrap(worker)()
    end
    local ok, message = pcall(worker)
    return count, ok, message
end

return stages, dynamic, fail, trace, protect, wrap_failure, wrapped_chain
