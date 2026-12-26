use crate::base_num::BaseNumT;
use crate::gui_common::GuiAction;
use crate::gui_common::OptionallyWindowed;
use crate::gui_common::clear_dynamic_targets_cache;
use crate::gui_common::collect_and_cache_dyn_dsts;
use crate::gui_common::collect_and_cache_dyn_srcs;
use crate::gui_common::draw_dyn_value_refs_list;
use crate::gui_status::draw_status_hay;
use crate::gui_style::GuiStyle;
use crate::hid_device::HID_AXIS_MAX_INTERVAL_INT;
use crate::num_interval::MAX_SPAN_INTERVAL;
use crate::relativity::Relativity;

use crate::config::MORE_DEBUG;
use crate::config::WithSelfSanitize;
use crate::gui_common::{
    DrawEgui, GuiCmd, GuiCmdScriptAuxRename, GuiDndJob, GuiDndJobMoveTfmStep, GuiDndJobNewTfmStep, GuiInKinds,
    ScriptAuxKind, bool_to_simple_change_gui_cmd, draw_collapsing_ui, get_item_name_with_random_suffix,
};
use crate::gui_mapping::ValueUsageContext;
use crate::gui_telemetry_graph::{GuiTelemetryGraphStates, make_trace_graph_2d};
use crate::gui_value::{GuiInInterval, GuiInValue, GuiInValueEditParams};
use crate::mapping::MappingEngineCmd;
use crate::num_interval::NumInterval;
use crate::num_interval::SYMM_UNIT_INTERVAL;
use crate::schemas_cfg::DescriptionCfg;
use crate::schemas_cfg::{DevicesCfgNew, VariablesCfg};
use crate::schemas_common::{ObjId, WithRuntimeId};
use crate::schemas_mapping::MapperMode;
use crate::schemas_transform::*;
use crate::schemas_value::AutoOrManual;
use crate::schemas_value::WithLastKnownIO;
use crate::schemas_value_port::ValuePortIface;
use crate::tracing::GraphDisplayStyle;
use egui::{Button, CollapsingHeader, Sense};
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use strum::IntoEnumIterator;
use unchecked_refcell::UncheckedRefCell;

// -----------------------------

const EMBEDDED_GRAPH_MAX_WIDTH: f32 = 500.0;

pub(crate) enum TfmStepTraceStage {
    In,
    Out,
    Custom(GraphDisplayStyle),
}

impl TfmStepCfg {
    pub(crate) fn get_graph_hash_key_string(&self) -> String {
        self.to_string() + " / @id: " + &self.get_id().to_string()
    }

    pub(crate) fn get_graph_legend(&self) -> String {
        format!(
            "Input: Blue, range: {}, Output: Red, range: {}.",
            self.common_state_ref().get_in_interval(),
            self.common_state_ref().get_out_interval()
        )
    }
}

// ---------------------------------

fn draw_graph_docked_or_windowed(
    tfm_step: &mut TfmStepCfg,
    gui_graphs: &UncheckedRefCell<GuiTelemetryGraphStates>,
    ui: &mut egui::Ui,
) -> bool {
    let mut changed = false;

    if tfm_step.common_state_ref().trace_channel.is_none()
        || gui_graphs
            .borrow_mut()
            .get_mut(&tfm_step.get_graph_hash_key_string())
            .is_none()
    {
        let (trace_graph_handle, gui_graph_state) = make_trace_graph_2d(
            &tfm_step.get_graph_hash_key_string(),
            &tfm_step.get_graph_legend(),
            Some(SYMM_UNIT_INTERVAL),
        );

        tfm_step.common_state_mut().trace_channel = Some(Arc::new(crate::tracing::make_trace_channel(vec![
            crate::tracing::TraceTarget::Graph(trace_graph_handle),
        ])));

        gui_graphs
            .borrow_mut()
            .insert(tfm_step.get_graph_hash_key_string(), gui_graph_state);

        changed = true; // to sync channel from gui to mapper.
    }

    let graph_displayed = std::cell::Cell::<bool>::new(false);

    ui.horizontal(|ui| {
        fn draw_graph(
            tfm_step: &TfmStepCfg,
            gui_graph: &mut crate::gui_telemetry_graph::GuiGraphState,
            ui: &mut egui::Ui,
        ) {
            if !tfm_step.common_state_ref().is_gui_tracing_enabled() {
                tfm_step.common_state_ref().enable_gui_tracing();
            }
            // TODO: move to sanitization.
            if gui_graph._in_interval != tfm_step.common_state_ref().get_in_interval() {
                gui_graph.legend = tfm_step.get_graph_legend();
            }
            gui_graph.consume_input_queue_and_draw_gui(ui);
        }

        OptionallyWindowed::new(ui.scope_id().with(tfm_step.get_id()).with("io graph"))
            .with_title(format!("{} transform input-output monitor.", tfm_step))
            .with_initial_trigger_ui(|ui| -> GuiAction {
                let ret = ui
                    .button(egui_phosphor::regular::APP_WINDOW)
                    .on_hover_text("Open graph in a separate window")
                    .clicked();

                ui.collapsing("live monitor", |ui| {
                    if let Some(gui_graph) = gui_graphs.borrow_mut().get_mut(&tfm_step.get_graph_hash_key_string()) {
                        draw_graph(tfm_step, gui_graph, ui);
                    }
                    graph_displayed.set(true);
                });

                if ret { GuiAction::WindowOpen } else { GuiAction::None }
            })
            .with_placeholder_ui(|ui| {
                ui.label("... live monitor graph window opened ... ");
                GuiAction::None
            })
            .with_window_ui(|ui| {
                if let Some(gui_graph) = gui_graphs.borrow_mut().get_mut(&tfm_step.get_graph_hash_key_string()) {
                    draw_graph(tfm_step, gui_graph, ui);
                }
                graph_displayed.set(true);
                GuiAction::None
            })
            .show(ui);
    });

    if !graph_displayed.get() && tfm_step.common_state_ref().is_gui_tracing_enabled() {
        tfm_step.common_state_ref().disable_gui_tracing();
    }

    changed
}

// ---------------------------------

#[derive(Copy, Clone)]
pub(crate) struct GuiInCommon<'g> {
    pub(crate) style: &'g GuiStyle,
    pub(crate) graph_states: &'g UncheckedRefCell<GuiTelemetryGraphStates>,
    pub(crate) mode: &'g MapperMode,
    pub(crate) cfg_devices: &'g DevicesCfgNew,
    pub(crate) cfg_variables: &'g VariablesCfg,
    #[allow(clippy::all)]
    pub(crate) transient_script_aux_edits: &'g UncheckedRefCell<HashMap<(ObjId, ScriptAuxKind), (String, String)>>,
    pub(crate) hier: &'g UncheckedRefCell<Vec<usize>>,
    pub(crate) exe_ctx_requires_base_tick: bool,
}

impl<'g> GuiInCommon<'g> {
    pub(crate) fn clone_and_push_hier(&self, id: ObjId) -> Self {
        #[allow(clippy::clone_on_copy)]
        let tmp = self.clone();
        tmp.hier.borrow_mut().push(*id);
        tmp
    }

    pub(crate) fn get_hier(&self) -> Option<Vec<usize>> {
        self.hier.borrow_mut().to_vec().into()
    }
}

fn egui_dnd_drop_job_to_insert_job(
    egui_drop_job_tuple: (egui::InnerResponse<()>, Option<Arc<GuiDndJob>>),
    obj_ids_hier: &[usize],
    target_drop_idx: usize,
) -> Option<(usize, GuiDndJob)> {
    if let Some(dnd_job) = egui_drop_job_tuple.1 {
        match &*dnd_job {
            GuiDndJob::MoveTfmStep(dnd_job) => {
                if !obj_ids_hier.contains(&dnd_job.src_obj_runtime_id) {
                    // dbg!(&dnd_job);
                    return Some((target_drop_idx, GuiDndJob::MoveTfmStep((*dnd_job).clone())));
                } else if MORE_DEBUG {
                    dbg!("Won't drop inside self");
                }
            }
            GuiDndJob::NewTfmStep(dnd_job) => {
                return Some((target_drop_idx, GuiDndJob::NewTfmStep((*dnd_job).clone())));
            }
        }
    }
    None
}

