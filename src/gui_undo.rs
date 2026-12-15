// ----------------------------------

use egui::util::undoer::{Settings as UndoerSettings, Undoer};
use egui::{Key, KeyboardShortcut, Modifiers};
use std::collections::HashMap;

use crate::config::WithSelfSanitize;
use crate::gui_common::GuiCmd;
use crate::gui_main::GuiMain;
use crate::schemas_cfg::Config;
use crate::schemas_value::CfgSanitizeCtx;

const DEBUG: bool = false;

// ---------------------------------------
const CFG_UNDO_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
static CFG_REDO_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);

const CFG_UNDOER_SETTINGS: UndoerSettings = UndoerSettings {
    max_undos: 100,
    stable_time: 0.2,
    auto_save_interval: 10.0,
};

pub(super) struct GuiCfgUndo {
    pub(super) undoer: Undoer<Config>,
    pub(super) last_epoch_with_no_pending_cmds: usize,
    pub(super) prev_saved_epoch: usize,
    pub(super) cmds_prepared_to_be_saved: Vec<GuiCmd>,
    pub(super) pending_cmds_hist: HashMap<usize, HistoricPendingCommands>,
    pub(super) cmds_on_redo: HashMap<usize, Vec<GuiCmd>>,
    pub(super) cmds_on_undo: HashMap<usize, Vec<GuiCmd>>,
    pub(super) in_progress: bool,
}

impl GuiCfgUndo {
    pub(super) fn new_with_cfg(cfg: &Config, ui_time: f64) -> Self {
        let mut tmp: Self = Self {
            last_epoch_with_no_pending_cmds: cfg.edit_epoch,
            prev_saved_epoch: cfg.edit_epoch,
            ..Default::default()
        };
        tmp.undoer.feed_state(ui_time, cfg);
        tmp
    }
}

