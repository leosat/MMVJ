use crate::config::WithSelfSanitize;
use crate::device_and_device_manager::{MatchesAvailableDeviceIface, WithDeviceClassification};
use crate::gui_common::{DrawEgui, GuiCmd, GuiCmdControlMatcherChange, GuiCmdControlMatcherRemove, draw_collapsing_ui};
use crate::gui_common::{GuiDeviceClassifications, draw_regex_editor};
use crate::gui_device::{GuiInDeviceCfg, draw_create_control_matcher_gui};
use crate::gui_value::GuiInInterval;
use crate::hid_device::{HID_AXIS_MAX_INTERVAL_INT, HID_AXIS_MAX_RANGE_INT};
use crate::hid_manager::AvailableHIDDeviceInfo;
use crate::hid_owned_and_ffb::{X_AXIS_IDX, Y_AXIS_IDX};
use crate::mapped_controls::MappedCtls;
use crate::schemas_control_matcher::ControlMatchers;
use crate::schemas_hid::{
    HIDDeviceForceFeedbackCfg, HidControlMatcherCfg, HidDeviceCfg, HidGrabbing, HidMatchingFilter,
    HidMatchingFilterEntry, HidMatchingFilterEntryKinds,
};
use crate::schemas_value::WithLastKnownIO;
use strum::IntoEnumIterator;

impl<'s> DrawEgui<'s> for HIDDeviceForceFeedbackCfg {
    type In = &'s [MappedCtls];
    type Out = Option<GuiCmd>;

