use crate::config::ConfigManager;
use crate::config::MORE_DEBUG;
use crate::debug::DebugLevel;
use crate::device_and_device_manager::DeviceManagerCommon;
use crate::device_and_device_manager::DeviceManagerStopMode;
use crate::device_and_device_manager::WithDeviceClassification;
use crate::hid_manager::HidManager;
use crate::mapping::MappedHidManager;
#[cfg(feature = "midi")]
use crate::mapping::MappedMidiManager;
use crate::mapping::Mapper;
use crate::mapping::MappingEngine;
use crate::mapping::MappingEngineCmd;
#[cfg(feature = "midi")]
use crate::midi::{MidiLearnMode, MidiManager};
use crate::schemas_cfg::Config;
use crate::schemas_mapping::MapperMode;
use crate::schemas_mapping::Mapping;
use anyhow::{Result, bail};
use clap::Subcommand;
use colored::Colorize;
use log::{error, info, warn};
use std::fs;
use std::path::Path;
use std::path::PathBuf;
#[cfg(feature = "gui")]
use tokio_util::sync::CancellationToken;

const COMMAND_RECV_CAPACITY: usize = 100;

#[derive(Debug, Clone)]
pub(crate) enum LoadCfgSource {
    File(PathBuf),
    Demo(String),
    Blank(),
}

pub(crate) type DriverResponseOneShotSync = std::sync::mpsc::Sender<()>;
pub(crate) type DriverResponseOneShotCfg = std::sync::mpsc::Sender<Result<Config, String>>;
enum DriverResponseOneShotChannels {
    Sync(DriverResponseOneShotSync),
    Cfg(DriverResponseOneShotCfg),
}

#[derive(Debug, Clone)]
pub(crate) enum DriverCmd {
    ChangeConfigSimple {
        cfg: Config,
    },
    ChangeVirtualHid {
        cfg: Config,
        virtual_hid_key: String,
        sync_tx: DriverResponseOneShotSync,
    },
    ChangeMappings {
        mappings: Option<Vec<Mapping>>,
        action: MappingEngineCmd,
    },
    ChangeMappingMode {
        mode: MapperMode,
    },
    #[cfg(feature = "gui")]
    StatusGuiClosed,
    #[allow(unused)]
    SaveCfg {
        cfg_file: Option<PathBuf>,
        cfg_suffix: Option<String>,
    },
    LoadCfg {
        cfg_source: LoadCfgSource,
        cfg_tx: DriverResponseOneShotCfg,
    },
    Reload {
        sync_tx: Option<DriverResponseOneShotSync>,
    },
    #[allow(unused)]
    ReloadWithInitialCfg,
    #[allow(unused)]
    Halt,
}

impl PartialEq for DriverCmd {
    fn eq(&self, other: &Self) -> bool {
        core::mem::discriminant(self) == core::mem::discriminant(other)
    }
}

#[derive(Subcommand, Clone)]
pub enum AuxDriverTask {
    #[cfg(feature = "midi")]
    EnumMidi,
    #[cfg(feature = "midi")]
    MonitorMidi {
        name_regex: Option<String>,
    },
    #[cfg(feature = "midi")]
    MidiLearn,
    EnumHid,
    MonitorHid {
        name_regex: Option<String>,
    },
    ValidateConfig {
        save_after_validation: Option<bool>,
    },
}

