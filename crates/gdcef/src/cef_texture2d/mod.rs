use crate::browser::RenderMode;
use crate::browser_session::{BrowserSession, backend};
use godot::classes::image::Format as ImageFormat;
use godot::classes::notify::ObjectNotification;
use godot::classes::{
    Engine, ITexture2D, Image, ImageTexture, InputEvent, InputEventKey, InputEventMagnifyGesture,
    InputEventMouseButton, InputEventMouseMotion, InputEventPanGesture, InputEventScreenDrag,
    InputEventScreenTouch, RenderingServer, SceneTree, Texture2D,
};
use godot::prelude::*;

mod lifecycle;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod popup_compositor;
mod rendering;

#[derive(GodotClass)]
#[class(base=Texture2D, tool)]
pub struct CefTexture2D {
    base: Base<Texture2D>,
    runtime: BrowserSession,
    fallback_texture: Gd<ImageTexture>,
    texture_proxy: Rid,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    stable_texture_2d_rd: Option<Gd<godot::classes::Texture2Drd>>,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    popup_compositor: Option<popup_compositor::PopupCompositor>,

    #[export]
    #[var(get = get_url_property, set = set_url_property)]
    url: GString,

    #[export]
    #[var(
        get = get_enable_accelerated_osr,
        set = set_enable_accelerated_osr
    )]
    enable_accelerated_osr: bool,

    #[export]
    #[var(
        get = get_background_color,
        set = set_background_color
    )]
    background_color: Color,

    #[export]
    #[var(get = get_browser_hidden, set = set_browser_hidden)]
    /// Resources have no scene visibility; their owner explicitly controls OSR.
    browser_hidden: bool,

    #[export(enum = (Block = 0, Redirect = 1, SignalOnly = 2))]
    #[var(get = get_popup_policy, set = set_popup_policy)]
    popup_policy: i32,

    #[export(enum = (ProjectDefault = -1, DenyAll = 0, AllowAll = 1, Signal = 2))]
    #[var(get = get_permission_policy, set = set_permission_policy)]
    permission_policy: i32,

    #[export(enum = (Native = 0, Signal = 1, Cancel = 2))]
    #[var(get = get_dialog_policy, set = set_dialog_policy)]
    dialog_policy: i32,

    #[export]
    #[var(get = get_preload_script, set = set_preload_script)]
    preload_script: GString,

    #[export]
    #[var(get = get_preload_script_path, set = set_preload_script_path)]
    preload_script_path: GString,

    #[export]
    #[var(get = get_texture_size_property, set = set_texture_size_property)]
    texture_size: Vector2i,

    process_hook: Option<(InstanceId, Callable)>,
    frame_hook: Option<Callable>,
}

#[godot_api]
impl ITexture2D for CefTexture2D {
    fn init(base: Base<Texture2D>) -> Self {
        let texture_size = Vector2i::new(1024, 1024);
        let fallback_texture = Self::make_placeholder_texture(texture_size);
        let texture_proxy =
            RenderingServer::singleton().texture_proxy_create(fallback_texture.get_rid());
        let editor_hint = Engine::singleton().is_editor_hint();
        // Wait until construction and scene loading finish. Method callables only
        // keep the object ID, so neither this queued call nor the signal hooks
        // keep an otherwise unused resource alive.
        if !editor_hint {
            base.to_init_gd()
                .call_deferred("_connect_runtime_hooks", &[]);
        }

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let stable_texture_2d_rd = Some(godot::classes::Texture2Drd::new_gd());

        Self {
            base,
            // Game and headless runs start enabled; editor tool instances do not.
            runtime: BrowserSession::new(!editor_hint),
            fallback_texture,
            texture_proxy,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            stable_texture_2d_rd,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            popup_compositor: None,
            url: "https://google.com".into(),
            enable_accelerated_osr: true,
            background_color: Color::from_rgba(0.0, 0.0, 0.0, 0.0),
            browser_hidden: false,
            popup_policy: crate::browser::popup_policy::BLOCK,
            permission_policy: -1,
            dialog_policy: 0,
            preload_script: GString::new(),
            preload_script_path: GString::new(),
            texture_size,
            process_hook: None,
            frame_hook: None,
        }
    }

    fn on_notification(&mut self, what: ObjectNotification) {
        if what == ObjectNotification::PREDELETE {
            self.cleanup_instance();
            self.free_texture_proxy();
        }
    }

    fn get_width(&self) -> i32 {
        self.texture_size.x
    }

    fn get_height(&self) -> i32 {
        self.texture_size.y
    }

    fn has_alpha(&self) -> bool {
        true
    }

    fn get_rid(&self) -> Rid {
        if self.texture_proxy.is_valid() {
            self.texture_proxy
        } else {
            self.fallback_texture.get_rid()
        }
    }
}

include!("api.rs");