impl<'s> DrawEgui<'s> for TfmSeqCfg {
    type In = GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        egui::Frame::default()
            .fill(
                ui.visuals()
                    .panel_fill
                    .lerp_to_gamma(ui.visuals().extreme_bg_color, 1.0),
            )
            .corner_radius(20.0)
            .inner_margin(7.0)
            .outer_margin(5.0)
            .shadow(egui::Shadow {
                offset: [0, 4],
                blur: 5,
                spread: 4,
                color: ui.visuals().popup_shadow.color,
            })
            .show(ui, |ui| {
                let mut gui_out = None;
                let gui_out_mut = &mut gui_out;

                let draw_step_add_ui = |ui: &mut egui::Ui, _pos: usize, id: egui::Id| -> Option<TfmStepCfg> {
                    let mut step_to_add = None;
                    OptionallyWindowed::new(id)
                        .with_initial_trigger_ui(|ui| {
                            if ui
                                .small_button(egui_phosphor::regular::STEPS)
                                .on_hover_text(
                                    "Add new step. Hint: to choose the new step \
                        click on its name or drag and drop into appropriate slot in the pipeline",
                                )
                                .clicked()
                            {
                                GuiAction::WindowOpen
                            } else {
                                GuiAction::None
                            }
                        })
                        .with_placeholder_ui(|ui| {
                            ui.label("... choosing step to add ...");
                            GuiAction::None
                        })
                        .with_title("Select transformation to add...")
                        .with_window_ui(|ui| {
                            ui.add_space(5.0);
                            static STEPS_TEMPLATES_CLASSIFIED_CACHE: std::sync::LazyLock<
                                /* TODO?: excessive mutex here makes it Sync to be used with static.
                                refactor: can use std::cell::LazyCell and no excessive synchronization at all,
                                but need to put it in app struct, without going for static */
                                std::sync::Mutex<BTreeMap<TfmClassification, Vec<TfmStepCfg>>>,
                            > = std::sync::LazyLock::new(|| {
                                let mut db: BTreeMap<TfmClassification, Vec<TfmStepCfg>> = Default::default();
                                for step in TfmStepCfg::iter() {
                                    for class in step.get_operation_classification() {
                                        db.entry(*class).or_default().push(step.clone());
                                    }
                                }
                                db.into()
                            });
                            for (class, steps) in &*STEPS_TEMPLATES_CLASSIFIED_CACHE.lock().unwrap() {
                                ui.collapsing(class.to_string(), |ui| {
                                    for step in steps.iter() {
                                        let btn_response =
                                            ui.add(Button::new(step.to_string()).sense(Sense::click_and_drag()));
                                        if btn_response.clicked() {
                                            step_to_add = Some(step.duplicate_with_new_state());
                                        } else if btn_response.drag_started() {
                                            btn_response.dnd_set_drag_payload(GuiDndJob::NewTfmStep(
                                                std::sync::Arc::new(std::sync::Mutex::new(GuiDndJobNewTfmStep {
                                                    step: step.duplicate_with_new_state(),
                                                })),
                                            ));
                                            // TODO?: maybe visual feedback of draggin the button...
                                        }
                                    }
                                });
                            }
                            ui.add_space(5.0);
                            if step_to_add.is_some() {
                                GuiAction::WindowClose
                            } else {
                                GuiAction::None
                            }
                        })
                        .show(ui);

                    step_to_add
                };

                draw_status_hay(self, ui);

                ui.add_space(5.0);

                // ui.collapsing("Description", |ui| self.desc.egui(GuiInKinds::Edit, ui))
                //     .body_returned
                //     .unwrap_or_default()
                //     .inspect(|out| *gui_out_mut = Some(out.clone()));

                ui.horizontal(|ui| {
                    ui.label(format!("{} {} ", self.get_in_relativity(), self.get_in_interval(),));

                    if let Ok(dynamic_srcs) = collect_and_cache_dyn_srcs(ui, self, false).try_lock()
                        && !dynamic_srcs.is_empty()
                    {
                        ui.label("(+...)").on_hover_ui(|ui| {
                            draw_dyn_value_refs_list(ui, dynamic_srcs.as_slice(), "in-pipeline dynamic sources")
                        });
                    }

                    let relativity = self.get_in_relativity();
                    if let AutoOrManual::Manual(in_meta) = self.in_meta_mut() {
                        ui.add_space(5.0);
                        let mut changed = false;
                        ui.horizontal(|ui| {
                            ui.label("Input range:");
                            changed |= in_meta.interval.draw_mut(
                                GuiInInterval::Edit {
                                    max_range: HID_AXIS_MAX_INTERVAL_INT.cast::<_>().unwrap().make_range_inclusive(),
                                    from_label: "",
                                    to_label: "",
                                    sanitize_and_sort: true,
                                    truncate: false,
                                    relativity,
                                },
                                ui,
                            );

                            ui.add_space(5.0);
                            ui.label("Input relativity:");
                            changed |= in_meta.relativity.draw_mut(GuiInKinds::Edit, ui).is_some();
                        });

                        if changed {
                            self.recompute_metadata_and_sanitize_recursive(None);
                            *gui_out_mut = Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize));
                        }
                    }
                });

                ui.add_space(3.0);

                let mut matched_dnd_job = None;
                let mut step_to_add_at_idx = None;
                let hier = gui_in.get_hier().unwrap();

                fn draw_dnd_zone_ui(ui: &mut egui::Ui) {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(egui_phosphor::regular::ARROW_FAT_DOWN)
                                .size(18.0)
                                .background_color(ui.visuals().extreme_bg_color)
                                .strong(),
                        );
                    });
                }

                for (step_idx, step) in self.steps.iter_mut().enumerate() {
                    // -- dnd detect drop.
                    ui.horizontal(|ui| {
                        if matched_dnd_job.is_none() {
                            matched_dnd_job = egui_dnd_drop_job_to_insert_job(
                                ui.dnd_drop_zone::<GuiDndJob, _>(egui::Frame::new().invisible(), draw_dnd_zone_ui),
                                &hier,
                                step_idx,
                            );
                        }
                        if let Some(step) = draw_step_add_ui(ui, step_idx, ui.scope_id().with(self.id).with(step_idx)) {
                            step_to_add_at_idx = Some((step, step_idx))
                        };
                    });
                    ui.push_id(step.get_id(), |ui| {
                        let shadow = egui::Shadow {
                            offset: [0, 4],
                            blur: 12,
                            spread: 3,
                            color: ui.visuals().window_shadow.color,
                        };

                        egui::Frame::default()
                            .fill(ui.visuals().panel_fill.lerp_to_gamma(ui.visuals().faint_bg_color, 0.7))
                            .corner_radius(8.0)
                            .inner_margin(3.0)
                            .outer_margin(2.0) // leave room so the shadow doesn't clip/overlap neighbors
                            .shadow(shadow)
                            .show(ui, |ui| {
                                if let Some(out) = step.draw_mut((step_idx, *self.id, gui_in), ui)
                                    && gui_out_mut.is_none()
                                {
                                    gui_out_mut.replace(out);
                                }
                            });
                    });
                }

                ui.horizontal(|ui| {
                    // -- dnd detect drop at array tail.
                    if let Some(job) = egui_dnd_drop_job_to_insert_job(
                        ui.dnd_drop_zone::<GuiDndJob, _>(egui::Frame::NONE, draw_dnd_zone_ui),
                        &hier,
                        usize::MAX,
                    ) {
                        matched_dnd_job.replace(job);
                    };
                    if self.steps.is_empty()
                        && let Some(step) = draw_step_add_ui(ui, 0, ui.scope_id().with(self.id).with("add step"))
                    {
                        step_to_add_at_idx = Some((step, 0))
                    }
                });

                if let Some((step, idx)) = step_to_add_at_idx {
                    self.steps.insert(idx, step);
                    *gui_out_mut = Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize));
                }

                ui.horizontal(|ui| {
                    ui.label(format!("{} {}", self.get_out_relativity(), self.get_out_interval(),));

                    if let Ok(dynamic_dsts) = collect_and_cache_dyn_dsts(ui, self, false).try_lock()
                        && !dynamic_dsts.is_empty()
                    {
                        ui.label("(+...)").on_hover_ui(|ui| {
                            draw_dyn_value_refs_list(ui, dynamic_dsts.as_slice(), "in-pipeline dynamic destinations")
                        });
                    }
                });

                if let Some((dst_obj_idx, dnd_job_tmp)) = &mut matched_dnd_job {
                    if MORE_DEBUG {
                        dbg!("Dropping!");
                    }
                    match dnd_job_tmp {
                        GuiDndJob::MoveTfmStep(dnd_job_tmp) => {
                            if dnd_job_tmp.dst_container_id_opt.is_none() {
                                dnd_job_tmp.dst_container_id_opt = Some(self.id);
                            }
                            if dnd_job_tmp.dst_idx_opt.is_none() {
                                dnd_job_tmp.dst_idx_opt = Some(*dst_obj_idx);
                            }
                            dnd_job_tmp.do_copy = ui.input(|i| i.modifiers.ctrl);
                            gui_out =
                                gui_out.or(Some(GuiCmd::DragAndDrop(GuiDndJob::MoveTfmStep(dnd_job_tmp.clone()))));
                        }
                        GuiDndJob::NewTfmStep(dnd_job) => {
                            if *dst_obj_idx == usize::MAX {
                                self.steps.push(dnd_job.lock().unwrap().step.clone());
                            } else {
                                self.steps.insert(*dst_obj_idx, dnd_job.lock().unwrap().step.clone());
                            }
                            gui_out = gui_out.or(Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize)));
                        }
                    }
                }

                // -----------------------------------------
                if gui_out.is_some() {
                    if let Some(GuiCmd::LocalItemRemove(idx)) = gui_out {
                        self.steps.remove(idx);
                        gui_out = Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize));
                    }

                    clear_dynamic_targets_cache(ui);
                    self.recompute_metadata_and_sanitize_recursive(None);
                }

                // dbg!(&gui_out);
                gui_out
            })
            .inner
    }
}

