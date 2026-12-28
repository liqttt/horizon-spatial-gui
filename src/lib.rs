//! Spatial GUI — renders inventory and container screens as a 3D plane in the world
//! with smooth third-person over-the-shoulder camera transitions.
//!
//! Horizon Rust port of Spatial GUI (MIT License), originally created by tastytrash
//! (https://github.com/tastytrash/Spatial-GUI).

#![deny(unsafe_code)]

pub mod math;
pub mod transform;

use math::{AvatarPose, Preset, SpatialConfig, ViewMode, runtime};
use mod_api::{
    self, CameraPoseEvent, ClientHost, ClientTickPostEvent, ClipBlock, ClipFluid, Flow, Hooks,
    HumanoidPart, KeyConflictContext, KeyRegistration, MenuBackgroundEvent, PartPose, Registrar, RegistrationContext,
    ScreenClosingEvent, ScreenOpening, ScreenOpeningEvent, ScreenTransparentBackgroundEvent,
    SetPlayerPoseEvent, SettingChangedEvent, SettingSpec, SettingValue,
};
use std::sync::atomic::{AtomicBool, Ordering};

const MOD_ID: &str = "spatial_gui";
static SETTINGS_SYNCED: AtomicBool = AtomicBool::new(false);

fn clip_camera_position(
    host: &dyn ClientHost,
    level: Option<mod_api::LevelRef>,
    from: [f64; 3],
    to: [f64; 3],
) -> [f64; 3] {
    let Some(level) = level else {
        return from;
    };
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    if dist <= 1e-4 {
        return to;
    }
    let Some(hit) = level.clip(host, from, to, ClipBlock::Collider, ClipFluid::None) else {
        return from;
    };
    if hit.miss {
        return to;
    }
    let hx = hit.location[0] - from[0];
    let hy = hit.location[1] - from[1];
    let hz = hit.location[2] - from[2];
    let hit_dist = (hx * hx + hy * hy + hz * hz).sqrt();
    let safe_dist = (hit_dist - 0.12).max(0.0);
    let scale = safe_dist / dist;
    [
        from[0] + dx * scale,
        from[1] + dy * scale,
        from[2] + dz * scale,
    ]
}

#[derive(Default)]
struct SpatialGuiMod;

enum Field {
    Toggle(fn(&mut SpatialConfig) -> &mut bool),
    /// `[min, max, step]` and the field it edits.
    Range([f64; 3], fn(&mut SpatialConfig) -> &mut f32),
}

/// One row of the config page. Its default comes from `SpatialConfig::default()`.
struct Setting {
    key: &'static str,
    category: &'static str,
    field: Field,
}

impl Setting {
    const fn toggle(
        key: &'static str,
        category: &'static str,
        field: fn(&mut SpatialConfig) -> &mut bool,
    ) -> Self {
        Self { key, category, field: Field::Toggle(field) }
    }

    const fn range(
        key: &'static str,
        category: &'static str,
        bounds: [f64; 3],
        field: fn(&mut SpatialConfig) -> &mut f32,
    ) -> Self {
        Self { key, category, field: Field::Range(bounds, field) }
    }
}

