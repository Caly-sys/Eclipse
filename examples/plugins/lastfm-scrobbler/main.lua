local ENDPOINT = "https://ws.audioscrobbler.com/2.0/"

local function url_encode(str)
    if not str then return "" end
    return (string.gsub(tostring(str), "([^%w%-_%.~])", function(c)
        return string.format("%%%02X", string.byte(c))
    end))
end

local function sign_params(params, secret)
    local keys = {}
    for k, _ in pairs(params) do
        if k ~= "format" then
            table.insert(keys, k)
        end
    end
    table.sort(keys)

    local buf = {}
    for _, k in ipairs(keys) do
        table.insert(buf, k .. tostring(params[k]))
    end
    table.insert(buf, secret)
    return eclipse.crypto.md5(table.concat(buf))
end

local function encode_form(params)
    local keys = {}
    for k, _ in pairs(params) do
        table.insert(keys, k)
    end
    table.sort(keys)

    local parts = {}
    for _, k in ipairs(keys) do
        table.insert(parts, url_encode(k) .. "=" .. url_encode(params[k]))
    end
    return table.concat(parts, "&")
end

local function load_credentials()
    local api_key = eclipse.config.get("api_key")
    local api_secret = eclipse.config.get("api_secret")
    local session_key = eclipse.config.get("session_key")
    if not api_key or api_key == "" or not api_secret or api_secret == "" or not session_key or session_key == "" then
        return nil
    end
    return api_key, api_secret, session_key
end

local function post_signed(params, api_secret)
    params.format = "json"
    params.api_sig = sign_params(params, api_secret)
    local resp = eclipse.http.request({
        method = "POST",
        url = ENDPOINT,
        headers = { ["Content-Type"] = "application/x-www-form-urlencoded" },
        body = encode_form(params)
    })
    if resp.status < 200 or resp.status >= 300 then
        eclipse.log("error", "Last.fm HTTP " .. tostring(resp.status) .. ": " .. tostring(resp.body))
    end
    return resp
end

function on_track_start(track)
    local api_key, api_secret, session_key = load_credentials()
    if not api_key or not track or not track.artist or track.artist == "" or not track.title or track.title == "" then
        return
    end

    local params = {
        method = "track.updateNowPlaying",
        api_key = api_key,
        sk = session_key,
        artist = track.artist,
        track = track.title
    }
    if track.album and track.album ~= "" then
        params.album = track.album
    end
    if track.duration_secs and track.duration_secs > 0 then
        params.duration = tostring(math.floor(track.duration_secs))
    end

    post_signed(params, api_secret)
    eclipse.log("info", "Updated Now Playing: " .. track.artist .. " - " .. track.title)
end

function on_scrobble(track)
    local api_key, api_secret, session_key = load_credentials()
    if not api_key or not track or not track.artist or track.artist == "" or not track.title or track.title == "" then
        return
    end

    local ts = tonumber(track.timestamp) or 0
    local params = {
        method = "track.scrobble",
        api_key = api_key,
        sk = session_key,
        artist = track.artist,
        track = track.title,
        timestamp = tostring(math.floor(ts))
    }
    if track.album and track.album ~= "" then
        params.album = track.album
    end

    post_signed(params, api_secret)
    eclipse.log("info", "Scrobbled: " .. track.artist .. " - " .. track.title)
end