// ---------------------------------

impl<'s> DrawEgui<'s> for TfmStepCfg {
    type In = (usize, usize, GuiInCommon<'s>);
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let step_idx = gui_in.0;
        let container_id = gui_in.1;
        let gui_style = gui_in.2.style;
        let step_id = self.get_id();

        let transform_name = self.to_string();
        let label = format!("({}) {}", step_idx + 1, transform_name);
        let is_enabled = *self.get_enabled_ref_mut();
        let state_id = self.get_id();
        let heading = if !is_enabled {
            gui_in.2.style.tfm_title_decorate_disabled(egui::RichText::new(&label))
        } else {
            gui_in.2.style.tfm_title_decorate_enabled(egui::RichText::new(&label))
        };

        let gui_out = ui
            .scope_builder(
                egui::UiBuilder::new().scope_id(egui::Id::unique(container_id).with(state_id)),
                |ui| {
                    let collapsing = egui::collapsing_header::CollapsingState::load_with_default_open(
                        ui.ctx(),
                        ui.scope_id().with("collapsing"),
                        // egui::Id::unique(container_id).with(state_id),
                        false,
                    );
                    let header_response = collapsing
                        .show_header(ui, |ui| {
                            ui.horizontal(|ui| {
                                if crate::config::MORE_DEBUG {
                                    ui.label(format!(
                                        "ui.scope_id() = {:?} + container_id: {} + tfm step state_id: {}",
                                        ui.scope_id(),
                                        container_id,
                                        state_id
                                    ));
                                }
                                let _dnd_src = ui.dnd_drag_source(
                                    ui.scope_id().with("DND Source"),
                                    GuiDndJob::MoveTfmStep(GuiDndJobMoveTfmStep {
                                        src_container_id: container_id.into(),
                                        src_obj_runtime_id: state_id,
                                        dst_container_id_opt: None,
                                        dst_idx_opt: None,
                                        do_copy: false,
                                    }),
                                    |ui| {
                                        ui.label(heading);
                                    },
                                );

                                if self.doc_str() != DEFAULT_TRANSFORM_DESCRIPTION {
                                    ui.label(
                                        egui::RichText::from(egui_phosphor::bold::CIRCLE_WAVY_QUESTION).size(16.0),
                                    )
                                    .on_hover_text(self.doc_str());
                                }

                                let mut gui_out = None;

                                ui.add_space(5.0);
                                let enable_disable_text = if is_enabled { "on" } else { "off" };
                                gui_out = gui_out.or(bool_to_simple_change_gui_cmd(
                                    ui.checkbox(self.get_enabled_ref_mut(), enable_disable_text).changed(),
                                ));

                                ui.add_space(5.0);
                                ui.scope(|ui| {
                                    ui.set_max_width(EMBEDDED_GRAPH_MAX_WIDTH);
                                    if draw_graph_docked_or_windowed(self, gui_in.2.graph_states, ui) {
                                        gui_out = Some(GuiCmd::ConfigChangeMiscNoUndoCheckpoint);
                                    }
                                });

                                let (last_in, last_out) = self.common_state_ref().get_last_known_io();
                                let in_rel_txt = self.common_state_ref().get_in_relativity().to_string();
                                let out_rel_txt = self.common_state_ref().get_out_relativity().to_string();
                                let srcs_txt = gui_style.tfm_io_info_decorate(
                                    format!(
                                        "{} ({:+08.2}) {}",
                                        in_rel_txt,
                                        last_in,
                                        self.common_state_ref().get_in_interval(),
                                    )
                                    .into(),
                                    self.is_enabled(),
                                );

                                let dst_txt = gui_style.tfm_io_info_decorate(
                                    format!(
                                        "-> {} ({:+08.2}) {}",
                                        out_rel_txt,
                                        last_out,
                                        self.common_state_ref().get_out_interval()
                                    )
                                    .into(),
                                    self.is_enabled(),
                                );

                                ui.label(srcs_txt);
                                if let Ok(dynamic_srcs) = collect_and_cache_dyn_srcs(ui, self, true).try_lock()
                                    && !dynamic_srcs.is_empty()
                                {
                                    ui.label(gui_style.tfm_io_info_decorate("(+...)".into(), self.is_enabled()))
                                        .on_hover_ui(|ui| {
                                            draw_dyn_value_refs_list(
                                                ui,
                                                dynamic_srcs.as_slice(),
                                                "aux transform step dynamic sources",
                                            )
                                        });
                                }

                                ui.label(dst_txt);
                                if let Ok(dynamic_dsts) = collect_and_cache_dyn_dsts(ui, self, true).try_lock()
                                    && !dynamic_dsts.is_empty()
                                {
                                    ui.label(gui_style.tfm_io_info_decorate("(+...)".into(), self.is_enabled()))
                                        .on_hover_ui(|ui| {
                                            draw_dyn_value_refs_list(
                                                ui,
                                                dynamic_dsts.as_slice(),
                                                "aux transform step dynamic destinations",
                                            )
                                        });
                                }

                                ui.add_space(5.0);
                                if ui
                                    .button(egui_phosphor::bold::TRASH.to_string())
                                    .on_hover_text("Remove step")
                                    .clicked()
                                {
                                    gui_out = Some(GuiCmd::LocalItemRemove(step_idx));
                                }
                                gui_out
                            })
                            .inner
                        })
                        .body(|ui| {
                            if crate::config::MORE_DEBUG {
                                ui.label(format!("{:?}", ui.scope_id()));
                            }
                            if !is_enabled {
                                // let mut style = ui.style().as_ref().clone();
                                // style.visuals.widgets.inactive.fg_stroke.color =
                                //     style.visuals.widgets.inactive.fg_stroke.color.gamma_multiply(0.3);
                                // ui.set_style(style);
                                ui.disable();
                            }

                            // if let Some(desc) = self.description_mut() {
                            //     ui.add_space(5.0);
                            //     if let Some(gui_out) = ui
                            //         .collapsing("Description", |ui| desc.egui(GuiInKinds::Edit, ui))
                            //         .body_returned
                            //         .unwrap_or_default()
                            //     {
                            //         return Some(gui_out);
                            //     }
                            // }

                            draw_status_hay(self, ui);

                            ui.add_space(5.0);

                            ui.scope(
                                // .collapsing(
                                //     "Parameters",
                                #[allow(unused)]
                                |ui| {
                                    let label = self.to_string();
                                    let in_interval = self.common_state_ref().get_in_interval();
                                    match self {
                                        Self::Sum(s) => {
                                            s.draw_mut((ArithOpType::Sum, gui_in.2.clone_and_push_hier(step_id)), ui)
                                        }
                                        Self::Sub(s) => {
                                            s.draw_mut((ArithOpType::Sub, gui_in.2.clone_and_push_hier(step_id)), ui)
                                        }
                                        Self::Mul(s) => {
                                            s.draw_mut((ArithOpType::Mul, gui_in.2.clone_and_push_hier(step_id)), ui)
                                        }
                                        Self::Div(s) => {
                                            s.draw_mut((ArithOpType::Div, gui_in.2.clone_and_push_hier(step_id)), ui)
                                        }
                                        Self::VelocityToDisplacement(s) => s.draw_mut(gui_in.2, ui),
                                        #[cfg(feature = "scripting")]
                                        Self::Script(s) => s.draw_mut(
                                            (
                                                step_id,
                                                gui_in.2.clone_and_push_hier(step_id),
                                                gui_in.2.cfg_variables,
                                                gui_in.2.cfg_devices,
                                            ),
                                            ui,
                                        ),
                                        Self::Nop(_) | Self::Invert(_) => None,
                                        Self::Integrate(s) => s.draw_mut(&gui_in.2, ui),
                                        Self::Steering(s) => {
                                            ui.push_id(state_id, |ui| {
                                                s.draw_mut(gui_in.2.clone_and_push_hier(step_id), ui)
                                            })
                                            .inner
                                        }
                                        Self::Clamp(s) => s.draw_mut(&gui_in.2, ui),
                                        Self::RaiseFall(s) => s.draw_mut((&gui_in.2, in_interval), ui),
                                        Self::Ema(s) => s.draw_mut(&gui_in.2, ui),
                                        Self::Linear(s) => s.draw_mut(in_interval, ui),
                                        Self::Smoothstep(_) => None,
                                        Self::SCurve(s) => s.draw_mut((), ui),
                                        Self::Exp(s) => s.draw_mut((), ui),
                                        Self::SignedPower(s) => s.draw_mut((), ui),
                                        Self::OneEuro(s) => s.draw_mut(&gui_in.2, ui), // Self::_HighPass(_) => None,
                                                                                       // Self::_ForceFeedback(_) => None,
                                    }
                                },
                            )
                            .inner
                        });

                    header_response.1.inner.or(header_response.2.and_then(|v| v.inner))
                },
            )
            .inner;

        if gui_out.is_some() {
            clear_dynamic_targets_cache(ui);
        }

        gui_out
    }
}