    fn draw_mut(&mut self, available_abs_ctls: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut gui_out = None;
        let gui_out_mut = &mut gui_out;

        ui.separator();
        if ui.checkbox(&mut self.enabled, "Enabled").changed() {
            gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
        };
        ui.separator();

        ui.horizontal(|ui| {
            for (label, idx) in [("Cur. X force sum: ", X_AXIS_IDX), ("Cur. Y force sum: ", Y_AXIS_IDX)] {
                ui.label(label);
                ui.label(
                    egui::RichText::from(format!(
                        "{:+09.4}",
                        self.ffb_sum_xy_symm_norm[idx].load(std::sync::atomic::Ordering::Relaxed)
                    ))
                    // .color(egui::Color32::CYAN.gamma_multiply(0.7))
                    .monospace(),
                );
                ui.separator();
            }
            ui.separator();
        });

        let select_new_cond_effects_axis = |text: &str, target: &mut MappedCtls, ui: &mut egui::Ui| -> bool {
            ui.push_id(text, |ui| {
                ui.label(text);
                ui.separator();
                if let Some(axis) = {
                    let mut new_axis = None;
                    egui::ComboBox::from_label(egui_phosphor::bold::LINK.to_string())
                        .selected_text("Change linked axis to...")
                        .show_ui(ui, |ui| {
                            for axis in available_abs_ctls {
                                if ui.button(axis.to_string()).clicked() {
                                    new_axis = Some(axis);
                                }
                            }
                        });
                    new_axis
                } && *target != *axis
                {
                    *target = *axis;
                    return true;
                }
                false
            })
            .inner
        };

        // changed |= ui.checkbox(&mut self.autocenter,"Autocenter").changed();
        // changed |= ui
        //     .add(egui::Slider::new(&mut self.gain, 0.0..=1.0))
        //     .changed();
        ui.separator();
        ui.label("Max effects:");
        if ui.add(egui::Slider::new(&mut self.max_effects, 1..=96)).changed() {
            gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
        };

        ui.separator();
        ui.collapsing("Effects", |ui| {
            let mut selected_effect: Option<crate::schemas_hid::HidFfEffect> = None;
            egui::ComboBox::from_label(egui_phosphor::bold::MAGIC_WAND.to_string())
                .selected_text("Add effect...")
                .show_ui(ui, |ui| {
                    for effect in crate::schemas_hid::HidFfEffect::iter() {
                        let is_already_added = self.effects.contains(&effect);
                        if ui.selectable_label(is_already_added, effect.to_string()).clicked() {
                            selected_effect = Some(effect);
                        }
                    }
                });

            if let Some(effect) = selected_effect
                && !self.effects.contains(&effect)
            {
                self.effects.push(effect);
                gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
            }

            ui.separator();
            let mut idx_to_remove = None;
            for (i, effect) in self.effects.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "{} {}",
                        effect,
                        if effect.is_supported() {
                            egui_phosphor::regular::MAGIC_WAND
                        } else {
                            " (unsupported, but will fake acceptance)"
                        }
                    ));
                    ui.add_space(4.0);
                    if ui
                        .button(egui_phosphor::bold::TRASH.to_string())
                        .on_hover_text("Remove effect")
                        .clicked()
                    {
                        idx_to_remove = Some(i);
                    }
                });
            }

            if let Some(idx) = idx_to_remove {
                self.effects.remove(idx);
                gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
            }

            ui.separator();
            let cond_effects_enabled = self.effects.iter().any(|eff| eff.is_conditional());
            let cond_effects = "Spring, Damper, Friction, Inertia";
            // HidFfEffect::iter()
            //     .filter(|eff| eff.is_conditional())
            //     .map(|eff| eff.to_string())
            //     .collect::<Vec<_>>()
            //     .join(",");

            ui.scope(|ui| {
                if !cond_effects_enabled {
                    ui.label(format!(
                        "Conditional effects ({cond_effects}) axis linkage params are not enabled since \
                        no conditional effects are configured for the device.",
                    ));
                    ui.disable();
                }
                ui.collapsing("Conditional effects axis linkage", |ui| {
                    ui.horizontal(|ui| {
                        if select_new_cond_effects_axis(
                            &format!("Component X linked to: {}", self.cond_effects_axis_x),
                            &mut self.cond_effects_axis_x,
                            ui,
                        ) {
                            gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                        };
                    });

                    ui.separator();
                    ui.horizontal(|ui| {
                        if select_new_cond_effects_axis(
                            &format!("Component Y linked to: {}", self.cond_effects_axis_y),
                            &mut self.cond_effects_axis_y,
                            ui,
                        ) {
                            gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                        };
                    });
                })
                .header_response
                .on_hover_text_at_pointer(format!(
                    "Conditional effects ({cond_effects}) \
                            are played with respect to relevant axis position \
                            or movement. This section displays current assignment.",
                ));
            });
        });

        gui_out
    }
}

impl<'s> DrawEgui<'s> for HidDeviceCfg {
    type In = (&'s [AvailableHIDDeviceInfo], GuiInDeviceCfg<'s>);
    type Out = Option<GuiCmd>;
    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let available_devices = gui_in.0;
        match gui_in.1 {
            GuiInDeviceCfg::Edit { device_key } => {
                let mut gui_out = None;
                let gui_out_mut = &mut gui_out;

                ui.separator();

                if self.get_classification().is_a_virtual() {
                    ui.horizontal(|ui| {
                        ui.label("System device name:")
                            .on_hover_text("This name is assigned in the operating system for informal purposes");
                        if ui
                            .text_edit_singleline(
                                self.virtual_device_name_mut()
                                    .expect("Virtual device matchers must have name setting"),
                            )
                            .changed()
                        {
                            gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                        };
                    });

                    if let Some(bus_cfg) = self.virtual_device_bus_info_mut() {
                        ui.separator();
                        ui.collapsing("Bus parameters", |ui| {
                            ui.separator();

                            egui::ComboBox::from_label("Bus type")
                                .selected_text(format!("{:?}", bus_cfg.r#type))
                                .show_ui(ui, |ui| {
                                    for bus_type in crate::schemas_hid::HidDeviceBusType::iter() {
                                        if ui
                                            .selectable_label(bus_cfg.r#type == bus_type, format!("{:?}", bus_type))
                                            .clicked()
                                        {
                                            bus_cfg.r#type = bus_type;
                                            gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                                        }
                                    }
                                });

                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("Vendor ID:");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut bus_cfg.vendor_id)
                                            .range(0..=u16::MAX)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                                };

                                ui.label(format!("(0x{:04X})", bus_cfg.vendor_id));

                                ui.label("Product ID:");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut bus_cfg.product_id)
                                            .range(0..=u16::MAX)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                                };

                                ui.label(format!("(0x{:04X})", bus_cfg.product_id));

                                ui.label("Version:");
                                if ui
                                    .add(egui::DragValue::new(&mut bus_cfg.version).range(0..=0xFFFF).speed(1.0))
                                    .changed()
                                {
                                    gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                                };

                                ui.label(format!("(0x{:04X})", bus_cfg.version));
                            });
                        });
                    }

