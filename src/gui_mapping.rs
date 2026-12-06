use crate::config::{MORE_DEBUG, WithSelfSanitize};
use crate::gui_common::{
    DrawEgui, GuiAction, GuiCmd, GuiDndJobMoveTfmStep, OptionallyWindowed, bool_to_simple_change_gui_cmd,
    clear_clipping_indicators_cache, clear_dynamic_targets_cache, collect_and_cache_dyn_dsts,
    collect_and_cache_dyn_srcs, draw_button_to_window, draw_collapsing_ui, draw_dyn_value_refs_list,
};
use crate::gui_transform_step::GuiInCommon;
use crate::gui_value::{GuiInValue, GuiInValueEditParams};
use crate::mapping::MappingEngineCmd;

use strum::IntoEnumIterator;

use crate::schemas_common::WithRuntimeId;
use crate::schemas_mapping::{Mapping, MappingTriggerPredicate};
use crate::schemas_transform::TfmCfgDuplicateTreeWithNewState;
use crate::schemas_transform::{TfmSeqCfg, TfmStepCfg};
use crate::schemas_value::{DynValueRefs, ValueDsts};
use crate::schemas_value_port::ValuePortIface;
use std::any::Any;
use std::sync::atomic::Ordering::Relaxed;

use egui::epaint::CornerRadiusF32;
use egui::scroll_area::ScrollSource;
use egui::{Frame, Shadow, TextEdit};
use unchecked_refcell::UncheckedRefCell;
// -------------------------------

#[derive(Clone, Copy, Debug)]
pub(crate) enum ValueUsageContext {
    MappingSrc,
    MappingDst,
    TfmStepAuxSrc,
    TfmStepAuxDst,
    TfmStepAuxXrc,
}

impl ValueUsageContext {
    pub(crate) fn is_dst(&self) -> bool {
        match self {
            Self::MappingDst => true,
            Self::TfmStepAuxDst => true,
            Self::MappingSrc => false,
            Self::TfmStepAuxSrc => false,
            Self::TfmStepAuxXrc => true,
        }
    }
    pub(crate) fn is_src(&self) -> bool {
        match self {
            Self::MappingDst => false,
            Self::TfmStepAuxDst => false,
            Self::MappingSrc => true,
            Self::TfmStepAuxSrc => true,
            Self::TfmStepAuxXrc => true,
        }
    }
}

