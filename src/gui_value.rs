use crate::gui_common::WithChangedManually;
use std::ops::RangeInclusive;

use eframe::egui;
use eframe::emath::Numeric;
use egui::scroll_area::ScrollSource;

use crate::config::WithSelfSanitize;
use crate::gui_common::{GuiCmd, bool_to_simple_change_gui_cmd, draw_button_to_window};
use crate::gui_transform_step::GuiInCommon;
use crate::hid_device::HID_AXIS_MAX_INTERVAL_INT;
use crate::mapping::MappingEngineCmd;
use crate::num_interval::NumIntervalValue;
use crate::relativity::Relativity;

use crate::schemas_common::{WithRuntimeId, WithWritebackShadowing};
use crate::schemas_mapping::{MappingTriggerPredicate, WithMappingTriggerPredicateMut};
use crate::schemas_value::{AutoOrManual, ValueXrcs, WithNumIntervalSettable};
use crate::schemas_value::{ValueEndpointIface, WithNumericValueSettable};

use crate::schemas_value_port::{
    PortRemapPolicy, PortSanPolicy, SanPolicyNone, SanPolicyUseFromPortInner, TfmPolicyDefaultChoice, TfmPolicyIface,
    ValuePort, ValuePortIface, WithNumericValueSanitizerStatic,
};

use crate::{
    base_num::BaseNumT,
    device_and_device_manager::WithDeviceClassification,
    gui_common::{DrawEgui, GuiInKinds},
    gui_mapping::ValueUsageContext,
    num_interval::NumInterval,
    schemas_cfg::{DevicesCfgNew, VariablesCfg},
    schemas_control_matcher::ControlMatchers,
    schemas_hid::HidDeviceCfg,
    schemas_value::{
        DeviceControlMatcherRef, DynValueRefs, ValueDsts, ValueSrcs, ValueTargets, VariableCfg, WithLastKnownIO,
        WithNumInterval, WithNumIntervalMut, WithNumericValue, WithRelativity,
    },
};

// -------------------

pub(crate) const VALUE_SLIDER_FIXED_DECIMALS: usize = 4;
pub(crate) const VALUE_RANGE_MAX_DECIMALS: usize = 4;
pub(crate) fn value_slider_custom_formatter(value: f64, _: std::ops::RangeInclusive<usize>) -> String {
    format!("{value:+011.4}")
}

// -------------------

#[derive(Clone, Copy)]
pub(crate) struct GuiInValueEditParams<'s> {
    pub(crate) name: &'s str,
    pub(crate) choice_case: Option<ValueUsageContext>,
    pub(crate) allow_interval_edit: bool,
    pub(crate) slider_log_scale: bool,
    pub(crate) gui_common_ctx: &'s GuiInCommon<'s>,
}

#[derive(Clone, Copy)]
pub(crate) enum GuiInValue<'s> {
    Edit(GuiInValueEditParams<'s>),
    Display {
        #[allow(unused)]
        usage_context: ValueUsageContext,
    },
}

impl<'s> GuiInValue<'s> {
    pub(crate) fn set_value_choice_ctx(&mut self, usage_ctx: Option<ValueUsageContext>) {
        if let Self::Edit(params) = self {
            params.choice_case = usage_ctx;
        }
    }

    pub(crate) fn _common_ref(&self) -> Option<&'_ GuiInCommon<'_>> {
        match self {
            GuiInValue::Edit(params) => Some(params.gui_common_ctx),
            GuiInValue::Display { .. } => None,
        }
    }
}

// -------------------------------------

impl<'s> DrawEgui<'s> for DynValueRefs {
    type In = GuiInValue<'s>;
    type Out = bool;

    fn draw_mut(&mut self, _gui_in: Self::In, _ui: &mut egui::Ui) -> Self::Out {
        false
    }

    fn draw_ref(&self, _gui_in: Self::In, ui: &mut egui::Ui) {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => {
                ui.label(
                    egui::RichText::new(format!(
                        "dev: {} / ctl: {} (range: {}, {:?}, {:08.2}) mode: {}",
                        d.device_matcher_key,
                        d.control_matcher_key,
                        d.control_matcher.get_interval(),
                        d.control_matcher.get_relativity(),
                        d.control_matcher.get_last_known_io(),
                        if d.triggers_mapping.is_always_off() {
                            "(observing: does not drive mapping)"
                        } else {
                            "(active: drives mapping)"
                        }
                    ))
                    .size(12.0)
                    .monospace()
                    .strong(),
                );
            }
            DynValueRefs::Variable(v) => {
                ui.label(
                    egui::RichText::new(format!(
                        "var: {} (range: {}, {:?}, {:08.2})",
                        v.variable_key,
                        v.variable.get_interval(),
                        v.variable.get_relativity(),
                        v.variable.get_numeric_value()
                    ))
                    .size(12.0)
                    .monospace()
                    .strong(),
                );
            }
        }
    }
}