                    let available_abs_ctls = self
                        .controls
                        .iter()
                        .map(|ctl| ctl.1.r#type)
                        .filter(|t| t.is_absolute())
                        .collect::<Vec<_>>();

                    if let Some(ff) = self.virtual_device_force_feedback_info_mut() {
                        ui.separator();
                        ui.collapsing("Force feedback", |ui| {
                            if let Some(out) = ff.draw_mut(&available_abs_ctls, ui) {
                                gui_out_mut.replace(out);
                            };
                        });
                    } else {
                        ui.separator();
                        if ui.button("Enable force feedback support").clicked() {
                            gui_out_mut.replace(GuiCmd::ConfigChangeSimple);
                            self.add_virtual_device_force_feedback_params();
                            self.add_special_force_feedback_controls();
                            if let Some(ff) = &mut self.virtual_device_force_feedback_info_mut() {
                                ff.effects.push(crate::schemas_hid::HidFfEffect::Constant);
                                *ff.enabled = true;
                                ff.gain = 1.0;
                                ff.max_effects = 16;
                            }
                        }
                    }
                } else {
                    let matching_available = available_devices.iter().filter(|ad| self.matches_available_device(*ad));

                    crate::gui_main::GuiMain::draw_available_devices(
                        "Matching devices",
                        "No devices matched",
                        matching_available.clone(),
                        self,
                        ui,
                    );

                    if !matching_available.clone().collect::<Vec<_>>().is_empty()
                        && let Some(Some(grab)) = self.matcher_grab_ref()
                    {
                        ui.separator();
                        crate::gui_main::GuiMain::draw_available_devices(
                            "Grabbed devices",
                            "No devices grabbed",
                            matching_available.filter(|ad| grab.matches_available_device(*ad)),
                            self,
                            ui,
                        );
                    }

                    ui.separator();

                    if self
                        .matcher_filter_mut()
                        .is_some_and(|filter| filter.draw_mut(available_devices, ui))
                    {
                        gui_out_mut.replace(GuiCmd::ConfigChangeDriverRestart);
                    };
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.collapsing("Grab sub-filter", |ui| {
                            if self.matcher_grab_mut().is_some_and(|mut v| v.draw_mut(available_devices, ui)) {
                                gui_out_mut.replace(GuiCmd::ConfigChangeDriverRestart);
                            };
                        }).header_response.on_hover_text(
                            "Grabbing will take matched devices and make them unavailable to other applications. \
                            Beware that changing this setting may disable your interaction with desktop until the program is terminated\
                            or the setting restored to previous state, where you had control.",
                        );
                    });
                }

                ui.separator();

                ui.collapsing("Controls", |ui| {
                    let mut update_classification = false;
                    for (cn, c) in &mut self.controls {
                        ui.separator();
                        draw_collapsing_ui(ui, None::<()>, Some(cn), |ui| {
                            ui.separator();
                            let mut val = c.get_last_known_io();
                            ui.label(egui::RichText::new(format!("{:+09.2}", val)).monospace());
                            ui.separator();
                            ui.add(egui::Slider::new(&mut val, c.range.make_range_inclusive()).show_value(false));
                            ui.separator();
                            if c.r#type.is_button() || c.r#type.is_key() {
                                if val != 0 {
                                    ui.label(egui::RichText::new(egui_phosphor::bold::TRAY_ARROW_DOWN).size(20.0))
                                        .on_hover_text("Pressed (for any inputs values != 0)");
                                } else {
                                    ui.label(egui::RichText::new(egui_phosphor::bold::TRAY_ARROW_UP).size(20.0))
                                        .on_hover_text("Not pressed (for any inputs values != 0)");
                                }
                            } else {
                                if c.r#type.is_absolute() {
                                    ui.label(egui::RichText::new(egui_phosphor::bold::ARROWS_OUT_CARDINAL).size(20.0))
                                        .on_hover_text("Absolute axis");
                                } else {
                                    ui.label(
                                        egui::RichText::new(if val <= 0 {
                                            egui_phosphor::bold::ARROWS_COUNTER_CLOCKWISE
                                        } else {
                                            egui_phosphor::bold::ARROWS_CLOCKWISE
                                        })
                                        .size(20.0),
                                    )
                                    .on_hover_text("Relative movement");
                                }
                            }
                            ui.separator();
                            if ui
                                .small_button(egui_phosphor::fill::TRASH.to_string())
                                .on_hover_text("Remove control (will be removed if not referenced)")
                                .clicked()
                            {
                                update_classification = true;
                                gui_out_mut.replace(GuiCmd::ControlMatcherRemove(GuiCmdControlMatcherRemove {
                                    device_key: device_key.to_string(),
                                    control_key: cn.clone(),
                                }));
                            }
                        })
                        .body(|ui| {
                            ui.group(|ui| {
                                ui.separator();
                                if c.draw_mut((), ui) {
                                    update_classification = true;
                                    gui_out_mut.replace(GuiCmd::ControlMatcherChange(GuiCmdControlMatcherChange {
                                        new_cm: ControlMatchers::Hid(c.clone()),
                                    }));
                                }
                            });
                        });
                    }

                    if let Some((n, ControlMatchers::Hid(cm))) =
                        draw_create_control_matcher_gui(ui, GuiDeviceClassifications::Hid(self.get_classification()))
                        && self.controls.insert(n, cm).is_none()
                    {
                        update_classification = true;
                        gui_out_mut.replace(if self.is_a_virtual() {
                            GuiCmd::ConfigChangeSimple
                        } else {
                            GuiCmd::ConfigChangeDriverRestart
                        });
                    }

                    if update_classification {
                        self.update_classification();
                    }
                })
                .header_response
                .on_hover_text(
                    "Classification depends on set of controls configured for the device or device matcher.
                        Notice that the operating system may or may not recognize device similarly, but we aim \
                        to match the general case.",
                );

                ui.separator();

                if gui_out.is_some() {
                    self.sanitize_inplace(());
                }

                gui_out
            }
        }
    }
}

