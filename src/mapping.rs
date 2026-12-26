use crate::base_num::{BaseAtomicIntNumT, BaseAtomicT, BaseIntNumT, BaseNumT};
use crate::hid_device::HidDeviceEvent;

use crate::debug::DebugLevel;
use crate::device_and_device_manager::MatchesAvailableDeviceIface;
use crate::device_and_device_manager::{DeviceKind, OpenedDeviceInfoIface};
use crate::device_and_device_manager::{DeviceManagerCommon, DeviceManagerWithFfb};
use crate::mapped_controls::MappedCtls;
#[cfg(feature = "midi")]
use crate::midi::MidiDeviceEvent;
use crate::schemas_cfg::Config;
use crate::schemas_common::ControlCfgCommonIface;
use crate::schemas_common::{ObjId, WithRuntimeId};
use crate::schemas_control_matcher::ControlMatchers;

use crate::schemas_hid::HidDeviceCfg;
use crate::schemas_mapping::MapperMode;
use crate::schemas_mapping::Mapping;
#[cfg(feature = "midi")]
use crate::schemas_midi::MidiMatcherCfg;
use crate::schemas_transform::{DynValFilter, collect_dynamic_value_matchers};
use crate::schemas_value::WithNumericValue;
use crate::schemas_value::{
    DeviceControlMatcherRef, ValueDsts, WithDeviceControlMatcherRef, WithLastKnownIOSettable, WithNumericValueSettable,
};
use crate::schemas_value::{DynValueRefs, TfmValueData};
use crate::schemas_value::{ValueSrcs, VariableRef};

use crate::schemas_value_port::{PortWriteMode, ValuePortIface};
use crate::stats::StatsIface;
use crate::status::{GlobalLogAs, Status, WithStatusUtils};
use crate::tfm_exec::{TfmExecCtx, WithTfmExec};
use anyhow::Result;
use crossbeam_utils::CachePadded;
use log::{debug, info};
// use num_traits::Zero;
use std::collections::HashMap;
use std::fs;
#[cfg(not(feature = "midi"))]
use std::marker::PhantomData;
use std::ops::Not;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use tokio::select;
use tokio::time::{MissedTickBehavior, interval};

// ---------------------------------------------
const EMERGENCY_THROTTLE_DURATION_SEC_INC: BaseNumT = 0.3 as BaseNumT;
const EMERGENCY_THROTTLE_DURATION_SEC_MIN: BaseNumT = 1.0 as BaseNumT;
const EMERGENCY_THROTTLE_DURATION_SEC_MAX: BaseNumT = 15.0 as BaseNumT;
const EMERGENCY_THROTTLE_TIMEOUT_RESET_AFTER_PROCESSED_EVENTS_NUM: usize = 10000;

// ---------------------------------------------
// N.B. this can reduce index size, however will result in unmapped control matchers
//      having their values not updated when corresponding device events arrive,
//      which is unexpected behavior when observing cm state via Gui.
//      Currenly disabled irrespective to cfg!(not(feature = "gui"));
const ROUTER_INDEX_RETAIN_ONLY_MAPPED_ENTRIES: bool = false;

// ---------------------------------------------
const MAX_VARIABLE_TRIGGER_CHAIN_DEPTH: u16 = 16;

// -------------------------------------
#[derive(Clone, Copy, Debug)]
struct VariableUpdateEvent {
    variable_id: ObjId,
    #[allow(unused)]
    value: BaseNumT,
    sched_ctx: MappingSchedContext,
    chain_depth: u16,
}

impl VariableUpdateEvent {
    fn exceeds_chain_depth_limit(&self) -> bool {
        self.chain_depth > MAX_VARIABLE_TRIGGER_CHAIN_DEPTH
    }
}

// ---------------------------------------------
#[derive(Debug, Default, Clone, PartialEq, PartialOrd)]
pub(crate) enum MappingEngineCmd {
    LogNewMappingAppended,
    #[default]
    ResetBaseTickMappingsInfo,
    ReInitialize,
}

// ---------------------------------------------
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RouterKey {
    DeviceControl(ObjId, MappedCtls),
    Variable(ObjId),
}

// ---------------------------------------------
pub(crate) trait MappedHidManager:
    DeviceManagerCommon<DeviceCfgT = HidDeviceCfg, DeviceEventT = HidDeviceEvent> + DeviceManagerWithFfb
{
}

// ---------------------------------------------
#[cfg(feature = "midi")]
pub(crate) trait MappedMidiManager:
    DeviceManagerCommon<DeviceCfgT = MidiMatcherCfg, DeviceEventT = MidiDeviceEvent>
{
}

// ---------------------------------------------
pub(crate) struct MappingEngineDeviceManagers<
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> {
    hid_mgr: &'d HidManagerT,
    #[cfg(feature = "midi")]
    midi_mgr: &'d MidiManagerT,
    #[cfg(not(feature = "midi"))]
    midi_mgr_placeholder: PhantomData<MidiManagerT>,
}

