use crate::{
    base_num::{BaseAtomicIntNumT, BaseAtomicT, BaseIntNumT, BaseNumT},
    config::WithSelfSanitize,
    device_and_device_manager::{
        AvailableDeviceInfoIface, DeviceClassification, MatchesAvailableDeviceIface, WithDeviceClassification,
    },
    hid_device::{HID_AXIS_MAX_INTERVAL_INT, sanitize_hid_name},
    mapped_controls::MappedCtls,
    num_interval::NumInterval,
    schemas_cfg::DescriptionCfg,
    schemas_common::{
        ControlCfgCommonIface, DeviceCfgCommonIface, EnabledFlagCfg, LastActiveInputIdInfo,
        MarkedAsFromPredefinedControl, ObjId, WithRuntimeId, WithWritebackShadowing, deserialize_device_controls,
        deserialize_lenient_int, deserialize_lenient_int_range, is_false, is_none_or_default,
    },
    schemas_predefined::HidControlPredefined,
    schemas_value::{
        _WithDstRefCount, WithLastKnownIO, WithLastKnownIOSettable, WithNumericValue, WithNumericValueSettable,
    },
};
use crossbeam_utils::CachePadded;
use evdev::FFEffectCode;
use garde::Validate;
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};
use strum_macros::{Display, EnumIter, EnumString};
use traversable::{Traversable, TraversableMut};

use schemars::JsonSchema;
// use serde_valid::Validate;

pub(crate) fn default_vendor_id() -> u16 {
    0x1234
}

pub(crate) fn default_product_id() -> u16 {
    0x5678
}

pub(crate) fn default_version() -> u16 {
    0x0100
}

pub(crate) fn default_max_effects() -> usize {
    16
}

pub(crate) fn default_gain() -> BaseNumT {
    1.0
}

pub(crate) fn default_resolution() -> BaseIntNumT {
    1
}

pub(crate) fn deserialize_jk_device_controls<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, HidControlMatcherCfg>, D::Error> {
    deserialize_device_controls::<'de, D, HidControlMatcherCfg>(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(crate) enum HidMatchingFilterEntryKinds {
    #[serde(with = "serde_regex", rename = "name_regex", alias = "match_name_regex")]
    #[schemars(with = "Option<String>")]
    NameRegex(regex::Regex),
    #[serde(with = "serde_regex", rename = "path_regex", alias = "match_path_regex")]
    #[schemars(with = "Option<String>")]
    PathRegex(regex::Regex),
    #[serde(rename = "bus")]
    BusSpec(HidDeviceBusSpecCfg),
}

impl PartialEq for HidMatchingFilterEntryKinds {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::NameRegex(l0), Self::NameRegex(r0)) => l0.as_str() == r0.as_str(),
            (Self::PathRegex(l0), Self::PathRegex(r0)) => l0.as_str() == r0.as_str(),
            (Self::BusSpec(l0), Self::BusSpec(r0)) => l0 == r0,
            _ => false,
        }
    }
}

impl Default for HidMatchingFilterEntryKinds {
    fn default() -> Self {
        Self::NameRegex(regex::Regex::new(".*").unwrap())
    }
}

#[derive(Default, Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub(crate) struct HidMatchingFilterEntry {
    // #[serde(
    //     default,
    //     alias = "match_virtual",
    //     alias = "match_owned",
    //     skip_serializing_if = "is_false"
    // )]
    // TODO??? pub(crate) match_owned_virtual: bool,
    #[serde(flatten)]
    pub(crate) inner: HidMatchingFilterEntryKinds,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(from = "HidMatchingFilterSerdeHelper", into = "HidMatchingFilterSerdeHelper")]
pub(crate) struct HidMatchingFilter {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) include: Vec<HidMatchingFilterEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) exclude: Vec<HidMatchingFilterEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub(crate) enum HidMatchingFilterSerdeHelper {
    Short(HidMatchingFilterEntry),
    Full {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        include: Vec<HidMatchingFilterEntry>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        exclude: Vec<HidMatchingFilterEntry>,
    },
}

