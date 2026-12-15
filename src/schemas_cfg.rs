use crate::device_and_device_manager::DeviceKind;
use crate::device_and_device_manager::WithDeviceClassification;
use crate::schemas_hid::HidDeviceCfg;
use crate::schemas_mapping::MapperMode;
use crate::schemas_mapping::Mapping;
#[cfg(feature = "midi")]
use crate::schemas_midi::MidiMatcherCfg;
use crate::schemas_ui::UiCfg;
use crate::schemas_value::VariableCfg;
use anyhow::Result;
use deserialize_untagged_verbose_error::DeserializeUntaggedVerboseError;
use garde::Validate;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::Deref;
use std::ops::DerefMut;
use std::path::PathBuf;
use traversable::{Traversable, TraversableMut};
use with_doc_str::with_doc_str;

#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema, PartialOrd)]
pub(crate) struct DescriptionCfg(pub(crate) String);

impl DescriptionCfg {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub(crate) trait _WithDescriptionMut {
    fn description_mut(&mut self) -> Option<&mut DescriptionCfg>;
}

impl From<&str> for DescriptionCfg {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl From<String> for DescriptionCfg {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl Deref for DescriptionCfg {
    type Target = String;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for DescriptionCfg {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(
    Debug, Clone, Default, Serialize, Deserialize, TraversableMut, Traversable, JsonSchema, Validate, PartialEq,
)]
#[serde(deny_unknown_fields)]
pub(crate) struct DevicesCfgLegacy {
    #[cfg(feature = "midi")]
    #[serde(rename = "midi_devices")]
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[garde(skip)]
    pub(crate) midi: BTreeMap<String, MidiMatcherCfg>,
    #[serde(rename = "mouse_devices")]
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[garde(skip)]
    pub(crate) mice: BTreeMap<String, HidDeviceCfg>,
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[garde(skip)]
    pub(crate) virtual_joysticks: BTreeMap<String, HidDeviceCfg>,
}

#[derive(
    Debug, Clone, Default, Serialize, Deserialize, TraversableMut, Traversable, JsonSchema, Validate, PartialEq,
)]
#[serde(deny_unknown_fields)]
pub(crate) struct DevicesCfgNew {
    #[cfg(feature = "midi")]
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[garde(skip)]
    pub(crate) midi: BTreeMap<String, MidiMatcherCfg>,
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[garde(skip)]
    pub(crate) hid: BTreeMap<String, HidDeviceCfg>,
}

#[derive(Debug, Clone, Serialize, DeserializeUntaggedVerboseError, TraversableMut, Traversable, JsonSchema)]
#[serde(untagged)]
#[serde(deny_unknown_fields)]
enum ConfigVariants {
    ConfigNewFormat(ConfigNew),
    ConfigOldFormat(ConfigOld),
}

impl From<DevicesCfgLegacy> for DevicesCfgNew {
    fn from(value: DevicesCfgLegacy) -> Self {
        Self {
            #[cfg(feature = "midi")]
            midi: value.midi,
            hid: {
                let mut hid = value.mice;
                hid.append(&mut value.virtual_joysticks.clone());
                hid
            },
        }
    }
}

impl From<DevicesCfgNew> for DevicesCfgLegacy {
    fn from(value: DevicesCfgNew) -> Self {
        Self {
            #[cfg(feature = "midi")]
            midi: value.midi,
            mice: value
                .hid
                .iter()
                .filter(|cfg| cfg.1.get_classification().contains(DeviceKind::Mouse))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<BTreeMap<_, _>>(),
            virtual_joysticks: value
                .hid
                .iter()
                .filter(|cfg| cfg.1.get_classification().contains(DeviceKind::Joystick))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<BTreeMap<_, _>>(),
        }
    }
}

impl From<ConfigVariants> for Config {
    fn from(value: ConfigVariants) -> Self {
        match value {
            ConfigVariants::ConfigOldFormat(c) => Self {
                cfg_file: c.cfg_file,
                description: c.description,
                global: c.global,
                devices: c.devices.into(),
                variables: c.variables,
                mappings: c.mappings,
                ui: Default::default(),
                title: c.title,
                #[cfg(feature = "gui")]
                edit_epoch: Default::default(),
            },
            ConfigVariants::ConfigNewFormat(c) => Self {
                cfg_file: c.cfg_file,
                description: c.description,
                global: c.global,
                devices: c.devices,
                variables: c.variables,
                mappings: c.mappings,
                ui: c.ui,
                title: c.title,
                #[cfg(feature = "gui")]
                edit_epoch: Default::default(),
            },
        }
    }
}

// TODO: remove macro: "old" top-level config structure is not actual at all.
macro_rules! config_struct_tpl {
  ($n:ident,$( $devices_meta:meta )?, $devices:ident) => {
    config_struct_tpl!(, $( $devices_meta )?, $n, $devices);
  };
  ($( $m:meta )*, $( $devices_meta:meta )?, $n:ident, $devices:ident) => {
    #[derive(Default, Debug, Clone, Serialize, Deserialize, TraversableMut, Traversable, JsonSchema, Validate)]
    $( #[$m] )*
    #[serde(deny_unknown_fields)]
    pub(crate) struct $n {
        #[cfg(feature = "gui")]
        #[traverse(skip)]
        #[serde(skip)]
        #[garde(skip)]
        #[allow(unused)]
        pub(crate) edit_epoch: usize,
        #[traverse(skip)]
        #[serde(skip)]
        #[garde(skip)]
        pub(crate) cfg_file: Option<PathBuf>,
        #[garde(skip)]
        #[traverse(skip)]
        #[serde(skip_serializing_if = "String::is_empty")]
        #[serde(default)]
        #[schemars(default)]
        pub(crate) title: String,
        #[garde(skip)]
        #[serde(
            default,
            rename = "desc",
            alias = "description",
            skip_serializing_if = "DescriptionCfg::is_empty"
        )]
        #[traverse(skip)]
        #[schemars(default)]
        pub(crate) description: DescriptionCfg,
        #[traverse(skip)]
        #[garde(dive)]
        pub(crate) global: GlobalSettingsCfg,
        $( #[ $devices_meta ] ) ?
        #[garde(dive)]
        pub(crate) devices: $devices,
        #[serde(default)]
        #[garde(skip)]
        pub(crate) variables: VariablesCfg,
        #[serde(default, rename = "map", alias = "mappings")]
        #[garde(dive)]
        pub(crate) mappings: Vec<Mapping>,
        #[serde(default)]
        #[garde(skip)]
        pub(crate) ui: UiCfg,
    }
  };
}

config_struct_tpl!(
    serde(from = "ConfigVariants"),
    ,
    Config,
    DevicesCfgNew
);
config_struct_tpl!(ConfigOld, serde(flatten), DevicesCfgLegacy);
config_struct_tpl!(ConfigNew, , DevicesCfgNew);

impl PartialEq for Config {
    fn eq(&self, other: &Self) -> bool {
        let mut check = self.cfg_file == other.cfg_file
            && self.title == other.title
            && self.description == other.description
            && self.global == other.global
            && self.devices == other.devices
            && self.variables == other.variables
            && self.mappings == other.mappings
            && self.ui == other.ui;
        #[cfg(feature = "gui")]
        {
            check &= self.edit_epoch == other.edit_epoch
        }
        check
    }
}

// --------------------------------------

pub(crate) type VariablesCfg = BTreeMap<String, VariableCfg>;

// --------------------------------------

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, Default, Validate, PartialEq)]
//#[serde(deny_unknown_fields)]
#[with_doc_str]
pub(crate) struct GlobalSettingsCfg {
    /// The program will run base tick with this rate in Hz.
    // #[serde(default = "default_update_rate")]
    // #[garde(range(min=crate::config::MIN_BASE_FREQ_HZ))]
    // pub(crate) base_tick_rate: u32,
    #[garde(dive)]
    #[serde(flatten)]
    pub(crate) mode: MapperMode,
    /// If true, all virtual joysticks will be persistent (not destroyed on hot-reload) by default.
    #[serde(default)]
    #[garde(skip)]
    pub(crate) persistent_joysticks: bool,
}