impl<
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> MappingEngineDeviceManagers<'d, HidManagerT, MidiManagerT>
{
    fn dcm_write_to_devices(&self, d: &DeviceControlMatcherRef, value: BaseIntNumT, debug: DebugLevel) {
        match d.control_matcher {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(_) => {
                log::warn!(
                    "MIDI is not yet supported as a destination device. Only supporting variables and HID destinations."
                )
            }

            // TODO !!!: stable mode: for relative deltas out of bounds of estimated range emit multiple events.
            ControlMatchers::Hid(_) => self.hid_mgr.set_control_matcher_and_broadcast(
                &d.device_matcher_key,
                &d.control_matcher_key,
                value,
                !debug.is_on(),
            ),
        }
    }
}

#[derive(Default, Debug)]
struct MappingEngineSchedQueues {
    immediate: Vec<usize>,
    base_tick: Vec<usize>,
    normal: Vec<usize>,
    init: Vec<usize>,
}

impl MappingEngineSchedQueues {
    fn unschedule_spare_base_tick_mappings(&mut self) {
        debug_assert!(self.immediate.is_empty());
        self.base_tick.iter().copied().for_each(|base_tick_mapping_idx| {
            self.normal
                .extract_if(.., |idx| *idx == base_tick_mapping_idx)
                .for_each(drop);
        });
    }

    fn mappings_by_ctx_mut(&mut self, sched_ctx: MappingSchedContext) -> &mut Vec<usize> {
        match sched_ctx {
            MappingSchedContext::BaseTick => &mut self.base_tick,
            MappingSchedContext::Normal => &mut self.normal,
            MappingSchedContext::Immediate => &mut self.immediate,
            MappingSchedContext::Init => &mut self.init,
        }
    }

    fn mappings_by_ctx_ref(&self, sched_ctx: MappingSchedContext) -> &Vec<usize> {
        match sched_ctx {
            MappingSchedContext::BaseTick => &self.base_tick,
            MappingSchedContext::Normal => &self.normal,
            MappingSchedContext::Immediate => &self.immediate,
            MappingSchedContext::Init => &self.init,
        }
    }

    fn clear(&mut self) {
        self.immediate.clear();
        self.base_tick.clear();
        self.normal.clear();
        self.init.clear();
    }
}

pub(crate) struct MappingEngine<
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> {
    running: bool,
    // ---
    debug: DebugLevel,
    debug_base_tick: bool,
    // ---
    cfg: Config,
    device_managers: MappingEngineDeviceManagers<'d, HidManagerT, MidiManagerT>,
    // ---
    //  Mapping router algorithm index and runtime buffer.
    // ---
    #[allow(clippy::type_complexity)]
    router_index: HashMap<RouterKey, (Vec<ControlMatchers>, Vec<Vec<usize>>)>,
    rel_ctls: Vec<Arc<CachePadded<BaseAtomicIntNumT>>>,
    rel_vars: Vec<(ObjId, Arc<CachePadded<BaseAtomicT>>)>,
    sched_queues: MappingEngineSchedQueues,
    // ---
    variable_events_tx: tokio::sync::mpsc::UnboundedSender<VariableUpdateEvent>,
    variable_events_rx: tokio::sync::mpsc::UnboundedReceiver<VariableUpdateEvent>,
    current_variable_chain_depth: u16,
    // ---
    #[cfg(feature = "lua")]
    lua: &'d mlua::Lua,
    mapped_events_dt_stats: MappingEngineStats,
}

pub(crate) trait Mapper<'d> {
    type HidManagerT: MappedHidManager;
    #[cfg(feature = "midi")]
    type MidiManagerT: MappedMidiManager;

    fn new(
        debug: DebugLevel,
        debug_base_tick: bool,
        cfg: Config,
        hid_mgr: &'d Self::HidManagerT,
        #[cfg(feature = "midi")] midi_mgr: &'d Self::MidiManagerT,
        #[cfg(feature = "lua")] lua: &'d mlua::Lua,
    ) -> Result<Self>
    where
        Self: Sized;

    fn set_cfg(&mut self, cfg: Config);
    fn set_mappings(&mut self, mappings: &[Mapping]);
    fn active_mappings_count(&self) -> usize;

    fn set_mode(&mut self, mode: MapperMode);
    fn get_mode(&self) -> &MapperMode;

    fn init(&mut self) -> Result<()>;
    fn base_tick_mappings_reset(&mut self);

    async fn run(&mut self);
    fn stop(&mut self) -> Result<()>;
}

impl<
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> Drop for MappingEngine<'d, HidManagerT, MidiManagerT>
{
    fn drop(&mut self) {
        let _ = self
            .stop()
            .inspect_err(|e| log::error!("Error on mapping engine shutdown: {e}"));
    }
}

#[derive(Clone, Copy, Debug)]
enum MappingSchedContext {
    Init,
    Normal,
    BaseTick,
    Immediate,
}

impl MappingSchedContext {
    fn is_base(&self) -> bool {
        matches!(self, MappingSchedContext::BaseTick)
    }
    #[allow(unused)]
    fn is_immediate(&self) -> bool {
        matches!(self, MappingSchedContext::Immediate)
    }
    fn is_normal(&self) -> bool {
        matches!(self, MappingSchedContext::Normal)
    }
}