// ---------------------------------

impl<'s> DrawEgui<'s> for ClampCfg {
    type In = &'s GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        if !gui_in.mode.is_reactive() && self.common_state_ref().is_out_relative() {
            ui.label(
                egui::RichText::new("NOTICE: with relative input in non-reactive mode clamp will not clamp!")
                    .color(egui::Color32::RED)
                    .strong(),
            );
            ui.disable();
        }

        let mut changed = false;
        let in_interval = self.common_state_ref().get_in_interval();
        let clamping_interval = self.get_clamping_interval();
        let mut clamp_from_iherited_from_in_interval = clamping_interval.from == in_interval.from;
        let mut clamp_to_iherited_from_in_interval = clamping_interval.to == in_interval.to;

        changed |= ui
            .checkbox(
                &mut clamp_from_iherited_from_in_interval,
                "Lower bound inherited from current input interval.",
            )
            .changed();

        changed |= ui
            .checkbox(
                &mut clamp_to_iherited_from_in_interval,
                "Upper bound inherited from current input interval.",
            )
            .changed();

        ui.add_space(5.0);

        ui.horizontal(|ui| {
            if clamp_from_iherited_from_in_interval {
                self.range.from = in_interval.from;
            }

            if clamp_to_iherited_from_in_interval {
                self.range.to = in_interval.to;
            }

            changed |= self.range.draw_mut(
                GuiInInterval::Edit {
                    max_range: HID_AXIS_MAX_INTERVAL_INT.cast::<_>().unwrap().make_range_inclusive(),
                    from_label: "",
                    to_label: "",
                    sanitize_and_sort: true,
                    truncate: false,
                    relativity: self.common_state_ref().get_in_relativity(),
                },
                ui,
            );
        });

        ui.add_space(5.0);
        changed |= ui
            .checkbox(&mut self.override_range, "Override output interval.")
            .changed();

        if changed {
            self.sanitize_inplace(());
        }

        bool_to_simple_change_gui_cmd(changed)
    }
}

impl<'s> DrawEgui<'s> for IntegrateCfg {
    type In = &'s GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;

        ui.horizontal(|ui| {
            let current_input = self.common_state_ref().get_last_known_io().0;
            ui.label("(Input gain(");
            if ui
                .add(egui::Slider::new(&mut self.in_gain, 0.001..=1.0).logarithmic(false))
                .changed()
            {
                *gui_out_mut = bool_to_simple_change_gui_cmd(true);
            };
            ui.label(")");
            ui.label(
                egui::RichText::new(format!(
                    "* {:+011.04}",
                    self.get_delta_acc_norm(current_input * self.in_gain, gui_in.mode.is_reactive())
                ))
                .monospace(),
            );
        });

        ui.add_space(5.0);

        ui.horizontal(|ui| {
            ui.label(egui_phosphor::bold::PLUS);
            ui.label("Accumulator(");
            if let Some(out) = self.accumulator.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    allow_interval_edit: self.accumulator.port_user_defined_remapping_allowed(),
                    slider_log_scale: false,
                    name: "Accumulator",
                    choice_case: ValueUsageContext::TfmStepAuxXrc.into(),
                    gui_common_ctx: gui_in,
                }),
                ui,
            ) {
                gui_out_mut.replace(out);
            };
            ui.label(")");
        });

        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.label(").remap_to(");
            if self.out_interval.draw_mut(
                GuiInInterval::Edit {
                    max_range: MAX_SPAN_INTERVAL.make_range_inclusive(),
                    from_label: "",
                    to_label: "",
                    sanitize_and_sort: true,
                    truncate: false,
                    relativity: Relativity::Abs,
                },
                ui,
            ) {
                *gui_out_mut = bool_to_simple_change_gui_cmd(true);
            };
            ui.label(")");
        });

        ui.add_space(5.0);

        gui_out
    }
}

impl<'s> DrawEgui<'s> for RaiseFallCfg {
    type In = (&'s GuiInCommon<'s>, NumInterval<BaseNumT>);
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let input_interval = gui_in.1;
        let rize_and_fall_rates_interval = 0.01..=input_interval.to() * 10.0; // TODO: make multiplier configurable.
        let mut changed_simple = false;
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;
        ui.label(format!("Input interval: {}", input_interval));
        ui.add_space(5.0);
        changed_simple |= ui
            .add(
                egui::Slider::new(&mut self.fall_delay, 0.0..=10.0).text("Fall delay"), // .drag_value_speed(0.001),
            )
            .changed();
        ui.add_space(5.0);
        changed_simple |= ui
            .add(egui::Slider::new(&mut self.raise_rate, rize_and_fall_rates_interval.clone()).text("Raise rate"))
            .changed();
        ui.add_space(5.0);
        changed_simple |= ui
            .add(egui::Slider::new(&mut self.fall_rate, rize_and_fall_rates_interval).text("Fall rate"))
            .changed();
        ui.add_space(5.0);
        changed_simple |= ui
            .add(
                egui::Slider::new(&mut self.smoothing_alpha, 0.01..=1.0)
                    .text("Smoothing alpha")
                    .logarithmic(false),
            )
            .changed();
        ui.add_space(5.0);
        ui.collapsing("Fall hold factor:", |ui| {
            ui.horizontal(|ui| {
                if let Some(out) = self.fall_hold_factor.draw_mut(
                    GuiInValue::Edit(GuiInValueEditParams {
                        allow_interval_edit: false,
                        slider_log_scale: false,
                        name: "Choose hold factor source",
                        choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                        gui_common_ctx: gui_in.0,
                    }),
                    ui,
                ) {
                    gui_out_mut.replace(out);
                };
                ui.add_space(5.0);
                changed_simple |= ui
                    .checkbox(&mut self.invert_fall_hold_factor, "Invert fall hold factor")
                    .changed();
            });
        });

        gui_out.or(bool_to_simple_change_gui_cmd(changed_simple))
    }
}

impl<'s> DrawEgui<'s> for EmaCfg {
    type In = &'s GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        ui.horizontal(|ui| {
            let param_name = "Time constant";
            ui.label(param_name).on_hover_text(self.tau_doc_str());
            gui_out = self.tau.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    allow_interval_edit: self.tau.port_user_defined_remapping_allowed(),
                    slider_log_scale: true,
                    name: param_name,
                    choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                    gui_common_ctx: gui_in,
                }),
                ui,
            );
        });
        if self.common_state_ref().is_in_relative() {
            ui.add_space(5.0);
            gui_out = gui_out.or(ui.horizontal(|ui| self.gating.draw_mut((None, true), ui)).inner);
        }
        gui_out
    }
}