pub async fn run_aux_task(aux_task: &AuxDriverTask, cfg_file_path: Option<PathBuf>, debug: DebugLevel) -> Result<()> {
    match aux_task {
        #[cfg(feature = "midi")]
        AuxDriverTask::EnumMidi => {
            info!("\n-------------------------\nAvailable MIDI devices:\n-------------------------");
            for device in MidiManager::new(debug)?.enumerate_available_devices(None) {
                info!("Name: {}", device.name);
            }
        }
        AuxDriverTask::EnumHid => {
            info!(
                "\n-------------------------\nAvailable HID (Mice/Keyboards/etc) devices:\n-------------------------"
            );
            for device in HidManager::new(debug, debug.is_on())?.enumerate_available_devices(None) {
                info!(
                    " Name: {} @@ Path: {} @@ Classification: {}",
                    device.name,
                    device.path.display(),
                    device.classification
                );
            }
        }
        #[cfg(feature = "midi")]
        AuxDriverTask::MonitorMidi { name_regex: device } => {
            MidiManager::new(debug)?
                .device_monitor(&regex::Regex::new(&device.clone().unwrap_or(".*".to_string()))?, None)
                .await?;
        }
        AuxDriverTask::MonitorHid { name_regex: device } => {
            HidManager::new(debug, debug.is_on())?
                .device_monitor(&regex::Regex::new(&device.clone().unwrap_or(".*".to_string()))?, None)
                .await?;
        }
        #[cfg(feature = "midi")]
        AuxDriverTask::MidiLearn => {
            MidiLearnMode::new(MidiManager::new(debug)?).run().await?;
        }
        AuxDriverTask::ValidateConfig {
            save_after_validation: save_after_valiadation,
        } => {
            if let Some(cfg_file_path) = cfg_file_path {
                let mut cfg_mgr = ConfigManager::new();
                cfg_mgr.load_from_file(cfg_file_path)?;
                if save_after_valiadation.unwrap_or_default() {
                    cfg_mgr.save(&None, &None)?;
                }
            } else {
                bail!("Config validation triggered, but no cfgfile path specified.");
            }
        }
    }
    Ok(())
}

fn watch_config_file(cfg_file_path: &std::path::Path, tx: tokio::sync::mpsc::Sender<()>) -> Result<()> {
    use notify_debouncer_full::{DebounceEventResult, new_debouncer};

    let mut debouncer = new_debouncer(
        std::time::Duration::from_millis(500),
        None,
        move |result: DebounceEventResult| match result {
            Ok(events) => {
                for event in events {
                    if event.kind.is_modify() || event.kind.is_create() {
                        let _ = tx.blocking_send(());
                        break;
                    }
                }
            }
            Err(e) => error!("Config file watch error: {:?}", e),
        },
    )?;

    debouncer.watch(
        cfg_file_path,
        notify_debouncer_full::notify::RecursiveMode::NonRecursive,
    )?;

    std::mem::forget(debouncer);

    Ok(())
}

fn check_and_load_new_cfg<'d>(cfg_mgr: &'d mut ConfigManager, new_cfg_file: &Path) -> Result<&'d mut ConfigManager> {
    cfg_mgr.load_from_file(new_cfg_file.into()).inspect_err(|e| {
        log::error!("\n---\n!!! Configuration load failed while trying to hot-reload.");
        log::error!("!!! Will continue running with previous config.    _o_O-`  \n---\n");
        log::error!("The error was: \n {:?} \n", e);
        log::warn!("Running with previous (valid) configuration.");
    })
}

