use crate::audio::PlayerController;
use crate::config::{KeybindingsConfig, RepeatMode, ShortcutAction};
use crate::library::format_time_secs;
use crate::streams::controller::StreamController;
use crate::ui::bento_player_bar::{current_playback_time, seek_to};
use egui::{Context, Event};

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct ShortcutOutcome {
    pub status_message: Option<String>,
    pub focus_search: bool,
    pub exit_app: bool,
    pub toggle_sidebar: bool,
    pub toggle_fullscreen: bool,
    pub toggle_lyrics: bool,
    pub toggle_mini_player: bool,
    pub toggle_cli_mode: bool,
}

pub fn handle_shortcuts(
    ctx: &Context,
    player: &mut PlayerController,
    stream_controller: Option<&StreamController>,
    keybindings: &KeybindingsConfig,
    suppress_global: bool,
) -> ShortcutOutcome {
    if suppress_global {
        return ShortcutOutcome::default();
    }

    let has_key_press = ctx.input(|i| {
        i.events.iter().any(|ev| {
            matches!(
                ev,
                Event::Key {
                    pressed: true,
                    repeat: false,
                    ..
                }
            )
        })
    });
    if !has_key_press {
        return ShortcutOutcome::default();
    }

    let wants_text = ctx.wants_keyboard_input();

    // Collect active bindings sorted by modifier specificity descending (Ctrl+Right before Right)
    let mut candidates: Vec<(ShortcutAction, crate::config::KeyBinding, egui::Key)> =
        ShortcutAction::ALL
            .iter()
            .filter_map(|&act| {
                let b = keybindings.get(act)?;
                let k = b.egui_key()?;
                Some((act, b, k))
            })
            .collect();
    candidates.sort_by_key(|a| std::cmp::Reverse(a.1.modifier_count()));

    let matched = ctx.input(|i| {
        for (act, binding, key) in &candidates {
            if wants_text && !(act.allow_when_typing() && (binding.ctrl || binding.alt)) {
                continue;
            }
            let pressed = i.events.iter().any(|ev| {
                matches!(
                    ev,
                    Event::Key {
                        key: k,
                        pressed: true,
                        repeat: false,
                        modifiers: m,
                        ..
                    } if *k == *key && binding.matches_modifiers(*m)
                )
            });
            if pressed {
                return Some(*act);
            }
        }
        None
    });

    let mut out = ShortcutOutcome::default();
    let Some(action) = matched else {
        return out;
    };

    match action {
        ShortcutAction::QuitApp => {
            out.status_message = Some("Exiting Eclipse...".to_string());
            out.exit_app = true;
        }
        ShortcutAction::FocusSearch => {
            out.focus_search = true;
        }
        ShortcutAction::ToggleSidebar => {
            out.toggle_sidebar = true;
        }
        ShortcutAction::ToggleFullscreen => {
            out.toggle_fullscreen = true;
        }
        ShortcutAction::ToggleLyrics => {
            out.toggle_lyrics = true;
        }
        ShortcutAction::ToggleMiniPlayer => {
            out.toggle_mini_player = true;
        }
        ShortcutAction::ToggleCliMode => {
            out.toggle_cli_mode = true;
        }
        ShortcutAction::PlayPause => {
            if player.engine.current_path().is_some()
                || (!player.playback_source.is_stream() && player.current_track().is_some())
            {
                player.engine.toggle_play_pause();
                let is_paused = player.engine.is_paused() || player.engine.is_fading_out();
                out.status_message = Some(if is_paused { "Paused" } else { "Playing" }.to_string());
            } else if player.playback_source.is_stream() {
                if let Some(sc) = stream_controller {
                    let prov_id = player.stream_provider_id().unwrap_or("spotify");
                    let is_playing = sc.active_state.as_ref().map(|s| s.is_playing).unwrap_or(false);
                    if is_playing {
                        sc.pause(prov_id);
                    } else {
                        sc.resume(prov_id);
                    }
                    out.status_message =
                        Some(if is_playing { "Paused" } else { "Playing" }.to_string());
                }
            } else if !player.queue.is_empty() {
                player.play_index(0);
                out.status_message = Some("Playing queue".to_string());
            }
        }
        ShortcutAction::NextTrack => {
            if !player.playback_source.is_stream() {
                player.next();
                out.status_message = Some("Next track".to_string());
            }
        }
        ShortcutAction::PreviousTrack => {
            if !player.playback_source.is_stream() {
                player.prev();
                out.status_message = Some("Previous track".to_string());
            }
        }
        ShortcutAction::SeekBackward => {
            let (cur, _) = current_playback_time(player, stream_controller);
            let new_pos = (cur - 5.0).max(0.0);
            seek_to(player, stream_controller, new_pos);
            out.status_message = Some(format!("Seek -5s  [{}]", format_time_secs(new_pos)));
        }
        ShortcutAction::SeekForward => {
            let (cur, dur) = current_playback_time(player, stream_controller);
            let new_pos = if dur > 0.0 {
                (cur + 5.0).min(dur)
            } else {
                cur + 5.0
            };
            seek_to(player, stream_controller, new_pos);
            out.status_message = Some(format!("Seek +5s  [{}]", format_time_secs(new_pos)));
        }
        ShortcutAction::VolumeUp => {
            let new_vol = (player.engine.volume() + 0.05).min(1.0);
            if player.engine.is_muted() {
                player.engine.set_muted(false);
            }
            player.engine.set_volume(new_vol);
            out.status_message = Some(format!("Volume: {}%", (new_vol * 100.0).round() as u32));
        }
        ShortcutAction::VolumeDown => {
            let new_vol = (player.engine.volume() - 0.05).max(0.0);
            player.engine.set_volume(new_vol);
            out.status_message = Some(format!("Volume: {}%", (new_vol * 100.0).round() as u32));
        }
        ShortcutAction::Mute => {
            player.engine.toggle_mute();
            let is_muted = player.engine.is_muted();
            let msg = if is_muted {
                "Muted".to_string()
            } else {
                format!(
                    "Unmuted ({}%)",
                    (player.engine.volume() * 100.0).round() as u32
                )
            };
            out.status_message = Some(msg);
        }
        ShortcutAction::ToggleShuffle => {
            player.toggle_shuffle();
            out.status_message =
                Some(if player.shuffle { "Shuffle: ON" } else { "Shuffle: OFF" }.to_string());
        }
        ShortcutAction::CycleRepeat => {
            player.cycle_repeat();
            let msg = match player.repeat {
                RepeatMode::Off => "Repeat: OFF",
                RepeatMode::All => "Repeat: ALL",
                RepeatMode::One => "Repeat: ONE",
            };
            out.status_message = Some(msg.to_string());
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppConfig, KeyBinding};
    use egui::{Key, Modifiers, RawInput};

    fn press_key(ctx: &Context, key: Key, mods: Modifiers) {
        let mut input = RawInput {
            modifiers: mods,
            ..Default::default()
        };
        input.events.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        });
        let _ = ctx.run(input, |_| {});
    }

    #[test]
    fn test_shortcuts_toggle_shuffle_and_repeat() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        press_key(&ctx, Key::S, Modifiers::default());
        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert!(player.shuffle, "Shuffle should be toggled ON");
        assert_eq!(action.status_message.as_deref(), Some("Shuffle: ON"));

        press_key(&ctx, Key::R, Modifiers::default());
        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert_eq!(player.repeat, RepeatMode::All, "Repeat should cycle to All");
        assert_eq!(action.status_message.as_deref(), Some("Repeat: ALL"));
    }

    #[test]
    fn test_shortcuts_volume_and_mute() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        player.engine.set_volume(0.5);

        press_key(&ctx, Key::ArrowUp, Modifiers::default());
        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert!((player.engine.volume() - 0.55).abs() < 0.001);
        assert_eq!(action.status_message.as_deref(), Some("Volume: 55%"));

        press_key(&ctx, Key::M, Modifiers::default());
        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert!(player.engine.is_muted());
        assert_eq!(action.status_message.as_deref(), Some("Muted"));
    }

    #[test]
    fn test_ctrl_k_focus_search() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        press_key(
            &ctx,
            Key::K,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );

        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert!(action.focus_search, "Ctrl+K must trigger search focus");
    }

    #[test]
    fn test_shortcuts_suppressed_when_typing() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        let mut text = String::new();
        let mut input = RawInput::default();
        input.events.push(Event::Key {
            key: Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        });

        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let edit = ui.add(egui::TextEdit::singleline(&mut text));
                edit.request_focus();
            });
        });

        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert!(
            action.status_message.is_none(),
            "Space should NOT toggle playback when typing"
        );
    }

    #[test]
    fn test_shortcuts_arrow_seek_local() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        press_key(&ctx, Key::ArrowLeft, Modifiers::default());
        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert_eq!(action.status_message.as_deref(), Some("Seek -5s  [00:00]"));

        press_key(&ctx, Key::ArrowRight, Modifiers::default());
        let action = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert_eq!(action.status_message.as_deref(), Some("Seek +5s  [00:05]"));
    }

    #[test]
    fn test_shortcuts_arrow_seek_stream() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let stream_ctrl = StreamController::new(vec![]);

        let stream_track = crate::streams::provider::StreamTrack::new(
            "sp-456",
            "Stream Hit",
            "Artist",
            "Album",
            210.0,
            None,
            "spotify:track:456",
            "spotify",
        );
        player.switch_to_stream("spotify", Some(stream_track));

        press_key(&ctx, Key::ArrowRight, Modifiers::default());
        let action = handle_shortcuts(
            &ctx,
            &mut player,
            Some(&stream_ctrl),
            &cfg.keybindings,
            false,
        );
        assert_eq!(action.status_message.as_deref(), Some("Seek +5s  [00:05]"));
    }

    #[test]
    fn test_shortcuts_arrow_seek_stream_zero_duration() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let stream_ctrl = StreamController::new(vec![]);

        let stream_track = crate::streams::provider::StreamTrack::new(
            "sp-live",
            "Live Stream",
            "Artist",
            "Album",
            0.0,
            None,
            "spotify:track:live",
            "spotify",
        );
        player.switch_to_stream("spotify", Some(stream_track));

        press_key(&ctx, Key::ArrowRight, Modifiers::default());
        let action = handle_shortcuts(
            &ctx,
            &mut player,
            Some(&stream_ctrl),
            &cfg.keybindings,
            false,
        );
        assert_eq!(action.status_message.as_deref(), Some("Seek +5s  [00:05]"));

        press_key(&ctx, Key::ArrowLeft, Modifiers::default());
        let action = handle_shortcuts(
            &ctx,
            &mut player,
            Some(&stream_ctrl),
            &cfg.keybindings,
            false,
        );
        assert_eq!(action.status_message.as_deref(), Some("Seek -5s  [00:00]"));
    }

    #[test]
    fn test_shortcuts_space_bar_toggle_stream() {
        let ctx = Context::default();
        let cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);
        let stream_ctrl = StreamController::new(vec![]);

        let stream_track = crate::streams::provider::StreamTrack::new(
            "sp-toggle",
            "Title",
            "Artist",
            "Album",
            180.0,
            None,
            "spotify:track:toggle",
            "spotify",
        );
        player.switch_to_stream("spotify", Some(stream_track));

        press_key(&ctx, Key::Space, Modifiers::default());
        let action = handle_shortcuts(
            &ctx,
            &mut player,
            Some(&stream_ctrl),
            &cfg.keybindings,
            false,
        );
        assert_eq!(action.status_message.as_deref(), Some("Playing"));
    }

    #[test]
    fn test_modifier_precedence_custom_rebind_and_modal_suppression() {
        let ctx = Context::default();
        let mut cfg = AppConfig::default();
        let mut player = PlayerController::new(&cfg);

        // Ctrl + Right triggers NextTrack, NOT SeekForward
        press_key(
            &ctx,
            Key::ArrowRight,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        let out = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert_eq!(out.status_message.as_deref(), Some("Next track"));

        // Custom rebind: bind ToggleFullscreen to F10 and verify dispatch
        cfg.keybindings.set(
            ShortcutAction::ToggleFullscreen,
            Some(KeyBinding::new("F10", false, false, false)),
        );
        press_key(&ctx, Key::F10, Modifiers::default());
        let out_fs = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, false);
        assert!(out_fs.toggle_fullscreen);

        // suppress_global = true blocks all shortcuts (even Ctrl + Q)
        press_key(
            &ctx,
            Key::Q,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        let out_suppressed = handle_shortcuts(&ctx, &mut player, None, &cfg.keybindings, true);
        assert_eq!(out_suppressed, ShortcutOutcome::default());
    }
}