impl<'s> DrawEgui<'s> for HidGrabbing {
    type In = &'s [AvailableHIDDeviceInfo];
    type Out = bool;

    fn draw_mut(&mut self, available_devices: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;
        ui.horizontal(|ui| {
            for grab_mode in HidGrabbing::iter() {
                if ui
                    .add_enabled(
                        true, //matches!(grab_mode, HidGrabbing::All),
                        egui::Button::selectable(
                            std::mem::discriminant(self) == std::mem::discriminant(&grab_mode),
                            format!("{}", grab_mode),
                        ),
                    )
                    .clicked()
                {
                    *self = grab_mode.clone();
                    changed = true;
                }
            }
        });

        match self {
            HidGrabbing::All => {}
            HidGrabbing::Subset(hid_matching_filter) => {
                changed |= hid_matching_filter.draw_mut(available_devices, ui);
            }
        }

        changed
    }
}

impl<'s> DrawEgui<'s> for &mut Option<HidGrabbing> {
    type In = &'s [AvailableHIDDeviceInfo];
    type Out = bool;

    fn draw_mut(&mut self, available_devices: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;
        let mut canceled = false;
        if let Some(grab) = self {
            let mut disable = false;
            ui.horizontal(|ui| {
                if ui
                    .button(egui_phosphor::regular::TRASH)
                    .on_hover_text("Disable matching devices grabbing")
                    .clicked()
                {
                    disable = true;
                    changed = true;
                }
                ui.separator();
                changed |= grab.draw_mut(available_devices, ui);
            });
            if disable {
                **self = None;
            }
            ui.separator();
        } else {
            let enabling_in_progess_id = ui.scope_id().with("grabbing enabling in progress");
            let enabling_in_progress = ui.data(|d| d.get_temp::<bool>(enabling_in_progess_id).unwrap_or_default());
            if !enabling_in_progress
                && ui
                    .button(egui_phosphor::regular::HAND_GRABBING)
                    .on_hover_text("Enable matching devices grabbing")
                    .clicked()
            {
                ui.data_mut(|d| d.insert_temp(enabling_in_progess_id, true));
            } else if enabling_in_progress {
                egui::Modal::new(enabling_in_progess_id.with("modal")).show(ui.ctx(), |ui| {
                    ui.set_width(400.0);
                    ui.label("Choose grabbing mode:");
                    ui.separator();
                    let grab_setup_id = enabling_in_progess_id.with("setup");
                    let mut setup = ui.data_mut(|d| {
                        d.get_temp_mut_or_insert_with(grab_setup_id, HidGrabbing::default)
                            .clone()
                    });
                    if setup.draw_mut(available_devices, ui) {
                        ui.data_mut(|d| d.insert_temp(grab_setup_id, setup.clone()));
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Don't grab, cancel").clicked() {
                            **self = None;
                            canceled = true;
                        }
                        ui.separator();
                        if ui
                            .button("Grab!")
                            .on_hover_text(
                                "Warning! This will (unless re-mapped) make all the corresponding devices inaccessible \
                                    while app is running!",
                            )
                            .clicked()
                        {
                            **self = Some(setup);
                            changed = true;
                        }
                    });
                    if changed || canceled {
                        ui.data_mut(|d| d.remove_temp::<bool>(grab_setup_id));
                    }
                });
                if changed || canceled {
                    ui.data_mut(|d| d.remove_temp::<bool>(enabling_in_progess_id));
                }
            }
        }
        changed
    }
}