impl From<HidMatchingFilterSerdeHelper> for HidMatchingFilter {
    fn from(value: HidMatchingFilterSerdeHelper) -> Self {
        match value {
            HidMatchingFilterSerdeHelper::Full { include, exclude } => Self { include, exclude },
            HidMatchingFilterSerdeHelper::Short(hid_matching_filter_entry) => {
                let mut tmp: Self = Default::default();
                tmp.include.push(hid_matching_filter_entry);
                tmp
            }
        }
    }
}

impl From<HidMatchingFilter> for HidMatchingFilterSerdeHelper {
    fn from(value: HidMatchingFilter) -> Self {
        if value.exclude.is_empty() && value.include.len() == 1 {
            Self::Short(value.include[0].clone())
        } else {
            Self::Full {
                include: value.include.clone(),
                exclude: value.exclude.clone(),
            }
        }
    }
}

impl MatchesAvailableDeviceIface for HidMatchingFilterEntry {
    fn matches_available_device(&self, available_device_info: &impl AvailableDeviceInfoIface) -> bool {
        match &self.inner {
            HidMatchingFilterEntryKinds::NameRegex(regex) => {
                (!regex.as_str().is_empty()) && regex.is_match(available_device_info.get_name())
            }
            HidMatchingFilterEntryKinds::PathRegex(regex) => available_device_info
                .get_path()
                .is_some_and(|path| (!regex.as_str().is_empty()) && regex.is_match(&path.to_string_lossy())),
            HidMatchingFilterEntryKinds::BusSpec(_hid_device_bus_spec_cfg) => {
                todo!("Bus parameters matching is not yet implemented.")
            }
        }
    }
}

impl MatchesAvailableDeviceIface for HidMatchingFilter {
    fn matches_available_device(&self, available_device_info: &impl AvailableDeviceInfoIface) -> bool {
        ((self.include.is_empty() && !self.exclude.is_empty())
            || self
                .include
                .iter()
                .any(|f| f.matches_available_device(available_device_info)))
            && self
                .exclude
                .iter()
                .all(|f| !f.matches_available_device(available_device_info))
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, PartialEq, EnumIter, EnumString, Display)]
// #[serde(rename_all = "snake_case")]
// #[strum(serialize_all = "snake_case")]
pub(crate) enum HidGrabbing {
    #[default]
    #[serde(rename = "all", alias = "All")]
    All,
    #[serde(rename = "subset", alias = "Subset")]
    Subset(HidMatchingFilter),
}

impl MatchesAvailableDeviceIface for HidGrabbing {
    fn matches_available_device(&self, available_device_info: &impl AvailableDeviceInfoIface) -> bool {
        match self {
            HidGrabbing::All => true,
            HidGrabbing::Subset(hid_matching_filter) => {
                hid_matching_filter.matches_available_device(available_device_info)
            }
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, TraversableMut, Traversable, JsonSchema, PartialEq)]
//#[serde(deny_unknown_fields)]
pub(crate) struct HidMatcherParamsCfg {
    #[serde(flatten)]
    #[traverse(skip)]
    filter: HidMatchingFilter,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[traverse(skip)]
    grab: Option<HidGrabbing>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TraversableMut, Traversable, JsonSchema, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct HidVirtualParamsCfg {
    #[serde(default)]
    // #[serde(skip_serializing_if = "String::is_empty")]
    // TODO: sanitize_hid_name !!! (e.g. it gets truncated before spawhing a device, but need to sanitize it here)
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) persistent: bool,
    #[traverse(skip)]
    #[serde(default)]
    #[serde(alias = "properties")]
    // #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bus: Option<HidDeviceBusSpecCfg>,
    #[traverse(skip)]
    pub(crate) force_feedback: Option<HIDDeviceForceFeedbackCfg>,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    TraversableMut,
    deserialize_untagged_verbose_error::DeserializeUntaggedVerboseError,
    Traversable,
    JsonSchema,
    PartialEq,
)]
#[serde(untagged)]
pub(crate) enum HidVirtualOrMatcherParamsCfg {
    VirtualDevice(HidVirtualParamsCfg),
    DeviceMatcher(HidMatcherParamsCfg),
}