impl<
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> Mapper<'d> for MappingEngine<'d, HidManagerT, MidiManagerT>
{
    type HidManagerT = HidManagerT;
    #[cfg(feature = "midi")]
    type MidiManagerT = MidiManagerT;

    #[allow(clippy::too_many_arguments)]
    fn new(
        debug: DebugLevel,
        debug_base_tick: bool,
        cfg: Config,
        hid_mgr: &'d Self::HidManagerT,
        #[cfg(feature = "midi")] midi_mgr: &'d Self::MidiManagerT,
        #[cfg(feature = "lua")] lua: &'d mlua::Lua,
    ) -> Result<Self> {
        let (variable_events_tx, variable_events_rx) = tokio::sync::mpsc::unbounded_channel();

        Ok(Self {
            // ---
            running: false,
            // ---
            debug,
            debug_base_tick,
            // ---
            cfg,
            // ---
            router_index: Default::default(),
            rel_ctls: Default::default(),
            sched_queues: Default::default(),
            // ---
            #[cfg(feature = "lua")]
            lua,
            mapped_events_dt_stats: MappingEngineStats::default()
                .with_mean_alpha(0.7)
                .with_threshold_from(1e-6),
            device_managers: MappingEngineDeviceManagers {
                hid_mgr,
                #[cfg(feature = "midi")]
                midi_mgr,
                #[cfg(not(feature = "midi"))]
                midi_mgr_placeholder: PhantomData,
            },
            variable_events_tx,
            variable_events_rx,
            current_variable_chain_depth: 0,
            rel_vars: Default::default(),
        })
    }

    fn set_cfg(&mut self, cfg: Config) {
        self.cfg = cfg;
        self.rel_ctls_cache_reset();
        self.drain_variable_events();
    }

    fn set_mappings(&mut self, mappings: &[Mapping]) {
        self.cfg.mappings = mappings.to_vec();
    }

    fn active_mappings_count(&self) -> usize {
        self.cfg.mappings.iter().filter(|m| *m.enabled).count()
    }

    // In order to provide shorter names for variables, the following acronims are used:
    // sysdev: system device: a device available in current system including virtual ones.
    // dmk: Device matcher key (a config key with which we reference a device mather, used as 'device: "mydevice"').
    // dm: Device matcher.
    // cmk: Control matcher key.
    // cm: Control matcher.
    fn init(&mut self) -> Result<()> {
        info!("Initializing mapping engine router.");

        // +++++++++++++++++++++++++++++++++++++++++++++++++++++++++
        self.sched_queues.clear();
        self.router_index.clear();
        // +++++++++++++++++++++++++++++++++++++++++++++++++++++++++
        self.base_tick_mappings_reset();
        self.init_tick_mappings_reset();
        self.rel_ctls_cache_reset();
        self.rel_vars_cache_reset();
        self.drain_variable_events();

        // +++++++++++++++++++++++++++++++++++++++++++++++++++++++++
        let mut info_sysdev_to_enabled_mappings: HashMap<ObjId, Vec<usize>> = Default::default();

        let mut collect_enabled_mappings_for_dmk_and_cm =
            |dmk: &str, cm_id: ObjId, cm_idx, mappings: &mut Vec<Vec<usize>>, opened_device_id: ObjId| {
                if mappings.get(cm_idx).is_none() {
                    mappings.resize(cm_idx + 1, Vec::new());
                };

                self.cfg
                    .mappings
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| *m.enabled)
                    .for_each(|(mapping_idx, mapping)| {
                        collect_dynamic_value_matchers(
                            mapping,
                            |ctx| ctx.contains(DynValFilter::Control | DynValFilter::Src),
                            false,
                        )
                        .iter()
                        .map(|v| {
                            v.get_device_control_matcher_ref()
                                .expect("Only device control matchers expected here")
                                .clone()
                        })
                        .filter(|src| {
                            src.device_matcher_key == *dmk
                                && src.control_matcher.get_id() == cm_id
                                && !src.triggers_mapping.is_always_off()
                        })
                        .collect::<Vec<_>>()
                        .is_empty()
                        .not()
                        .then(|| {
                            let cm_sourcing_mappings: &mut Vec<usize> = mappings.get_mut(cm_idx).unwrap();
                            cm_sourcing_mappings.push(mapping_idx);
                            cm_sourcing_mappings.sort();
                            cm_sourcing_mappings.dedup();

                            info_sysdev_to_enabled_mappings
                                .entry(opened_device_id)
                                .or_default()
                                .push(mapping_idx);
                        });
                    });
            };

        macro_rules! setup_mapping_metadata_for {
            ($available_device_info:ident, $cfg:expr, $device_manager:expr, $cms_variant:expr) => {{
                for (dmk, dm) in $cfg
                    .iter()
                    .filter(|(_, device_cfg)| {
                        device_cfg.is_enabled() && device_cfg.matches_available_device($available_device_info)
                    })
                    .collect::<Vec<(_, _)>>()
                {
                    let opened_device_id = $device_manager
                        .open_device($available_device_info, dmk, dm)?
                        .get_opened_device_id();

                    for cm in dm.controls.values() {
                        let (cms, mappings) = self
                            .router_index
                            .entry(RouterKey::DeviceControl(opened_device_id, cm.get_ctl_type()))
                            .or_default();
                        cms.push($cms_variant(cm.clone()));
                        collect_enabled_mappings_for_dmk_and_cm(
                            dmk,
                            cm.get_id(),
                            cms.len() - 1,
                            mappings,
                            opened_device_id,
                        );
                    }
                }
            }};
        }

        for available_hid_device_info in &self.device_managers.hid_mgr.enumerate_available_devices(Some(
            (DeviceKind::Mouse | DeviceKind::Keyboard | DeviceKind::Gamepad | DeviceKind::Joystick).into(),
        )) {
            setup_mapping_metadata_for!(
                available_hid_device_info,
                self.cfg.devices.hid,
                self.device_managers.hid_mgr,
                ControlMatchers::Hid
            );
        }

        #[cfg(feature = "midi")]
        for available_midi_device_info in &self.device_managers.midi_mgr.enumerate_available_devices(None) {
            setup_mapping_metadata_for!(
                available_midi_device_info,
                self.cfg.devices.midi,
                self.device_managers.midi_mgr,
                ControlMatchers::Midi
            );
        }

        if ROUTER_INDEX_RETAIN_ONLY_MAPPED_ENTRIES {
            self.router_index.retain(|_, v| v.1.iter().any(|v| !v.is_empty()));
        }

        //---------------
        Self::router_index_add_variable_sources(&mut self.router_index, &self.cfg);

        for v in info_sysdev_to_enabled_mappings.values_mut() {
            v.sort();
            v.dedup();
        }

        // ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
        info!(
            "Mapping Router built. Mapped source devices: {}, mapped variable sources: {}",
            info_sysdev_to_enabled_mappings.len(),
            self.router_index
                .keys()
                .filter(|k| matches!(k, RouterKey::Variable(_)))
                .count()
        );

        if self.debug.is_on() {
            let _ = fs::write(
                format!("{}.mapping_router_debug.txt", crate::config::APP_NAME),
                format!("{:#?}", self.router_index),
            );
        }

        // Initialize HID device ABS controls to init positions.
        self.cfg
            .devices
            .hid
            .iter()
            .filter(|hid| hid.1.virtual_device_bus_info_ref().is_some())
            .for_each(|hid| {
                hid.1
                    .controls
                    .iter()
                    .filter(|cm| {
                        cm.1.r#type.is_absolute()
                            && !(cm.1.r#type.is_special_force_feedback_x() || cm.1.r#type.is_special_force_feedback_y())
                    })
                    .for_each(|cm| {
                        cm.1.set_numeric_value(cm.1.initial_value);
                        cm.1.set_last_known_io(cm.1.initial_value);
                        self.device_managers.hid_mgr.set_control_matcher_and_broadcast(
                            hid.0,
                            cm.0,
                            cm.1.initial_value,
                            true,
                        )
                    })
            });

        // ----------------------------
        self.process_and_run_mappings(MappingSchedContext::Init);

        Ok(())
    }

    fn base_tick_mappings_reset(&mut self) {
        self.sched_queues.base_tick = self
            .cfg
            .mappings
            .iter()
            .enumerate()
            .filter(|(_, mapping)| *mapping.enabled && mapping.autorun.is_on_base_tick())
            .map(|(idx, _)| idx)
            .collect::<_>();
    }

    async fn run(&mut self) {
        self.running = true;

        let mode = self.cfg.global.mode;
        let is_reactive: bool = mode.is_reactive();
        let is_capped: bool = mode.is_capped();
        let target_mapping_tick_dt = mode.calc_mapping_tick_period();

        let mut base_ticker = interval(mode.calc_base_tick_period());
        let mut mapping_ticker = interval(target_mapping_tick_dt);

        let mut events_count: usize = 0;
        let mut last_throttle_at_events_count: usize = 0;

        base_ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        mapping_ticker.set_missed_tick_behavior(MissedTickBehavior::Burst);

        //-------------------------------- MAIN LOOP ----------------------------------
        const DBG_MAIN_LOOP_TIMING: bool = false;
        const DBG_CAPPED_MODE: bool = false;

        #[allow(clippy::unnecessary_cast)]
        let mut current_throttle_duration =
            std::time::Duration::from_secs_f32(EMERGENCY_THROTTLE_DURATION_SEC_MIN as f32);

        let main_loop_processing_time_stats = MappingEngineStats::default();
        let mut last_event_time = std::time::Instant::now();

        while self.running {
            let main_loop_iter_start = std::time::Instant::now();

            let mut update_mapped_events_dt_stat = |stats: &MappingEngineStats| {
                stats.record((main_loop_iter_start - last_event_time).as_secs_f32() as BaseNumT);
                last_event_time = main_loop_iter_start;
            };

            select! {
            biased;
            _ = mapping_ticker.tick(), if !is_reactive => {
                debug_assert!(self.sched_queues.immediate.is_empty());
                self.current_variable_chain_depth = 0;
                self.process_and_run_mappings(MappingSchedContext::Normal)
            },
            _ = async {
                select! {
                    event = {#[cfg(feature = "midi")] {self.device_managers.midi_mgr.consume_any_opened_device_event()}
                             #[cfg(not(feature = "midi"))] std::future::pending::<()>()} =>
                        {#[cfg(feature = "midi")] {
                        match event {
                            Some(event) =>
                                if self.on_midi_event(event) {
                                    update_mapped_events_dt_stat(&self.mapped_events_dt_stats);
                                },
                            None => { log::error!("MIDI manager connection is gone");
                            self.running = false; }}}},
                    event = self.device_managers.hid_mgr.consume_any_opened_device_event() =>
                        match event {
                            Some(event) =>
                                if self.on_hid_event(event) {
                                    update_mapped_events_dt_stat(&self.mapped_events_dt_stats);
                                },
                            None => { log::error!("HID manager connection is gone");
                            self.running = false; }},
                    event = self.variable_events_rx.recv() =>
                        if let Some(event) = event
                            && self.on_variable_event(event)
                        {
                            update_mapped_events_dt_stat(&self.mapped_events_dt_stats);
                        },
                }
            } => {
                (last_throttle_at_events_count, current_throttle_duration) = self
                    .emergency_throttling(last_throttle_at_events_count, events_count, current_throttle_duration)
                    .await;

                self.process_and_run_mappings(MappingSchedContext::Immediate);
                if is_reactive {
                    self.process_and_run_mappings(MappingSchedContext::Normal);
                } else if is_capped {
                    if self.mapped_events_dt_stats.get_mean() > target_mapping_tick_dt.as_secs_f32() as BaseNumT  {
                        self.process_and_run_mappings(MappingSchedContext::Normal);
                        if DBG_CAPPED_MODE { dbg!("Capped mode: mappings run"); }
                    } else if DBG_CAPPED_MODE {
                        dbg!("Capped mode: mappings throttled");
                        dbg!(&self.mapped_events_dt_stats);
                    }
                }

                events_count = events_count.wrapping_add(1);
            },
            _ = base_ticker.tick() => {
                    self.current_variable_chain_depth = 0;
                    self.process_and_run_mappings(MappingSchedContext::BaseTick)
                }
            }

            if DBG_MAIN_LOOP_TIMING {
                dbg!(&main_loop_processing_time_stats, target_mapping_tick_dt);
            }

            main_loop_processing_time_stats
                .record((std::time::Instant::now() - main_loop_iter_start).as_secs_f32() as BaseNumT);
        }
    }

    fn stop(&mut self) -> Result<()> {
        self.running = false;
        Ok(())
    }

    fn set_mode(&mut self, mode: MapperMode) {
        self.cfg.global.mode = mode;
    }

    fn get_mode(&self) -> &MapperMode {
        &self.cfg.global.mode
    }
}

