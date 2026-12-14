local function url_encode(str)
    if not str then return "" end
    return (string.gsub(str, "([^%w%-_%.~])", function(c)
        return string.format("%%%02X", string.byte(c))
    end))
end

function fetch_lyrics(track)
    if not track or not track.artist or track.artist == "" or not track.title or track.title == "" then
        return nil
    end

    local url = string.format(
        "https://api.lyrics.ovh/v1/%s/%s",
        url_encode(track.artist),
        url_encode(track.title)
    )
    local resp = eclipse.http.request({
        method = "GET",
        url = url,
        headers = { ["Accept"] = "application/json" }
    })

    if resp.status ~= 200 or not resp.body or resp.body == "" then
        eclipse.log("info", "No lyrics found (" .. tostring(resp.status) .. ") for " .. track.title)
        return nil
    end

    local data = eclipse.json.decode(resp.body)
    if type(data) ~= "table" or type(data.lyrics) ~= "string" or data.lyrics == "" then
        return nil
    end

    return {
        plain = data.lyrics,
        source = "lyrics.ovh"
    }
end
