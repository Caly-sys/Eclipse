local function url_encode(str)
    if not str then return "" end
    return (string.gsub(tostring(str), "([^%w%-_%.~])", function(c)
        return string.format("%%%02X", string.byte(c))
    end))
end

local function clean_query_term(str)
    return (string.gsub(tostring(str or ""), '"', ""))
end

function identify_track(track)
    if not track or not track.title or track.title == "" then
        return nil
    end

    local query = 'recording:"' .. clean_query_term(track.title) .. '"'
    if track.artist and track.artist ~= "" then
        query = query .. ' AND artist:"' .. clean_query_term(track.artist) .. '"'
    end

    local url = "https://musicbrainz.org/ws/2/recording/?query="
        .. url_encode(query)
        .. "&fmt=json&limit=3"

    local resp = eclipse.http.request({
        method = "GET",
        url = url,
        headers = { ["Accept"] = "application/json" }
    })
    if resp.status ~= 200 or not resp.body or resp.body == "" then
        eclipse.log("error", "MusicBrainz HTTP " .. tostring(resp.status))
        return nil
    end

    local data = eclipse.json.decode(resp.body)
    if type(data) ~= "table" or type(data.recordings) ~= "table" or #data.recordings == 0 then
        return nil
    end

    local best = data.recordings[1]
    if type(best) ~= "table" then
        return nil
    end

    local patch = {}
    if type(best.title) == "string" and best.title ~= "" then
        patch.title = best.title
    end
    if type(best["artist-credit"]) == "table" and best["artist-credit"][1] then
        local ac = best["artist-credit"][1]
        if type(ac.name) == "string" and ac.name ~= "" then
            patch.artist = ac.name
        end
    end

    local fetch_cover = eclipse.config.get("fetch_cover") ~= "false"
    if type(best.releases) == "table" and best.releases[1] then
        local rel = best.releases[1]
        if type(rel.title) == "string" and rel.title ~= "" then
            patch.album = rel.title
        end
        if type(rel.date) == "string" and #rel.date >= 4 then
            local yr = tonumber(string.sub(rel.date, 1, 4))
            if yr and yr > 1900 then
                patch.year = yr
            end
        end
        if fetch_cover and type(rel.id) == "string" and rel.id ~= "" then
            patch.cover_url = "https://coverartarchive.org/release/" .. rel.id .. "/front-500"
        end
    end

    if type(best.score) == "number" then
        patch.confidence = best.score / 100.0
    end

    eclipse.log("info", "Matched MusicBrainz recording: " .. tostring(patch.title or track.title))
    return patch
end