impl Default for HidVirtualOrMatcherParamsCfg {
    fn default() -> Self {
        Self::DeviceMatcher(Default::default())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct HidDeviceClassificationCfg(pub(crate) DeviceClassification);

#[derive(Debug, Clone, Serialize, Deserialize, TraversableMut, Traversable, JsonSchema, Default, PartialEq)]
// #[serde(deny_unknown_fields)]
pub(crate) struct HidDeviceCfg {
    #[garde(skip)]
    #[traverse(skip)]
    #[serde(default, skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(
        default,
        rename = "desc",
        alias = "description",
        skip_serializing_if = "DescriptionCfg::is_empty"
    )]
    #[traverse(skip)]
    #[schemars(default)]
    pub(crate) description: DescriptionCfg,
    #[schemars(skip)]
    #[traverse(skip)]
    #[serde(skip)]
    pub(crate) classification: Option<HidDeviceClassificationCfg>,
    #[serde(flatten)]
    pub(crate) params__: HidVirtualOrMatcherParamsCfg,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_jk_device_controls")]
    pub(crate) controls: BTreeMap<String, HidControlMatcherCfg>,
}

impl DeviceCfgCommonIface for HidDeviceCfg {
    fn is_enabled_mut(&mut self) -> &mut bool {
        &mut self.enabled
    }

    fn _is_virtual(&self) -> bool {
        self.get_classification().is_a_virtual()
    }

    fn is_persistent_mut(&mut self) -> Option<&mut bool> {
        self.virtual_device_persistent_mut()
    }
}

impl WithSelfSanitize for HidDeviceCfg {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, _: Self::SanInputT) {
        if let Some(name) = self.virtual_device_name_mut() {
            *name = sanitize_hid_name(name).to_string();
        }
        if let Some(ff) = self.virtual_device_force_feedback_info_mut() {
            ff.sanitize_inplace(());
        }
    }
}

impl HidDeviceCfg {
    pub(crate) fn new_matcher() -> Self {
        Self {
            params__: HidVirtualOrMatcherParamsCfg::DeviceMatcher(HidMatcherParamsCfg::default()),
            ..Default::default()
        }
    }