// ----------------

pub(crate) enum GuiInInterval<'s, NumT: eframe::emath::Numeric> {
    Edit {
        max_range: RangeInclusive<NumT>,
        relativity: Relativity,
        from_label: &'s str,
        to_label: &'s str,
        sanitize_and_sort: bool,
        #[allow(unused)]
        truncate: bool,
    },
    Display,
}

impl<'s, T> DrawEgui<'s> for NumInterval<T>
where
    T: NumIntervalValue + eframe::emath::Numeric + std::ops::Neg<Output = T>,
{
    type In = GuiInInterval<'s, T>;
    type Out = bool;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;
        match gui_in {
            GuiInInterval::Edit {
                max_range,
                from_label,
                to_label,
                sanitize_and_sort,
                truncate: _,
                relativity,
            } => {
                if !from_label.is_empty() {
                    ui.label(from_label);
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut self.from)
                            .range(max_range.clone())
                            .max_decimals(VALUE_RANGE_MAX_DECIMALS),
                    )
                    .changed()
                {
                    changed |= true;
                    if relativity.is_relative() {
                        self.to = -self.from;
                    }
                };
                ui.label(",");
                if !to_label.is_empty() {
                    ui.label(to_label);
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut self.to)
                            .range(max_range.clone())
                            .max_decimals(VALUE_RANGE_MAX_DECIMALS),
                    )
                    .changed()
                {
                    changed |= true;
                    if relativity.is_relative() {
                        self.from = -self.to;
                    }
                };

                if sanitize_and_sort {
                    *self = self.sanitize_and_sort();
                }

                // if truncate {
                //     *self = self.trunc();
                // }
            }
            GuiInInterval::Display => {
                ui.label(format!("{}", self));
            }
        };
        changed
    }
}

impl<'s, PortInnerT, SanPolicyT, RemapT, TfmT> DrawEgui<'s> for ValuePort<PortInnerT, SanPolicyT, RemapT, TfmT>
where
    PortInnerT: WithLastKnownIO<LastKnownIOValueT = BaseNumT>
        + for<'r> WithMappingTriggerPredicateMut<PredicateMutT<'r> = Option<&'r mut MappingTriggerPredicate>>,
    RemapT: PortRemapPolicy<PortInnerT::ValueT>,
    TfmT: TfmPolicyIface,
    SanPolicyT: PortSanPolicy<PortInnerT> + GuiSanInfo<PortInnerT>,
    PortInnerT: ValueEndpointIface + DrawEgui<'s, In = GuiInValue<'s>, Out = Option<GuiCmd>> + TfmPolicyDefaultChoice,
    NumInterval<<PortInnerT as WithNumericValue>::ValueT>:
        DrawEgui<'s, In = GuiInInterval<'s, <PortInnerT as WithNumericValue>::ValueT>, Out = bool>,
    BaseNumT: From<<PortInnerT as WithNumericValue>::ValueT>,
    <PortInnerT as WithNumericValue>::ValueT: From<BaseNumT> + eframe::emath::Numeric,
{
    type In = GuiInValue<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let gui_out = draw_egui_for_port::<SanPolicyT, Self>(self, gui_in, ui);
        if gui_out.is_some() {
            self.sanitize_inplace(());
        }
        gui_out
    }
}

fn get_new_value_target<'s>(gui_in: GuiInValue<'s>, ui: &mut egui::Ui) -> Option<ValueTargets> {
    if let GuiInValue::Edit(params) = gui_in
        && let Some(choice_case) = params.choice_case
        && let Some(target) = draw_value_choice_iface(
            choice_case,
            ui,
            params.name,
            params.name,
            params.gui_common_ctx.cfg_devices,
            params.gui_common_ctx.cfg_variables,
        )
    {
        target.into()
    } else {
        None
    }
}

trait GuiSanInfo<T: WithNumericValueSanitizerStatic> {
    fn draw_san_info<PortInnerT: WithNumericValueSanitizerStatic>(ui: &mut egui::Ui);
}