impl<'s> DrawEgui<'s> for Mapping {
    type In = (usize, GuiInCommon<'s>);
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let _mapping_idx = gui_in.0;
        let gui_in_common = gui_in.1;
        let gui_style = gui_in.1.style;

        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;
        Frame::default()
            .inner_margin(0)
            .shadow(Shadow::default())
            .corner_radius(CornerRadiusF32::default().at_least(5.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            TextEdit::singleline(&mut self.name)
                                .desired_width(0.0)
                                .clip_text(false)
                                .hint_text("Enter mapping name..."),
                        )
                        .changed()
                    {
                        *gui_out_mut = bool_to_simple_change_gui_cmd(true);
                    };

                    ui.separator();

                    ui.collapsing("Autorun", |ui| {
                        ui.horizontal(|ui| {
                            if self.autorun
                                .draw_mut("Run on base tick (including when no user input)", ui).is_some() {
                                *gui_out_mut = Some(GuiCmd::MappingChange(MappingEngineCmd::UpdateMappingRouterBaseTickOnly));
                            }
                            ui.separator();
                            if *self.autorun {
                                let shadowing_hint = "Running on base tick can be automatically shadowed (temporarily disabled) \
                                    if another mapping having same main destination but not requiring base tick gets user input. \
                                    This allows such mappings being configured for the same destination and be used alternatively in sequence. \
                                    NB: current implementation is limited to above scenario only and applies to main mapping destination port."
                                    /* TODO: shadowing. When fully supported this will work for any destination mentioned in a mapping.*/;
                                ui.label("Shadowing: ").on_hover_text(shadowing_hint);
                                #[allow(clippy::single_match)]
                                match &self.dst.port_inner_ref() {
                                    ValueDsts::Dynamic(DynValueRefs::DeviceControlMatcher(d)) =>
                                    if d.control_matcher.get_base_tick_enabled_flag().load(Relaxed) {
                                        ui.label("not shadowed").on_hover_text(shadowing_hint);
                                    } else { ui.label("shadowed").on_hover_text(shadowing_hint); },
                                    _ => { ui.label("unapplicable").on_hover_text(shadowing_hint); },
                                }
                            }
                        });
                    });

                    // ui.horizontal(|ui| {
                    // });
                });
                ui.separator();
                // ----------------------------------
                ui.horizontal(|ui| {
                    self.src.draw_mut(GuiInValue::Edit(GuiInValueEditParams {
                        allow_interval_edit: true,
                        slider_log_scale: false,
                        name: "Choose main mapping source",
                        choice_case: ValueUsageContext::MappingSrc.into(),
                        gui_common_ctx: &gui_in_common,
                    }), ui).inspect(|out| *gui_out_mut = Some(out.clone()));
                });
                if let Ok(srcs) = collect_and_cache_dyn_srcs(ui, &self.transformation).try_lock()
                    && !srcs.is_empty() {
                    ui.separator();
                    draw_dyn_value_refs_list(ui, srcs.as_slice(), "in-pipeline dynamic sources");
                }
                ui.separator();
                ui.horizontal(|ui| {
                    self.dst.draw_mut(GuiInValue::Edit(GuiInValueEditParams {
                        allow_interval_edit: true,
                        slider_log_scale: false,
                        name: "Choose main mapping destination",
                        choice_case: ValueUsageContext::MappingDst.into(),
                        gui_common_ctx: &gui_in_common,
                    }), ui).inspect(|out| *gui_out_mut = Some(out.clone()));
                });
                let dsts = collect_and_cache_dyn_dsts(ui, &self.transformation);
                if let Ok(dsts) = dsts.try_lock() && !dsts.is_empty() {
                    ui.separator();
                    draw_dyn_value_refs_list(ui, &dsts, "in-pipeline dynamic destinations");
                }
                ui.separator();
                ui.collapsing(
                    gui_style.tfm_big_title_decorate(egui::RichText::new("Transformation")),
                    |ui| {
                        self.transformation
                            .draw_mut(gui_in_common, ui)
                            .inspect(|out| *gui_out_mut = Some(out.clone()))
                    },
                );
                ui.separator();
            });

        if gui_out.is_some() {
            clear_clipping_indicators_cache(ui);
            clear_dynamic_targets_cache(ui);
            self.sanitize_inplace(());
        }

        gui_out
    }
}

// -------------------------------------

