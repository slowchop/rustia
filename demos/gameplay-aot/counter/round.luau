if result_count == 0 then
    return
elseif result_count == 1 then
    return nil
end

local function award(points)
    if points > 0 then
        return points + 2, nil
    end
    return 0, nil
end

local function unused(value)
    return value
end

round_score = initial_score
for turn = 1, 3 do
    local points = award(turn)
    round_score += points
end
return round_score, award, nil
