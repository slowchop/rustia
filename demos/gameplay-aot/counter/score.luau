local score = 0
return function(points)
    score += points
    return score
end