impl crate::gui_main::GuiMain {
    pub(crate) fn draw_mappings_editor_gui(&mut self, ui: &mut egui::Ui) {
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;

        let open_mapping_editor_window_text = egui_phosphor::regular::TERMINAL_WINDOW;
        let open_mapping_editor_window_text_placeholder = "< ... >";
        let open_mapping_editor_window_tooltip = "Open mapping editor window";

        draw_collapsing_ui(
            ui,
            Some("Mappings list"),
            Some(&format!(
                "{} Mappings list (total: {}) ",
                egui_phosphor::bold::LIST,
                self.cfg.mappings.len(),
            )),
            |ui| {
                ui.horizontal(|ui| {
                    if self.cfg.mappings.iter().any(|v| *v.enabled)
                        && ui
                            .button(egui_phosphor::bold::STOP_CIRCLE.to_string())
                            .on_hover_text("Disable all mappings")
                            .clicked()
                    {
                        for m in &mut *self.cfg.mappings {
                            *m.enabled = false;
                            *gui_out_mut = Some(GuiCmd::MappingChange(MappingEngineCmd::UpdateMappingRouter));
                        }
                    };
                    if !self.cfg.mappings.iter().all(|v| *v.enabled)
                        && ui
                            .button(egui_phosphor::bold::PLAY.to_string())
                            .on_hover_text("Enable all mappings")
                            .clicked()
                    {
                        for m in &mut *self.cfg.mappings {
                            *m.enabled = true;
                            *gui_out_mut = Some(GuiCmd::MappingChange(MappingEngineCmd::UpdateMappingRouter));
                        }
                    };

                    ui.separator();
                    if ui
                        .button(egui_phosphor::bold::PLUS.to_string())
                        .on_hover_text("Create new mapping")
                        .clicked()
                    {
                        self.submit_post_draw_cmd(GuiCmd::ConfigChangeSimple);
                        self.cfg.mappings.push(Mapping::default());
                        self.update_cfg_yaml();
                    };
                });
            },
        )
        .body(|ui| {
            for (mapping_idx, mapping) in &mut self.cfg.mappings.iter_mut().enumerate() {
                ui.separator();
                ui.push_id(mapping_idx, |ui| {
                    ui.horizontal(|ui| {
                        {
                            let (label, on_hover_text) = if *mapping.enabled {
                                (egui_phosphor::bold::STOP_CIRCLE.to_string(), "Disable")
                            } else {
                                (egui_phosphor::bold::PLAY.to_string(), "Enable")
                            };

                            let window_title = format!("Editing mapping {}", mapping.name);
                            if self.gui_tab_mappings_current_opened_mapping_idx != mapping_idx {
                                if draw_button_to_window(
                                    &window_title,
                                    egui::Id::unique("window").with(mapping.get_id()),
                                    open_mapping_editor_window_text,
                                    open_mapping_editor_window_tooltip,
                                    open_mapping_editor_window_text_placeholder,
                                    ui,
                                    |ui| {
                                        egui::ScrollArea::vertical()
                                            .scroll_source(ScrollSource::ALL)
                                            .show(ui, |ui| {
                                                mapping
                                                    .draw_mut(
                                                        (
                                                            self.gui_tab_mappings_current_opened_mapping_idx,
                                                            GuiInCommon {
                                                                graph_states: &self.telemetry_graphs,
                                                                cfg_devices: &self.cfg.devices,
                                                                cfg_variables: &self.cfg.variables,
                                                                transient_script_aux_edits: &self
                                                                    .transient_states_script_aux_edit,
                                                                hier: &UncheckedRefCell::new(Vec::new()),
                                                                style: &self.style,
                                                                mode: &self.cfg.global.mode,
                                                            },
                                                        ),
                                                        ui,
                                                    )
                                                    .inspect(|out| *gui_out_mut = Some(out.clone()));
                                            });
                                    },
                                ) {
                                    self.gui_tab_mappings_windowed_mappings.insert(mapping_idx);
                                }
                                // else {
                                //     self.gui_tab_mappings_windowed_mappings.remove(&mapping_idx);
                                // };
                            } else {
                                self.gui_tab_mappings_windowed_mappings.remove(&mapping_idx);
                                if ui.button(open_mapping_editor_window_text).clicked() {
                                    ui.data_mut(|d| {
                                        d.insert_persisted(egui::Id::unique("window").with(mapping.get_id()), true)
                                    });
                                    self.gui_tab_mappings_current_opened_mapping_idx = usize::MAX;
                                };
                                // ui.horizontal(|ui| {
                                //     ui.separator();
                                // });
                            }

                            ui.separator();

                            if ui.button(label).on_hover_text(on_hover_text).clicked() {
                                *mapping.enabled = !*mapping.enabled;
                                *gui_out_mut = Some(GuiCmd::MappingChange(MappingEngineCmd::UpdateMappingRouter));
                            }
                        }

                        ui.separator();

                        if ui
                            .selectable_value(
                                &mut self.gui_tab_mappings_current_opened_mapping_idx,
                                mapping_idx,
                                format!(
                                    "({mapping_idx}) {} {}",
                                    mapping.name,
                                    egui_phosphor::bold::DOTS_SIX_VERTICAL,
                                ),
                            )
                            .changed()
                        {
                            ui.request_discard("");
                            return;
                        };

                        ui.separator();

                        if ui
                            .button(egui_phosphor::bold::TRASH.to_string())
                            .on_hover_text("Remove mapping")
                            .clicked()
                        {
                            *gui_out_mut = Some(GuiCmd::LocalItemRemove(mapping_idx));
                        }
                    });
                });
            }
            ui.separator();
        });

        if !self
            .gui_tab_mappings_windowed_mappings
            .contains(&self.gui_tab_mappings_current_opened_mapping_idx)
        {
            ui.separator();
            if self.cfg.mappings.len() > self.gui_tab_mappings_current_opened_mapping_idx {
                let mapping = &mut self.cfg.mappings[self.gui_tab_mappings_current_opened_mapping_idx];
                ui.group(|ui| {
                    ui.push_id("mapping editor", |ui| {
                        mapping
                            .draw_mut(
                                (
                                    self.gui_tab_mappings_current_opened_mapping_idx,
                                    GuiInCommon {
                                        graph_states: &self.telemetry_graphs,
                                        cfg_devices: &self.cfg.devices,
                                        cfg_variables: &self.cfg.variables,
                                        transient_script_aux_edits: &self.transient_states_script_aux_edit,
                                        hier: &UncheckedRefCell::new(Vec::new()),
                                        style: &self.style,
                                        mode: &self.cfg.global.mode,
                                    },
                                ),
                                ui,
                            )
                            .inspect(|out| *gui_out_mut = Some(out.clone()));
                    })
                });
            }

            // if let Some(cmd) = &gui_out_mut {
            //     dbg!(cmd);
            // }

            if let Some(GuiCmd::LocalItemRemove(mapping_idx_to_remove)) = *gui_out_mut {
                self.cfg.mappings.remove(mapping_idx_to_remove);
                *gui_out_mut = Some(GuiCmd::MappingChange(MappingEngineCmd::UpdateMappingRouter))
            }

            if let Some(cmd) = gui_out {
                // dbg!(&cmd);
                self.submit_post_draw_cmd(cmd);
            }
        }
    }
}