    pub(crate) fn new_virtual(name: &str) -> Self {
        Self {
            params__: HidVirtualOrMatcherParamsCfg::VirtualDevice(HidVirtualParamsCfg {
                name: name.to_string(),
                persistent: false,
                bus: Some(Default::default()),
                force_feedback: Default::default(),
            }),
            ..Default::default()
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        *self.enabled
    }

    pub(crate) fn is_persistent(&self) -> bool {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref p) => p.persistent,
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => false,
        }
    }

    pub(crate) fn virtual_device_persistent_mut(&mut self) -> Option<&mut bool> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref mut p) => Some(&mut p.persistent),
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => None,
        }
    }

    #[allow(unused)]
    pub(crate) fn description_ref(&self) -> &str {
        &self.description
    }

    pub(crate) fn virtual_device_name_ref(&self) -> Option<&str> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref p) => Some(&p.name),
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => None,
        }
    }

    pub(crate) fn virtual_device_name_mut(&mut self) -> Option<&mut String> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref mut p) => Some(&mut p.name),
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => None,
        }
    }

    // pub(crate) fn matcher_name_regex_mut(&mut self) -> Option<&mut regex::Regex> {
    //     match self.params__ {
    //         HidVirtualOrMatcherParamsCfg::VirtualDevice(_) => None,
    //         HidVirtualOrMatcherParamsCfg::DeviceMatcher(ref mut p) => Some(&mut p.filter.match_name_regex),
    //     }
    // }

    pub(crate) fn matcher_filter_ref(&self) -> Option<&HidMatchingFilter> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(_) => None,
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(ref p) => Some(&p.filter),
        }
    }

    pub(crate) fn matcher_filter_mut(&mut self) -> Option<&mut HidMatchingFilter> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(_) => None,
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(ref mut p) => Some(&mut p.filter),
        }
    }

    pub(crate) fn matcher_grab_mut(&mut self) -> Option<&mut Option<HidGrabbing>> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(_) => None,
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(ref mut p) => Some(&mut p.grab),
        }
    }

    pub(crate) fn matcher_grab_ref(&self) -> Option<&Option<HidGrabbing>> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(_) => None,
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(ref p) => Some(&p.grab),
        }
    }

    // pub(crate) fn matcher_name_regex_ref(&self) -> Option<&regex::Regex> {
    //     match self.params__ {
    //         HidVirtualOrMatcherParamsCfg::VirtualDevice(_) => None,
    //         HidVirtualOrMatcherParamsCfg::DeviceMatcher(ref p) => Some(&p.filter.match_name_regex),
    //     }
    // }

    pub(crate) fn virtual_device_bus_info_ref(&self) -> Option<&HidDeviceBusSpecCfg> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref p) => p.bus.as_ref(),
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => None,
        }
    }

    pub(crate) fn virtual_device_bus_info_mut(&mut self) -> Option<&mut HidDeviceBusSpecCfg> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref mut p) => p.bus.as_mut(),
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => None,
        }
    }

    pub(crate) fn virtual_device_force_feedback_info_ref(&self) -> Option<&HIDDeviceForceFeedbackCfg> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref p) => p.force_feedback.as_ref(),
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => None,
        }
    }

    pub(crate) fn add_virtual_device_force_feedback_params(&mut self) {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref mut p) => {
                p.force_feedback = Some(Default::default());
            }
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => {
                log::error!(
                    "Force feedback parameters are only available for virtual device config, calling it on device matcher config {self:#?}"
                );
            }
        }
    }

    pub(crate) fn virtual_device_force_feedback_info_mut(&mut self) -> Option<&mut HIDDeviceForceFeedbackCfg> {
        match self.params__ {
            HidVirtualOrMatcherParamsCfg::VirtualDevice(ref mut p) => p.force_feedback.as_mut(),
            HidVirtualOrMatcherParamsCfg::DeviceMatcher(_) => None,
        }
    }

    pub(crate) fn add_special_force_feedback_controls(&mut self) {
        if self.is_a_virtual() && self.virtual_device_force_feedback_info_ref().is_some() {
            for ctl_type in [MappedCtls::ForceFeedbackX, MappedCtls::ForceFeedbackY] {
                if !self.controls.iter().any(|v| v.1.r#type == ctl_type) {
                    self.controls.insert(
                        ctl_type.to_string(),
                        HidControlMatcherCfg {
                            r#type: ctl_type,
                            range: HID_AXIS_MAX_INTERVAL_INT,
                            properties: Default::default(),
                            initial_value: 0,
                            id: Default::default(),
                            last_active_input_info: Default::default(),
                            last_known_io_value: Default::default(),
                            from_predefined: Default::default(),
                            _dst_refs_count: Default::default(),
                            current_value: Default::default(),
                        },
                    );
                }
            }
        }
    }

    pub(crate) fn virtual_device_is_ff_enabled(&self) -> bool {
        if !self.is_a_virtual() {
            log::error!(
                "Trying to get count of FF effects-related info on a device matcher. Only actual for a virtual device."
            );
            return false;
        }
        self.virtual_device_force_feedback_info_ref()
            .as_ref()
            .map(|c| *c.enabled)
            .unwrap_or(false)
    }

    pub(crate) fn virtual_device_fake_accepting_all_effects(&self) -> bool {
        if !self.is_a_virtual() {
            log::error!(
                "Trying to get count of FF effects-related info on a device matcher. Only actual for a virtual device."
            );
            return false;
        }
        self.virtual_device_force_feedback_info_ref()
            .as_ref()
            .map(|c| c.fake_accepting_all_effects)
            .unwrap_or(false)
    }

    pub(crate) fn virtual_device_get_ff_max_effects(&self) -> usize {
        if !self.is_a_virtual() {
            log::error!(
                "Trying to get count of suuported FF effects on a device matcher. Only actual for a virtual device."
            );
            return 0;
        }
        self.virtual_device_force_feedback_info_ref()
            .as_ref()
            .map(|c| c.max_effects)
            .unwrap_or(default_max_effects())
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, PartialOrd, Validate)]
pub(crate) struct AxisProperties {
    #[serde(default = "default_resolution")]
    #[garde(range(min = 0))]
    /// Resolution must be positive
    pub(crate) resolution: BaseIntNumT,
    #[serde(default)]
    #[garde(range(min = 0))]
    /// Fuzz/Flat thresholds must be positive
    pub(crate) fuzz: BaseIntNumT,
    #[serde(default)]
    #[garde(range(min = 0))]
    pub(crate) flat: BaseIntNumT,
}

