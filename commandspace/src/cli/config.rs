use cba::bo::{load_type, load_type_or_default};
use commandspace_config::LOG_TARGET_CONFIG;
use commandspace_config::action::WindowAction;
use commandspace_config::global_bindings::{GlobalAction, GlobalBindings};
use commandspace_config::paths::cb_config_path;
use mm_clipboard_config::ServerConfig;

use crate::cli::Options;

use crate::config::AlacrittyConfig;
use crate::config::configs::{AlacrittyConfigGeneral, AlacrittyConfigSpecific, Config};
use crate::config::terminal::Terminal;
use crate::config::types::Program;
use crate::paths::{alacritty_config_path, config_path};

/// Load the configuration file.
pub fn load(options: &mut Options) -> (AlacrittyConfig, Config, ServerConfig) {
    let specific_cfg: AlacrittyConfigSpecific =
        load_type_or_default(alacritty_config_path(), Some(LOG_TARGET_CONFIG), |s| {
            toml::from_str(s)
        });
    let cfg: Config = load_type_or_default(config_path(), Some(LOG_TARGET_CONFIG), |s| {
        toml::from_str(s)
    });

    let cb_cfg: mm_clipboard_config::Config =
        load_type_or_default(cb_config_path(), Some(LOG_TARGET_CONFIG), |s| {
            toml::from_str(s)
        });

    // cfg.alacritty remains in the main cfg
    let mut alacritty_cfg = specific_into_alacritty_config(specific_cfg, cfg.alacritty.clone());

    // Override config with CLI options.
    options.override_config(&mut alacritty_cfg);

    (alacritty_cfg, cfg, cb_cfg.server)
}

pub fn try_load_ui_config(options: &Options) -> Option<(AlacrittyConfig, GlobalBindings, bool)> {
    let specific_cfg: AlacrittyConfigSpecific = if alacritty_config_path().exists() {
        load_type(alacritty_config_path(), |s| toml::from_str(s))
                .inspect_err(|err| log::error!(target: LOG_TARGET_CONFIG, "{err}"))
                .ok()?
    } else {
        Default::default()
    };

    let mut cfg: Config = load_type(config_path(), |s| toml::from_str(s))
        .inspect_err(|err| log::error!(target: LOG_TARGET_CONFIG, "{err}"))
        .ok()?;

    let mut alacritty_cfg = specific_into_alacritty_config(specific_cfg, cfg.alacritty);

    // Override config with CLI options.
    options.override_config(&mut alacritty_cfg);

    cfg.bindings.0.insert(cfg.bindings.1, GlobalAction::Window(WindowAction::Toggle));

    Some((alacritty_cfg, cfg.bindings, cfg.misc.start_at_login))
}

pub fn specific_into_alacritty_config(
    specific: AlacrittyConfigSpecific,
    cfg: AlacrittyConfigGeneral,
) -> AlacrittyConfig {
    let AlacrittyConfigSpecific { mouse, bell, hints, keyboard } = specific;
    let AlacrittyConfigGeneral {
        env,

        window,
        colors,
        font,

        cursor,
        scrolling,
        selection,

        debug,
        default_command,
        tabs,
    } = cfg;
    let mut terminal = Terminal::default();
    terminal.shell = Some(default_command.unwrap_or_else(default_program));

    AlacrittyConfig {
        env,
        scrolling,
        cursor,
        selection,
        font,
        window,
        mouse,
        debug,
        bell,
        colors,
        hints,
        terminal,
        keyboard,
        tabs,
    }
}

// pub fn save(config: &Config, alacritty_cfg: &AlacrittyConfig) {
//     let specific_cfg: AlacrittyConfigSpecific = specific_from_alacritty_config(alacritty_cfg);
//     dump_type(config_path(), config, toml::to_string)._elog();
//     dump_type(alacritty_config_path(), &specific_cfg, toml::to_string)._elog();
// }

// pub fn specific_from_alacritty_config(cfg: &AlacrittyConfig) -> AlacrittyConfigSpecific {
//     let AlacrittyConfig { env, scrolling, selection, font, mouse, bell, hints, keyboard, .. } =
//         cfg.clone();

//     AlacrittyConfigSpecific { env, scrolling, selection, font, mouse, bell, hints, keyboard }
// }

// todo: lowpri: make this configurable
use crate::paths::fzs_path;
fn default_program() -> Program {
    Program::WithArgs { program: fzs_path().to_path_buf(), args: vec!["run".into(), "main".into()] }
}