impl<T: WithNumericValueSanitizerStatic> GuiSanInfo<T> for SanPolicyUseFromPortInner {
    fn draw_san_info<PortInnerT: WithNumericValueSanitizerStatic>(ui: &mut egui::Ui) {
        ui.separator();
        ui.label(egui::RichText::new(egui_phosphor::bold::BROOM).size(14.0))
            .on_hover_text(PortInnerT::get_value_sanitizer_policy_doc_str());
    }
}

impl<T: WithNumericValueSanitizerStatic> GuiSanInfo<T> for SanPolicyNone {
    #[allow(unused)]
    fn draw_san_info<PortInnerT: WithNumericValueSanitizerStatic>(ui: &mut egui::Ui) {
        // ui.separator();
        // ui.label(egui::RichText::new(egui_phosphor::bold::FUNNEL_X).size(14.0))
        //     .on_hover_text(<Self as PortSanPolicy<T>>::san_policy_doc_str());
    }
}

fn draw_egui_for_port<'s, SanPolicyT, PortT>(
    port: &mut PortT,
    mut gui_in: GuiInValue<'s>,
    ui: &mut egui::Ui,
) -> Option<GuiCmd>
where
    PortT: ValuePortIface + WithLastKnownIO + WithRuntimeId,
    BaseNumT: From<<PortT as WithLastKnownIO>::LastKnownIOValueT>
        + From<<<PortT as ValuePortIface>::InnerT as WithNumericValue>::ValueT>,
    SanPolicyT: GuiSanInfo<<PortT as ValuePortIface>::InnerT>,
    <PortT as WithLastKnownIO>::LastKnownIOValueT: std::fmt::Display,
    <PortT as ValuePortIface>::InnerT: WithLastKnownIO<LastKnownIOValueT = BaseNumT>
        + ValueEndpointIface
        + DrawEgui<'s, In = GuiInValue<'s>, Out = Option<GuiCmd>>
        + for<'r> WithMappingTriggerPredicateMut<PredicateMutT<'r> = Option<&'r mut MappingTriggerPredicate>>,
    <<PortT as ValuePortIface>::InnerT as WithNumericValue>::ValueT: eframe::emath::Numeric + From<BaseNumT>,
    NumInterval<<<PortT as ValuePortIface>::InnerT as WithNumericValue>::ValueT>: DrawEgui<
            's,
            In = GuiInInterval<'s, <<PortT as ValuePortIface>::InnerT as WithNumericValue>::ValueT>,
            Out = bool,
        >,
{
    let mut gui_out = None;
    let gui_out_mut = &mut gui_out;

    match gui_in {
        GuiInValue::Edit(params) => {
            if let Some(new_target) = get_new_value_target(gui_in, ui) {
                *port.port_inner_mut() = new_target.into();
                return Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize));
            }

            gui_in.set_value_choice_ctx(None);

            let draw_interval_reset_ui = |port: &mut PortT, ui: &mut egui::Ui| -> Option<GuiCmd> {
                if port.port_user_defined_remapping_allowed() || port.port_get_remap_interval().is_none() {
                    let interval = port
                        .port_get_remap_interval()
                        .unwrap_or(port.port_inner_ref().get_interval());
                    let default_inner_interval = port.port_get_default_interval_from_inner().cast().unwrap();
                    if interval == default_inner_interval {
                        ui.label("(default range)");
                    } else if ui
                        .button(egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE)
                        .on_hover_text(format!("reset to {default_inner_interval}"))
                        .clicked()
                    {
                        if port.port_inner_ref().value_is_static() && port.port_inner_ref().value_is_src() {
                            port.port_inner_mut().set_interval(default_inner_interval);
                        } else {
                            port.port_set_remap_interval(default_inner_interval);
                        }
                        return Some(GuiCmd::ConfigChangeSimple);
                    }
                }
                return None;
            };

            if port.port_inner_ref().value_is_static() {
                SanPolicyT::draw_san_info::<<PortT as ValuePortIface>::InnerT>(ui);
                ui.separator();
                if let Some(out) = port.port_inner_mut().draw_mut(gui_in, ui) {
                    gui_out_mut.replace(out);
                }
                if !port.port_inner_ref().value_is_void()
                    && let Some(out) = draw_interval_reset_ui(port, ui)
                {
                    gui_out_mut.replace(out);
                };
            } else {
                // --------------------------
                let is_xrc = port.port_inner_ref().value_is_xrc();
                if let Some(mapping_trigger) = port.port_inner_mut().triggers_mapping_pred_mut() {
                    ui.scope(|ui| {
                        if is_xrc {
                            ui.horizontal(|ui| {
                                ui.disable();
                                mapping_trigger.draw_mut(gui_in, ui)
                            })
                            .response
                            .on_hover_text("Destination-source (xrc) ports can not drive mappings execution");
                        } else if let Some(out) = mapping_trigger.draw_mut(gui_in, ui) {
                            *gui_out_mut = Some(out);
                        }
                    });
                }

                let mut draw_value_port_editor = |ui: &mut egui::Ui, port: &mut PortT| {
                    ui.separator();
                    if let Some(out) = ui.horizontal(|ui| port.port_inner_mut().draw_mut(gui_in, ui)).inner {
                        *gui_out_mut = Some(out);
                    };

                    if port.port_is_transformable() {
                        ui.separator();

                        if let Some(tfm) = port.port_transformation_mut() {
                            let mut remove_tfm = false;
                            ui.collapsing("Transformation", |ui| {
                                if let Some(out) = tfm.draw_mut(*params.gui_common_ctx, ui) {
                                    *gui_out_mut = Some(out);
                                }
                                ui.separator();
                                if ui.button("remove transformation").clicked() {
                                    remove_tfm = true;
                                }
                            });
                            if remove_tfm {
                                port.port_transformation_off();
                                *gui_out_mut = Some(GuiCmd::ConfigChangeSimple);
                            }
                        } else {
                            if ui.small_button("transform").clicked() {
                                port.port_transformation_on();
                                *gui_out_mut = Some(GuiCmd::ConfigChangeSimple);
                            }
                        }
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        if let Some(mut remap_to) = port.port_get_remap_interval() {
                            if port.port_user_defined_remapping_allowed() {
                                ui.label("Remap: ");
                                if remap_to.draw_mut(
                                    GuiInInterval::Edit {
                                        max_range: <<PortT as ValuePortIface>::InnerT as WithNumericValue>::ValueT::MIN
                                            ..=<<PortT as ValuePortIface>::InnerT as WithNumericValue>::ValueT::MAX,
                                        from_label: "",
                                        to_label: "",
                                        sanitize_and_sort: true,
                                        truncate: false,
                                        relativity: port.port_get_relativity(),
                                    },
                                    ui,
                                ) {
                                    port.port_set_remap_interval(remap_to);
                                    *gui_out_mut = Some(GuiCmd::ConfigChangeSimple);
                                };

                                if let Some(out) = draw_interval_reset_ui(port, ui) {
                                    gui_out_mut.replace(out);
                                };

                                if ui
                                    .button(egui::RichText::new(egui_phosphor::bold::TRASH).size(14.0))
                                    .on_hover_text("Turn remapping Off")
                                    .clicked()
                                {
                                    port.port_set_remap_off();
                                    *gui_out_mut = Some(GuiCmd::ConfigChangeSimple);
                                }
                            } else {
                                ui.label(format!("Port-enforced remapping range: {remap_to}",));
                            }
                        } else if port.port_user_defined_remapping_allowed()
                            && ui.button("remap").on_hover_text("Turn remapping On").clicked()
                        {
                            port.port_set_remap_from_inner_default();
                            *gui_out_mut = Some(GuiCmd::ConfigChangeSimple);
                        }
                    });
                };

                //---------------------------
                let draw_clipping_indicator = |ui: &mut egui::Ui, port: &mut PortT| {
                    crate::gui_common::with_clipping_indicator_state(
                        ui,
                        ui.scope_id().with(port as *mut PortT),
                        port.port_inner_ref().get_interval().cast::<BaseNumT>().unwrap(),
                        |ui, ci| {
                            ci.update(port.port_inner_ref().get_last_known_io().into(), None);
                            ci.ui(ui);
                        },
                    );
                    // ui.label("...").on_hover_ui(|ui| {
                    // ui.set_min_width(200.0);
                    ui.label(
                        egui::RichText::new(
                            if port.port_inner_ref().value_is_dst()
                                || port.port_get_remap_interval().is_some()
                                || port.port_transformation_ref().is_some()
                            {
                                format!(
                                    "Last I/O: Port({:+011.4}), Target({:+011.4})",
                                    port.get_last_known_io(),
                                    // port.port_inner_ref().value_identity(),
                                    port.port_inner_ref().get_last_known_io(),
                                )
                            } else {
                                format!("Last I/O: Port({:+011.4})", port.get_last_known_io(),)
                            },
                        )
                        .monospace()
                        .size(10.0),
                    );
                    // });
                };

                // -------------------------
                let draw_shadowing_info = |ui: &mut egui::Ui, port: &mut PortT| {
                    if params.gui_common_ctx.exe_ctx_requires_base_tick
                        && port.port_inner_ref().value_is_dst()
                        && port.port_inner_ref().writeback_is_shadowed(true, *port.get_id())
                    {
                        ui.separator();
                        ui.label(
                            egui::RichText::new(egui_phosphor::regular::X_CIRCLE)
                                .size(18.0)
                                .color(egui::Color32::RED),
                        )
                        .on_hover_text("Writeback is shadowed on base tick due to concurrent active input");
                    }
                };

                // --------------------------
                if port.port_transformation_ref().is_none() && port.port_get_remap_interval().is_none() {
                    SanPolicyT::draw_san_info::<<PortT as ValuePortIface>::InnerT>(ui);
                    draw_value_port_editor(ui, port);
                    draw_clipping_indicator(ui, port);
                    draw_shadowing_info(ui, port);
                } else {
                    draw_button_to_window(
                        "Editing value port parameters",
                        ui.scope_id().with(port.get_id()),
                        egui::RichText::new(egui_phosphor::bold::GEAR_SIX).size(14.0),
                        "Edit value port remapping and transformation parameters",
                        "... editing ...",
                        ui,
                        |ui| draw_value_port_editor(ui, port),
                    );

                    SanPolicyT::draw_san_info::<<PortT as ValuePortIface>::InnerT>(ui);

                    ui.separator();

                    ui.label(
                        params
                            .gui_common_ctx
                            .style
                            .value_identity_decorate(egui::RichText::new(port.port_get_identity_str())),
                    );

                    ui.add(
                        egui::Slider::new(
                            &mut port.port_get_numeric_value(None::<&()>),
                            port.port_get_interval().make_range_inclusive(),
                        )
                        .custom_formatter(value_slider_custom_formatter),
                    )
                    .on_hover_ui_at_pointer(|ui| {
                        egui::ScrollArea::vertical()
                            .scroll_source(ScrollSource::ALL)
                            .min_scrolled_height(300.0)
                            .show(ui, |ui| {
                                ui.push_id("on hover editor", |ui| draw_value_port_editor(ui, port));
                            });
                    });

                    ui.separator();
                    port.port_get_relativity().draw_mut(GuiInKinds::Display, ui);
                    ui.separator();
                    port.port_get_interval().draw_mut(GuiInInterval::Display, ui);

                    draw_clipping_indicator(ui, port);
                    draw_shadowing_info(ui, port);
                }
            }
        }
        GuiInValue::Display { .. } => {}
    }

    gui_out
}