impl<'s> DrawEgui<'s> for HidMatchingFilter {
    type In = &'s [AvailableHIDDeviceInfo];
    type Out = bool;

    fn draw_mut(&mut self, _available_devices: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;
        ui.vertical(|ui| {
            for (label, entry_icon, entries) in [
                ("Include...", egui_phosphor::regular::SUBSET_OF, &mut self.include),
                ("Exclude...", egui_phosphor::regular::NOT_SUBSET_OF, &mut self.exclude),
            ] {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.separator();
                    if ui
                        .button(egui_phosphor::regular::LIST_PLUS)
                        .on_hover_text("Add filter entry")
                        .clicked()
                    {
                        entries.push(Default::default());
                        changed = true;
                    }
                });

                let mut entry_to_remove = None;
                if !entries.is_empty() {
                    changed |= entries.iter_mut().enumerate().any(|(idx, f)| {
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(entry_icon);
                            ui.separator();
                            let mut ret = f.draw_mut((), ui);
                            if ui.button(egui_phosphor::regular::TRASH_SIMPLE).clicked() {
                                entry_to_remove = Some(idx);
                                ret = true;
                            }
                            ret
                        })
                        .inner
                    });
                }

                if let Some(idx) = entry_to_remove {
                    entries.remove(idx);
                }
            }

            ui.separator();
        });

        changed
    }
}