impl Default for AxisProperties {
    fn default() -> Self {
        Self {
            resolution: 1,
            fuzz: Default::default(),
            flat: Default::default(),
        }
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, Default, EnumIter, EnumString, PartialEq, PartialOrd)]
pub(crate) enum HidDeviceBusType {
    #[default]
    Virtual,
    Usb,
    IsaPnp,
    Isa,
    Gameport,
}

#[derive(
    JsonSchema, Debug, Display, Clone, Serialize, Deserialize, Default, EnumIter, EnumString, PartialEq, PartialOrd,
)]
#[strum(serialize_all = "PascalCase")]
#[strum(ascii_case_insensitive)]
pub(crate) enum HidFfEffect {
    #[default]
    #[serde(alias = "constant")]
    Constant,
    #[serde(alias = "periodic")]
    Periodic,
    #[serde(alias = "rumble")]
    Rumble,
    #[serde(alias = "spring")]
    Spring,
    #[serde(alias = "friction")]
    Friction,
    #[serde(alias = "damper")]
    Damper,
    #[serde(alias = "inertia")]
    Intertia,
    #[serde(alias = "ramp")]
    Ramp,
    #[serde(alias = "square")]
    Square,
    #[serde(alias = "triangle")]
    Triangle,
    #[serde(alias = "sine")]
    Sine,
    #[serde(alias = "saw_up")]
    SawUp,
    #[serde(alias = "saw_down")]
    SawDown,
    #[serde(alias = "custom")]
    Custom,
    #[serde(alias = "gain")]
    Gain,
    #[serde(alias = "autocenter")]
    Autocenter,
}

impl HidFfEffect {
    pub(crate) fn is_supported(&self) -> bool {
        matches!(self, |HidFfEffect::Constant| HidFfEffect::Ramp
            | HidFfEffect::Spring
            //| HidFfEffect::Intertia
            //| HidFfEffect::Damper
            | HidFfEffect::Friction)
    }
    pub(crate) fn is_conditional(&self) -> bool {
        matches!(self, |HidFfEffect::Spring| HidFfEffect::Intertia
            | HidFfEffect::Damper
            | HidFfEffect::Friction)
    }
    pub(crate) fn is_periodic(&self) -> bool {
        matches!(
            self,
            HidFfEffect::Periodic
                | HidFfEffect::Rumble
                | HidFfEffect::Square
                | HidFfEffect::Triangle
                | HidFfEffect::Sine
                | HidFfEffect::SawUp
                | HidFfEffect::SawDown
                | HidFfEffect::Custom
        )
    }
}