pub(crate) fn draw_egui_for_a_value<'s, ValueT>(
    this: &mut ValueT,
    gui_in: GuiInValue<'s>,
    ui: &mut egui::Ui,
) -> Option<GuiCmd>
where
    ValueT: 's,
    ValueT: ValueEndpointIface + From<ValueTargets>,
    NumInterval<<ValueT as WithNumericValue>::ValueT>:
        DrawEgui<'s, Out = bool, In = GuiInInterval<'s, <ValueT as WithNumericValue>::ValueT>>,
    <ValueT as WithNumericValue>::ValueT: eframe::emath::Numeric,
{
    match &gui_in {
        GuiInValue::Edit(params) => {
            let mut changed = false;

            if let Some(new_target) = get_new_value_target(gui_in, ui) {
                *this = new_target.into();
                return Some(GuiCmd::MappingChange(MappingEngineCmd::ReInitialize));
            }

            ui.label(
                params
                    .gui_common_ctx
                    .style
                    .value_identity_decorate(egui::RichText::new(this.value_identity())),
            );

            if this.value_is_void() {
                return None;
            }

            let mut value = this.get_numeric_value();

            let value_slider = ui.add(
                egui::Slider::new(&mut value, this.get_interval().make_range_inclusive())
                    .logarithmic(params.slider_log_scale)
                    .custom_formatter(value_slider_custom_formatter)
                    .fixed_decimals(VALUE_SLIDER_FIXED_DECIMALS),
            );

            if this.value_is_static() && value_slider.changed_manually() {
                changed = true;
                this.set_numeric_value(value);
            }

            // --
            ui.separator();
            this.get_relativity().draw_mut(GuiInKinds::Display, ui);
            ui.separator();

            if params.allow_interval_edit && this.value_is_static() {
                ui.label("[");
                let mut interval = this.get_interval();
                if interval.draw_mut(
                    GuiInInterval::Edit {
                        max_range: HID_AXIS_MAX_INTERVAL_INT.cast::<_>().unwrap().make_range_inclusive(),
                        from_label: "",
                        to_label: "",
                        sanitize_and_sort: true,
                        truncate: false,
                        relativity: this.get_relativity(),
                    },
                    ui,
                ) {
                    this.set_interval_manual(interval);
                    changed = true;
                }
                ui.label("]");
            } else {
                ui.label(format!("{}", this.get_interval()));
            }
            bool_to_simple_change_gui_cmd(changed)
        }
        GuiInValue::Display { .. } => {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Value: {}, Range: {}",
                        // self.get_port_identity_str(),
                        this.get_numeric_value(),
                        this.get_interval()
                    ))
                    .size(14.0)
                    .monospace()
                    .strong(),
                );
            });
            None
        }
    }
}