impl<'s> DrawEgui<'s> for Option<FilterGatingModes> {
    type In = bool;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, is_relative: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        ui.label("Gating: ");
        if is_relative {
            match self {
                Some(gating_mode) => {
                    ui.label(gating_mode.to_string()).on_hover_text(gating_mode.get_desc());
                    if ui.button("disable").clicked() {
                        *self = None;
                        gui_out = GuiCmd::ConfigChangeSimple.into();
                    }
                }
                None => {
                    if ui.button("enable").clicked() {
                        *self = Some(FilterGatingModes::GateOnRelativeIdle);
                        gui_out = GuiCmd::ConfigChangeSimple.into();
                    }
                }
            }
        }
        gui_out
    }
}

impl<'s> DrawEgui<'s> for LinearCfg {
    type In = NumInterval<BaseNumT>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, interval: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = ui
            .add(
                // TODO: intervals, validation!
                egui::Slider::new(&mut self.slope, -30.0..=30.0).text("Slope"),
            )
            .changed();
        let span = interval.span() as BaseNumT;
        changed |= ui
            .add(
                egui::Slider::new(&mut self.shift_x, -span..=span)
                    .text("Input shift by.")
                    .logarithmic(false),
            )
            .changed();
        changed |= ui
            .add(
                egui::Slider::new(&mut self.shift_y, -span..=span)
                    .text("Output shift by")
                    .logarithmic(false),
            )
            .changed();
        ui.horizontal(|ui| {
            changed |= self
                .center_symmetric
                .draw_mut((None, "Apply symmetrically around center of the value interval"), ui)
                .is_some();
        });
        bool_to_simple_change_gui_cmd(changed)
    }
}

impl<'s> DrawEgui<'s> for SCurveCfg {
    type In = ();
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, _state: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = ui
            .add(
                // TODO: intervals, validation!
                egui::Slider::new(&mut self.steepness, 1.0..=30.0)
                    .text("Steepness")
                    .logarithmic(false),
            )
            .changed();
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            changed |= self
                .center_symmetric
                .draw_mut((None, "Apply symmetrically around center of the value interval"), ui)
                .is_some();
        });
        bool_to_simple_change_gui_cmd(changed)
    }
}

impl<'s> DrawEgui<'s> for NormExpCfg {
    type In = ();
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, _state: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed: bool = false;
        changed |= ui
            .add(
                egui::Slider::new(&mut self.base, 1.001..=200.0)
                    .text("Base")
                    .logarithmic(true),
            )
            .changed();
        ui.horizontal(|ui| {
            changed |= self
                .center_symmetric
                .draw_mut((None, "Apply symmetrically around center of the value interval"), ui)
                .is_some();
        });
        if changed {
            Some(GuiCmd::ConfigChangeSimple)
        } else {
            None
        }
    }
}

impl<'s> DrawEgui<'s> for SignedPowerCfg {
    type In = ();
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, _state: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed: bool = false;
        changed |= ui
            .add(
                egui::Slider::new(&mut self.power, 0.001..=30.0)
                    .text("Power")
                    .logarithmic(true),
            )
            .changed();
        ui.horizontal(|ui| {
            changed |= self
                .center_symmetric
                .draw_mut((None, "Apply symmetrically around center of the value interval"), ui)
                .is_some();
        });
        bool_to_simple_change_gui_cmd(changed)
    }
}

impl<'s> DrawEgui<'s> for ArithCfg {
    type In = (ArithOpType, GuiInCommon<'s>);
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        let step_id = self.common_state_ref().get_id();
        let mut source_to_remove = None;

        ui.label(format!("( {} ", self.common_state_ref().get_last_known_io().0));

        for (src_idx, src) in self.sources.iter_mut().enumerate() {
            ui.add_space(5.0);
            ui.push_id((step_id, src_idx), |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(match gui_in.0 {
                            ArithOpType::Sum => egui_phosphor::bold::PLUS,
                            ArithOpType::Sub => egui_phosphor::bold::MINUS,
                            ArithOpType::Mul => egui_phosphor::bold::ASTERISK,
                            ArithOpType::Div => egui_phosphor::bold::DIVIDE,
                        })
                        .size(16.0),
                    );
                    if let Some(out) = src.draw_mut(
                        GuiInValue::Edit(GuiInValueEditParams {
                            name: "Operand source",
                            choice_case: Some(ValueUsageContext::TfmStepAuxSrc),
                            allow_interval_edit: src.port_user_defined_remapping_allowed(),
                            slider_log_scale: false,
                            gui_common_ctx: &gui_in.1,
                        }),
                        ui,
                    ) {
                        gui_out.replace(out);
                    };
                    ui.add_space(5.0);
                    if ui.button(egui_phosphor::bold::TRASH).clicked() {
                        source_to_remove = Some(src_idx);
                    }
                });
            });
        }

        ui.add_space(5.0);
        if ui.button("add source").clicked() {
            self.sources.push(Default::default());
            gui_out = bool_to_simple_change_gui_cmd(true);
        }

        ui.add_space(5.0);
        ui.horizontal(|ui| {
            if !gui_in.1.mode.is_reactive() && self.common_state_ref().is_out_relative() {
                ui.label(").assign_out_range(");
            } else {
                ui.label(").clamp(");
            }

            if let Some(out) = self.out_interval.draw_mut(
                (
                    Some("reset to input range".into()),
                    GuiInInterval::Edit {
                        max_range: MAX_SPAN_INTERVAL.make_range_inclusive(),
                        from_label: "",
                        to_label: "",
                        sanitize_and_sort: true,
                        truncate: false,
                        relativity: *self.out_relativity,
                    },
                ),
                ui,
            ) {
                gui_out = Some(out);
            };

            ui.label(egui::RichText::new(format!(
                ") {} {}",
                egui_phosphor::bold::EQUALS,
                self.common_state_ref().get_last_known_io().1
            )));
        });

        if let Some(src_to_remove) = source_to_remove {
            self.sources.remove(src_to_remove);
            gui_out = Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize));
        }

        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.label("Output relativity: ")
                .on_hover_text("... either set manually or automatically relative if any operand is relative");
            if let Some(out) = self.out_relativity.draw_mut((None, GuiInKinds::Edit), ui) {
                gui_out.replace(out);
            };
        });

        if gui_out.is_some() {
            self.sanitize_inplace(());
        }
        gui_out
    }
}

impl<'s> DrawEgui<'s> for bool {
    type In = &'s str;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        bool_to_simple_change_gui_cmd(ui.checkbox(self, gui_in).changed())
    }
}

impl TryFrom<bool> for GuiCmd {
    type Error = String;
    fn try_from(value: bool) -> Result<Self, Self::Error> {
        bool_to_simple_change_gui_cmd(value).ok_or("no change".into())
    }
}

impl TryFrom<Option<GuiCmd>> for GuiCmd {
    type Error = String;
    fn try_from(value: Option<GuiCmd>) -> Result<Self, Self::Error> {
        value.ok_or("no change".into())
    }
}

impl<'s, InnerT, OutT, InnerDrawEguiIn> DrawEgui<'s> for AutoOrManual<InnerT>
where
    OutT: TryInto<GuiCmd>,
    InnerT: Clone + Default + DrawEgui<'s, In = InnerDrawEguiIn, Out = OutT>,
{
    type In = (Option<egui::WidgetText>, InnerDrawEguiIn);
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = self.inner_mut().draw_mut(gui_in.1, ui).try_into().ok();
        if gui_out.is_some() {
            *self = self.clone().make_manual();
        }
        if self.is_manual() {
            if ui
                .button(egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE)
                .on_hover_text(gui_in.0.unwrap_or("reset to auto".into()))
                .clicked()
            {
                *self = self.clone().make_auto();
                gui_out = bool_to_simple_change_gui_cmd(true);
            }
        } else {
            ui.label("(automatically deduced)");
        }
        gui_out
    }
}