impl From<evdev::FFEffectCode> for HidFfEffect {
    fn from(value: evdev::FFEffectCode) -> Self {
        match value {
            FFEffectCode::FF_RUMBLE => Self::Rumble,
            FFEffectCode::FF_PERIODIC => Self::Periodic,
            FFEffectCode::FF_CONSTANT => Self::Constant,
            FFEffectCode::FF_SPRING => Self::Spring,
            FFEffectCode::FF_FRICTION => Self::Friction,
            FFEffectCode::FF_DAMPER => Self::Damper,
            FFEffectCode::FF_INERTIA => Self::Intertia,
            FFEffectCode::FF_RAMP => Self::Ramp,
            FFEffectCode::FF_SQUARE => Self::Square,
            FFEffectCode::FF_TRIANGLE => Self::Triangle,
            FFEffectCode::FF_SINE => Self::Sine,
            FFEffectCode::FF_SAW_UP => Self::SawUp,
            FFEffectCode::FF_SAW_DOWN => Self::SawDown,
            FFEffectCode::FF_CUSTOM => Self::Custom,
            FFEffectCode::FF_GAIN => Self::Gain,
            FFEffectCode::FF_AUTOCENTER => Self::Autocenter,
            _ => unreachable!(),
        }
    }
}

impl From<HidFfEffect> for evdev::FFEffectCode {
    fn from(value: HidFfEffect) -> Self {
        match value {
            HidFfEffect::Rumble => FFEffectCode::FF_RUMBLE,
            HidFfEffect::Periodic => FFEffectCode::FF_PERIODIC,
            HidFfEffect::Constant => FFEffectCode::FF_CONSTANT,
            HidFfEffect::Spring => FFEffectCode::FF_SPRING,
            HidFfEffect::Friction => FFEffectCode::FF_FRICTION,
            HidFfEffect::Damper => FFEffectCode::FF_DAMPER,
            HidFfEffect::Intertia => FFEffectCode::FF_INERTIA,
            HidFfEffect::Ramp => FFEffectCode::FF_RAMP,
            HidFfEffect::Square => FFEffectCode::FF_SQUARE,
            HidFfEffect::Triangle => FFEffectCode::FF_TRIANGLE,
            HidFfEffect::Sine => FFEffectCode::FF_SINE,
            HidFfEffect::SawUp => FFEffectCode::FF_SAW_UP,
            HidFfEffect::SawDown => FFEffectCode::FF_SAW_DOWN,
            HidFfEffect::Custom => FFEffectCode::FF_CUSTOM,
            HidFfEffect::Gain => FFEffectCode::FF_GAIN,
            HidFfEffect::Autocenter => FFEffectCode::FF_AUTOCENTER,
        }
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, Default, PartialEq, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(crate) struct HidDeviceBusSpecCfg {
    #[serde(default)]
    pub(crate) r#type: HidDeviceBusType,
    #[serde(default = "default_vendor_id")]
    pub(crate) vendor_id: u16,
    #[serde(default = "default_product_id")]
    pub(crate) product_id: u16,
    #[serde(default = "default_version")]
    pub(crate) version: u16,
}

pub(crate) fn is_default_ffb_axis_x(ctl: &MappedCtls) -> bool {
    *ctl == default_ffb_axis_x()
}

pub(crate) fn is_default_ffb_axis_y(ctl: &MappedCtls) -> bool {
    *ctl == default_ffb_axis_y()
}

pub(crate) fn default_ffb_axis_x() -> MappedCtls {
    MappedCtls::AbsX
}

pub(crate) fn default_ffb_axis_y() -> MappedCtls {
    MappedCtls::AbsY
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct HIDDeviceForceFeedbackCfg {
    #[serde(skip)]
    #[garde(skip)]
    pub(crate) ffb_sum_xy_symm_norm: Arc<[CachePadded<BaseAtomicT>; 2]>,
    #[garde(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default)]
    #[garde(skip)]
    pub(crate) effects: Vec<HidFfEffect>,
    #[serde(default = "default_max_effects")]
    #[garde(range(min = 1))]
    /// Must support at least 1 effect if enabled
    pub(crate) max_effects: usize,
    #[serde(default = "default_ffb_axis_x", skip_serializing_if = "is_default_ffb_axis_x")]
    #[garde(skip)]
    pub(crate) cond_effects_axis_x: MappedCtls,
    #[serde(default = "default_ffb_axis_y", skip_serializing_if = "is_default_ffb_axis_y")]
    #[garde(skip)]
    pub(crate) cond_effects_axis_y: MappedCtls,
    #[serde(default = "default_gain")]
    #[serde(skip)]
    #[allow(unused)]
    #[garde(range(min = 0.0))]
    pub(crate) gain: BaseNumT,
    #[serde(default)]
    #[serde(skip)]
    #[allow(unused)]
    #[garde(skip)]
    pub(crate) autocenter: bool,
    #[serde(default)]
    #[serde(skip_serializing_if = "is_false")]
    #[garde(skip)]
    pub(crate) fake_accepting_all_effects: bool,
}

impl PartialEq for HIDDeviceForceFeedbackCfg {
    fn eq(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.effects == other.effects
            && self.max_effects == other.max_effects
            && self.cond_effects_axis_x == other.cond_effects_axis_x
            && self.cond_effects_axis_y == other.cond_effects_axis_y
            && self.gain == other.gain
            && self.autocenter == other.autocenter
            && self.fake_accepting_all_effects == other.fake_accepting_all_effects
    }
}

impl WithSelfSanitize for HIDDeviceForceFeedbackCfg {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
        if self.effects.is_empty() {
            log::warn!(
                "Force feedback is enabled, but the list of effects is empty. \
                Adding Constant force to avoid confusion"
            );
            self.effects.push(HidFfEffect::Constant);
        }
        if !self.cond_effects_axis_x.is_absolute() {
            self.cond_effects_axis_x = default_ffb_axis_x()
        }
        if !self.cond_effects_axis_y.is_absolute() {
            self.cond_effects_axis_y = default_ffb_axis_y()
        }
    }
}

impl Default for HIDDeviceForceFeedbackCfg {
    fn default() -> Self {
        Self {
            ffb_sum_xy_symm_norm: Default::default(),
            enabled: Default::default(),
            effects: Default::default(),
            max_effects: 16,
            fake_accepting_all_effects: false,
            cond_effects_axis_x: default_ffb_axis_x(),
            cond_effects_axis_y: default_ffb_axis_y(),
            gain: 1.0,
            autocenter: false,
        }
    }
}

impl MarkedAsFromPredefinedControl for HidControlMatcherCfg {
    fn set_from_predefined_control_marker(&mut self, v: String) {
        self.from_predefined = v
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TraversableMut, Traversable, JsonSchema, Default)]
pub(crate) struct HidControlMatcherCfg {
    #[traverse(skip)]
    pub(crate) r#type: MappedCtls,
    #[serde(skip)]
    #[traverse(skip)]
    #[serde(default)]
    pub(crate) from_predefined: String,
    #[traverse(skip)]
    #[serde(deserialize_with = "deserialize_lenient_int_range")]
    pub(crate) range: NumInterval<BaseIntNumT>,
    #[traverse(skip)]
    #[serde(skip_serializing_if = "is_none_or_default")]
    pub(crate) properties: Option<AxisProperties>,
    #[serde(default)]
    #[serde(skip_serializing_if = "crate::schemas_common::is_zero_base_int")]
    #[serde(deserialize_with = "deserialize_lenient_int")]
    pub(crate) initial_value: BaseIntNumT,
    #[serde(skip)]
    #[traverse(skip)]
    pub(crate) id: ObjId,
    #[serde(skip)]
    #[traverse(skip)]
    last_active_input_info: LastActiveInputIdInfo,
    #[serde(skip)]
    #[traverse(skip)]
    last_known_io_value: Arc<CachePadded<BaseAtomicIntNumT>>,
    #[serde(skip)]
    #[traverse(skip)]
    current_value: Arc<CachePadded<BaseAtomicIntNumT>>,
    #[serde(skip)]
    #[traverse(skip)]
    _dst_refs_count: Arc<CachePadded<AtomicUsize>>,
}

impl PartialOrd for HidControlMatcherCfg {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match self.r#type.partial_cmp(&other.r#type) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        // match self.from_predefined.partial_cmp(&other.from_predefined) {
        //     Some(core::cmp::Ordering::Equal) => {}
        //     ord => return ord,
        // }
        match self.range.partial_cmp(&other.range) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        match self.properties.partial_cmp(&other.properties) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        match self.initial_value.partial_cmp(&other.initial_value) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        self.id.partial_cmp(&other.id)
    }
}

impl WithWritebackShadowing for HidControlMatcherCfg {
    type LastActiveInputIdInT = usize;
    type LastActiveInputIdOutT = usize;
    fn writeback_shadowing_set_last_active_input_id(&self, mapping_id: usize) {
        self.last_active_input_info.0.store(mapping_id, Relaxed);
    }