// -----------------------------
impl<'s> DrawEgui<'s> for ValueDsts {
    type In = GuiInValue<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        draw_egui_for_a_value(self, gui_in, ui)
    }
}

// -----------------------------
impl<'s> DrawEgui<'s> for ValueSrcs {
    type In = GuiInValue<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        draw_egui_for_a_value(self, gui_in, ui)
    }
}

// -----------------------------
impl<'s> DrawEgui<'s> for ValueXrcs {
    type In = GuiInValue<'s>;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        draw_egui_for_a_value(self, gui_in, ui)
    }
}

// -------------------------------------
impl<'s> DrawEgui<'s> for Relativity {
    type In = GuiInKinds;
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;
        match gui_in {
            GuiInKinds::Edit => {
                changed |= ui.selectable_value(self, Self::Abs, "Abs").changed();
                changed |= ui.selectable_value(self, Self::Rel, "Rel").changed();
            }
            GuiInKinds::Display => {
                ui.label(format!("{self:?}"));
            }
        };
        bool_to_simple_change_gui_cmd(changed)
    }
}

impl<'s> DrawEgui<'s> for VariableCfg {
    type In = GuiInKinds;
    type Out = bool; // Option<GuiCmd>;

    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;
        match gui_in {
            GuiInKinds::Edit => {
                ui.separator();
                changed |= self.relativity.draw_mut(GuiInKinds::Edit, ui).is_some();
                ui.separator();
                ui.label("Range: ");

                let relativity = self.get_relativity();
                changed |= self.interval_mut().draw_mut(
                    GuiInInterval::Edit {
                        max_range: HID_AXIS_MAX_INTERVAL_INT.cast::<_>().unwrap().make_range_inclusive(),
                        from_label: "From: ",
                        to_label: "To: ",
                        sanitize_and_sort: true,
                        truncate: false,
                        relativity,
                    },
                    ui,
                );

                ui.separator();
                ui.label(
                    egui::RichText::new(format!(" Value: {}", self.get_numeric_value(),))
                        .monospace()
                        .strong(),
                );
            }
            GuiInKinds::Display => {
                ui.horizontal(|ui| {
                    self.get_interval().draw_mut(GuiInInterval::Display, ui);
                    ui.separator();
                    self.get_relativity().draw_mut(GuiInKinds::Display, ui);
                    ui.separator();
                    let mut value = self.get_numeric_value();
                    match self.value {
                        AutoOrManual::Manual(_) => {
                            let slider = ui
                                .add(
                                    egui::Slider::new(&mut value, self.get_interval().make_range_inclusive())
                                        .logarithmic(false)
                                        .custom_formatter(value_slider_custom_formatter)
                                        .fixed_decimals(VALUE_SLIDER_FIXED_DECIMALS),
                                );

                            if slider.changed_manually() {
                                changed = true;
                                self.set_numeric_value(value);
                            }

                            ui.separator();
                            if ui
                                .button(egui_phosphor::bold::ROBOT.to_string())
                                .on_hover_text(
                                    "Convert to runtime variable (if clicked, will NOT be saved or restored from config)",
                                )
                                .clicked()
                            {
                                self.value = AutoOrManual::Auto((*self.value).clone());
                                changed = true;
                            }
                        }
                        AutoOrManual::Auto(_) => {
                            ui.label(egui::RichText::new(format!("{value:+11.4}")).monospace().strong());
                            if self.relativity.is_absolute() {
                                ui.separator();

                            if ui.button(egui_phosphor::bold::HAND_TAP.to_string())
                                .on_hover_text(
                                    "Convert to manually-set param (if clicked, WILL be saved and restored from config) \
                                    (WARNING: it can still be dynamically overridden from mappings)")
                                        .clicked() {
                                self.value = AutoOrManual::Manual((*self.value).clone());
                                changed = true;
                            }}
                        }
                    };
                });
            }
        }