impl<'s> DrawEgui<'s> for HidMatchingFilterEntryKinds {
    type In = ();
    type Out = bool;

    fn draw_mut(&mut self, _gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;

        ui.horizontal(|ui| match self {
            HidMatchingFilterEntryKinds::NameRegex(regex) => {
                ui.label("Name regex: ");
                changed |= draw_regex_editor(regex, ui);
            }
            HidMatchingFilterEntryKinds::PathRegex(regex) => {
                ui.label("Path regex: ");
                changed |= draw_regex_editor(regex, ui);
            }
            HidMatchingFilterEntryKinds::BusSpec(_hid_device_bus_spec_cfg) => {
                ui.label("Bus spec regex Gui is not yet implemented ");
            }
        });

        changed
    }
}

impl<'s> DrawEgui<'s> for HidMatchingFilterEntry {
    type In = ();
    type Out = bool;

    fn draw_mut(&mut self, _gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;
        ui.horizontal(|ui| {
            // TODO????
            // changed |= ui
            //     .checkbox(
            //         &mut self.match_owned_virtual,
            //         format!(
            //             "{} {}",
            //             egui_phosphor::regular::SUPERSET_OF,
            //             egui_phosphor::regular::VIRTUAL_REALITY
            //         ),
            //     )
            //     .on_hover_text(
            //         "By default virtual devices spawned by current program shall not be considered for matching \
            //     neither for mapping nor for grabbing purpose",
            //     )
            //     .changed();
            // ui.separator();
            changed |= self.inner.draw_mut((), ui);
        });
        changed
    }
}

impl<'s> DrawEgui<'s> for HidControlMatcherCfg {
    type In = ();
    type Out = bool;
    fn draw_mut(&mut self, _state: Self::In, ui: &mut egui::Ui) -> Self::Out {
        let mut changed = false;

        ui.horizontal(|ui| {
            ui.label("Control type: ");
            ui.label(self.r#type.to_string());
        });

        if !self.r#type.is_button() {
            ui.separator();
            ui.horizontal(|ui| {
                changed |= self.range.draw_mut(
                    GuiInInterval::Edit {
                        max_range: HID_AXIS_MAX_INTERVAL_INT.make_range_inclusive(),
                        from_label: "From: ",
                        to_label: "To: ",
                        sanitize_and_sort: true,
                        truncate: true,
                        relativity: self.r#type.get_relativity(),
                    },
                    ui,
                );

                ui.label("Initial value:");
                // self.initial_value = self.initial_value.trunc().floor();
                let range = self.get_interval().make_range_inclusive();
                changed |= ui.add(egui::Slider::new(&mut self.initial_value, range)).changed();
            });
            if let Some(p) = self.properties.as_mut() {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.disable(); // TODO: not applied in the engine.
                    ui.label("Flat");
                    changed |= ui.add(egui::Slider::new(&mut p.flat, HID_AXIS_MAX_RANGE_INT)).changed();
                    ui.separator();
                    ui.label("Fuzz");
                    changed |= ui.add(egui::Slider::new(&mut p.fuzz, HID_AXIS_MAX_RANGE_INT)).changed();
                    ui.separator();
                    ui.label("Resolution");
                    changed |= ui
                        .add(egui::Slider::new(&mut p.resolution, HID_AXIS_MAX_RANGE_INT))
                        .changed();
                });
            }
        }
        changed
    }
}

impl<'s> DrawEgui<'s> for AvailableHIDDeviceInfo {
    type In = ();
    type Out = ();
    fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
        self.draw_ref(gui_in, ui);
    }

    fn draw_ref(&self, _gui_in: Self::In, ui: &mut egui::Ui) {
        ui.separator();
        ui.label(format!("Device name: {}", self.name));
        ui.separator();
        ui.label(format!("Classification: {}", self.classification));
        ui.separator();
        ui.label(format!("Path: {}", self.path.to_string_lossy()));
    }
}