impl MappedHidManager for HidManager {}
#[cfg(feature = "midi")]
impl MappedMidiManager for MidiManager {}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    blank: bool,
    cfg_file_path: Option<PathBuf>,
    no_hot_reload: bool,
    debug: DebugLevel,
    debug_ff: bool,
    debug_base_tick: bool,
    update_rate_hz: Option<u32>,
    persistent_joysticks_cli: Option<Vec<String>>,
    write_schema_and_predefined_controls_dump: bool,
    #[cfg(feature = "gui")] gui_monitors: bool,
    #[cfg(feature = "gui")] gui_full: bool,
) -> Result<()> {
    crate::debug::set_debug_level__(debug);

    let (cfg_watcher_tx, mut cfg_watcher_rx) = tokio::sync::mpsc::channel::<()>(1);

    #[cfg(feature = "gui")]
    let any_gui = gui_monitors || gui_full;

    let mut post_restart_response_channel: Option<DriverResponseOneShotChannels> = None;

    #[cfg(feature = "gui")]
    let gui_monitor_only = gui_monitors && !gui_full;

    //----------------------------- CFG MANAGER --------------------------------------
    let mut cfg_mgr = ConfigManager::new();

    if let Some(cfg_file_path) = cfg_file_path.clone() {
        cfg_mgr.load_from_file(cfg_file_path.clone())?;

        #[cfg(feature = "gui")]
        if !any_gui {
            watch_config_file(&cfg_file_path, cfg_watcher_tx)?;
        }
        #[cfg(not(feature = "gui"))]
        {
            watch_config_file(&cfg_file_path, cfg_watcher_tx)?;
        }
    } else if blank {
        cfg_mgr.load(("blank".to_string(), Default::default()))?;
    } else {
        cfg_mgr.load_demo()?;
    }

    if write_schema_and_predefined_controls_dump {
        cfg_mgr
            .write_schema_and_predefined_controls_files()
            .inspect_err(|e| log::warn!("Unable to write schema and predefined controls dump: {e}"))?;
    }

    //----------------------------- DEVICE MANAGERS ---------------------------------
    let hid_mgr = HidManager::new(debug, debug_ff)?;
    #[cfg(feature = "midi")]
    let midi_mgr = MidiManager::new(debug)?;

    //----------------------------- LUA VM -------------------------------------------
    #[cfg(feature = "lua")]
    let lua = mlua::Lua::new();

    //----------------------------- COMMAND BUFFERS ----------------------------------
    let mut cmd_rx_buf: Vec<DriverCmd> = Vec::with_capacity(COMMAND_RECV_CAPACITY);
    let (cmd_channel_tx, mut cmd_channel_rx) = tokio::sync::mpsc::unbounded_channel::<DriverCmd>();

    //------------------------------ GUI---------------------------------
    #[cfg(feature = "gui")]
    let gui_thread_cancellation_token = CancellationToken::new();

    #[cfg(feature = "gui")]
    let mut gui_thread_handle = if any_gui {
        let command_channel_tx = cmd_channel_tx.clone();
        let cancellation_token = gui_thread_cancellation_token.clone();
        let cfg = cfg_mgr.cfg_ref().clone();
        Some(std::thread::spawn(move || {
            crate::gui_main::run(gui_monitor_only, command_channel_tx, cancellation_token, cfg)
        }))
    } else {
        None
    };

    let mut is_first_run = true;

    'restart_mapping_engine: loop {
        if !is_first_run {
            log::info!("---------------------- ... ---------------------");
            log::info!("-------------------           ------------------");
            log::info!("---------------------- ... ---------------------");

            let _ = hid_mgr
                .stop(DeviceManagerStopMode::StopAllNonPersistent)
                .inspect_err(|e| {
                    log::error!("Error while stopping HID manager: {e}");
                });

            #[cfg(feature = "midi")]
            {
                let _ = midi_mgr
                    .stop(DeviceManagerStopMode::StopAllNonPersistent)
                    .inspect_err(|e| {
                        log::error!("Error while stopping MIDI manager: {e}");
                    });
            }
        }

        is_first_run = false;

        for (key, resolved_joystick) in cfg_mgr
            .cfg_ref()
            .devices
            .hid
            .iter()
            .filter(|d| d.1.get_classification().is_a_virtual())
        {
            if !resolved_joystick.is_enabled() {
                hid_mgr.destroy_virtual_device_if_exists(key);
                continue;
            } else {
                log::info!("Creating virtual joystick {key}");
                let is_persistent = resolved_joystick.is_persistent()
                    || persistent_joysticks_cli.as_ref().is_some_and(|cli_list| {
                        cli_list.contains(&"all".to_string()) || cli_list.contains(&key.into())
                    });
                if !is_persistent {
                    hid_mgr.destroy_virtual_device_if_exists(key);
                }

                let create_virtual_device_res = hid_mgr.create_virtual_device(key, resolved_joystick, is_persistent);
                #[cfg(feature = "gui")]
                if gui_full && create_virtual_device_res.is_err() {
                    log::error!("{create_virtual_device_res:?}");
                } else {
                    create_virtual_device_res?;
                }

                #[cfg(not(feature = "gui"))]
                create_virtual_device_res?;
            }
        }

        let mut mapping_engine = MappingEngine::new(
            debug,
            debug_base_tick,
            // TODO: perf: maybe use shared memory and left-right pattern
            cfg_mgr.cfg_ref().clone(),
            &hid_mgr,
            #[cfg(feature = "midi")]
            &midi_mgr,
            #[cfg(feature = "lua")]
            &lua,
        )?;

        if debug.is_on() {
            log::debug!("Configuring mapping engine.");
        }

        if let Some(rate) = update_rate_hz {
            mapping_engine.set_mode(*cfg_mgr.cfg_ref().global.mode.clone().set_base_rate(rate));
        }

        // if debug.is_on() {
        //     log::debug!("Initializing mapping engine.");
        //     let _ = fs::write("cfg_tree.debug_dump.1.txt", format!("{:#?}", cfg_mgr.cfg_ref()));
        // }

        if let Some(tx) = post_restart_response_channel {
            match tx {
                DriverResponseOneShotChannels::Sync(tx) => {
                    let _ = tx.send(()).inspect_err(|e| log::error!("{e}"));
                }
                DriverResponseOneShotChannels::Cfg(tx) => {
                    let _ = tx
                        .send(Ok(cfg_mgr.cfg_ref().clone()))
                        .inspect_err(|e| log::error!("{e}"));
                }
            }
            post_restart_response_channel = None;
        }

        mapping_engine.init()?;

        if debug.is_on() {
            let _ = fs::write("cfg_tree.debug_dump.2.txt", format!("{:#?}", cfg_mgr.cfg_ref()));
        }

        {
            let active_mappings = mapping_engine.active_mappings_count();
            if active_mappings == 0 {
                warn!("----");
                warn!(
                    "No active mappings found - nothing to do, spinning in vain (joysticks if configured are still there)."
                );
                warn!("Please configure mappings in configuration file and we'll catch up with hot-reload.");
                warn!("You don't need to manually restart.");
                warn!("----");
            }
            info!("Active mappings: {}", active_mappings);
        }

        info!("Starting...");

        #[cfg(feature = "gui")]
        if !any_gui {
            info!(
                "\n{}. \n  (Use --log-to-console for log output to console even in Gui mode \
                \n    Use --gui-monitor to run monitoring overlays only).",
                "Running in command line mode. To run with Gui, use --gui option."
                    .cyan()
                    .bold(),
            );
        }

        if !no_hot_reload {
            info!(
                "{} {}.",
                "Hot-reload on configuration file change is active".magenta().bold(),
                "(disable with --no-hot-reload)"
            );
        }

        info!("{}", "Press Ctrl+C to stop.".green().bold());
        info!("{}", "=".repeat(50));

        display_mapper_exe_mode_banner(&mapping_engine);

        loop {
            #[rustfmt::skip]
            tokio::select! {
                // -------------------- COMMANDS --------------------------
                commands_rx_count = cmd_channel_rx.recv_many(&mut cmd_rx_buf, COMMAND_RECV_CAPACITY)
                  , if crate::config::GUI_ENABLED_CONST
                    && !cmd_channel_rx.is_closed()
                        => {
                    match crate::driver::handle_cmd(
                        //----
                        &mut cfg_mgr,
                        &hid_mgr,
                        //----
                        &mut mapping_engine,
                        //----
                        commands_rx_count,
                        &mut cmd_rx_buf,

                    ) {
                        (DriverMainLoopAction::Continue,_) => {},
                        (DriverMainLoopAction::Halt,_) => {
                            #[cfg(feature = "gui")]
                            #[allow(clippy::option_map_unit_fn)]
                            if let Some(gui_thread_handle) = gui_thread_handle {
                                gui_thread_handle.join().ok().map(|v|
                                    log::info!("Gui thread finitied with status {v:?}, \
                                        proceeding to stop engine and exit the main process"));
                            }
                            std::process::exit(0);
                        }
                        (DriverMainLoopAction::GoToStartWithCurrentCfg, report_done_tx) => {
                            post_restart_response_channel = report_done_tx;
                            continue 'restart_mapping_engine;
                        }
                        (DriverMainLoopAction::GoToStartWithInitialCfg,_) => {
                            mapping_engine.stop()?;
                            if let Some(ref cfg_file_path) = cfg_file_path {
                                log::info!("Full reload with initial config {}", cfg_file_path.to_string_lossy());
                                cfg_mgr.load_from_file(cfg_file_path.clone())?;
                            } else {
                                log::info!("Full reload with initial config (no file)");
                                cfg_mgr.load_demo()?;
                            }
                            continue 'restart_mapping_engine
                        },
                    }
                }
                // ------------------ MAPPING ENGINE --------------------------
                _ = mapping_engine.run() => { }

                // ------------------ CONFIG WATCHER --------------------------
                _ = cfg_watcher_rx.recv(), if !no_hot_reload && (|| {
                        #[cfg(feature = "gui")]             // Config watcher will only trigger
                        return gui_thread_handle.is_none() || gui_monitor_only; // reload in case Gui is closed or monitors only Gui mode.
                        #[cfg(not(feature = "gui"))]
                        return true; })()
                => {
                    if let Some(cfg_file_name) = cfg_mgr.cfg_ref().cfg_file.clone() &&
                        check_and_load_new_cfg(&mut cfg_mgr, &cfg_file_name).is_ok() {
                        log::info!("Config watcher triggered, reloading from file {}.", cfg_file_name.display());
                        mapping_engine.stop()?;
                        continue 'restart_mapping_engine;
                    }
                }
                _ = tokio::signal::ctrl_c() => {
                    info!("Ctrl+C received, going to terminate.");
                    #[cfg(feature = "gui")]
                    {
                        gui_thread_cancellation_token.cancel();
                        if let Some(gui_thread_handle) = gui_thread_handle.take() &&
                                !gui_thread_handle.is_finished() {
                            info!("Gui thread still not finished, terminating immediately.");
                            std::process::exit(0);
                        }

                    }
                    info!("Terminating.");
                    return Ok(())
                }
            }
        }
    }
}