        if changed {
            self.sanitize_inplace(Default::default());
        }

        changed
    }
}

// -------------------------------------

pub(crate) fn draw_value_choice_iface_window(
    choice_context: &ValueUsageContext,
    ui: &mut egui::Ui,
    cfg_devices: &DevicesCfgNew,
    cfg_variables: &VariablesCfg,
) -> Option<DynValueRefs> {
    let mut gui_out = None;
    let gui_out_mut = &mut gui_out;
    let (allow_special_ffb, allow_joysticks_or_gamepads, allow_midi, allow_mice_or_kbd, allow_vars) =
        match choice_context {
            ValueUsageContext::MappingSrc => (true, true, true, true, true),
            ValueUsageContext::MappingDst => (false, true, false, true, true),
            ValueUsageContext::TfmStepAuxSrc => (true, true, true, true, true),
            ValueUsageContext::TfmStepAuxDst => (false, true, false, true, true),
            ValueUsageContext::TfmStepAuxXrc => (false, true, false, true, true),
        };

    if allow_vars {
        ui.separator();
        egui::CollapsingHeader::new("Variables").show(ui, |ui| {
            for v in cfg_variables {
                ui.separator();
                if ui
                    .add(egui::Button::new(format!(" Variable {}", v.0)))
                    .on_hover_text(serde_saphyr::to_string(&v).expect("Can't serialize variable"))
                    .clicked()
                {
                    *gui_out_mut = Some(DynValueRefs::Variable(crate::schemas_value::VariableRef {
                        variable_key: v.0.clone(),
                        variable: v.1.clone(),
                        triggers_mapping: Default::default(),
                    }));
                };
            }
        });
    }
    ui.separator();
    egui::CollapsingHeader::new("Device control matchers").show(ui, |ui| {
        ui.separator();
        ui.label("Hint: hover to see control details, click to select.");
        ui.separator();

        fn choose_hid(
            ui: &mut egui::Ui,
            filter: impl FnMut(&(&String, &HidDeviceCfg)) -> bool,
            cfg_devices: &DevicesCfgNew,
        ) -> Option<DynValueRefs> {
            for dm in cfg_devices.hid.iter().filter(filter) {
                if let Some(choice) = egui::CollapsingHeader::new(dm.0)
                    .show(ui, |ui| {
                        for cm in &dm.1.controls {
                            ui.separator();
                            if ui
                                .add(egui::Button::new(format!("{}: ({})", cm.0, cm.0,)))
                                .on_hover_text(serde_saphyr::to_string(&cm.1).expect("Can't serialize device control"))
                                .clicked()
                            {
                                return Some(DynValueRefs::DeviceControlMatcher(DeviceControlMatcherRef {
                                    device_matcher_key: dm.0.to_string(),
                                    control_matcher_key: cm.0.to_string(),
                                    control_matcher: ControlMatchers::Hid(cm.1.clone()),
                                    triggers_mapping: Default::default(),
                                }));
                            };
                        }
                        None
                    })
                    .body_returned
                    .unwrap_or_default()
                {
                    return Some(choice);
                };
            }
            None
        }

        if allow_joysticks_or_gamepads || allow_special_ffb {
            ui.separator();
            if let Some(out) = egui::CollapsingHeader::new("Joysticks or gamepads control matchers")
                .show(ui, |ui| {
                    choose_hid(
                        ui,
                        |dm: &(&String, &HidDeviceCfg)| dm.1.is_a_joystick() || dm.1.is_a_gamepad(),
                        cfg_devices,
                    )
                })
                .body_returned
                .unwrap_or_default()
            {
                *gui_out_mut = Some(out);
            }
        }

        if allow_mice_or_kbd {
            ui.separator();
            if let Some(out) = egui::CollapsingHeader::new("Mice or keyboard control matchers")
                .show(ui, |ui| {
                    choose_hid(
                        ui,
                        |dm: &(&String, &HidDeviceCfg)| dm.1.is_a_mouse() || dm.1.is_a_keyboard(),
                        cfg_devices,
                    )
                })
                .body_returned
                .unwrap_or_default()
            {
                gui_out_mut.replace(out);
            };
        }

        #[cfg(feature = "midi")]
        if allow_midi {
            ui.separator();
            egui::CollapsingHeader::new("MIDI control matchers").show(ui, |ui| {
                ui.separator();
                for d in &cfg_devices.midi {
                    egui::CollapsingHeader::new(d.0).show(ui, |ui| {
                        for c in &d.1.controls {
                            ui.separator();
                            if ui
                                .add(egui::Button::new(format!("{}: ({})", c.0, c.0,)))
                                .on_hover_text(serde_saphyr::to_string(&c.1).expect("Can't serialize device control"))
                                .clicked()
                            {
                                *gui_out_mut = Some(DynValueRefs::DeviceControlMatcher(DeviceControlMatcherRef {
                                    device_matcher_key: d.0.to_string(),
                                    control_matcher_key: c.0.to_string(),
                                    control_matcher: ControlMatchers::Midi(c.1.clone()),
                                    triggers_mapping: Default::default(),
                                }));
                            };
                        }
                    });
                }
            });
        }
    });
    gui_out
}