#[allow(non_camel_case_types)]
pub(crate) struct DndJobMoveTfmStep_Visitor {
    pub(crate) dnd_job: GuiDndJobMoveTfmStep,
    pub(crate) dropped_tfm_step: Option<TfmStepCfg>,
}

impl traversable::VisitorMut for DndJobMoveTfmStep_Visitor {
    type Break = ();

    #[allow(clippy::all)]
    fn enter_mut(&mut self, node: &mut dyn Any) -> std::ops::ControlFlow<Self::Break> {
        if let Some(tfm_seq) = node.downcast_mut::<TfmSeqCfg>() {
            if MORE_DEBUG {
                dbg!(format!("Drag and drop: visiting tfm step id {}", tfm_seq.id));
            }
            if self.dropped_tfm_step.is_none() {
                if let Some(found) = tfm_seq
                    .steps
                    .iter()
                    .enumerate()
                    .find(|&(_, step)| step.get_id() == self.dnd_job.src_obj_runtime_id)
                {
                    if MORE_DEBUG {
                        dbg!("Drag and drop: found object to drag.");
                        dbg!(found);
                    }
                    if self.dnd_job.do_copy {
                        self.dropped_tfm_step = Some(found.1.clone().duplicate_tree_with_new_state());
                    } else {
                        self.dropped_tfm_step = Some(found.1.clone());

                        if self.dnd_job.dst_idx_opt.unwrap() != usize::MAX
                            && self.dnd_job.dst_container_id_opt.unwrap() == self.dnd_job.src_container_id
                            && self.dnd_job.dst_idx_opt.unwrap() > found.0
                        {
                            self.dnd_job.dst_idx_opt = Some(self.dnd_job.dst_idx_opt.unwrap() - 1);
                            debug_assert!(self.dnd_job.dst_idx_opt.unwrap() < tfm_seq.steps.len());
                        }

                        tfm_seq
                            .steps
                            .retain_mut(|step| step.get_id() != self.dnd_job.src_obj_runtime_id);

                        tfm_seq.recompute_metadata_and_sanitize_recursive(None);
                    }
                }
            } else if tfm_seq.id == self.dnd_job.dst_container_id_opt.unwrap() {
                //if MORE_DEBUG {
                // dbg!("Drag and drop: inserting!");
                //}

                if self.dnd_job.dst_idx_opt.unwrap() == usize::MAX {
                    tfm_seq.steps.push(self.dropped_tfm_step.as_ref().unwrap().clone());
                    tfm_seq.steps.len() - 1
                } else {
                    tfm_seq.steps.insert(
                        self.dnd_job.dst_idx_opt.unwrap(),
                        self.dropped_tfm_step.as_ref().unwrap().clone(),
                    );
                    self.dnd_job.dst_idx_opt.unwrap()
                };

                tfm_seq.recompute_metadata_and_sanitize_recursive(None);
                return std::ops::ControlFlow::Break(());
            }
        }
        std::ops::ControlFlow::Continue(())
    }
}