impl<'s> DrawEgui<'s> for VelocityToDisplacementCfg {
    type In = GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.label("Scale by:");
            gui_out = self.multiplier.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    name: "Scalar",
                    choice_case: Some(ValueUsageContext::TfmStepAuxSrc),
                    allow_interval_edit: self.multiplier.port_user_defined_remapping_allowed(),
                    slider_log_scale: false,
                    gui_common_ctx: &gui_in,
                }),
                ui,
            );
        });
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.label("Remap to output range:");
            if let Some(out) = self.out_interval.draw_mut(
                (
                    None,
                    GuiInInterval::Edit {
                        max_range: MAX_SPAN_INTERVAL.make_range_inclusive(),
                        from_label: "",
                        to_label: "",
                        sanitize_and_sort: true,
                        truncate: false,
                        relativity: Relativity::Rel,
                    },
                ),
                ui,
            ) {
                gui_out = Some(out);
            };
        });
        gui_out
    }
}

impl<'s> DrawEgui<'s> for OneEuroFilterCfg {
    type In = &'s GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;
        ui.horizontal(|ui| {
            let param_name = "Lowpass base cutoff";
            ui.label(param_name).on_hover_text(self.min_cutoff_hz_doc_str());
            ui.add_space(5.0);
            *gui_out_mut = self.min_cutoff_hz.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    allow_interval_edit: self.min_cutoff_hz.port_user_defined_remapping_allowed(),
                    slider_log_scale: true,
                    name: param_name,
                    choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                    gui_common_ctx: gui_in,
                }),
                ui,
            );
        });
        ui.add_space(5.0);

        ui.horizontal(|ui| {
            let param_name = "Beta (speed coefficient)";
            ui.label(param_name).on_hover_text(self.beta_doc_str());
            ui.add_space(5.0);
            if let Some(out) = self.beta.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    allow_interval_edit: self.beta.port_user_defined_remapping_allowed(),
                    slider_log_scale: true,
                    name: param_name,
                    choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                    gui_common_ctx: gui_in,
                }),
                ui,
            ) {
                gui_out_mut.replace(out);
            };
        });
        ui.add_space(5.0);

        ui.horizontal(|ui| {
            let param_name = "Derivative cutoff";
            ui.label(param_name).on_hover_text(self.d_cutoff_hz_doc_str());
            ui.add_space(5.0);
            if let Some(out) = self.d_cutoff_hz.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    allow_interval_edit: self.d_cutoff_hz.port_user_defined_remapping_allowed(),
                    slider_log_scale: true,
                    name: param_name,
                    choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                    gui_common_ctx: gui_in,
                }),
                ui,
            ) {
                gui_out_mut.replace(out);
            };
        });

        if self.common_state_ref().is_in_relative() {
            ui.add_space(5.0);
            gui_out = gui_out.or(ui.horizontal(|ui| self.gating.draw_mut((None, true), ui)).inner);
        }

        gui_out
    }
}

impl<'s> DrawEgui<'s> for ForceFeedbackCfg {
    type In = GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;
        let mut changed = false;
        let mut use_custom = self.custom_source.is_some();

        ui.horizontal(|ui| {
            changed |= ui
                .checkbox(&mut use_custom, "Use custom source")
                .on_hover_text(self.custom_source_doc_str())
                .changed();
        });

        ui.add_space(5.0);

        if !use_custom {
            ui.horizontal(|ui| {
                ui.label("Use force feedback component from mapping destination HID device: ")
                    .on_hover_text(
                        "Force feedback is received in 2d space with direction (Const force effect) or bound to X or Y \
                    component (Spring/Friction/Damper/Inertia effects). \
                    We are using FFB readings from destination virtual HID associated with the pipeline",
                    );
                changed |= ui
                    .selectable_value(&mut self.component, ForceFeedbackComponent::X, "X")
                    .on_hover_text("Use X component of FFB")
                    .changed();
                changed |= ui
                    .selectable_value(&mut self.component, ForceFeedbackComponent::Y, "Y")
                    .on_hover_text("Use Y component of FFB")
                    .changed();
            });
        } else if let Some(ref mut custom_src) = self.custom_source {
            ui.horizontal(|ui| {
                if let Some(out) = custom_src.draw_mut(
                    GuiInValue::Edit(GuiInValueEditParams {
                        allow_interval_edit: custom_src.port_user_defined_remapping_allowed(),
                        slider_log_scale: false,
                        name: "Custom force feedback source",
                        choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                        gui_common_ctx: &gui_in,
                    }),
                    ui,
                ) {
                    gui_out_mut.replace(out);
                };
            })
            .response
            .on_hover_text(self.custom_source_doc_str());
        }

        if !use_custom && self.custom_source.is_some() {
            self.custom_source = None;
            changed = true;
        } else if use_custom && self.custom_source.is_none() {
            self.custom_source = Some(Default::default());
            changed = true;
        }

        ui.add_space(5.0);
        ui.horizontal(|ui| {
            changed |= ui
                .checkbox(&mut self.invert, "Invert")
                .on_hover_text(self.invert_doc_str())
                .changed();
        });

        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.label("Gain");
            if let Some(out) = self.gain.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    allow_interval_edit: self.gain.port_user_defined_remapping_allowed(),
                    slider_log_scale: false,
                    name: "FFB gain",
                    choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                    gui_common_ctx: &gui_in,
                }),
                ui,
            ) {
                gui_out_mut.replace(out);
            }
        })
        .response
        .on_hover_text(self.gain_doc_str());

        if let Some(out) = bool_to_simple_change_gui_cmd(changed) {
            gui_out_mut.replace(out);
        };

        ui.add_space(5.0);
        if let Some(out) = {
            let c = ui.collapsing("Transformation", |ui| {
                self.transformation
                    .draw_mut(gui_in.clone().clone_and_push_hier(self.transformation.id), ui)
            });
            c.header_response.on_hover_text(self.transformation_doc_str());
            c.body_returned.unwrap_or_default()
        } {
            gui_out_mut.replace(out);
        };

        gui_out
    }
}

impl<'s> DrawEgui<'s> for SteeringCfg {
    type In = GuiInCommon<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed_simple = false;
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;

        ui.horizontal(|ui| {
            let param_name = "Input gain";
            ui.label(param_name).on_hover_text(self.in_gain_doc_str());
            if let Some(out) = self.in_gain.draw_mut(
                GuiInValue::Edit(GuiInValueEditParams {
                    allow_interval_edit: self.in_gain.port_user_defined_remapping_allowed(),
                    slider_log_scale: false,
                    name: param_name,
                    choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                    gui_common_ctx: &gui_in,
                }),
                ui,
            ) {
                gui_out_mut.replace(out);
            };
        })
        .response
        .on_hover_text(self.in_gain_doc_str());

        ui.add_space(5.0);
        ui.collapsing("Accumulator", |ui| {
            ui.horizontal(|ui| {
                if let Some(out) = self.accumulator.draw_mut(
                    GuiInValue::Edit(GuiInValueEditParams {
                        allow_interval_edit: self.accumulator.port_user_defined_remapping_allowed(),
                        slider_log_scale: false,
                        name: "Accumulator",
                        choice_case: ValueUsageContext::TfmStepAuxXrc.into(),
                        gui_common_ctx: &gui_in,
                    }),
                    ui,
                ) {
                    gui_out_mut.replace(out);
                };
                ui.add_space(5.0);
            });

            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.collapsing("Transformation", |ui| {
                    if let Some(out) = self
                        .integrated_user_input_transform
                        .draw_mut(gui_in.clone_and_push_hier(self.integrated_user_input_transform.id), ui)
                    {
                        gui_out_mut.replace(out);
                    }
                })
                .header_response
                .on_hover_text(self.integrated_user_input_transform_doc_str());
            })
        })
        .header_response
        .on_hover_text(self.accumulator_doc_str());

        ui.add_space(5.0);
        ui.collapsing("Hold factor", |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                if let Some(out) = self.hold_factor.draw_mut(
                    GuiInValue::Edit(GuiInValueEditParams {
                        allow_interval_edit: self.hold_factor.port_user_defined_remapping_allowed(),
                        slider_log_scale: false,
                        name: "Choose hold factor source",
                        choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                        gui_common_ctx: &gui_in,
                    }),
                    ui,
                ) {
                    gui_out_mut.replace(out);
                };
            });
        })
        .header_response
        .on_hover_text(self.hold_factor_doc_str());

        ui.add_space(5.0);
        ui.horizontal(|ui| {
            let param_name = "Auto-center halflife";
            ui.label("Auto-center halflife (0 == off)")
                .on_hover_text(self.auto_center_halflife_doc_str());
            if let Some(out) = ui
                .horizontal(|ui| {
                    self.auto_center_halflife.draw_mut(
                        GuiInValue::Edit(GuiInValueEditParams {
                            allow_interval_edit: self.auto_center_halflife.port_user_defined_remapping_allowed(),
                            slider_log_scale: false,
                            name: param_name,
                            choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                            gui_common_ctx: &gui_in,
                        }),
                        ui,
                    )
                })
                .inner
            {
                gui_out_mut.replace(out);
            };
        });

        if self.auto_center_halflife.port_get_numeric_value(None::<&()>) > 0.0 {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                let param_name = "Auto-center + force feedback";
                ui.label(param_name)
                    .on_hover_text(Self::auto_center_along_force_feedback_doc_str_static());
                if let Some(out) = self.auto_center_along_force_feedback.draw_mut(
                    GuiInValue::Edit(GuiInValueEditParams {
                        allow_interval_edit: self
                            .auto_center_along_force_feedback
                            .port_user_defined_remapping_allowed(),
                        slider_log_scale: false,
                        name: param_name,
                        choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                        gui_common_ctx: &gui_in,
                    }),
                    ui,
                ) {
                    gui_out_mut.replace(out);
                };
            });
        }

        if let Some(ff) = &mut self.force_feedback {
            ui.add_space(5.0);
            ui.collapsing("Force Feedback", |ui| {
                if let Some(out) = ff.draw_mut(gui_in, ui) {
                    gui_out_mut.replace(out);
                };
            })
            .header_response
            .on_hover_text(self.doc_str());
        } else {
            ui.add_space(5.0);
            #[allow(clippy::field_reassign_with_default)]
            if ui.button("Add Force Feedback").clicked() {
                let mut ff = ForceFeedbackCfg::default();
                *ff.enabled = true;
                self.force_feedback = Some(ff);
                changed_simple |= true;
            }
        }

        if let Some(out) = bool_to_simple_change_gui_cmd(changed_simple) {
            gui_out_mut.replace(out);
        };

        gui_out
    }
}

