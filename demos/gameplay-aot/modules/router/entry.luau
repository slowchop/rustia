visits = 0
local record = require("./record")
local selected = require(first_path)
local cached = require(alias_path)
local again = require(record_path)
return selected + cached, visits, again
