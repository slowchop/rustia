local combat = require("./combat")
local rules = require(rules_path)
return combat.new(rules, apply_damage).advance