    fn writeback_shadowing_get_last_active_input_id(&self) -> usize {
        self.last_active_input_info.0.load(Relaxed)
    }

    fn writeback_shadowing_reset(&self) {
        self.last_active_input_info.0.store(Default::default(), Relaxed);
    }
}

impl HidControlMatcherCfg {
    pub(crate) fn current_value_ptr_ref(&self) -> &Arc<CachePadded<BaseAtomicIntNumT>> {
        &self.current_value
    }
}

impl ControlCfgCommonIface for HidControlMatcherCfg {
    fn get_ctl_type(&self) -> MappedCtls {
        self.r#type
    }
}

impl WithLastKnownIOSettable for HidControlMatcherCfg {
    type LastKnownIOSettableValueT = <Self as WithLastKnownIO>::LastKnownIOValueT;

    fn set_last_known_io(&self, v: Self::LastKnownIOSettableValueT) {
        self.last_known_io_value.store(v, Relaxed);
    }
}

impl WithNumericValue for HidControlMatcherCfg {
    type ValueT = BaseIntNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        self.current_value.load(Relaxed)
    }
}

impl WithNumericValueSettable for HidControlMatcherCfg {
    fn set_numeric_value(&self, v: Self::ValueT) {
        self.current_value.store(v, Relaxed);
    }
}