/// Every setting after `enabled`, `view_mode` and `preset`, in the order the config page shows them.
const SETTINGS: &[Setting] = &[
    Setting::toggle("show_inventory", "general", |c| &mut c.show_inventory),
    Setting::toggle("show_containers", "general", |c| &mut c.show_containers),
    Setting::toggle("auto_scale_fov", "general", |c| &mut c.auto_scale_fov),
    Setting::toggle("subdivide", "general", |c| &mut c.subdivide),
    Setting::toggle("remove_backdrop", "appearance", |c| &mut c.remove_backdrop),
    Setting::toggle("drop_shadow", "appearance", |c| &mut c.drop_shadow),
    Setting::toggle("mirror_third_person", "third_person", |c| &mut c.mirror_third_person),
    Setting::range("camera_distance", "third_person", [0.5, 6.0, 0.05], |c| &mut c.camera_distance),
    Setting::range("camera_side_offset", "third_person", [-4.0, 4.0, 0.05], |c| &mut c.camera_side_offset),
    Setting::range("camera_height_offset", "third_person", [-1.0, 4.0, 0.05], |c| &mut c.camera_height_offset),
    Setting::range("camera_orbit_yaw", "third_person", [-180.0, 180.0, 1.0], |c| &mut c.camera_orbit_yaw),
    Setting::range("camera_target_pitch", "third_person", [-90.0, 90.0, 1.0], |c| &mut c.camera_target_pitch),
    Setting::range("screen_distance", "third_person", [0.5, 8.0, 0.05], |c| &mut c.screen_distance),
    Setting::range("screen_side_offset", "third_person", [-4.0, 4.0, 0.05], |c| &mut c.screen_side_offset),
    Setting::range("screen_height_offset", "third_person", [-3.0, 3.0, 0.05], |c| &mut c.screen_height_offset),
    Setting::range("screen_yaw_offset", "third_person", [0.0, 360.0, 1.0], |c| &mut c.screen_yaw_offset),
    Setting::range("screen_pitch_offset", "third_person", [-90.0, 90.0, 1.0], |c| &mut c.screen_pitch_offset),
    Setting::range("screen_scale", "third_person", [0.5, 8.0, 0.05], |c| &mut c.screen_scale),
    Setting::range("parallax_yaw", "third_person", [0.0, 1.0, 0.01], |c| &mut c.parallax_yaw),
    Setting::range("parallax_pitch", "third_person", [0.0, 1.0, 0.01], |c| &mut c.parallax_pitch),
    Setting::range("elytra_side_offset", "third_person", [-2.0, 2.0, 0.05], |c| &mut c.elytra_side_offset),
    Setting::range("elytra_height_offset", "third_person", [-2.0, 2.0, 0.05], |c| &mut c.elytra_height_offset),
    Setting::toggle("avatar_pose", "avatar", |c| &mut c.avatar_pose),
    Setting::toggle("avatar_mirror_head", "avatar", |c| &mut c.avatar_mirror_head),
    Setting::range("avatar_body_turn", "avatar", [-180.0, 180.0, 1.0], |c| &mut c.avatar_body_turn),
    Setting::range("avatar_head_turn", "avatar", [-180.0, 180.0, 1.0], |c| &mut c.avatar_head_turn),
    Setting::range("avatar_look_yaw", "avatar", [0.0, 90.0, 1.0], |c| &mut c.avatar_look_yaw),
    Setting::range("avatar_look_pitch", "avatar", [0.0, 60.0, 1.0], |c| &mut c.avatar_look_pitch),
    Setting::range("fp_screen_distance", "first_person", [0.5, 5.0, 0.05], |c| &mut c.fp_screen_distance),
    Setting::range("fp_screen_scale", "first_person", [0.5, 6.0, 0.05], |c| &mut c.fp_screen_scale),
    Setting::range("fp_screen_side_offset", "first_person", [-3.0, 3.0, 0.05], |c| &mut c.fp_screen_side_offset),
    Setting::range("fp_screen_height_offset", "first_person", [-3.0, 3.0, 0.05], |c| &mut c.fp_screen_height_offset),
    Setting::range("fp_screen_yaw_offset", "first_person", [120.0, 240.0, 1.0], |c| &mut c.fp_screen_yaw_offset),
    Setting::range("fp_screen_pitch_offset", "first_person", [-90.0, 90.0, 1.0], |c| &mut c.fp_screen_pitch_offset),
    Setting::range("fp_parallax_yaw", "first_person", [0.0, 1.0, 0.01], |c| &mut c.fp_parallax_yaw),
    Setting::range("fp_parallax_pitch", "first_person", [0.0, 1.0, 0.01], |c| &mut c.fp_parallax_pitch),
    Setting::range("transition_ms", "animations", [50.0, 1500.0, 10.0], |c| &mut c.transition_ms),
    Setting::range("open_animation_ms", "animations", [50.0, 1000.0, 10.0], |c| &mut c.open_animation_ms),
    Setting::range("open_start_scale", "animations", [1.0, 100.0, 1.0], |c| &mut c.open_start_scale),
];

fn label(key: &str) -> String {
    format!("{MOD_ID}.setting.{key}")
}

fn register_setting(registrar: &mut dyn Registrar, category: &str, spec: SettingSpec) {
    let key = spec.key.clone();
    let tooltip = format!("{}.tooltip", label(&key));
    let _ = registrar.register_setting(spec.tooltip(&tooltip));
    let _ = registrar.categorize_setting(&key, &format!("{MOD_ID}.category.{category}"));
}

fn sync_all_settings(host: &dyn ClientHost, cfg: &mut SpatialConfig) {
    if let Some(v) = host.setting_bool("enabled") {
        cfg.enabled = v;
    }
    if let Some(v) = host.setting_choice("view_mode") {
        cfg.view_mode = ViewMode::from_choice(v);
    }
    for setting in SETTINGS {
        match setting.field {
            Field::Toggle(field) => {
                if let Some(v) = host.setting_bool(setting.key) {
                    *field(cfg) = v;
                }
            }
            Field::Range(_, field) => {
                if let Some(v) = host.setting_f64(setting.key) {
                    *field(cfg) = v as f32;
                }
            }
        }
    }
    // Laid over the values above, which stay saved for when the preset is turned off.
    if let Some(v) = host.setting_choice("preset") {
        Preset::from_choice(v).apply(cfg);
    }
}

