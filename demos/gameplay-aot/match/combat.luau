local combat = {}

function combat.new(rules, damage)
    local score = 0
    local function tick(attack)
        while attack do
            score += damage(rules.damage(attack))
            attack = coroutine.yield(score)
        end
        return score
    end

    local turn = coroutine.create(tick)
    local function advance(attack)
        local ok, points = coroutine.resume(turn, attack)
        assert(ok, points)
        return points
    end
    return { advance = advance }
end

return combat