#[derive(Clone, Debug, Default)]
struct MappingEngineStats {
    threshold_from: BaseNumT,
    mean_alpha: BaseNumT,
    last: std::cell::Cell<BaseNumT>,
    mean: std::cell::Cell<BaseNumT>,
    min: std::cell::Cell<BaseNumT>,
    max: std::cell::Cell<BaseNumT>,
}

impl StatsIface for MappingEngineStats {
    type In = BaseNumT;
    type Out = BaseNumT;

    fn record(&self, v: Self::In) {
        if v >= self.threshold_from {
            self.mean
                .set(self.mean.get() * (1.0 - self.mean_alpha) + v * self.mean_alpha);
            if self.max.get() < v {
                self.max.set(v);
            }
            if self.min.get() == 0.0 || self.min.get() > v {
                self.min.set(v);
            }
            self.last.set(v);
        }
    }

    fn get_mean(&self) -> Self::Out {
        self.mean.get()
    }

    fn get_max(&self) -> Self::Out {
        self.max.get()
    }

    fn get_min(&self) -> Self::Out {
        self.min.get()
    }

    fn get_last(&self) -> Self::Out {
        self.last.get()
    }

    fn with_threshold_from(mut self, threshold: Self::In) -> Self {
        self.threshold_from = threshold;
        self
    }