// --------------------------
//
impl MappingTriggerPredicate {
    const fn variant_button_text_ref(&self) -> &'static str {
        match self {
            MappingTriggerPredicate::Always => "Yes, run this mapping on every value update",
            MappingTriggerPredicate::Never => "No, do not run this mapping on value update",
            MappingTriggerPredicate::Conditionally___(..) => "Conditionally trigger mapping based on custom predicate",
        }
    }

    const fn variant_description_ref(&self) -> &'static str {
        match self {
            MappingTriggerPredicate::Always => "Triggers mapping whenever value is updated.",
            MappingTriggerPredicate::Never => "Does not trigger mapping on value update.",
            MappingTriggerPredicate::Conditionally___(..) => {
                "Conditionally triggers mapping based on custom predicate \
            evaluated on value update or every base tick, if configured."
            }
        }
    }
}

impl<'s> DrawEgui<'s> for MappingTriggerPredicate {
    type In = GuiInValue<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, mut gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;

        match gui_in {
            GuiInValue::Edit(params) => {
                ui.push_id(self as *mut _, |ui| {
                    let button_icon = match self {
                        MappingTriggerPredicate::Always => egui_phosphor::regular::BICYCLE,
                        MappingTriggerPredicate::Never => egui_phosphor::regular::BINOCULARS,
                        MappingTriggerPredicate::Conditionally___(..) => egui_phosphor::regular::CIRCLE_WAVY_QUESTION,
                    };

                    let button_on_hover = self.variant_description_ref();

                    OptionallyWindowed::new(ui.scope_id().with("mapping trigger"))
                        .with_title("Triggers mapping?")
                        .with_initial_trigger_ui(|ui| {
                            if ui
                                .button(egui::RichText::new(button_icon).size(16.0))
                                .on_hover_text(button_on_hover)
                                .clicked()
                            {
                                GuiAction::WindowOpen
                            } else {
                                GuiAction::None
                            }
                        })
                        .with_window_ui(|ui| {
                            ui.separator();
                            ui.label(
                                "Does value update in the source of this value port result \
                            in mapping execution?",
                            );

                            ui.separator();
                            for variant in Self::iter() {
                                if variant.is_custom() {
                                    continue; // TODO: not supported yet.
                                }

                                if ui
                                    .selectable_label(
                                        std::mem::discriminant(self) == std::mem::discriminant(&variant),
                                        variant.variant_button_text_ref(),
                                    )
                                    .on_hover_text(variant.variant_description_ref())
                                    .clicked()
                                {
                                    *self = variant;
                                    gui_out = Some(GuiCmd::MappingChange(MappingEngineCmd::UpdateMappingRouter));

                                    if !self.is_custom() {
                                        return GuiAction::WindowClose;
                                    }
                                };
                            }

                            if let Self::Conditionally___(custom_predicate_port) = self {
                                ui.vertical(|ui| {
                                    gui_in.set_value_choice_ctx(Some(ValueUsageContext::TfmStepAuxSrc));
                                    if let Some(out) = custom_predicate_port.draw_mut(*params.gui_common_ctx, ui) {
                                        gui_out = Some(out);
                                    }
                                });
                            }

                            GuiAction::None
                        })
                        .show(ui);
                });
            }
            GuiInValue::Display { .. } => {}
        }

        gui_out
    }
}