pub(crate) fn draw_value_choice_iface(
    choice_context: ValueUsageContext,
    ui: &mut egui::Ui,
    egui_id_hashable: &str,
    window_title: &str,
    cfg_devices: &DevicesCfgNew,
    cfg_variables: &VariablesCfg,
) -> Option<ValueTargets> {
    let mut choice = None;
    ui.scope_builder(egui::UiBuilder::default(), |ui| {
        let egui_id_window_open = ui.auto_id_with(egui_id_hashable);
        let mut choose_ctl_window_opened = ui.data_mut(|d| d.get_temp(egui_id_window_open).unwrap_or(false));
        if choose_ctl_window_opened {
            ui.label("selecting...");
        } else if ui
            .button(egui_phosphor::regular::LIST_MAGNIFYING_GLASS.to_string())
            .on_hover_text(match choice_context {
                ValueUsageContext::MappingSrc => "Select main source",
                ValueUsageContext::MappingDst => "Select main destination",
                ValueUsageContext::TfmStepAuxSrc => "Select source",
                ValueUsageContext::TfmStepAuxDst => "Select destination",
                ValueUsageContext::TfmStepAuxXrc => "Select source-destination",
            })
            .clicked()
        {
            choose_ctl_window_opened = true;
        }
        if choose_ctl_window_opened {
            choice = egui::Window::new(window_title)
                .open(&mut choose_ctl_window_opened)
                .id(egui_id_window_open)
                .scroll([true, true])
                .show(ui.ctx(), |ui| {
                    egui::ScrollArea::vertical()
                        .scroll_source(ScrollSource::ALL)
                        .min_scrolled_height(400.0)
                        .show(ui, |ui| {
                            let mut static_value = None;
                            if choice_context.is_dst() {
                                if choice_context.is_src() {
                                    ui.separator();
                                    ui.collapsing("Sink (a local variable)", |ui| {
                                        ui.separator();
                                        if ui.button("Sink").clicked() {
                                            static_value = Some(ValueTargets::Xrc(ValueXrcs::Sink(Default::default())));
                                        }
                                    });
                                } else {
                                    ui.separator();
                                    ui.collapsing("Void", |ui| {
                                        ui.separator();
                                        if ui.button("Void").clicked() {
                                            static_value = Some(ValueTargets::Dst(ValueDsts::Void(None)));
                                        }
                                    });
                                }
                            } else {
                                ui.separator();
                                ui.collapsing("Static", |ui| {
                                    ui.separator();
                                    if ui.button("Local static value").clicked() {
                                        static_value = Some(ValueTargets::Src(ValueSrcs::Static(Default::default())));
                                    }
                                });
                            }

                            if static_value.is_some() {
                                return static_value;
                            }

                            if let Some(dynamic) =
                                draw_value_choice_iface_window(&choice_context, ui, cfg_devices, cfg_variables)
                            {
                                return match choice_context {
                                    ValueUsageContext::TfmStepAuxSrc | ValueUsageContext::MappingSrc => {
                                        Some(ValueTargets::Src(ValueSrcs::Dynamic(dynamic)))
                                    }
                                    ValueUsageContext::MappingDst => {
                                        Some(ValueTargets::Dst(ValueDsts::Dynamic(dynamic)))
                                    }
                                    ValueUsageContext::TfmStepAuxDst => {
                                        Some(ValueTargets::Dst(ValueDsts::Dynamic(dynamic)))
                                    }
                                    ValueUsageContext::TfmStepAuxXrc => {
                                        Some(ValueTargets::Xrc(ValueXrcs::Dynamic(dynamic)))
                                    }
                                };
                            }
                            None
                        })
                        .inner
                })
                .unwrap()
                .inner
                .flatten();
            // dbg!(&choice);
            if choice.is_some() {
                choose_ctl_window_opened = false;
            }
        }
        ui.data_mut(move |d| {
            d.insert_temp(egui_id_window_open, choose_ctl_window_opened);
        });
    });
    choice
}