impl Default for GuiCfgUndo {
    fn default() -> Self {
        Self {
            undoer: Undoer::with_settings(CFG_UNDOER_SETTINGS),
            last_epoch_with_no_pending_cmds: Default::default(),
            in_progress: Default::default(),
            pending_cmds_hist: Default::default(),
            cmds_on_redo: Default::default(),
            cmds_on_undo: Default::default(),
            prev_saved_epoch: Default::default(),
            cmds_prepared_to_be_saved: Default::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum HistoricPendingCommands {
    Applied(Vec<GuiCmd>),
    Unapplied(Vec<GuiCmd>),
}

// ---------------------------------------
impl GuiCmd {
    // N.B. commands beingoutput from this function are meant to be applied in any order.
    //      basic idea is to output either signals to reconfigure driver with or
    //      without restarting virtual devices. This is asserted below.
    //      Other output commands would make no sense in such a context.
    pub(super) fn get_on_restore_cmd(&self, is_pending: bool) -> Option<GuiCmd> {
        let translated_cmd = match self {
            //----------------
            GuiCmd::CmdSeqence(cmds) => GuiCmd::CmdSeqence(
                cmds.iter()
                    .filter_map(|cmd| cmd.get_on_restore_cmd(is_pending))
                    .collect::<Vec<_>>(),
            )
            .into(),
            //-------ignored---------
            GuiCmd::BreakOnErr
            | GuiCmd::Dummy
            | GuiCmd::SubmitPending(..)
            | GuiCmd::LoadCfgFile(..)
            | GuiCmd::LoadCfgDemo(..)
            | GuiCmd::LoadCfgBlank(..)
            | GuiCmd::SaveCfg(..)
            | GuiCmd::DragAndDrop(..)
            | GuiCmd::ConfigChangeMiscNoUndoCheckpoint
            | GuiCmd::LocalItemRemove(..) => None,
            //--------simple--------
            GuiCmd::ChangeVirtualHid(..)
              if !is_pending => Some(GuiCmd::ConfigChangeSimple), // TODO: if pending commands get removed,
                                                                  //       retain cloned variant only
            GuiCmd::VariableChange(..)
            | GuiCmd::ScriptAuxRename(..)     // anything removed is already guaranteed not
            | GuiCmd::VariableRemove(..)      // to be referenced anywhere else in cfg, hence
            | GuiCmd::DeviceMatcherRemove(..) // removal may not have any side effects
            | GuiCmd::ControlMatcherRemove(..) => Some(GuiCmd::ConfigChangeSimple),
            //-------pass through (clone the command) ---------
            GuiCmd::ChangeVirtualHid(..)
            | GuiCmd::ConfigChangeSimple
            | GuiCmd::ConfigChangeDriverRestart
            | GuiCmd::BaseTickRateChange => Some(self.clone()),
            //-------restart driver because side-effects are possible ---------
            GuiCmd::DeviceMatcherRename(..)
            | GuiCmd::ControlMatcherChange(..)
            | GuiCmd::MappingChange(..) => {
                Some(GuiCmd::ConfigChangeDriverRestart)
            }
        };

        if let Some(ref translated_cmd) = translated_cmd {
            debug_assert!(matches!(
                translated_cmd,
                GuiCmd::CmdSeqence(..)
                    | GuiCmd::ChangeVirtualHid(..)
                    | GuiCmd::ConfigChangeSimple
                    | GuiCmd::BaseTickRateChange
                    | GuiCmd::ConfigChangeDriverRestart // | GuiCmd::MappingChange(..)
            ));
        }

        translated_cmd
    }

    pub(super) fn triggers_undo_checkpoint(&self) -> bool {
        match self {
            GuiCmd::CmdSeqence(cmds) => cmds.iter().any(|cmd| cmd.triggers_undo_checkpoint()),
            GuiCmd::SubmitPending(cmd) => cmd.triggers_undo_checkpoint(),
            GuiCmd::ConfigChangeMiscNoUndoCheckpoint
            | GuiCmd::LoadCfgFile(..)
            | GuiCmd::LoadCfgDemo(..)
            | GuiCmd::LoadCfgBlank()
            | GuiCmd::SaveCfg(..)
            | GuiCmd::Dummy
            | GuiCmd::BreakOnErr => false,
            GuiCmd::ChangeVirtualHid(..)
            | GuiCmd::VariableChange(..)
            | GuiCmd::VariableRemove(..)
            | GuiCmd::DeviceMatcherRename(..)
            | GuiCmd::DeviceMatcherRemove(..)
            | GuiCmd::ControlMatcherChange(..)
            | GuiCmd::ControlMatcherRemove(..)
            | GuiCmd::ScriptAuxRename(..)
            | GuiCmd::MappingChange(..)
            | GuiCmd::ConfigChangeSimple
            | GuiCmd::ConfigChangeDriverRestart
            | GuiCmd::BaseTickRateChange
            | GuiCmd::DragAndDrop(..)
            | GuiCmd::LocalItemRemove(_) => true,
        }
    }
}

// ------------------------------------------
impl GuiMain {
    pub(super) fn store_applied_pending_commands_for_undo(&mut self, _ui: &mut egui::Ui) {
        self.cfg_hist.pending_cmds_hist.insert(
            self.cfg_hist.last_epoch_with_no_pending_cmds,
            HistoricPendingCommands::Applied(
                self.pending_cmds
                    .clone()
                    .iter()
                    .filter_map(|cmd| cmd.get_on_restore_cmd(true))
                    .collect::<Vec<_>>(),
            ),
        );

        self.cfg_hist.pending_cmds_hist.insert(
            self.cfg.edit_epoch,
            HistoricPendingCommands::Applied(self.pending_cmds.clone()),
        );
    }

    fn on_history_saved(&mut self, _ui: &mut egui::Ui) {
        if self.pending_cmds.is_empty() {
            if DEBUG {
                dbg!("Store last fully applied eposh as", self.cfg.edit_epoch);
            }
            self.cfg_hist.last_epoch_with_no_pending_cmds = self.cfg.edit_epoch;
        } else {
            if DEBUG {
                dbg!("Saved unapplied pending commands");
            }
            self.cfg_hist.pending_cmds_hist.insert(
                self.cfg.edit_epoch,
                HistoricPendingCommands::Unapplied(self.pending_cmds.clone()),
            );
        }
        if DEBUG {
            dbg!("Retaining only pending commands before ", self.cfg.edit_epoch);
        }
        self.cfg_hist
            .pending_cmds_hist
            .retain(|epoch, _| *epoch <= self.cfg.edit_epoch);
        self.cfg_hist
            .cmds_on_redo
            .retain(|epoch, _| *epoch <= self.cfg.edit_epoch);
        self.cfg_hist
            .cmds_on_undo
            .retain(|epoch, _| *epoch <= self.cfg.edit_epoch);

        {
            self.cfg_hist
                .cmds_prepared_to_be_saved
                .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Less));
            self.cfg_hist.cmds_prepared_to_be_saved.dedup();
            self.cfg_hist.cmds_on_undo.insert(
                self.cfg_hist.prev_saved_epoch,
                self.cfg_hist.cmds_prepared_to_be_saved.clone(),
            );
        }

        self.cfg_hist
            .cmds_on_redo
            .insert(self.cfg.edit_epoch, self.cfg_hist.cmds_prepared_to_be_saved.clone());

        self.cfg_hist.prev_saved_epoch = self.cfg.edit_epoch;
    }

    pub(super) fn cfg_undo_checkpoint_start(&mut self, ui: &mut egui::Ui) {
        self.cfg.edit_epoch = self.cfg.edit_epoch.wrapping_add(1);
        if DEBUG {
            dbg!("Checkpinted epoch is ", self.cfg.edit_epoch);
            dbg!("Undo checkpoint start");
        }

        self.cfg_hist.cmds_prepared_to_be_saved = self
            .post_draw_cmds
            .iter()
            .filter_map(|cmd| cmd.get_on_restore_cmd(false))
            .collect::<Vec<_>>();

        self.cfg_hist.in_progress = true;
        self.cfg_undo_checkpoint_try_finish(ui);
    }

    pub(super) fn cfg_undo_checkpoint_try_finish(&mut self, ui: &mut egui::Ui) {
        if self.cfg_hist.in_progress {
            if DEBUG {
                dbg!("Undo checkpoint in progress ... feeding state.");
            }
            self.cfg_hist.undoer.feed_state(ui.ctx().time(), &self.cfg);
            if !self.cfg_hist.undoer.is_in_flux() {
                if DEBUG {
                    dbg!("Finishing undo checkpoint");
                }
                self.cfg_hist.in_progress = false;
                self.on_history_saved(ui);
            }
        }
    }

    pub(super) fn apply_cfg_undo_redo(&mut self, is_redo: bool, ui: &mut egui::Ui) -> Result<bool, String> {
        self.cfg = {
            let Some(maybe_restored_cfg) = (if is_redo {
                self.cfg_hist.undoer.redo(&self.cfg)
            } else {
                self.cfg_hist.undoer.undo(&self.cfg)
            }) else {
                return Ok(false);
            };
            maybe_restored_cfg.clone()
        };

        self.reset_runtime_state();

        log::info!("Restored configuration, edit epoch {}", self.cfg.edit_epoch);

        if DEBUG {
            dbg!(self.cfg.edit_epoch);
        }
        self.cfg_hist
            .pending_cmds_hist
            .get(&self.cfg.edit_epoch)
            .cloned()
            .inspect(|cmds| {
                if DEBUG {
                    dbg!("Processing memorized pending commands!");
                }
                match cmds {
                    HistoricPendingCommands::Applied(pending_commands) => {
                        log::info!("Applying associated pending commands");
                        if DEBUG {
                            dbg!("Historic pending commands applied!");
                        }
                        self.pending_cmds.extend_from_slice(pending_commands);
                        self.process_pending_commands(ui);
                    }
                    HistoricPendingCommands::Unapplied(pending_commands) => {
                        log::info!("Restoring unapplied associated pending commands");
                        if DEBUG {
                            dbg!("Historic pending commands restored unapplied!");
                        }
                        self.pending_cmds.extend_from_slice(pending_commands);
                    }
                }
            });

        if self.pending_cmds.is_empty() {
            if DEBUG {
                dbg!("Associating last fully applied epoch with ", self.cfg.edit_epoch);
            }
            log::info!(
                "Setting {} as last fully applied epoch (has no associated pending commands)",
                self.cfg.edit_epoch
            );
            self.cfg_hist.last_epoch_with_no_pending_cmds = self.cfg.edit_epoch;
        }

        // TODO: support for whole config in case it's required for any other parts of it.
        // TODO: or change variables to static/dynamic, removing the below state restoration.
        self.cfg
            .variables
            .values_mut()
            .for_each(|var| var.sanitize_inplace(CfgSanitizeCtx::PostRestore));

        self.update_cfg_yaml();

        let apply_cmds = |cmds: &Vec<GuiCmd>, app: &mut GuiMain, ui: &mut egui::Ui| -> Result<bool, String> {
            for cmd in cmds {
                if DEBUG {
                    dbg!("Executing stored on-cfg restore command", &cmd);
                }
                app.execute_gui_command(cmd.clone(), ui)?;
            }
            Ok(true)
        };

        if is_redo {
            if let Some(cmds) = self.cfg_hist.cmds_on_redo.get(&self.cfg.edit_epoch).cloned() {
                apply_cmds(&cmds, self, ui)?;
            } else {
                // if DEBUG {
                dbg!("Executing default on-cfg restore command");
                // }
                self.execute_gui_command(GuiCmd::ConfigChangeDriverRestart, ui)?;
            }
        } else if let Some(undo_cmds) = self.cfg_hist.cmds_on_undo.get(&self.cfg.edit_epoch).cloned() {
            apply_cmds(&undo_cmds, self, ui)?;
        }

        Ok(true)
    }

    pub(super) fn cfg_undo_reset(&mut self, ui: &mut egui::Ui) {
        self.cfg_hist.undoer = Undoer::with_settings(CFG_UNDOER_SETTINGS);
        self.cfg_hist.undoer.feed_state(ui.ctx().time(), &self.cfg);
        self.cfg_hist.last_epoch_with_no_pending_cmds = self.cfg.edit_epoch;
        self.cfg_hist.pending_cmds_hist.clear();
        self.cfg_hist.cmds_on_redo.clear();
        self.cfg_hist.cmds_on_undo.clear();
        self.cfg_hist.prev_saved_epoch = self.cfg.edit_epoch;
        self.cfg_hist.cmds_prepared_to_be_saved.clear();
    }

    pub(super) fn draw_undo_redo_edit_menu(&mut self, ui: &mut egui::Ui) {
        let undo_txt = ui.ctx().format_shortcut(&CFG_UNDO_SHORTCUT);
        let redo_txt = ui.ctx().format_shortcut(&CFG_REDO_SHORTCUT);

        let can_undo = self.cfg_hist.undoer.has_undo(&self.cfg);
        let can_redo = self.cfg_hist.undoer.has_redo(&self.cfg);

        ui.separator();
        let undo_clicked = ui
            .add_enabled(
                can_undo,
                egui::Button::new(format!(
                    "{} {} Undo config change",
                    egui_phosphor::regular::ARROW_U_UP_LEFT,
                    egui_phosphor::regular::DOTS_SIX_VERTICAL
                ))
                .shortcut_text(undo_txt),
            )
            .clicked();
        ui.separator();
        let redo_clicked = ui
            .add_enabled(
                can_redo,
                egui::Button::new(format!(
                    "{} {} Redo config change",
                    egui_phosphor::regular::ARROW_U_UP_RIGHT,
                    egui_phosphor::regular::DOTS_SIX_VERTICAL
                ))
                .shortcut_text(redo_txt),
            )
            .clicked();
        ui.separator();

        if undo_clicked {
            let _ = self.apply_cfg_undo_redo(false, ui);
        } else if redo_clicked {
            let _ = self.apply_cfg_undo_redo(true, ui);
        }
    }

    pub(super) fn draw_undo_redo_buttons(&mut self, ui: &mut egui::Ui) {
        let can_undo = self.cfg_hist.undoer.has_undo(&self.cfg);
        let can_redo = self.cfg_hist.undoer.has_redo(&self.cfg);
        let undo_resp = ui
            .add_enabled(
                can_undo,
                egui::Button::new(egui_phosphor::bold::ARROW_U_UP_LEFT.to_string()),
            )
            .on_disabled_hover_text("Nothing to undo")
            .on_hover_ui(|ui| {
                ui.label("Undo last config change");
                ui.label(ui.ctx().format_shortcut(&CFG_UNDO_SHORTCUT));
            });
        let redo_resp = ui
            .add_enabled(
                can_redo,
                egui::Button::new(egui_phosphor::bold::ARROW_U_UP_RIGHT.to_string()),
            )
            .on_disabled_hover_text("Nothing to redo")
            .on_hover_ui(|ui| {
                ui.label("Redo last undone config change");
                ui.label(ui.ctx().format_shortcut(&CFG_REDO_SHORTCUT));
            });
        if undo_resp.clicked() {
            let _ = self.apply_cfg_undo_redo(false, ui);
        } else if redo_resp.clicked() {
            let _ = self.apply_cfg_undo_redo(true, ui);
        }
    }

    pub(super) fn handle_cfg_undo_redo_pressed(&mut self, ui: &mut egui::Ui) {
        // let text_edit_in_progress = ui.ctx().memory(|m| m.focused().is_some());
        // if !text_edit_in_progress {
        let undo_pressed = ui.ctx().input_mut(|i| i.consume_shortcut(&CFG_UNDO_SHORTCUT));
        let redo_pressed = ui.ctx().input_mut(|i| i.consume_shortcut(&CFG_REDO_SHORTCUT));

        if undo_pressed || redo_pressed {
            if undo_pressed && self.cfg_hist.undoer.is_in_flux() {
                log::warn!("Skipped applying undo while in flux");
                // self.cfg.edit_epoch = self.cfg.edit_epoch.wrapping_add(1);
                // self.undoer.add_undo(&self.cfg);
            } else {
                let _ = self
                    .apply_cfg_undo_redo(redo_pressed, ui)
                    .inspect_err(|e| log::error!("Config undo/redo failed: {e}"));
            }
        }
        // }
    }
}