#[mod_api::horizon_mod]
impl Hooks for SpatialGuiMod {
    fn register(&self, registrar: &mut dyn Registrar, _cx: &RegistrationContext) {
        let mut defaults = SpatialConfig::default();
        register_setting(
            registrar,
            "general",
            SettingSpec::toggle("enabled", label("enabled"), defaults.enabled),
        );
        register_setting(
            registrar,
            "general",
            SettingSpec::choice(
                "view_mode",
                label("view_mode"),
                [
                    "spatial_gui.view_mode.third_person",
                    "spatial_gui.view_mode.first_person",
                ],
                0,
            ),
        );
        register_setting(
            registrar,
            "general",
            SettingSpec::choice(
                "preset",
                label("preset"),
                [
                    "spatial_gui.preset.none",
                    "spatial_gui.preset.instant",
                    "spatial_gui.preset.facing_camera",
                ],
                0,
            ),
        );
        for setting in SETTINGS {
            let label = label(setting.key);
            let spec = match setting.field {
                Field::Toggle(field) => {
                    SettingSpec::toggle(setting.key, &label, *field(&mut defaults))
                }
                Field::Range([min, max, step], field) => {
                    // Round off the f32 noise, so 1.7 stays 1.7.
                    let default = (f64::from(*field(&mut defaults)) * 1000.0).round() / 1000.0;
                    SettingSpec::range(setting.key, &label, min, max, step, default)
                }
            };
            register_setting(registrar, setting.category, spec);
            // First-person rows always show: multiplayer uses them in Third Person mode too.
            if matches!(setting.category, "third_person" | "avatar") {
                let _ = registrar.show_setting_when_choice(
                    setting.key,
                    "view_mode",
                    SettingValue::Choice(ViewMode::ThirdPerson as _),
                );
            }
        }

        registrar.register_key_mapping(
            KeyRegistration::new("toggle", "key.keyboard.f8")
                .label("key.spatial_gui.toggle")
                .category("key.categories.spatial_gui")
                .context(KeyConflictContext::Universal),
        );
    }

    fn setting_changed(&self, host: &mut dyn ClientHost, _event: &mut SettingChangedEvent<'_>) {
        if let Ok(mut rt) = runtime().lock() {
            sync_all_settings(host, &mut rt.config);
            SETTINGS_SYNCED.store(true, Ordering::Relaxed);
        }
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPostEvent) {
        if !SETTINGS_SYNCED.swap(true, Ordering::Relaxed)
            && let Ok(mut rt) = runtime().lock()
        {
            sync_all_settings(host, &mut rt.config);
        }
        if host.consume_click(MOD_ID, "toggle")
            && let Ok(mut rt) = runtime().lock()
        {
            rt.config.enabled = !rt.config.enabled;
            let val = if rt.config.enabled { "true" } else { "false" };
            host.set_setting(MOD_ID, "enabled", val);
        }
        if let Some(player) = host.local_player() {
            let ent = player.entity();
            if let (Some(eye), Some(rot)) = (ent.eye_position(host), ent.rotation(host))
                && let Ok(mut rt) = runtime().lock()
            {
                let h = ent.eye_height(host).unwrap_or(1.62) as f32;
                rt.record_tick_pose(eye, h, rot);
            }
        }
    }

    fn screen_opening(
        &self,
        _host: &dyn ClientHost,
        event: &mut ScreenOpeningEvent<'_>,
    ) -> Option<ScreenOpening> {
        let own_inventory = matches!(&*event.new.id, "inventory" | "creative");
        let is_container = event.new.menu.is_some() || own_inventory;
        if let Ok(mut rt) = runtime().lock() {
            rt.set_screen_kind(own_inventory);
            rt.set_container_open(is_container);
        }
        None
    }

    fn screen_closing(&self, _host: &dyn ClientHost, _event: &mut ScreenClosingEvent<'_>) {
        if let Ok(mut rt) = runtime().lock() {
            rt.set_container_open(false);
        }
    }

    fn camera_pose(&self, host: &dyn ClientHost, event: &mut CameraPoseEvent<'_>) {
        let fov = host.camera().map(|c| c.fov_degrees).unwrap_or(70.0);
        let cur_type = host.camera_type();
        let level = host.local_player().and_then(|p| p.level(host));
        let allow_tp = level.is_some() && is_singleplayer_session(host);
        let fall_flying = host.local_is_fall_flying();
        let override_res = match runtime().lock() {
            Ok(mut rt) => {
                rt.set_fall_flying(fall_flying);
                rt.compute_camera_pose(
                    event.partial,
                    *event.position,
                    event.yaw,
                    event.pitch,
                    cur_type,
                    fov,
                    allow_tp,
                    |from, to| clip_camera_position(host, level, from, to),
                )
            }
            Err(_) => return,
        };
        if let Some((pos, yaw, pitch, desired_type)) = override_res {
            *event.position = pos;
            event.yaw = yaw;
            event.pitch = pitch;
            if desired_type != cur_type {
                host.set_camera_type(desired_type);
            }
        }
    }

