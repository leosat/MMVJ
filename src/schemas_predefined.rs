#[cfg(feature = "midi")]
use crate::schemas_midi::MidiMessageCfg;
use crate::{
    base_num::BaseIntNumT,
    schemas_common::{deserialize_lenient_int, deserialize_lenient_int_range},
};
use crate::{
    mapped_controls::MappedCtls, num_interval::NumInterval, schemas_cfg::DescriptionCfg, schemas_hid::AxisProperties,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// use serde_valid::Validate;
#[derive(JsonSchema, Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlsPredefinedCfg {
    #[cfg(feature = "midi")]
    #[serde(default)]
    pub(crate) midi_controls: BTreeMap<String, MidiControlPredefined>,
    #[serde(default)]
    pub(crate) hid_controls: BTreeMap<String, HidControlPredefined>,
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct HidControlPredefined {
    pub(crate) r#type: MappedCtls,
    #[serde(deserialize_with = "deserialize_lenient_int_range")]
    pub(crate) range: NumInterval<BaseIntNumT>,
    #[serde(default)]
    pub(crate) properties: Option<AxisProperties>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_lenient_int")]
    pub(crate) initial_value: BaseIntNumT,
    #[serde(
        default,
        rename = "desc",
        alias = "description",
        skip_serializing_if = "DescriptionCfg::is_empty"
    )]
    #[schemars(default)]
    pub(crate) description: DescriptionCfg,
}

#[cfg(feature = "midi")]
#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct MidiControlPredefined {
    pub(crate) midi_message: MidiMessageCfg,
    #[serde(deserialize_with = "deserialize_lenient_int_range")]
    pub(crate) range: NumInterval<BaseIntNumT>,
    #[serde(
        default,
        rename = "desc",
        alias = "description",
        skip_serializing_if = "DescriptionCfg::is_empty"
    )]
    #[schemars(default)]
    pub(crate) description: DescriptionCfg,
}
