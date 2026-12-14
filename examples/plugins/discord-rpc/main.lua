local function is_true(val)
    if val == nil then
        return false
    end
    local lower = string.lower(tostring(val))
    return lower == "true" or lower == "1" or lower == "yes"
end

function on_presence_update(state)
    local client_id = eclipse.config.get("client_id") or ""
    if client_id == "" then
        return
    end

    if not eclipse.discord.connect(client_id) then
        return
    end

    local clear_on_pause = is_true(eclipse.config.get("clear_on_pause"))
    if not state.is_playing and clear_on_pause then
        eclipse.discord.clear_activity()
        return
    end

    local details = state.title ~= "" and state.title or "Listening on Eclipse"
    local subtitle = state.artist or ""
    if state.album and state.album ~= "" then
        if subtitle ~= "" then
            subtitle = subtitle .. " - " .. state.album
        else
            subtitle = state.album
        end
    end
    if not state.is_playing then
        subtitle = subtitle ~= "" and (subtitle .. " (Paused)") or "Paused"
    end

    local activity = {
        details = details,
        state = subtitle,
        large_image = "eclipse",
        large_text = "Eclipse",
    }

    local show_timestamps = is_true(eclipse.config.get("show_timestamps"))
    if state.is_playing and show_timestamps and state.duration_secs > 0 and state.now_secs > 0 then
        local start_ts = state.now_secs - state.position_secs
        activity.start_timestamp = start_ts
        activity.end_timestamp = start_ts + state.duration_secs
    end

    eclipse.discord.set_activity(activity)
end

function on_presence_clear()
    eclipse.discord.clear_activity()
end