    fn set_player_pose(&self, host: &dyn ClientHost, event: &mut SetPlayerPoseEvent<'_>) {
        // Gliding and swimming lay the model down, where a turn about its axis would roll it.
        if !event.who.local || host.local_is_fall_flying() || host.local_is_swimming() {
            return;
        }
        let vanilla = AvatarPose {
            body: event.player.body_yaw,
            head_yaw: event.player.head_yaw,
            head_pitch: event.player.pitch,
        };
        let Some(pose) = runtime().lock().ok().and_then(|mut rt| rt.avatar_pose(vanilla)) else {
            return;
        };
        let mut root = event.pose.root().unwrap_or(PartPose::ZERO);
        root.y_rot += (pose.body - vanilla.body).to_radians();
        let _ = event.pose.set_root(root);
        if let Some(mut head) = event.pose.get(HumanoidPart::Head) {
            head.y_rot = pose.head_yaw.to_radians();
            head.x_rot = pose.head_pitch.to_radians();
            let _ = event.pose.set(HumanoidPart::Head, head);
        }
    }

    fn menu_background(&self, _host: &dyn ClientHost, event: &mut MenuBackgroundEvent<'_>) {
        if let Ok(rt) = runtime().lock()
            && rt.is_active()
            && rt.config.remove_backdrop
        {
            *event.radius = None;
        }
    }

    fn screen_transparent_background(
        &self,
        _host: &dyn ClientHost,
        event: &mut ScreenTransparentBackgroundEvent<'_>,
    ) -> Flow {
        if let Ok(rt) = runtime().lock()
            && rt.is_active()
            && rt.config.remove_backdrop
            && matches!(
                event.screen,
                "inventory" | "creative" | "station" | "beacon" | "merchant"
            )
        {
            return Flow::Cancel;
        }
        Flow::Continue
    }
}

/// Called from `Game::hud_layers_into` (`HEAD` mixin) to build the world plane and re-project `game.cursor`.
pub fn on_hud_head(
    is_container_screen: bool,
    gui_w: f32,
    gui_h: f32,
    current_cursor: (f32, f32),
) -> Option<(f32, f32)> {
    let Ok(mut rt) = runtime().lock() else {
        return None;
    };
    rt.step_hud(is_container_screen, gui_w, gui_h, current_cursor)
}

/// Called from `Game::inventory_drag_move` (`HEAD` mixin) on container mouse movement.
pub fn on_cursor_moved(raw_x: f32, raw_y: f32) -> (f32, f32) {
    let Ok(mut rt) = runtime().lock() else {
        return (raw_x, raw_y);
    };
    rt.update_cursor(raw_x, raw_y)
}

/// Returns `(plane, gui_w, gui_h, subdivide, drop_shadow)` if Spatial GUI is active this frame.
pub fn active_plane() -> Option<(math::WorldPlane, f32, f32, bool, bool)> {
    let Ok(rt) = runtime().lock() else {
        return None;
    };
    if !rt.is_active() {
        return None;
    }
    rt.current_plane.map(|plane| {
        (
            plane,
            plane.gui_w,
            plane.gui_h,
            rt.config.subdivide,
            rt.config.drop_shadow,
        )
    })
}

/// Returns `true` only for a local integrated singleplayer world (no remote server address).
pub(crate) fn is_singleplayer_server(integrated_local: bool, has_address: bool) -> bool {
    integrated_local && !has_address
}

fn is_singleplayer_session(host: &dyn ClientHost) -> bool {
    host.client_session()
        .client_server()
        .is_some_and(|s| is_singleplayer_server(s.integrated_local, s.address.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_text_and_a_default_in_range() {
        let lang = include_str!("../assets/spatial_gui/lang/en_us.json");
        let mut defaults = SpatialConfig::default();
        for setting in SETTINGS {
            let label = label(setting.key);
            for key in [
                label.clone(),
                format!("{label}.tooltip"),
                format!("{MOD_ID}.category.{}", setting.category),
            ] {
                assert!(lang.contains(&format!("\"{key}\":")), "missing text: {key}");
            }
            if let Field::Range([min, max, _], field) = setting.field {
                let default = f64::from(*field(&mut defaults));
                assert!((min..=max).contains(&default), "{}: {default}", setting.key);
            }
        }
    }
}
