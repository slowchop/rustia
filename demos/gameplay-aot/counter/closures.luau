local function factory(start)
    local score = start
    local function change(delta, ...)
        score += delta
        return score + bonus, ...
    end
    local function read()
        return score
    end
    return change, read
end

local function choose(first, left, right, ...)
    local target = if first then left else right
    return target(...)
end

local function with_prefix(target, ...)
    return "prefix", target(...)
end

local function adjusted(target, ...)
    local a, b, c = target(...)
    return a, b, c
end

local function nested(outer, inner, ...)
    return outer(inner(...))
end

local function invoke_method(receiver, ...)
    return receiver:award(...)
end

local function receive(self, ...)
    return self, ...
end

local function descend(n)
    if n == 0 then return 42 end
    return descend(n - 1)
end

local function separate_cells()
    local first, second
    for index = 1, 2 do
        local value = index
        local function getter()
            return value
        end
        if index == 1 then first = getter else second = getter end
    end
    return first, second
end

local function bind_varargs(...)
    local a, b = ...
    return b, a
end

local function tail(n, inspect)
    if n == 0 then return inspect() end
    return tail(n - 1, inspect)
end

local function tail_without_results(n, inspect)
    if n == 0 then inspect() return end
    tail_without_results(n - 1, inspect)
end

local function protected_round()
    local count = 0
    local function bounded()
        count += 1
        if count < 3 then return pcall(bounded) end
        return 7, nil
    end
    return bounded, function() return count end
end

return factory, choose, with_prefix, adjusted, nested, invoke_method, receive, descend, separate_cells, bind_varargs, tail, tail_without_results, protected_round