    fn with_mean_alpha(mut self, alpha: Self::In) -> Self {
        self.mean_alpha = alpha;
        self
    }
}

impl<
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> MappingEngine<'d, HidManagerT, MidiManagerT>
{
    fn init_tick_mappings_reset(&mut self) {
        self.sched_queues.init = self
            .cfg
            .mappings
            .iter()
            .enumerate()
            .filter(|(_, mapping)| *mapping.enabled && mapping.autorun.is_on_init())
            .map(|(idx, _)| idx)
            .collect::<_>();
    }

    fn router_index_add_variable_sources(
        router_index: &mut HashMap<RouterKey, (Vec<ControlMatchers>, Vec<Vec<usize>>)>,
        cfg: &Config,
    ) {
        for (mapping_idx, mapping) in cfg.mappings.iter().enumerate().filter(|(_, m)| *m.enabled) {
            for dyn_ref in collect_dynamic_value_matchers(
                mapping,
                |ctx| ctx.contains(DynValFilter::Var | DynValFilter::Src),
                false,
            ) {
                if let DynValueRefs::Variable(var_ref) = dyn_ref
                    && !var_ref.triggers_mapping.is_always_off()
                {
                    let (cms, mappings) = router_index
                        .entry(RouterKey::Variable(var_ref.variable.get_id()))
                        .or_insert_with(|| (Vec::new(), vec![Vec::new()]));
                    debug_assert!(cms.is_empty());
                    mappings[0].push(mapping_idx);
                }
            }
        }
        for (key, (_, mappings)) in router_index.iter_mut() {
            if matches!(key, RouterKey::Variable(_)) {
                mappings[0].sort();
                mappings[0].dedup();
            }
        }
    }

    fn rel_ctls_cache_reset(&mut self) {
        let mut rel_ctls: Vec<_> = Default::default();
        self.cfg.devices.hid.iter().for_each(|d| {
            rel_ctls.extend(
                d.1.controls
                    .values()
                    .filter(|c| c.r#type.is_relative())
                    .map(|c| c.current_value_ptr_ref().clone())
                    .collect::<Vec<_>>(),
            );
        });
        self.rel_ctls = rel_ctls;
    }

    #[cfg(feature = "midi")]
    #[must_use]
    fn on_midi_event(&mut self, event: MidiDeviceEvent) -> bool {
        self.current_variable_chain_depth = 0;

        let mut mapped = false;
        if let Some((cms, mappings)) = self.router_index.get(&RouterKey::DeviceControl(
            event.device_id,
            event.data.message_type.into(),
        )) {
            cms.iter()
                .enumerate()
                .filter(|(_, cm)| {
                    let ControlMatchers::Midi(cm) = cm else { unreachable!() };
                    event.data.matches_control_matcher(cm)
                })
                .for_each(|(cm_idx, cm)| {
                    cm.set_numeric_value(event.data.get_operational_value() as BaseIntNumT);

                    if !mappings[cm_idx].is_empty() {
                        mapped = true;
                        if event.data.message_type.is_a_button() {
                            self.sched_queues.immediate.extend(&mappings[cm_idx]);
                        } else {
                            self.sched_queues.normal.extend(&mappings[cm_idx]);
                        }
                    }
                });
        }
        mapped
    }

    #[must_use]
    fn on_variable_event(&mut self, event: VariableUpdateEvent) -> bool {
        if branches::unlikely(event.exceeds_chain_depth_limit()) {
            crate::status::GLOBAL_STATUS_HAY.set_status(
                Status::new(
                    crate::status::StatusKind::Misconfigured,
                    crate::status::StatusRetentionPolicy::Interactive {
                        acknowledged: false,
                        post_ack_timeout: std::time::Duration::from_secs(1),
                    },
                    format!(
                        "Variable-triggered mapping chain exceeded max depth of {MAX_VARIABLE_TRIGGER_CHAIN_DEPTH},
                 dropping variable update event! Mappings likely form an execution cycle via variables,
                 check your mapping configuration (use `triggers_mapping: off` on variable sources to break cycles)."
                    ),
                ),
                true,
                &[GlobalLogAs::Warn, GlobalLogAs::ConsoleRaw],
            );
            return false;
        }

        self.current_variable_chain_depth = event.chain_depth;

        self.cfg
            .variables
            .values()
            .find(|v| v.get_id() == event.variable_id)
            .map(|v| {
                v.set_numeric_value(if v.relativity.is_relative() {
                    v.get_numeric_value() + event.value
                } else {
                    event.value
                });
            });

        if let Some((_, mappings)) = self.router_index.get(&RouterKey::Variable(event.variable_id))
            && let Some(mappings) = mappings.first()
            && !mappings.is_empty()
        {
            let sched_ctx = if event.sched_ctx.is_immediate() {
                MappingSchedContext::Immediate
            } else {
                MappingSchedContext::Normal
            };

            self.sched_queues.mappings_by_ctx_mut(sched_ctx).extend(mappings);
            true
        } else {
            false
        }
    }

    fn drain_variable_events(&mut self) {
        while self.variable_events_rx.try_recv().is_ok() {}
        self.current_variable_chain_depth = 0;
    }

    #[must_use]
    fn on_hid_event(&mut self, event: HidDeviceEvent) -> bool {
        self.current_variable_chain_depth = 0;

        let mut mapped = false;
        if let Some((cms, mappings)) = self
            .router_index
            .get(&RouterKey::DeviceControl(event.device_id, event.data.control_type))
        {
            cms.iter().enumerate().for_each(|(cm_idx, cm)| {
                cm.set_last_known_io(event.data.value);
                cm.set_numeric_value(if cm.get_relativity().is_relative() {
                    cm.get_numeric_value() + event.data.value
                } else {
                    event.data.value
                });

                if !mappings[cm_idx].is_empty() {
                    mapped = true;
                    if event.data.control_type.is_button() || event.data.control_type.is_key() {
                        self.sched_queues.immediate.extend(&mappings[cm_idx]);
                    } else {
                        self.sched_queues.normal.extend(&mappings[cm_idx]);
                    }
                }
            });
        }
        mapped
    }

    fn dedup_and_shuffle<T: PartialEq + Ord>(v: &mut Vec<T>, dedup: bool, shuffle: bool) {
        if dedup {
            v.sort();
            v.dedup();
        }
        if shuffle {
            fastrand::shuffle(v);
        }
    }

    fn run_mappings<'m>(
        mut exe_ctx: MappingTfmExecCtx<'m, 'd, HidManagerT, MidiManagerT>,
        cfg: &'m Config,
        sched_queues: &'m mut MappingEngineSchedQueues,
        sched_ctx: MappingSchedContext,
    ) where
        Self: 'm,
    {
        if sched_ctx.is_base() {
            sched_queues.unschedule_spare_base_tick_mappings();
        }

        for mapping_idx in sched_queues.mappings_by_ctx_ref(sched_ctx) {
            let mapping = &cfg.mappings[*mapping_idx];

            exe_ctx.current_mapping_src = Some(mapping.src.port_inner_ref());
            exe_ctx.current_mapping_dst = Some(mapping.dst.port_inner_ref());

            let input = mapping.src.port_get_numeric_value(Some(&exe_ctx));

            mapping.set_last_known_io((Some(input), None));
            let output = mapping.transformation.exec(input, &exe_ctx);
            mapping.set_last_known_io((None, Some(output)));

            mapping.dst.port_tfm_value_write(
                TfmValueData {
                    value: output,
                    relativity: mapping.transformation.get_out_relativity(),
                    interval: mapping.transformation.get_out_interval(),
                },
                PortWriteMode::ExeCtxCoop,
                &exe_ctx,
            );

            if branches::unlikely(
                (exe_ctx.debug.is_on() && !exe_ctx.is_base_tick())
                    || (exe_ctx.debug_base_tick.is_on() && exe_ctx.is_base_tick()),
            ) {
                debug!(
                    "Mapped {} ({mapping}): main src: {input} -> main dst: {output}",
                    mapping.name
                );
            }
        }
    }

    fn rel_vars_cache_reset(&mut self) {
        self.rel_vars = self
            .cfg
            .variables
            .values()
            .filter(|v| v.relativity.is_relative())
            .map(|v| (v.get_id(), v.current_value_ptr_ref().clone()))
            .collect();
    }

    fn clear_rel_vars(&self) {
        debug_assert!(self.sched_queues.normal.is_empty());
        debug_assert!(self.sched_queues.immediate.is_empty());
        self.rel_vars
            .iter()
            .for_each(|(_, ptr)| ptr.store(BaseNumT::default(), Relaxed));
    }

    fn clear_rel_ctls(&self) {
        debug_assert!(self.sched_queues.normal.is_empty());
        debug_assert!(self.sched_queues.immediate.is_empty());
        self.rel_ctls.iter().for_each(|ctl| {
            ctl.store(0, Relaxed);
        });
    }

    fn process_and_run_mappings(&mut self, sched_ctx: MappingSchedContext) {
        if sched_ctx.is_base() && self.sched_queues.normal.is_empty() {
            self.clear_rel_ctls();
            self.clear_rel_vars();
        }

        let mappings = self.sched_queues.mappings_by_ctx_mut(sched_ctx);

        if mappings.is_empty() {
            return;
        }

        if !sched_ctx.is_base() {
            Self::dedup_and_shuffle(mappings, true, mappings.len() > 1);
        }

        let exe_ctx = MappingTfmExecCtx {
            #[cfg(feature = "lua")]
            lua: Some(self.lua),
            sched_ctx,
            current_mapping_src: None,
            current_mapping_dst: None,
            mapping_mode: *self.get_mode(),
            device_managers: &self.device_managers,
            mapped_events_dt_stats: &self.mapped_events_dt_stats,
            debug: self.debug,
            debug_base_tick: self.debug_base_tick.into(),
            variable_events_tx: &self.variable_events_tx,
            variable_chain_depth: self.current_variable_chain_depth,
        };

        Self::run_mappings(exe_ctx, &self.cfg, &mut self.sched_queues, sched_ctx);

        if !sched_ctx.is_base() {
            self.sched_queues.mappings_by_ctx_mut(sched_ctx).clear();
        }

        if self.get_mode().is_reactive() || sched_ctx.is_normal() {
            self.clear_rel_ctls();
            self.clear_rel_vars();
        }
    }

    #[allow(clippy::unnecessary_cast)]
    async fn emergency_throttling(
        &mut self,
        mut last_throttle_at_events_count: usize,
        events_count: usize,
        mut current_throttle_duration: std::time::Duration,
    ) -> (usize, std::time::Duration) {
        if events_count > 0
            && let Some(throttle_reason) = || -> Option<&'static str> {
                #[cfg(feature = "midi")]
                if branches::unlikely(self.device_managers.midi_mgr.events_queue_is_full()) {
                    self.device_managers.midi_mgr.drain_events_queue();
                    return "Throttling by incoming MIDI events backlog (events queue is full)".into();
                }
                if branches::unlikely(self.device_managers.hid_mgr.events_queue_is_full()) {
                    self.device_managers.hid_mgr.drain_events_queue();
                    return "Throttling by incoming HID events backlog (events queue is full)".into();
                }
                if branches::unlikely(self.variable_events_rx.len() > crate::config::MAX_DEVICE_EVENT_QUEUE_DEPTH) {
                    while self.variable_events_rx.try_recv().is_ok() {}
                    return "Throttling by variable update events backlog (events queue is over capacity)".into();
                }
                None
            }()
        {
            branches::mark_unlikely();
            let msg = format!(
                "\n-------\n{throttle_reason}, events will be dropped! Sleeping for {} seconds and draining events queue.\n\
                Mappings cause execution loop, check your mapping configuration!\n\
                {}",
                current_throttle_duration.as_secs_f32(),
                if self.get_mode().is_reactive() {
                    "In case you are using high-frequency gaming mouse, \
                        try switching to Stable or Capped execution mode (current mode is Reactive)"
                } else {
                    ""
                }
            );

            crate::status::GLOBAL_STATUS_HAY.set_status(
                Status::new(
                    crate::status::StatusKind::Misconfigured,
                    crate::status::StatusRetentionPolicy::Temporary {
                        expiring_at: std::time::Instant::now()
                            + std::time::Duration::from_secs_f32(current_throttle_duration.as_secs_f32()),
                    },
                    msg,
                ),
                true,
                &[GlobalLogAs::Warn, GlobalLogAs::ConsoleRaw],
            );

            if events_count.wrapping_sub(last_throttle_at_events_count)
                > EMERGENCY_THROTTLE_TIMEOUT_RESET_AFTER_PROCESSED_EVENTS_NUM
            {
                current_throttle_duration =
                    std::time::Duration::from_secs_f32(EMERGENCY_THROTTLE_DURATION_SEC_MIN as f32);
            }
            last_throttle_at_events_count = events_count;
            tokio::time::sleep(current_throttle_duration).await;
            current_throttle_duration = std::time::Duration::from_secs_f32(
                (current_throttle_duration.as_secs_f32() + EMERGENCY_THROTTLE_DURATION_SEC_INC as f32)
                    .min(EMERGENCY_THROTTLE_DURATION_SEC_MAX as f32),
            );
        }
        (last_throttle_at_events_count, current_throttle_duration)
    }
}

