mod bots;
mod bot_backend;
mod bot_assets;
mod nav_layout;
mod approvals;
mod artifact_preview;
mod browser;
mod artifacts;
mod attachments;
mod auxiliary;
mod backend;
mod calendar;
mod data;
mod chat;
mod code;
mod context;
mod create;
mod diff_presentation;
mod media_preview;
mod menus;
mod multiplexer;
mod multiplexer_model;
mod multiplexer_storage;
mod native_style;
mod navigation;
mod notes;
mod peer_management;
mod peers;
mod profile;
mod provider_timeline;
mod reviews;
mod routing;
mod runtimes;
mod saved_transport;
mod settings;
mod sidebars;
mod source_preferences;
mod surfaces;
mod terminal;
mod text_menu;
mod looks;
mod shell_appearance;
mod theme;
mod timeline;
mod ui;
mod workshops;
mod workspace;

const APP_ICON: &[u8] =
    include_bytes!("../../medousa-home/static/brand/app-icons/png/medousa-icon-1024.png");

#[test]
fn embedded_app_icon_is_square_and_accepted_by_rndr() {
    let icon = image::load_from_memory(APP_ICON).unwrap();
    assert_eq!((icon.width(), icon.height()), (1024, 1024));
    rndr_render::set_app_icon(APP_ICON.to_vec()).unwrap();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Embed the shared brand asset so Cargo launches also get the Dock icon.
    rndr_render::set_app_icon(APP_ICON.to_vec())
        .map_err(|error| std::io::Error::other(format!("Invalid embedded app icon: {error:?}")))?;
    medousa_desktop_host::paths::load_env_overlay();
    let mut app = ui::app();
    shell_appearance::install(
        app.world_mut(),
        &medousa_desktop_host::paths::medousa_config_dir(),
    );
    // Device chrome is local; it must not follow a daemon or legacy selection.
    app.world_mut().insert_resource(workspace::Workspace::local(
        medousa_desktop_host::paths::medousa_config_dir().join("native-workspace.json"),
    ));
    multiplexer::install(
        app.world_mut(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-desktops.json"),
    );
    let pins = ui::command_memory::install(
        app.world_mut(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-command-center.json"),
    );
    let workshop_choices = ui::chat_context::install(
        app.world_mut(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-chat-context.json"),
    );
    workshops::install(app.world_mut());
    let layouts = multiplexer::storage(app.world());
    rndr_render::Session::new(app)
        .native_host(|_| Box::new(browser::Host::default()))
        .run();
    // UI is closed: the bounded flush never blocks an interactive or async task.
    if let Some(layouts) = layouts {
        if let Err(error) = layouts.flush(std::time::Duration::from_secs(2)) {
            eprintln!("Desktop layout was not saved: {error}");
        }
    }
    if let Some(Err(error)) = pins.map(|p| p.flush(std::time::Duration::from_secs(2))) {
        eprintln!("Pins were not saved: {error}");
    }
    if let Some(Err(error)) = workshop_choices.map(|p| p.flush(std::time::Duration::from_secs(2))) {
        eprintln!("Workshop choices were not saved: {error}");
    }
    Ok(())
}