impl WithLastKnownIO for HidControlMatcherCfg {
    type LastKnownIOValueT = BaseIntNumT;
    fn get_last_known_io(&self) -> BaseIntNumT {
        self.last_known_io_value.load(Relaxed)
    }
}

impl From<HidControlPredefined> for HidControlMatcherCfg {
    fn from(predef: HidControlPredefined) -> Self {
        Self {
            r#type: predef.r#type,
            from_predefined: Default::default(),
            range: predef.range,
            properties: predef.properties,
            initial_value: predef.initial_value,
            id: Default::default(),
            last_active_input_info: Default::default(),
            last_known_io_value: Arc::new(CachePadded::new(BaseAtomicIntNumT::from(predef.initial_value))),
            _dst_refs_count: Default::default(),
            current_value: Default::default(),
        }
    }
}

impl From<String> for HidControlMatcherCfg {
    fn from(value: String) -> Self {
        Self {
            from_predefined: value,
            ..Default::default()
        }
    }
}

impl PartialEq for HidControlMatcherCfg {
    fn eq(&self, other: &Self) -> bool {
        self.r#type == other.r#type
            && self.range == other.range
            && self.properties == other.properties
            && self.initial_value == other.initial_value
    }
}

impl HidControlMatcherCfg {
    pub(crate) fn get_interval(&self) -> NumInterval<BaseIntNumT> {
        self.range
    }
}

impl _WithDstRefCount for HidControlMatcherCfg {
    fn _get_dst_refs_count(&self) -> usize {
        self._dst_refs_count.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn _set_dst_refs_count(&mut self, refs_count: usize) {
        self._dst_refs_count
            .store(refs_count, std::sync::atomic::Ordering::Relaxed)
    }
}

impl WithRuntimeId for HidControlMatcherCfg {
    fn get_id(&self) -> ObjId {
        self.id
    }

    fn assign_new_id(&mut self) {
        self.id = Default::default()
    }
}