pub(crate) struct MappingTfmExecCtx<
    'm,
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> {
    //    mapping_engine: &'m MappingEngine<'d, HidManagerT, MidiManagerT>,
    sched_ctx: MappingSchedContext,
    mapped_events_dt_stats: &'m MappingEngineStats,
    mapping_mode: MapperMode,
    device_managers: &'m MappingEngineDeviceManagers<'d, HidManagerT, MidiManagerT>,
    #[allow(unused)]
    current_mapping_src: Option<&'m ValueSrcs>,
    current_mapping_dst: Option<&'m ValueDsts>,
    #[cfg(feature = "lua")]
    lua: Option<&'m mlua::Lua>,
    debug: DebugLevel,
    debug_base_tick: DebugLevel,
    variable_events_tx: &'m tokio::sync::mpsc::UnboundedSender<VariableUpdateEvent>,
    variable_chain_depth: u16,
}

impl<
    'm,
    'd,
    HidManagerT: MappedHidManager,
    #[cfg(feature = "midi")] MidiManagerT: MappedMidiManager,
    #[cfg(not(feature = "midi"))] MidiManagerT,
> TfmExecCtx for MappingTfmExecCtx<'m, 'd, HidManagerT, MidiManagerT>
{
    fn get_events_dt_stats(&self) -> Option<&impl StatsIface> {
        Some(self.mapped_events_dt_stats)
    }

    fn is_immediate_mapping(&self) -> bool {
        matches!(self.sched_ctx, MappingSchedContext::Immediate)
    }

    fn is_reactive_mode(&self) -> bool {
        self.mapping_mode.is_reactive()
    }

    fn get_main_dst(&self) -> Option<&ValueDsts> {
        self.current_mapping_dst
    }

    fn get_ff_x(&self, dk: &str) -> BaseNumT {
        self.device_managers.hid_mgr.ff_get_x_sum_symm_norm(dk)
    }

    fn get_ff_y(&self, dk: &str) -> BaseNumT {
        self.device_managers.hid_mgr.ff_get_y_sum_symm_norm(dk)
    }

    fn variable_ref_write(&self, var_ref: &VariableRef, value: BaseNumT) {
        let _ = self
            .variable_events_tx
            .send(VariableUpdateEvent {
                variable_id: var_ref.variable.get_id(),
                value,
                sched_ctx: self.sched_ctx,
                chain_depth: self.variable_chain_depth.saturating_add(1),
            })
            .inspect_err(|e| log::error!("{e}"));
    }

    fn device_control_matcher_ref_write(&self, dcm: &DeviceControlMatcherRef, value: BaseIntNumT) {
        self.device_managers.dcm_write_to_devices(
            dcm,
            value,
            if self.is_base_tick() {
                self.debug_base_tick
            } else {
                self.debug
            },
        );
    }

    fn is_base_tick(&self) -> bool {
        matches!(self.sched_ctx, MappingSchedContext::BaseTick)
    }

    fn get_base_tick_rate(&self) -> u32 {
        self.mapping_mode.get_base_tick_rate()
    }

    #[cfg(feature = "lua")]
    fn get_lua(&self) -> Option<&mlua::Lua> {
        self.lua
    }
}