fn display_mapper_exe_mode_banner<'d>(mapper: &impl Mapper<'d>) {
    info!(
        "Mapping engine running. Execution mode: {} ",
        mapper.get_mode().display_full()
    );
}

#[derive(Debug)]
enum DriverMainLoopAction {
    Continue,
    GoToStartWithCurrentCfg,
    GoToStartWithInitialCfg,
    Halt,
}

fn handle_cmd<HidManagerT: MappedHidManager, #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager>(
    cfg_mgr: &mut ConfigManager,
    hid_mgr: &HidManagerT,
    #[cfg(feature = "midi")] mapping_engine: &mut MappingEngine<HidManagerT, MidiManagerT>,
    #[cfg(not(feature = "midi"))] mapping_engine: &mut MappingEngine<HidManagerT, ()>,
    cmd_rx_count: usize,
    cmd_rx_buf: &mut Vec<DriverCmd>,
) -> (DriverMainLoopAction, Option<DriverResponseOneShotChannels>) {
    let mut main_loop_action = DriverMainLoopAction::Continue;
    let mut post_reload_report_back_tx = None;
    if cmd_rx_count > 0 {
        cmd_rx_buf.dedup_by(|next, prev| {
            if let (
                DriverCmd::ChangeVirtualHid {
                    virtual_hid_key: vk1, ..
                },
                DriverCmd::ChangeVirtualHid {
                    virtual_hid_key: vk2, ..
                },
            ) = (&*next, &*prev)
                && vk1 == vk2
            {
                std::mem::swap(next, prev);
                true
            } else if let (DriverCmd::ChangeMappings { .. }, DriverCmd::ChangeMappings { .. }) = (&*next, &*prev) {
                std::mem::swap(next, prev);
                true
            } else {
                false
            }
        });

        for cmd in cmd_rx_buf.drain(..) {
            match cmd {
                DriverCmd::ChangeMappings { mappings, action } => {
                    if let Some(mappings) = mappings {
                        cfg_mgr.cfg_mut().mappings = mappings.to_vec();
                        mapping_engine.set_mappings(&cfg_mgr.cfg_ref().mappings);
                    }

                    match action {
                        MappingEngineCmd::_None => {
                            log::debug!("Mapping update: simple");
                        }
                        MappingEngineCmd::UpdateMappingRouterBaseTickOnly => {
                            log::debug!("Mapping update: update base tick info");
                            mapping_engine.base_tick_mappings_reset();
                        }
                        MappingEngineCmd::UpdateMappingRouter => {
                            log::debug!("Mapping update: update router info");
                            let _ = mapping_engine.init();
                        }
                    }
                }
                #[cfg(feature = "gui")]
                DriverCmd::StatusGuiClosed => {
                    for mapping in cfg_mgr.cfg_mut().mappings.iter_mut() {
                        mapping.transformation.disable_gui_tracing();
                    }
                    // command_channel_rx.close(); // NB: the channel would be closed anyways after last sender is out, but...
                }
                DriverCmd::LoadCfg {
                    cfg_source,
                    cfg_tx: resp_tx,
                } => {
                    let hid_mgr_full_stop = || {
                        let _ = hid_mgr
                            .stop(DeviceManagerStopMode::StopAll)
                            .inspect_err(|e| log::error!("Stopping joysticks failed: {e}."));
                    };
                    match cfg_source {
                        LoadCfgSource::File(cfg_file) => {
                            let loading_new_cfg_file =
                                cfg_mgr.cfg_ref().cfg_file.clone().unwrap_or_default() != *cfg_file;
                            match check_and_load_new_cfg(cfg_mgr, &cfg_file) {
                                Ok(_) => {
                                    if loading_new_cfg_file {
                                        log::warn!(
                                            "Loading new configuration file will make persistent joysticks stopped."
                                        );
                                        hid_mgr_full_stop();
                                    }
                                }
                                Err(e) => {
                                    let _ = resp_tx.send(Err(e.to_string())).inspect_err(|e| log::error!("{e}"));
                                }
                            }
                        }
                        LoadCfgSource::Demo(demo_name) => {
                            let _ = cfg_mgr
                                .load(
                                    crate::config::DEMO_CFG
                                        .lock()
                                        .unwrap()
                                        .iter()
                                        .find(|v| v.0 == demo_name)
                                        .cloned()
                                        .expect("Failed to get requested demo config"),
                                )
                                .inspect_err(|e| log::error!("{e}"));
                            hid_mgr_full_stop();
                        }
                        LoadCfgSource::Blank() => {
                            let _ = cfg_mgr.load(Default::default()).inspect_err(|e| log::error!("{e}"));
                            hid_mgr_full_stop();
                        }
                    };

                    let _ = mapping_engine.stop().inspect_err(|e| log::error!("{e}"));
                    log::info!("Sending new config to Gui");
                    post_reload_report_back_tx = Some(DriverResponseOneShotChannels::Cfg(resp_tx));
                    main_loop_action = DriverMainLoopAction::GoToStartWithCurrentCfg;
                }
                DriverCmd::SaveCfg {
                    ref cfg_file,
                    ref cfg_suffix,
                } => {
                    if let Err(e) = cfg_mgr.save(cfg_file, cfg_suffix) {
                        log::error!("{e}");
                    } else {
                        log::info!("Config saved successfully.");
                    }
                }
                DriverCmd::ChangeMappingMode { mode } => {
                    cfg_mgr.cfg_mut().global.mode = mode;
                    mapping_engine.set_mode(mode);
                    display_mapper_exe_mode_banner(mapping_engine);
                }
                DriverCmd::ChangeVirtualHid {
                    cfg,
                    virtual_hid_key,
                    sync_tx: report_done_tx,
                } => {
                    log::info!("Updating virtual joysticks definitions.");
                    let _ = mapping_engine.stop().inspect_err(|e| log::error!("{e}"));
                    cfg_mgr.set_cfg(cfg.clone());
                    mapping_engine.set_cfg(cfg);
                    log::warn!("Will destroy virtual device for cfg key {virtual_hid_key} if it exists");
                    hid_mgr.destroy_virtual_device_if_exists(&virtual_hid_key);
                    post_reload_report_back_tx = Some(DriverResponseOneShotChannels::Sync(report_done_tx));
                    main_loop_action = DriverMainLoopAction::GoToStartWithCurrentCfg;
                }
                DriverCmd::ChangeConfigSimple { cfg } => {
                    cfg_mgr.set_cfg(cfg.clone());
                    mapping_engine.set_cfg(cfg);
                }
                DriverCmd::ReloadWithInitialCfg => main_loop_action = DriverMainLoopAction::GoToStartWithInitialCfg,
                DriverCmd::Reload { sync_tx } => {
                    main_loop_action = DriverMainLoopAction::GoToStartWithCurrentCfg;
                    post_reload_report_back_tx = sync_tx.map(DriverResponseOneShotChannels::Sync);
                }
                DriverCmd::Halt => {
                    log::info!("Terminating due to halt command received, see ya!");
                    main_loop_action = DriverMainLoopAction::Halt;
                }
            }
        }
    }

    if MORE_DEBUG {
        dbg!(&main_loop_action);
    }

    (main_loop_action, post_reload_report_back_tx)
}

pub fn check_system_requirements() -> Result<()> {
    if !std::path::Path::new("/dev/uinput").exists() {
        let msg = "Error: /dev/uinput not found. Force feedback will not work. Run: sudo modprobe uinput";
        error!("{msg}");
        bail!(msg);
    }

    if !nix::unistd::Uid::current().is_root() {
        let groups = nix::unistd::getgroups()?;
        let input_gid = nix::unistd::Group::from_name("input")?.map(|g| g.gid);

        if let Some(gid) = input_gid
            && !groups.contains(&gid)
        {
            let msg = "Error: Current user not in 'input' group\nRun: sudo usermod -a -G input $USER\nThen logout and login again";
            error!("{msg}");
            bail!(msg);
        }
    }

    Ok(())
}