// =========================================

impl TfmStepCommonState {
    pub(crate) fn enable_gui_tracing(&self) {
        self.gui_trace_graph_opened.store(true, Relaxed);
    }

    pub(crate) fn disable_gui_tracing(&self) {
        self.gui_trace_graph_opened.store(false, Relaxed);
    }

    pub(crate) fn is_gui_tracing_enabled(&self) -> bool {
        self.gui_trace_graph_opened.load(Relaxed)
    }

    pub(crate) fn gui_trace(
        &self,
        stage: TfmStepTraceStage,
        value: BaseNumT,
        interval: NumInterval<BaseNumT>,
        timestamp: std::time::Instant,
    ) {
        if self.is_gui_tracing_enabled() {
            use egui::Color32;

            use crate::tracing::GraphDisplayStyle;

            let graph_style = match stage {
                TfmStepTraceStage::In => GraphDisplayStyle::as_line()
                    .with_color(Color32::BLUE)
                    .with_point_width(1.3),
                TfmStepTraceStage::Out => GraphDisplayStyle::as_line()
                    .with_color(Color32::RED)
                    .with_point_width(1.3),
                TfmStepTraceStage::Custom(graph_display_style) => graph_display_style,
            };

            if let Some(tc) = self.trace_channel.as_ref() {
                tc.trace(
                    SYMM_UNIT_INTERVAL.map_from(
                        value,
                        &interval,
                        crate::num_interval::OutOfRangePolicy::WarnIfDebugAndClamp,
                    ),
                    SYMM_UNIT_INTERVAL,
                    timestamp,
                    graph_style,
                );
            }
        }
    }
}

