use std::{
    collections::BTreeMap,
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use deserialize_untagged_verbose_error::DeserializeUntaggedVerboseError;
use num_traits::Zero;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    base_num::{BaseIntNumT, BaseNumT},
    device_and_device_manager::WithDeviceClassification,
    mapped_controls::MappedCtls,
    num_interval::NumInterval,
};

#[derive(Serialize, Debug, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ObjId(usize);

impl DerefMut for ObjId {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl std::fmt::Display for ObjId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.to_string())
    }
}

impl ObjId {
    pub(crate) fn new_next() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        if crate::config::MORE_DEBUG {
            dbg!(format!("New id: {}", COUNTER.load(Ordering::Relaxed)));
        }
        Self(COUNTER.fetch_add(1, Ordering::Relaxed) as usize)
    }
}

impl Default for ObjId {
    fn default() -> Self {
        Self::new_next()
    }
}

impl From<usize> for ObjId {
    fn from(value: usize) -> Self {
        Self(value)
    }
}

impl Deref for ObjId {
    type Target = usize;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[allow(unused)]
#[derive(Debug, Clone)]
pub(crate) struct CfgOpjectIdPath(Vec<ObjId>);

// ---------------------------------------

#[derive(Debug, Clone, JsonSchema)]
pub(crate) struct LastActiveInputIdInfo(pub(crate) Arc<AtomicUsize>);
impl Default for LastActiveInputIdInfo {
    fn default() -> Self {
        Self(Arc::new(Default::default()))
    }
}

pub(crate) trait WithWritebackShadowing {
    type LastActiveInputIdInT: Default + Into<Self::LastActiveInputIdOutT> + PartialEq + Copy;
    type LastActiveInputIdOutT: Default + From<Self::LastActiveInputIdInT> + PartialEq;
    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT);
    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT;
    #[allow(unused)]
    fn writeback_shadowing_reset(&self);
    fn writeback_is_shadowed(&self, is_base_tick: bool, active_input_id: Self::LastActiveInputIdInT) -> bool {
        let last_input_id = self.writeback_shadowing_get_last_active_input_id();
        is_base_tick
            && last_input_id != Self::LastActiveInputIdOutT::from(Self::LastActiveInputIdInT::default())
            && last_input_id != active_input_id.into()
    }
}

// ---------------------------------------
pub(crate) fn is_none_or_default<T: Default + PartialEq>(opt: &Option<T>) -> bool {
    opt.as_ref().is_none_or(|val| val == &T::default())
}

pub(crate) fn is_false(b: &bool) -> bool {
    !b
}

#[allow(unused)]
pub(crate) fn is_true(b: &bool) -> bool {
    *b
}

pub(crate) fn is_zero(v: &BaseNumT) -> bool {
    v.is_zero()
}

pub(crate) fn is_zero_base_int(v: &BaseIntNumT) -> bool {
    v.is_zero()
}

pub(crate) fn default_true() -> bool {
    true
}

pub(crate) const fn default_false() -> bool {
    false
}

pub(crate) const fn default_one() -> BaseNumT {
    1.0
}

// ------------------------

pub(crate) fn deserialize_lenient_int<'de, D>(deserializer: D) -> Result<BaseIntNumT, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum IntOrFloat {
        Int(BaseIntNumT),
        Float(f32),
    }

    match IntOrFloat::deserialize(deserializer)? {
        IntOrFloat::Int(i) => Ok(i),
        IntOrFloat::Float(f) => Ok(f as BaseIntNumT),
    }
}

// ----------------------------

pub(crate) fn deserialize_lenient_int_range<'de, D>(deserializer: D) -> Result<NumInterval<BaseIntNumT>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum IntOrFloat {
        Int(NumInterval<BaseIntNumT>),
        Float(NumInterval<BaseNumT>),
    }

    match IntOrFloat::deserialize(deserializer)? {
        IntOrFloat::Int(i) => Ok(i),
        IntOrFloat::Float(f) => Ok(f.cast::<_>().unwrap()),
    }
}

// ---------------------------------------

pub(crate) trait MarkedAsFromPredefinedControl {
    fn set_from_predefined_control_marker(&mut self, v: String);
}

#[derive(JsonSchema, DeserializeUntaggedVerboseError)]
#[serde(untagged)]
enum DeviceControlCfgVariations<T> {
    FullSpec(T),
    PredefinedControlRef(String),
}
pub(crate) fn deserialize_device_controls<
    'de,
    D: Deserializer<'de>,
    T: MarkedAsFromPredefinedControl + Default + Deserialize<'de>,
>(
    deserializer: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    let tmp = BTreeMap::deserialize(deserializer)?;
    let mut res: BTreeMap<String, T> = Default::default();
    for v in tmp {
        match v.1 {
            DeviceControlCfgVariations::FullSpec(cm) => {
                let _ = res.insert(v.0, cm);
            }
            DeviceControlCfgVariations::PredefinedControlRef(s) => {
                let mut cm = T::default();
                cm.set_from_predefined_control_marker(s);
                let _ = res.insert(v.0, cm);
            }
        }
    }

    Ok(res)
}

pub(crate) trait WithRuntimeId {
    fn get_id(&self) -> ObjId;
    fn assign_new_id(&mut self);
}

// ----------------------------
pub(crate) trait ControlCfgCommonIface {
    fn get_ctl_type(&self) -> MappedCtls;
}

// ----------------------------

#[derive(JsonSchema, Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub(crate) struct EnabledFlagCfg(pub(crate) bool);

impl EnabledFlagCfg {
    pub(crate) fn is_default(&self) -> bool {
        self.0 == default_enabled_flag_inner()
    }
}

impl DerefMut for EnabledFlagCfg {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Deref for EnabledFlagCfg {
    type Target = bool;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Default for EnabledFlagCfg {
    fn default() -> Self {
        Self(default_enabled_flag_inner())
    }
}

const fn default_enabled_flag_inner() -> bool {
    true
}

// -----------------------------------------

pub(crate) trait DeviceCfgCommonIface: WithDeviceClassification {
    fn is_enabled_mut(&mut self) -> &mut bool;
    fn is_persistent_mut(&mut self) -> Option<&mut bool>;
    fn _is_virtual(&self) -> bool;
}