// --------------------------------------------
#[cfg(feature = "scripting")]
impl<'s> DrawEgui<'s> for ScriptCfg {
    type In = (ObjId, GuiInCommon<'s>, &'s VariablesCfg, &'s DevicesCfgNew);
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let tfm_step_id = gui_in.0;
        let mut changed_settings_general = false;
        let mut changed_settings_simple = false;
        let mut changed_script = false;
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;

        ui.horizontal(|ui| {
            let script_doc_str = self.script_doc_str();
            OptionallyWindowed::new(ui.scope_id().with("Script text"))
                .with_title("Script editor")
                .with_initial_trigger_ui(|ui| {
                    if ui.button("Edit script").on_hover_text(script_doc_str).clicked() {
                        GuiAction::WindowOpen
                    } else {
                        GuiAction::None
                    }
                })
                .with_placeholder_ui(|ui| {
                    ui.label("Script is being edited...");
                    GuiAction::None
                })
                .with_window_min_width(500.0)
                .with_window_ui(|ui| {
                    egui::ScrollArea::vertical().max_height(f32::INFINITY).show(ui, |ui| {
                        ui.label(egui::RichText::new(format!("Language: {}", self.lang)).strong())
                            .on_hover_text(self.lang_doc_str());
                        ui.add_space(5.0);
                        changed_script = ui
                            .add(
                                egui::TextEdit::multiline(&mut self.script)
                                    .font(egui::TextStyle::Monospace)
                                    .interactive(true)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Create your script"),
                            )
                            .changed()
                    });
                    GuiAction::None
                })
                .show(ui);

            let mut draw_aux_data_ui = |aux_kind: ScriptAuxKind, separator| {
                ui.push_id(aux_kind, |ui| {
                    let title = match aux_kind {
                        ScriptAuxKind::Source => "Aux sources",
                        ScriptAuxKind::Destination => "Aux destinations",
                        ScriptAuxKind::Transformation => "Aux transformations",
                    };

                    let hover_str = match aux_kind {
                        ScriptAuxKind::Source => self.aux_srcs_doc_str(),
                        ScriptAuxKind::Destination => self.aux_dsts_doc_str(),
                        ScriptAuxKind::Transformation => self.aux_transformations_doc_str(),
                    };

                    let aux_data_opt_windowed = OptionallyWindowed::new(ui.scope_id().with(aux_kind))
                        .with_title(title)
                        .with_initial_trigger_ui(|ui| {
                            if separator {
                                ui.add_space(5.0);
                            }
                            if ui.button(title).on_hover_text(hover_str).clicked() {
                                GuiAction::WindowOpen
                            } else {
                                GuiAction::None
                            }
                        })
                        .with_placeholder_ui(|ui| {
                            ui.label(format!("{title} editor window opened..."));
                            GuiAction::None
                        })
                        .with_window_ui(|ui| {
                            egui::ScrollArea::vertical().max_height(f32::INFINITY).show(ui, |ui| {
                                if ui
                                    .button(egui_phosphor::bold::LIST_PLUS.to_string())
                                    .on_hover_text(match aux_kind {
                                        ScriptAuxKind::Source => "add source",
                                        ScriptAuxKind::Destination => "add destination",
                                        ScriptAuxKind::Transformation => "add transformation",
                                    })
                                    .clicked()
                                {
                                    match aux_kind {
                                        ScriptAuxKind::Source => {
                                            self.aux_srcs.insert(
                                                get_item_name_with_random_suffix("Src", self.aux_srcs.len() + 1),
                                                Default::default(),
                                            );
                                        }
                                        ScriptAuxKind::Destination => {
                                            self.aux_dsts.insert(
                                                get_item_name_with_random_suffix("Dst", self.aux_dsts.len() + 1),
                                                Default::default(),
                                            );
                                        }
                                        ScriptAuxKind::Transformation => {
                                            self.aux_transformations.insert(
                                                get_item_name_with_random_suffix(
                                                    "Tfm",
                                                    self.aux_transformations.len() + 1,
                                                ),
                                                TfmSeqCfg::new_with_manual_input_params(),
                                            );
                                        }
                                    };
                                    changed_settings_general = true;
                                }

                                ui.add_space(5.0);

                                let keys: Vec<String> = match aux_kind {
                                    ScriptAuxKind::Source => self.aux_srcs.keys().cloned().collect(),
                                    ScriptAuxKind::Destination => self.aux_dsts.keys().cloned().collect(),
                                    ScriptAuxKind::Transformation => self.aux_transformations.keys().cloned().collect(),
                                };

                                for (idx, name) in keys.iter().enumerate() {
                                    let key = (idx.into(), aux_kind);

                                    ui.add_space(5.0);
                                    draw_collapsing_ui(ui, Some(idx), Some(name), |ui| {
                                        ui.add_space(5.0);
                                        let is_editing =
                                            gui_in.1.transient_script_aux_edits.borrow().contains_key(&key);
                                        if !is_editing {
                                            if ui
                                                .button(egui_phosphor::bold::IDENTIFICATION_BADGE.to_string())
                                                .on_hover_text("Click to rename")
                                                .clicked()
                                            {
                                                gui_in
                                                    .1
                                                    .transient_script_aux_edits
                                                    .borrow_mut()
                                                    .insert(key, (name.clone(), name.clone()));
                                            }
                                        } else {
                                            let rename_state = &mut *gui_in.1.transient_script_aux_edits.borrow_mut();
                                            let (old, new) = rename_state.get_mut(&key).unwrap();
                                            ui.text_edit_singleline(new);
                                            ui.add_space(5.0);
                                            if ui.button("done").clicked() {
                                                if old != new && !new.is_empty() {
                                                    *gui_out_mut =
                                                        Some(GuiCmd::ScriptAuxRename(GuiCmdScriptAuxRename {
                                                            tfm_step_id,
                                                            kind: aux_kind,
                                                            old_key: old.clone(),
                                                            new_key: new.clone(),
                                                        }));
                                                }
                                                rename_state.remove(&key);
                                            }
                                            ui.add_space(5.0);
                                            if ui.small_button("cancel").clicked() {
                                                rename_state.remove(&key);
                                            }
                                        }

                                        ui.add_space(5.0);
                                        let remove = ui
                                            .button(egui_phosphor::bold::TRASH.to_string())
                                            .on_hover_text("Remove")
                                            .clicked();
                                        match aux_kind {
                                            ScriptAuxKind::Source => {
                                                if remove {
                                                    self.aux_srcs.remove(name);
                                                    changed_settings_general = true;
                                                }
                                            }
                                            ScriptAuxKind::Destination => {
                                                if remove {
                                                    self.aux_dsts.remove(name);
                                                    changed_settings_general = true;
                                                }
                                            }
                                            ScriptAuxKind::Transformation => {
                                                if remove {
                                                    self.aux_transformations.remove(name);
                                                    changed_settings_general = true;
                                                }
                                            }
                                        }
                                    })
                                    .body(|ui| {
                                        ui.group(|ui| {
                                            ui.horizontal(|ui| match aux_kind {
                                                ScriptAuxKind::Source => {
                                                    if let Some(src) = self.aux_srcs.get_mut(name) {
                                                        let window_title = format!("Choose script input {} ", name);
                                                        if let Some(out) = src.draw_mut(
                                                            GuiInValue::Edit(GuiInValueEditParams {
                                                                name: &window_title,
                                                                choice_case: ValueUsageContext::TfmStepAuxSrc.into(),
                                                                allow_interval_edit: src
                                                                    .port_user_defined_remapping_allowed(),
                                                                slider_log_scale: false,
                                                                gui_common_ctx: &gui_in.1,
                                                            }),
                                                            ui,
                                                        ) {
                                                            gui_out_mut.replace(out);
                                                        };
                                                    }
                                                }
                                                ScriptAuxKind::Destination => {
                                                    if let Some(dst) = self.aux_dsts.get_mut(name) {
                                                        let window_title = format!("Choose script output {} ", name);
                                                        if let Some(out) = dst.draw_mut(
                                                            GuiInValue::Edit(GuiInValueEditParams {
                                                                name: &window_title,
                                                                choice_case: ValueUsageContext::TfmStepAuxDst.into(),
                                                                allow_interval_edit: dst
                                                                    .port_user_defined_remapping_allowed(),
                                                                slider_log_scale: false,
                                                                gui_common_ctx: &gui_in.1,
                                                            }),
                                                            ui,
                                                        ) {
                                                            gui_out_mut.replace(out);
                                                        };
                                                    }
                                                }
                                                ScriptAuxKind::Transformation => {
                                                    if let Some(tfm) = self.aux_transformations.get_mut(name) {
                                                        ui.push_id(idx, |ui| {
                                                            ui.vertical(|ui| {
                                                                if let Some(out) = tfm.draw_mut(gui_in.1, ui) {
                                                                    gui_out_mut.replace(out);
                                                                };
                                                            });
                                                        });
                                                    }
                                                }
                                            });
                                        });
                                    });
                                }
                            });
                            GuiAction::None
                        });

                    aux_data_opt_windowed.show(ui);
                });
            };

            // -----------------------------------------------
            draw_aux_data_ui(ScriptAuxKind::Source, true);
            draw_aux_data_ui(ScriptAuxKind::Destination, true);
            draw_aux_data_ui(ScriptAuxKind::Transformation, true);
        });

        ui.add_space(5.0);
        let mut use_custom_interval = self.output_interval.is_some();
        changed_settings_simple |= ui
            .checkbox(&mut use_custom_interval, "Custom output interval")
            .on_hover_text(self.output_interval_doc_str())
            .changed();
        if use_custom_interval {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                if self.output_interval.is_none() {
                    self.output_interval = Some(self.common_state_ref().get_in_interval());
                    changed_settings_simple = true;
                }
                let relativity = self.common_state_ref().get_out_relativity();
                if let Some(interval) = &mut self.output_interval {
                    use crate::hid_device::HID_AXIS_MAX_INTERVAL_INT;

                    changed_settings_simple |= interval.draw_mut(
                        GuiInInterval::Edit {
                            max_range: HID_AXIS_MAX_INTERVAL_INT.cast::<_>().unwrap().make_range_inclusive(),
                            from_label: "",
                            to_label: "",
                            sanitize_and_sort: true,
                            truncate: false,
                            relativity,
                        },
                        ui,
                    );
                }
            });
        } else {
            self.output_interval = None;
        }

        ui.add_space(5.0);
        let mut use_custom_relativity = self.output_relativity.is_some();
        changed_settings_simple |= ui
            .checkbox(&mut use_custom_relativity, "Custom output relativity")
            .on_hover_text(self.output_relativity_doc_str())
            .changed();
        if use_custom_relativity {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                if self.output_relativity.is_none() {
                    self.output_relativity = Some(Relativity::Abs);
                    changed_settings_simple = true;
                }
                if let Some(rel) = &mut self.output_relativity {
                    changed_settings_simple |= ui.radio_value(rel, Relativity::Abs, "Absolute").changed();
                    ui.add_space(5.0);
                    changed_settings_simple |= ui.radio_value(rel, Relativity::Rel, "Relative").changed();
                }
            });
        } else {
            self.output_relativity = None;
        }

        if changed_script {
            self.edit_epoch += 1;
            gui_out = Some(GuiCmd::ConfigChangeSimple)
        } else if changed_settings_general {
            gui_out = Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize))
        } else if changed_settings_simple {
            gui_out = Some(GuiCmd::ConfigChangeSimple)
        }

        gui_out
    }
}

impl<'s> DrawEgui<'s> for Vec<TfmSeqCfg> {
    type In = GuiInCommon<'s>;
    type Out = Option<GuiCmd>;
    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        for (tfm_idx, tfm_seq) in self.iter_mut().enumerate() {
            ui.add_space(5.0);
            let ch = CollapsingHeader::new(format!("Aux transformation #{} ({:.80}...)", tfm_idx, *tfm_seq.desc))
                .id_salt(tfm_idx);
            gui_out = gui_out.or(ch
                .show(ui, |ui| ui.group(|ui| tfm_seq.draw_mut(gui_in, ui)).inner)
                .body_returned
                .unwrap_or_default());
            ui.add_space(5.0);
        }
        ui.add_space(5.0);
        if ui.button("Add transformation sequence").clicked() {
            self.push(TfmSeqCfg::default());
            gui_out = Some(GuiCmd::ConfigChangeSimple);
        }
        gui_out
    }
}

impl<'s> DrawEgui<'s> for DescriptionCfg {
    type In = GuiInKinds;
    type Out = Option<GuiCmd>;
    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        match gui_in {
            GuiInKinds::Edit => {
                gui_out = bool_to_simple_change_gui_cmd(
                    ui.add(
                        egui::TextEdit::multiline(&mut self.0)
                            .font(egui::TextStyle::Monospace)
                            .interactive(true)
                            // .background_color(Color32::DARK_BLUE)
                            // .text_color(Color32::GREEN)
                            .desired_width(f32::INFINITY)
                            .hint_text("Create description"),
                    )
                    .changed(),
                )
            }
            GuiInKinds::Display => {
                ui.label(format!("Description: {}", self.0));
            }
        };
        gui_out
    }
}
