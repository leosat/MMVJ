// ----------------------------------
// Value types hier:
// ----------------------------------
// 1. Src or Dst
// 2. Static|(Src) or Dynamic(Src or Dst) or Void|(Dst)
// 3. VarRef(Dynamic) or DeviceControlMatcher(Dynamic)

use std::{
    cell::Cell,
    fmt::Display,
    ops::{Deref, DerefMut},
    sync::{Arc, atomic::Ordering::Relaxed},
};

use crate::{
    base_num::{BaseIntNumT, base_num_to_base_int},
    config::WithSelfSanitize,
    relativity::Relativity,
    schemas_common::{LastActiveInputIdInfo, WithWritebackShadowing},
    schemas_mapping::{_WithMappingTriggerPredicateEval, MappingTriggerPredicate},
    tfm_exec::TfmExecCtx,
};
use crate::{
    num_interval::UNIT_INTERVAL,
    schemas_value_port::{WithNumIntervalSanitizerStatic, WithNumericValueSanitizerStatic},
};
use crate::{num_interval::ZERO_INTERVAL, schemas_mapping::WithMappingTriggerPredicateMut};
use crossbeam_utils::CachePadded;
use deserialize_untagged_verbose_error::DeserializeUntaggedVerboseError;
use garde::{Validate, rules::range::Bounds};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use traversable::{Traversable, TraversableMut};

use crate::{
    base_num::{BaseAtomicT, BaseNumT},
    num_interval::{NumInterval, NumIntervalValue},
    schemas_common::{ObjId, WithRuntimeId},
    schemas_control_matcher::ControlMatchers,
};

const XRC_SINK_VALUE_INTERVAL: NumInterval<BaseNumT> = NumInterval {
    from: -8675309.0,
    to: 8675309.0,
};

// --------------------------------------------------------

pub(crate) trait ValueEndpointIface:
    Clone
    // + crate::schemas_value_port::TfmPolicyDefaultChoice
    + From<ValueTargets>
    + std::fmt::Debug
    + Default
    + PartialEq
    + PartialOrd
    + WithRelativity
    + WithDeviceControlMatcherRef
    + WithVariableRef
    + WithWritebackShadowing<LastActiveInputIdInT = usize, LastActiveInputIdOutT = Option<usize>>
    + WithNumInterval
    + WithNumIntervalSettable
    + WithNumericValue
    + WithLastKnownIO
    + WithLastKnownIOSettable<LastKnownIOSettableValueT = BaseNumT>
    + WithNumericValueSettable
    + WithNumericValueSanitizerStatic
    + WithNumIntervalSanitizerStatic
    + WithSelfSanitize<SanInputT = ()>
    + for<'a> WithMappingTriggerPredicateMut<PredicateMutT<'a> = Option<&'a mut MappingTriggerPredicate>>
    + Serialize
    + for<'de> Deserialize<'de>
    + JsonSchema
    + Traversable
    + TraversableMut
{
    fn value_is_static(&self) -> bool;
    fn value_identity(&self) -> String;

    #[allow(unused)]
    fn value_is_src(&self) -> bool;
    #[allow(unused)]
    fn value_is_dst(&self) -> bool;
    #[allow(unused)]
    fn value_is_xrc(&self) -> bool;

    fn value_is_xrc_sink(&self) -> bool;
    fn value_is_void(&self) -> bool;
}

pub(crate) trait _WithDstRefCount {
    fn _get_dst_refs_count(&self) -> usize;
    fn _set_dst_refs_count(&mut self, refs_count: usize);
}

// -------------------------------
pub(crate) struct TfmValueData<ValueT: NumIntervalValue> {
    pub(crate) value: ValueT,
    pub(crate) interval: NumInterval<ValueT>,
    pub(crate) relativity: Relativity,
}

// -------------------------------
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, JsonSchema)]
pub(crate) struct InputValueMetadata<ValueT: NumIntervalValue> {
    #[serde(
        rename = "in_range",
        alias = "in_interval",
        alias = "input_range",
        alias = "input_interval"
    )]
    pub(crate) interval: NumInterval<ValueT>,
    #[serde(rename = "in_relativity")]
    pub(crate) relativity: Relativity,
}

// --------------------------

#[derive(Clone, Copy, PartialEq)]
#[repr(i8)]
pub(crate) enum Clipping {
    Underflow = -1,
    Overflow = 1,
}

pub(crate) trait ClippingIface {
    fn is_not_clipping(&self) -> bool;
    fn _is_underflow(&self) -> bool;
    fn _is_overflow(&self) -> bool;
}

impl ClippingIface for Option<Clipping> {
    fn is_not_clipping(&self) -> bool {
        self.is_none()
    }
    fn _is_underflow(&self) -> bool {
        matches!(self, Some(Clipping::Underflow))
    }
    fn _is_overflow(&self) -> bool {
        matches!(self, Some(Clipping::Overflow))
    }
}

// --------------------------
pub(crate) trait _WithClippingState {
    fn get_clipping_state(&self) -> Option<Clipping>;
    fn set_clipping_state(&self, clipping: Option<Clipping>);
}

// --------------------------
/// The point of this trait vs WithNumericValue trait is to give access to memorized
/// last input/output value(s) which is different from giving access to the current one.
/// The difference takes place for relative values, where current (in-the-moment) value may be 0,
/// whereas last memorized input or output may be != 0. In other cases both traits if implemented
/// may return the same value.
pub(crate) trait WithLastKnownIO {
    type LastKnownIOValueT;
    fn get_last_known_io(&self) -> Self::LastKnownIOValueT;
}

pub(crate) trait WithLastKnownIOSettable: WithLastKnownIO {
    type LastKnownIOSettableValueT;
    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT);
}

pub(crate) trait WithRelativity {
    fn get_relativity(&self) -> Relativity;
}

pub(crate) trait WithRelativityRef {
    fn relativity_ref(&self) -> &Relativity;
}

impl<T: WithRelativityRef> WithRelativity for T {
    fn get_relativity(&self) -> Relativity {
        *(self.relativity_ref())
    }
}

pub(crate) trait _WithRelativitySettable {
    fn with_relativity(&mut self, relativity: Relativity) -> &mut Self;
    fn set_relativity(&mut self, relativity: Relativity);
}

impl<T: _WithRelativityMut> _WithRelativitySettable for T {
    fn with_relativity(&mut self, relativity: Relativity) -> &mut Self {
        self.set_relativity(relativity);
        self
    }
    fn set_relativity(&mut self, relativity: Relativity) {
        *self.relativity_mut() = relativity
    }
}

pub(crate) trait _WithRelativityMut {
    fn relativity_mut(&mut self) -> &mut Relativity;
}

pub(crate) trait WithNumericValue {
    type ValueT: NumIntervalValue;
    fn get_numeric_value(&self) -> Self::ValueT;
}

/// This trait sets a numeric value within configuration tree/transformation state cache.
/// NB: its impl is not actually meant to write to any devices, separate API is used for that!
pub(crate) trait WithNumericValueSettable: WithNumericValue {
    fn set_numeric_value(&self, value: Self::ValueT);
}

pub(crate) trait WithNumInterval: WithNumericValue {
    fn get_interval(&self) -> NumInterval<Self::ValueT>;
    fn is_interval_auto(&self) -> bool {
        true
    }
    #[allow(unused)]
    fn is_interval_manual(&self) -> bool {
        !self.is_interval_auto()
    }
}

pub(crate) trait WithNumIntervalMut: WithNumericValue {
    fn interval_mut(&mut self) -> &mut NumInterval<Self::ValueT>;
}

//--------------------------------------------------
pub(crate) trait WithNumIntervalSettable: WithNumInterval {
    fn set_interval(&mut self, interval: NumInterval<Self::ValueT>);
    fn set_interval_auto(&mut self, interval: NumInterval<Self::ValueT>) {
        self.set_interval(interval);
    }
    fn set_interval_manual(&mut self, interval: NumInterval<Self::ValueT>) {
        self.set_interval(interval);
    }
}

pub(crate) mod variable_value_serde {
    use super::*;

    pub(crate) fn serialize<S>(
        value: &AutoOrManual<Arc<CachePadded<BaseAtomicT>>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        #[cfg(feature = "base_num_f64")]
        return serializer.serialize_f64(value.load(std::sync::atomic::Ordering::Relaxed));
        #[cfg(not(feature = "base_num_f64"))]
        return serializer.serialize_f32(value.load(std::sync::atomic::Ordering::Relaxed));
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<AutoOrManual<Arc<CachePadded<BaseAtomicT>>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[cfg(feature = "base_num_f64")]
        let value = f64::deserialize(deserializer)?;
        #[cfg(not(feature = "base_num_f64"))]
        let value = f32::deserialize(deserializer)?;
        Ok(AutoOrManual::Manual(Arc::new(CachePadded::new(BaseAtomicT::new(
            value,
        )))))
    }
}

#[derive(Clone, JsonSchema, Debug, Deserialize, Serialize, TraversableMut, Traversable, Default)]
pub(crate) struct VariableCfg {
    #[traverse(skip)]
    #[serde(alias = "range")]
    #[serde(rename = "range")]
    pub(crate) interval: NumInterval<BaseNumT>,
    #[traverse(skip)]
    #[serde(serialize_with = "variable_value_serde::serialize")]
    #[serde(deserialize_with = "variable_value_serde::deserialize")]
    #[serde(skip_serializing_if = "AutoOrManual::is_auto")]
    #[schemars(skip)] // TODO: implement schema!
    #[serde(default)]
    pub(crate) value: AutoOrManual<Arc<CachePadded<BaseAtomicT>>>,
    #[serde(skip)]
    #[traverse(skip)]
    last_known_io_value: Arc<CachePadded<BaseAtomicT>>,
    #[traverse(skip)]
    #[serde(default, alias = "rel", skip_serializing_if = "Relativity::is_absolute")]
    pub(crate) relativity: Relativity,
    #[serde(skip)]
    #[schemars(skip)]
    #[traverse(skip)]
    pub(crate) id: ObjId,
    #[cfg(feature = "gui")]
    #[serde(skip)]
    #[schemars(skip)]
    #[traverse(skip)]
    pub(crate) manual_value_restore_checkpoint: BaseNumT,
    #[serde(skip)]
    #[traverse(skip)]
    last_active_input_info: LastActiveInputIdInfo,
}

impl PartialOrd for VariableCfg {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match self.interval.partial_cmp(&other.interval) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }

        #[cfg(feature = "gui")]
        match self
            .manual_value_restore_checkpoint
            .partial_cmp(&other.manual_value_restore_checkpoint)
        {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        };

        self.id.partial_cmp(&other.id)
    }
}

impl WithLastKnownIOSettable for VariableCfg {
    type LastKnownIOSettableValueT = BaseNumT;

    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        self.last_known_io_value.store(value, Relaxed)
    }
}

impl WithLastKnownIO for VariableCfg {
    type LastKnownIOValueT = BaseNumT;

    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        self.last_known_io_value.load(Relaxed)
    }
}

impl WithWritebackShadowing for VariableCfg {
    type LastActiveInputIdInT = usize;
    type LastActiveInputIdOutT = usize;
    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
        self.last_active_input_info.0.store(active_input_id, Relaxed);
    }

    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        self.last_active_input_info.0.load(Relaxed)
    }

    fn writeback_shadowing_reset(&self) {
        self.last_active_input_info.0.store(Default::default(), Relaxed);
    }
}

// -------------------------------------
#[derive(Default, Clone, Copy)]
pub(crate) enum CfgSanitizeCtx {
    #[default]
    General,
    #[cfg(feature = "gui")]
    PostRestore,
}

impl WithSelfSanitize for VariableCfg {
    type SanInputT = CfgSanitizeCtx;

    fn sanitize_inplace(&mut self, san_ctx: Self::SanInputT) {
        let mut value = self.get_numeric_value();

        #[cfg(feature = "gui")]
        if let CfgSanitizeCtx::PostRestore = san_ctx {
            value = self.manual_value_restore_checkpoint;
        } else {
            self.manual_value_restore_checkpoint = value;
        }

        if self.relativity.is_relative() {
            if self.value.is_manual() {
                self.value = self.value.clone().make_auto();
            }
            if !self.interval.is_symm_around_zero() {
                let m = self.interval.from().abs().max(self.interval.to().abs());
                self.interval = NumInterval::new(-m, m);
            }
        }

        if self.relativity.is_absolute() {
            self.set_numeric_value(self.interval.clamp(value));
        }
    }
}

impl WithNumIntervalMut for VariableCfg {
    fn interval_mut(&mut self) -> &mut NumInterval<Self::ValueT> {
        &mut self.interval
    }
}

impl PartialEq for VariableCfg {
    fn eq(&self, other: &Self) -> bool {
        self.interval == other.interval && self.id == other.id && {
            if self.value.is_manual() && other.value.is_manual() {
                let check;
                #[cfg(feature = "gui")]
                {
                    check = self.manual_value_restore_checkpoint == other.manual_value_restore_checkpoint;
                }
                #[cfg(not(feature = "gui"))]
                {
                    check = self.get_numeric_value() == other.get_numeric_value();
                }
                check
            } else if self.value.is_auto() && other.value.is_auto() {
                true // non-serialized values are not accounted for in comparison
            } else {
                false
            }
        }
    }
}

impl VariableCfg {
    pub(crate) fn new(interval: NumInterval<BaseNumT>, relativity: Relativity) -> Self {
        Self {
            interval,
            relativity,
            ..Default::default()
        }
        .to_sanitized(CfgSanitizeCtx::General)
    }

    pub(crate) fn current_value_ptr_ref(&self) -> &Arc<CachePadded<BaseAtomicT>> {
        &self.value
    }
}

impl WithRuntimeId for VariableCfg {
    fn get_id(&self) -> ObjId {
        self.id
    }

    fn assign_new_id(&mut self) {
        self.id = Default::default()
    }
}

// impl Display for VariableState {
//     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
//         f.write_str(&self.to_string())
//     }
// }

impl WithNumericValue for VariableCfg {
    fn get_numeric_value(&self) -> BaseNumT {
        self.value.load(std::sync::atomic::Ordering::Relaxed) as BaseNumT
    }

    type ValueT = BaseNumT;
}

impl WithRelativityRef for VariableCfg {
    fn relativity_ref(&self) -> &Relativity {
        &self.relativity
    }
}

impl _WithRelativityMut for VariableCfg {
    fn relativity_mut(&mut self) -> &mut Relativity {
        &mut self.relativity
    }
}

impl WithNumInterval for VariableCfg {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        self.interval
    }
}

#[derive(JsonSchema, Debug, Clone, Deserialize, Serialize, TraversableMut, Traversable)]
pub(crate) struct VariableRef {
    #[traverse(skip)]
    #[serde(
        default = "MappingTriggerPredicate::default",
        skip_serializing_if = "MappingTriggerPredicate::is_default"
    )]
    pub(crate) triggers_mapping: MappingTriggerPredicate,
    #[traverse(skip)]
    #[serde(alias = "var")]
    #[serde(rename = "var")]
    pub(crate) variable_key: String,
    #[serde(skip)]
    #[serde(default = "dummy_variable")]
    pub(crate) variable: VariableCfg,
}

impl WithWritebackShadowing for VariableRef {
    type LastActiveInputIdInT = <VariableCfg as WithWritebackShadowing>::LastActiveInputIdInT;
    type LastActiveInputIdOutT = <VariableCfg as WithWritebackShadowing>::LastActiveInputIdOutT;

    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
        self.variable
            .writeback_shadowing_set_last_active_input_id(active_input_id);
    }

    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        self.variable.writeback_shadowing_get_last_active_input_id()
    }

    fn writeback_shadowing_reset(&self) {
        self.variable.writeback_shadowing_reset();
    }
}

impl WithWritebackShadowing for DeviceControlMatcherRef {
    type LastActiveInputIdInT = <ControlMatchers as WithWritebackShadowing>::LastActiveInputIdInT;
    type LastActiveInputIdOutT = <ControlMatchers as WithWritebackShadowing>::LastActiveInputIdOutT;

    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
        self.control_matcher
            .writeback_shadowing_set_last_active_input_id(active_input_id);
    }

    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        self.control_matcher.writeback_shadowing_get_last_active_input_id()
    }

    fn writeback_shadowing_reset(&self) {
        self.control_matcher.writeback_shadowing_reset();
    }
}

impl PartialEq for VariableRef {
    fn eq(&self, other: &Self) -> bool {
        self.variable_key == other.variable_key
    }
}

pub(crate) fn dummy_variable() -> VariableCfg {
    VariableCfg::new(ZERO_INTERVAL, Relativity::Abs)
}

impl Eq for VariableRef {}

impl Ord for VariableRef {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.partial_cmp(other)
            .expect("Variable refs can always be compared based on variable name.")
    }
}

#[allow(clippy::non_canonical_partial_ord_impl)]
impl PartialOrd for VariableRef {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match self.variable_key.partial_cmp(&other.variable_key) {
            Some(core::cmp::Ordering::Equal) => Some(std::cmp::Ordering::Equal),
            ord => ord,
        }
    }
}

// -------------------------------------------------
pub(crate) trait WithVariableRef {
    fn get_variable_ref(&self) -> Option<&VariableRef>;
}

impl WithVariableRef for DynValueRefs {
    fn get_variable_ref(&self) -> Option<&VariableRef> {
        if let DynValueRefs::Variable(v) = self {
            Some(v)
        } else {
            None
        }
    }
}

impl WithVariableRef for ValueSrcs {
    fn get_variable_ref(&self) -> Option<&VariableRef> {
        if let Self::Dynamic(d) = self {
            d.get_variable_ref()
        } else {
            None
        }
    }
}

impl WithLastKnownIO for ValueDsts {
    type LastKnownIOValueT = BaseNumT;

    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        match self {
            ValueDsts::Dynamic(d) => d.get_last_known_io(),
            ValueDsts::Void(_) => Default::default(),
        }
    }
}

impl WithLastKnownIOSettable for ValueDsts {
    type LastKnownIOSettableValueT = BaseNumT;

    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        match self {
            ValueDsts::Dynamic(d) => d.set_last_known_io(value),
            ValueDsts::Void(_) => {}
        }
    }
}

impl WithVariableRef for ValueDsts {
    fn get_variable_ref(&self) -> Option<&VariableRef> {
        if let Self::Dynamic(d) = self {
            d.get_variable_ref()
        } else {
            None
        }
    }
}

impl WithVariableRef for ValueXrcs {
    fn get_variable_ref(&self) -> Option<&VariableRef> {
        if let Self::Dynamic(d) = self {
            d.get_variable_ref()
        } else {
            None
        }
    }
}

// -------------------------------------------------
// #[allow(unused)]
// pub(crate) type DeviceControlMatcherKey<'k> = (&'k str, &'k str);
// pub(crate) trait WithDeviceControlMatcherKey {
//     fn _get_device_control_matcher_key(&self) -> Option<DeviceControlMatcherKey<'_>>;
// }

pub(crate) trait WithDeviceControlMatcherRef {
    fn get_device_control_matcher_ref(&self) -> Option<&DeviceControlMatcherRef>;
}
// ----------------------------------------------------

impl WithDeviceControlMatcherRef for ValueSrcs {
    fn get_device_control_matcher_ref(&self) -> Option<&crate::schemas_value::DeviceControlMatcherRef> {
        if let Self::Dynamic(DynValueRefs::DeviceControlMatcher(d)) = self {
            Some(d)
        } else {
            None
        }
    }
}

impl WithDeviceControlMatcherRef for ValueDsts {
    fn get_device_control_matcher_ref(&self) -> Option<&crate::schemas_value::DeviceControlMatcherRef> {
        if let Self::Dynamic(DynValueRefs::DeviceControlMatcher(d)) = self {
            Some(d)
        } else {
            None
        }
    }
}

// -----------------------------------------

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, TraversableMut, Traversable)]
pub(crate) struct DeviceControlMatcherRef {
    #[traverse(skip)]
    #[serde(default, skip_serializing_if = "MappingTriggerPredicate::is_default")]
    pub(crate) triggers_mapping: MappingTriggerPredicate,
    #[serde(rename = "dev")]
    #[serde(alias = "device")]
    #[serde(alias = "device-matcher")]
    #[traverse(skip)]
    pub(crate) device_matcher_key: String,
    #[serde(rename = "ctl")]
    #[serde(alias = "control")]
    #[serde(alias = "control-matcher")]
    #[traverse(skip)]
    pub(crate) control_matcher_key: String,
    #[serde(skip)]
    #[serde(default = "dummy_control_matcher")]
    pub(crate) control_matcher: ControlMatchers,
}

impl PartialEq for DeviceControlMatcherRef {
    fn eq(&self, other: &Self) -> bool {
        self.device_matcher_key == other.device_matcher_key && self.control_matcher_key == other.control_matcher_key
    }
}

impl _WithMappingTriggerPredicateEval for ValueSrcs {
    fn eval_mapping_predicate(&self, exe_ctx: Option<&impl TfmExecCtx>) -> bool {
        match self {
            ValueSrcs::Static(_) => false,
            ValueSrcs::Dynamic(d) => d.eval_mapping_predicate(exe_ctx),
        }
    }
}

impl _WithMappingTriggerPredicateEval for DynValueRefs {
    fn eval_mapping_predicate(&self, exe_ctx: Option<&impl TfmExecCtx>) -> bool {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => {
                if let Some(ctx) = exe_ctx {
                    d.triggers_mapping._evaluate(self.get_numeric_value(), ctx)
                } else {
                    d.triggers_mapping._evaluate(self.get_numeric_value(), &())
                }
            }
            DynValueRefs::Variable(v) => {
                if let Some(ctx) = exe_ctx {
                    v.triggers_mapping._evaluate(self.get_numeric_value(), ctx)
                } else {
                    v.triggers_mapping._evaluate(self.get_numeric_value(), &())
                }
            }
        }
    }
}

impl WithMappingTriggerPredicateMut for DynValueRefs {
    type PredicateMutT<'s>
        = &'s mut MappingTriggerPredicate
    where
        Self: 's;

    fn triggers_mapping_pred_mut(&mut self) -> Self::PredicateMutT<'_> {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => &mut d.triggers_mapping,
            DynValueRefs::Variable(v) => &mut v.triggers_mapping,
        }
    }
}

impl WithNumInterval for DeviceControlMatcherRef {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        self.control_matcher.get_interval()
    }
}

impl Eq for DeviceControlMatcherRef {}

impl Ord for DeviceControlMatcherRef {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.partial_cmp(other).unwrap_or(std::cmp::Ordering::Less)
    }
}

#[allow(clippy::non_canonical_partial_ord_impl)]
impl PartialOrd for DeviceControlMatcherRef {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match self.device_matcher_key.partial_cmp(&other.device_matcher_key) {
            Some(core::cmp::Ordering::Equal) => {
                match self.control_matcher_key.partial_cmp(&other.control_matcher_key) {
                    Some(core::cmp::Ordering::Equal) => Some(core::cmp::Ordering::Equal),
                    ord => ord,
                }
            }
            ord => ord,
        }
    }
}

pub(crate) fn dummy_control_matcher() -> ControlMatchers {
    ControlMatchers::Hid(Default::default())
}

#[derive(PartialOrd, Ord, Eq, JsonSchema, Debug, Clone, Serialize, PartialEq, TraversableMut, Traversable)]
#[serde(untagged)]
pub(crate) enum DynValueRefs {
    DeviceControlMatcher(DeviceControlMatcherRef),
    Variable(VariableRef),
}

impl WithWritebackShadowing for DynValueRefs {
    type LastActiveInputIdInT = usize;
    type LastActiveInputIdOutT = usize;

    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.writeback_shadowing_set_last_active_input_id(active_input_id),
            DynValueRefs::Variable(v) => v.writeback_shadowing_set_last_active_input_id(active_input_id),
        }
    }

    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.writeback_shadowing_get_last_active_input_id(),
            DynValueRefs::Variable(v) => v.writeback_shadowing_get_last_active_input_id(),
        }
    }

    fn writeback_shadowing_reset(&self) {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.writeback_shadowing_reset(),
            DynValueRefs::Variable(v) => v.writeback_shadowing_reset(),
        }
    }
}

impl WithDeviceControlMatcherRef for DynValueRefs {
    fn get_device_control_matcher_ref(&self) -> Option<&DeviceControlMatcherRef> {
        if let DynValueRefs::DeviceControlMatcher(d) = self {
            Some(d)
        } else {
            None
        }
    }
}

impl WithRelativity for DynValueRefs {
    fn get_relativity(&self) -> Relativity {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.control_matcher.get_relativity(),
            DynValueRefs::Variable(v) => v.variable.get_relativity(),
        }
    }
}

impl<'de> Deserialize<'de> for DynValueRefs {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;
        use serde::de::IntoDeserializer;
        let raw: serde_value::Value = Deserialize::deserialize(deserializer)?;
        match DeviceControlMatcherRef::deserialize(raw.clone().into_deserializer()) {
            Ok(matcher) => Ok(DynValueRefs::DeviceControlMatcher(matcher)),
            Err(err_matcher) => match VariableRef::deserialize(raw.clone().into_deserializer()) {
                Ok(variable) => Ok(DynValueRefs::Variable(variable)),
                Err(err_variable) => Err(D::Error::custom(format!(
                    "Dynamic value ref config error.\n\
                        Expected either a DeviceControlMatcher or a Variable reference.\n\n\
                        Received input: {:?}\n\n\
                        DeviceControlMatcher error: {}\n\
                        Variable error: {}",
                    raw, err_matcher, err_variable
                ))),
            },
        }
    }
}

#[allow(clippy::to_string_trait_impl)] // TODO: impl. Display
impl ToString for &DynValueRefs {
    fn to_string(&self) -> String {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.device_matcher_key.to_string() + "/" + &d.control_matcher_key,
            DynValueRefs::Variable(v) => v.variable_key.to_string(),
        }
    }
}

// -------
impl WithNumInterval for DynValueRefs {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.control_matcher.get_interval().cast::<_>().unwrap(),
            DynValueRefs::Variable(v) => v.variable.get_interval(),
        }
    }
}

impl WithRelativity for ValueSrcs {
    fn get_relativity(&self) -> Relativity {
        match self {
            Self::Static(..) => Relativity::Abs,
            Self::Dynamic(dynamic_value_ref_rt) => match dynamic_value_ref_rt {
                DynValueRefs::DeviceControlMatcher(d) => d.control_matcher.get_relativity(),
                DynValueRefs::Variable(v) => v.variable.get_relativity(),
            },
        }
    }
}

impl WithNumInterval for ValueSrcs {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        match self {
            Self::Static(s) => *s.interval,
            Self::Dynamic(d) => match d {
                DynValueRefs::DeviceControlMatcher(d) => d.control_matcher.get_interval().cast::<_>().unwrap(),
                DynValueRefs::Variable(v) => v.variable.interval,
            },
        }
    }

    fn is_interval_auto(&self) -> bool {
        match self {
            ValueSrcs::Static(s) => s.is_interval_auto(),
            ValueSrcs::Dynamic(d) => d.is_interval_auto(),
        }
    }

    fn is_interval_manual(&self) -> bool {
        !self.is_interval_auto()
    }
}

impl DynValueRefs {
    pub(crate) fn _is_var(&self) -> bool {
        if let Self::Variable { .. } = *self {
            return true;
        }
        false
    }

    pub(crate) fn _is_device_control_matcher(&self) -> bool {
        if let DynValueRefs::DeviceControlMatcher { .. } = *self {
            return true;
        }
        false
    }
}

fn default_src_value_interval() -> NumInterval<BaseNumT> {
    UNIT_INTERVAL
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
#[serde(deny_unknown_fields)]
enum StaticValueCfgSerdeHelper {
    ValueOnly(BaseNumT),
    Full {
        value: BaseNumT,
        #[serde(default = "default_src_value_interval")]
        #[serde(rename = "range")]
        #[serde(alias = "interval")]
        interval: NumInterval<BaseNumT>,
    },
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Default, Validate)]
#[serde(from = "StaticValueCfgSerdeHelper", into = "StaticValueCfgSerdeHelper")]
#[serde(deny_unknown_fields)]
pub(crate) struct StaticValueCfg {
    #[garde(skip)]
    pub(crate) value: Cell<BaseNumT>,
    #[serde(default = "default_unit_interval")]
    #[serde(rename = "range")]
    #[serde(alias = "interval")]
    #[garde(skip)]
    pub(crate) interval: AutoOrManual<NumInterval<BaseNumT>>,
}

impl WithNumIntervalSettable for StaticValueCfg {
    fn set_interval(&mut self, interval: NumInterval<Self::ValueT>) {
        *self.interval = interval;
    }

    fn set_interval_auto(&mut self, interval: NumInterval<Self::ValueT>) {
        self.interval = AutoOrManual::Auto(interval);
    }

    fn set_interval_manual(&mut self, interval: NumInterval<Self::ValueT>) {
        self.interval = AutoOrManual::Manual(interval);
    }
}

impl From<StaticValueCfgSerdeHelper> for StaticValueCfg {
    fn from(helper: StaticValueCfgSerdeHelper) -> Self {
        match helper {
            StaticValueCfgSerdeHelper::ValueOnly(value) => Self {
                value: value.into(),
                interval: AutoOrManual::Auto(default_src_value_interval()),
            },
            StaticValueCfgSerdeHelper::Full { value, interval } => Self {
                value: value.into(),
                interval: AutoOrManual::Manual(interval),
            },
        }
    }
}

impl From<StaticValueCfg> for StaticValueCfgSerdeHelper {
    fn from(orig: StaticValueCfg) -> Self {
        if orig.interval.is_auto() {
            StaticValueCfgSerdeHelper::ValueOnly(orig.value.get())
        } else {
            StaticValueCfgSerdeHelper::Full {
                value: orig.value.get(),
                interval: *orig.interval,
            }
        }
    }
}

impl std::fmt::Display for StaticValueCfg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!("{} {}", self.value.get(), *self.interval))
    }
}

// -------------------------------------------------
#[derive(
    JsonSchema,
    Debug,
    Clone,
    Serialize,
    Deserialize, // UntaggedVerboseError,
    PartialEq,
    TraversableMut,
    Traversable,
    Validate,
)]
#[serde(untagged)]
pub(crate) enum ValueSrcs {
    // Rand { distr: ... , interval: ... },
    #[traverse(skip)]
    #[garde(skip)]
    Static(#[garde(skip)] StaticValueCfg),
    #[garde(skip)]
    Dynamic(#[garde(skip)] DynValueRefs),
}

impl WithWritebackShadowing for ValueSrcs {
    type LastActiveInputIdInT = usize;
    type LastActiveInputIdOutT = Option<usize>;
    fn writeback_shadowing_set_last_active_input_id(&self, _active_input_id: Self::LastActiveInputIdInT) {}
    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        None
    }
    fn writeback_shadowing_reset(&self) {}

    fn writeback_is_shadowed(&self, _is_base_tick: bool, _active_input_id: Self::LastActiveInputIdInT) -> bool {
        false
    }
}

// impl WithDeviceControlMatcherKey for ValueSrcs {
//     fn _get_device_control_matcher_key(&self) -> Option<DeviceControlMatcherKey<'_>> {
//         if let Self::Dynamic(DynValueRefs::DeviceControlMatcher(d)) = self {
//             Some((&d.device_matcher_key, &d.control_matcher_key))
//         } else {
//             None
//         }
//     }
// }

impl WithMappingTriggerPredicateMut for ValueTargets {
    type PredicateMutT<'s>
        = Option<&'s mut MappingTriggerPredicate>
    where
        Self: 's;

    fn triggers_mapping_pred_mut(&mut self) -> Self::PredicateMutT<'_> {
        match self {
            ValueTargets::Src(s) => s.triggers_mapping_pred_mut(),
            // ValueTargets::Dst(..) | ValueTargets::Xrc(..) => None,
            ValueTargets::Dst(d) => d.triggers_mapping_pred_mut(), // Mapping trigger predicate must only be
            ValueTargets::Xrc(x) => x.triggers_mapping_pred_mut(), // structurally available on Src-s.
        }
    }
}

impl WithMappingTriggerPredicateMut for ValueXrcs {
    type PredicateMutT<'s>
        = Option<&'s mut MappingTriggerPredicate>
    where
        Self: 's;

    fn triggers_mapping_pred_mut(&mut self) -> Self::PredicateMutT<'_> {
        match self {
            ValueXrcs::Sink(..) => None,
            ValueXrcs::Dynamic(d) => Some(d.triggers_mapping_pred_mut()),
        }
    }
}

impl WithMappingTriggerPredicateMut for ValueDsts {
    type PredicateMutT<'s>
        = Option<&'s mut MappingTriggerPredicate>
    where
        Self: 's;

    fn triggers_mapping_pred_mut(&mut self) -> Self::PredicateMutT<'_> {
        None
    }
}

impl WithMappingTriggerPredicateMut for ValueSrcs {
    type PredicateMutT<'s>
        = Option<&'s mut MappingTriggerPredicate>
    where
        Self: 's;

    fn triggers_mapping_pred_mut(&mut self) -> Self::PredicateMutT<'_> {
        match self {
            ValueSrcs::Static(_) => None,
            ValueSrcs::Dynamic(d) => Some(d.triggers_mapping_pred_mut()),
        }
    }
}

impl ValueEndpointIface for ValueSrcs {
    fn value_identity(&self) -> String {
        match self {
            #[cfg(feature = "gui")]
            ValueSrcs::Static(_) => egui_phosphor::bold::PENCIL.into(),
            #[cfg(not(feature = "gui"))]
            ValueSrcs::Static(s) => s.to_string(),
            ValueSrcs::Dynamic(d) => format!(
                "Src({}({}))",
                if d._is_device_control_matcher() { "CTL:" } else { "VAR:" },
                d.to_string()
            ),
        }
    }

    fn value_is_static(&self) -> bool {
        self.is_static()
    }

    fn value_is_xrc_sink(&self) -> bool {
        false
    }

    fn value_is_void(&self) -> bool {
        false
    }

    fn value_is_src(&self) -> bool {
        true
    }

    fn value_is_dst(&self) -> bool {
        false
    }

    fn value_is_xrc(&self) -> bool {
        false
    }
}

impl ValueSrcs {
    fn display_no_modification_possible_error(what: &str) {
        #[cfg(debug_assertions)]
        {
            panic!("Setting {what} on dynamic value reference is not possible: modify the definition itself.");
        }
    }
}

impl WithNumIntervalSettable for ValueSrcs {
    fn set_interval(&mut self, interval: NumInterval<Self::ValueT>) {
        match self {
            Self::Static(s) => {
                s.set_interval(interval);
                s.set_numeric_value(s.get_interval().clamp(s.get_numeric_value()));
            }
            Self::Dynamic(_) => Self::display_no_modification_possible_error("interval"),
        }
    }

    fn set_interval_auto(&mut self, interval: NumInterval<Self::ValueT>) {
        match self {
            ValueSrcs::Static(s) => s.set_interval_auto(interval),
            ValueSrcs::Dynamic(_) => Self::display_no_modification_possible_error("interval"),
        }
    }

    fn set_interval_manual(&mut self, interval: NumInterval<Self::ValueT>) {
        match self {
            Self::Static(s) => {
                s.set_interval_manual(interval);
                s.set_numeric_value(s.get_interval().clamp(s.get_numeric_value()));
            }
            Self::Dynamic(_) => Self::display_no_modification_possible_error("interval"),
        }
    }
}

impl PartialOrd for ValueSrcs {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.get_numeric_value().partial_cmp(&other.get_numeric_value())
    }
}

impl Bounds for ValueSrcs {
    type Size = BaseNumT;
    const MIN: Self::Size = BaseNumT::MIN;
    const MAX: Self::Size = BaseNumT::MAX;
    fn validate_bounds(
        &self,
        lower_bound: Self::Size,
        upper_bound: Self::Size,
    ) -> Result<(), garde::rules::range::OutOfBounds> {
        let value = self.get_numeric_value();
        let expected_interval = NumInterval::new(lower_bound, upper_bound);
        debug_assert!(
            self.get_interval().contains_interval(expected_interval),
            "Interval expected in garde is not contained within the interval specified for the value source"
        );
        if value < expected_interval.from() {
            Err(garde::rules::range::OutOfBounds::Lower)
        } else if value > expected_interval.to() {
            Err(garde::rules::range::OutOfBounds::Upper)
        } else {
            Ok(())
        }
    }
}

pub(crate) const fn make_static_value_src(value: BaseNumT, interval: NumInterval<BaseNumT>) -> ValueSrcs {
    ValueSrcs::Static(StaticValueCfg {
        value: std::cell::Cell::new(value),
        interval: AutoOrManual::Auto(interval),
    })
}

impl From<BaseNumT> for ValueSrcs {
    fn from(value: BaseNumT) -> Self {
        make_static_value_src(value, UNIT_INTERVAL)
    }
}

impl WithNumericValue for StaticValueCfg {
    type ValueT = BaseNumT;
    fn get_numeric_value(&self) -> Self::ValueT {
        self.value.get()
    }
}

impl WithNumInterval for StaticValueCfg {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        *self.interval
    }

    fn is_interval_auto(&self) -> bool {
        self.interval.is_auto()
    }

    fn is_interval_manual(&self) -> bool {
        self.interval.is_manual()
    }
}

// #[allow(unused)]
// pub(crate) enum ClampPred {
//     IfStatic,
//     IfDynamic,
// }

// impl WithNumericValueClampedPredicated for ValueSrcs {
//     type PredicationParamsT = ClampPred;

//     fn get_numeric_value_clamped_predicated(
//         &self,
//         params: Self::PredicationParamsT,
//     ) -> <Self as WithNumericValue>::ValueT {
//         match self {
//             Self::Static(s) => match params {
//                 ClampPred::IfStatic => s.get_interval().clamp(s.get_numeric_value()),
//                 ClampPred::IfDynamic => s.get_numeric_value(),
//             },
//             Self::Dynamic(d) => match params {
//                 ClampPred::IfDynamic => d.get_interval().clamp(d.get_numeric_value()),
//                 ClampPred::IfStatic => d.get_numeric_value(),
//             },
//         }
//     }
// }

impl WithNumericValueSettable for ValueSrcs {
    fn set_numeric_value(&self, value: Self::ValueT) {
        match self {
            Self::Static(s) => s.value.set(value),
            Self::Dynamic(d) => d.set_numeric_value(value),
        }
    }
}

impl WithNumericValueSettable for StaticValueCfg {
    fn set_numeric_value(&self, value: Self::ValueT) {
        self.value.set(value)
    }
}

impl WithLastKnownIOSettable for DynValueRefs {
    type LastKnownIOSettableValueT = BaseNumT;

    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.control_matcher.set_last_known_io(base_num_to_base_int(value)),
            DynValueRefs::Variable(v) => v.variable.set_last_known_io(value),
        }
    }
}

impl WithNumericValueSettable for DynValueRefs {
    fn set_numeric_value(&self, value: Self::ValueT) {
        match self {
            Self::DeviceControlMatcher(d) => d.set_numeric_value(value as BaseIntNumT),
            Self::Variable(v) => v.set_numeric_value(value),
        }
    }
}

impl WithNumericValueSettable for VariableRef {
    fn set_numeric_value(&self, value: Self::ValueT) {
        self.variable.set_numeric_value(value);
    }
}

impl WithNumericValue for VariableRef {
    type ValueT = BaseNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        self.variable.get_numeric_value()
    }
}

impl WithNumericValueSettable for VariableCfg {
    fn set_numeric_value(&self, value: Self::ValueT) {
        self.value.store(value, std::sync::atomic::Ordering::Relaxed);
    }
}

impl WithNumericValueSettable for DeviceControlMatcherRef {
    fn set_numeric_value(&self, value: Self::ValueT) {
        self.control_matcher.set_numeric_value(value);
    }
}

impl WithNumericValue for ValueSrcs {
    type ValueT = BaseNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        match self {
            ValueSrcs::Static(s) => s.value.get(),
            ValueSrcs::Dynamic(d) => d.get_numeric_value(),
        }
    }
}

impl WithNumericValue for DynValueRefs {
    type ValueT = BaseNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        match self {
            DynValueRefs::DeviceControlMatcher(d) => d.get_numeric_value() as BaseNumT,
            DynValueRefs::Variable(v) => v.variable.get_numeric_value(),
        }
    }
}

impl WithNumericValue for DeviceControlMatcherRef {
    type ValueT = BaseIntNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        self.control_matcher.get_numeric_value()
    }
}

impl WithLastKnownIO for DynValueRefs {
    type LastKnownIOValueT = BaseNumT;
    fn get_last_known_io(&self) -> BaseNumT {
        match self {
            DynValueRefs::DeviceControlMatcher(cm) => cm.get_last_known_io() as BaseNumT,
            DynValueRefs::Variable(v) => v.variable.get_last_known_io() as BaseNumT,
        }
    }
}

impl WithLastKnownIO for DeviceControlMatcherRef {
    type LastKnownIOValueT = BaseIntNumT;
    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        self.control_matcher.get_last_known_io()
    }
}

pub(crate) fn serialize_value_src_rt_ignore_interval<S>(srcs: &ValueSrcs, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match srcs {
        #[cfg(not(feature = "base_num_f64"))]
        ValueSrcs::Static(s) => serializer.serialize_f32(s.get_numeric_value()),
        #[cfg(feature = "base_num_f64")]
        ValueSrcs::Static(s) => serializer.serialize_f64(s.get_numeric_value()),
        ValueSrcs::Dynamic(d) => d.serialize(serializer),
    }
}

impl Default for ValueSrcs {
    fn default() -> Self {
        Self::Static(StaticValueCfg {
            value: Default::default(),
            interval: Default::default(),
        })
    }
}

// -------------------------------------------------

impl std::fmt::Display for ValueSrcs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match &self {
            Self::Static(v) => format!("Static value: {v}"),
            Self::Dynamic(dynamic_value_ref_rt) => match dynamic_value_ref_rt {
                DynValueRefs::DeviceControlMatcher(d) => {
                    format!("Src: {}.{}", d.device_matcher_key, d.control_matcher_key)
                }
                DynValueRefs::Variable(v) => format!("Src var: {}", v.variable_key),
            },
        };
        f.write_str(&s)
    }
}

impl std::fmt::Display for ValueDsts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match &self {
            ValueDsts::Void(..) => "Dst: void".into(),
            Self::Dynamic(dynamic_value_ref_rt) => match dynamic_value_ref_rt {
                DynValueRefs::DeviceControlMatcher(d) => {
                    format!("Dst: {}.{}", d.device_matcher_key, d.control_matcher_key)
                }
                DynValueRefs::Variable(v) => format!("Dst var: {}", v.variable_key),
            },
        };
        f.write_str(&s)
    }
}

impl ValueSrcs {
    pub(crate) fn _get_device_matcher_key(&self) -> Option<&String> {
        match &self {
            ValueSrcs::Static(_) => None,
            ValueSrcs::Dynamic(dynamic_value_ref_rt) => match dynamic_value_ref_rt {
                DynValueRefs::DeviceControlMatcher(d) => Some(&d.device_matcher_key),
                DynValueRefs::Variable(_) => None,
            },
        }
    }

    pub(crate) fn _get_control_key(&self) -> Option<&String> {
        match &self {
            ValueSrcs::Static(_) => None,
            ValueSrcs::Dynamic(dynamic_value_ref_rt) => match dynamic_value_ref_rt {
                DynValueRefs::DeviceControlMatcher(d) => Some(&d.control_matcher_key),
                DynValueRefs::Variable(_) => None,
            },
        }
    }

    pub(crate) fn _get_control_matcher(&self) -> Option<&ControlMatchers> {
        match self {
            Self::Static { .. } => None,
            Self::Dynamic(dynamic_value_ref_rt) => match dynamic_value_ref_rt {
                DynValueRefs::DeviceControlMatcher(d) => Some(&d.control_matcher),
                DynValueRefs::Variable(_) => None,
            },
        }
    }

    pub(crate) fn _get_id(&self) -> Option<ObjId> {
        match self {
            Self::Static { .. } => None,
            Self::Dynamic(dynamic_value_ref_rt) => match dynamic_value_ref_rt {
                DynValueRefs::DeviceControlMatcher(d) => Some(d.control_matcher.get_id()),
                DynValueRefs::Variable(v) => Some(v.variable.get_id()),
            },
        }
    }

    pub(crate) fn is_static(&self) -> bool {
        matches!(self, Self::Static(..))
    }

    pub(crate) fn _is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic(..))
    }

    pub(crate) fn _is_device_control_matcher(&self) -> bool {
        matches!(self, Self::Dynamic(d) if d._is_device_control_matcher() )
    }
}

// ----------------------------------------------------------

#[derive(
    JsonSchema,
    Debug,
    Clone,
    Serialize,
    DeserializeUntaggedVerboseError,
    PartialEq,
    PartialOrd,
    TraversableMut,
    Traversable,
)]
#[serde(untagged)]
pub(crate) enum ValueDsts {
    Dynamic(DynValueRefs),
    Void(Option<bool>),
}

impl WithWritebackShadowing for ValueDsts {
    type LastActiveInputIdInT = usize;
    type LastActiveInputIdOutT = Option<usize>;
    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
        match self {
            ValueDsts::Dynamic(d) => d.writeback_shadowing_set_last_active_input_id(active_input_id),
            ValueDsts::Void(_) => {}
        }
    }
    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        match self {
            ValueDsts::Dynamic(d) => Some(d.writeback_shadowing_get_last_active_input_id()),
            ValueDsts::Void(_) => None,
        }
    }
    fn writeback_shadowing_reset(&self) {
        match self {
            ValueDsts::Dynamic(d) => d.writeback_shadowing_reset(),
            ValueDsts::Void(_) => {}
        }
    }
    fn writeback_is_shadowed(&self, is_base_tick: bool, active_input_id: Self::LastActiveInputIdInT) -> bool {
        match self {
            ValueDsts::Dynamic(d) => d.writeback_is_shadowed(is_base_tick, active_input_id),
            ValueDsts::Void(_) => false,
        }
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize)]
#[serde(from = "BaseNumT", into = "BaseNumT")]
pub(crate) struct XrcSink(#[schemars(with = "BaseNumT")] pub(crate) Arc<CachePadded<BaseAtomicT>>);

impl WithNumericValue for XrcSink {
    type ValueT = BaseNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        self.0.as_ref().load(Relaxed)
    }
}

impl WithNumericValueSettable for XrcSink {
    fn set_numeric_value(&self, value: Self::ValueT) {
        self.0.as_ref().store(value, Relaxed);
    }
}

impl WithNumInterval for XrcSink {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        XRC_SINK_VALUE_INTERVAL
    }
}

impl From<XrcSink> for BaseNumT {
    fn from(value: XrcSink) -> Self {
        value.get_numeric_value()
    }
}

impl From<BaseNumT> for XrcSink {
    fn from(value: BaseNumT) -> Self {
        Self(Arc::new(CachePadded::new(BaseAtomicT::from(value))))
    }
}

impl PartialOrd for XrcSink {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.get_numeric_value().partial_cmp(&other.get_numeric_value())
    }
}

impl PartialEq for XrcSink {
    fn eq(&self, _other: &Self) -> bool {
        true // Xrc sink is a local dynamically updated variable used in the context of value port.
        // Comparison is used in diff/undo-redo and for this purpose we treat any such entity as
        // equal to any other entity of this type, ignoring current value.
    }
}

impl Default for XrcSink {
    fn default() -> Self {
        Self(Arc::new(CachePadded::new(0.0.into())))
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, PartialOrd, TraversableMut, Traversable)]
#[serde(untagged)]
pub(crate) enum ValueXrcs {
    #[traverse(skip)]
    Sink(#[serde(skip)] XrcSink),
    Dynamic(DynValueRefs),
}

impl WithWritebackShadowing for ValueXrcs {
    type LastActiveInputIdInT = usize;
    type LastActiveInputIdOutT = Option<usize>;
    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
        match self {
            ValueXrcs::Dynamic(d) => d.writeback_shadowing_set_last_active_input_id(active_input_id),
            ValueXrcs::Sink(_) => {}
        }
    }
    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        match self {
            ValueXrcs::Dynamic(d) => Some(d.writeback_shadowing_get_last_active_input_id()),
            ValueXrcs::Sink(_) => None,
        }
    }
    fn writeback_shadowing_reset(&self) {
        match self {
            ValueXrcs::Dynamic(d) => d.writeback_shadowing_reset(),
            ValueXrcs::Sink(_) => {}
        }
    }

    fn writeback_is_shadowed(&self, is_base_tick: bool, active_input_id: Self::LastActiveInputIdInT) -> bool {
        match self {
            ValueXrcs::Sink(..) => false,
            ValueXrcs::Dynamic(d) => d.writeback_is_shadowed(is_base_tick, active_input_id),
        }
    }
}

impl WithLastKnownIOSettable for ValueXrcs {
    type LastKnownIOSettableValueT = BaseNumT;

    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        match self {
            ValueXrcs::Sink(_) => {} // TODO: support for sinc
            ValueXrcs::Dynamic(d) => d.set_last_known_io(value),
        }
    }
}

impl WithLastKnownIO for ValueXrcs {
    type LastKnownIOValueT = BaseNumT;

    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        match self {
            ValueXrcs::Sink(x) => x.get_numeric_value(), // TODO: support it for sink
            ValueXrcs::Dynamic(d) => d.get_last_known_io(),
        }
    }
}

impl WithNumericValue for ValueXrcs {
    type ValueT = <DynValueRefs as WithNumericValue>::ValueT;

    fn get_numeric_value(&self) -> Self::ValueT {
        match self {
            Self::Dynamic(d) => d.get_numeric_value(),
            Self::Sink(v) => v.get_numeric_value(),
        }
    }
}
impl WithNumericValueSettable for ValueXrcs {
    fn set_numeric_value(&self, value: Self::ValueT) {
        match self {
            Self::Dynamic(d) => d.set_numeric_value(value),
            Self::Sink(s) => s.set_numeric_value(value),
        }
    }
}
impl WithNumInterval for ValueXrcs {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        match self {
            Self::Dynamic(d) => d.get_interval(),
            Self::Sink(s) => s.get_interval(),
        }
    }
}
impl WithNumIntervalSettable for ValueXrcs {
    fn set_interval(&mut self, _: NumInterval<Self::ValueT>) {
        match self {
            Self::Dynamic(_) => log::error!("Can't set interval on a sink dynamic value ref."),
            Self::Sink(s) => log::error!(
                "Can't set interval other than the default one {} on a xrc sink value.",
                s.get_interval()
            ),
        }
    }
}

impl Default for ValueXrcs {
    fn default() -> Self {
        Self::Sink(Default::default())
    }
}

impl ValueEndpointIface for ValueXrcs {
    fn value_is_xrc_sink(&self) -> bool {
        matches!(self, Self::Sink(..))
    }

    fn value_identity(&self) -> String {
        match self {
            Self::Dynamic(d) => d.to_string(),
            Self::Sink(_) => "XRC(sink value)".into(),
        }
    }

    fn value_is_static(&self) -> bool {
        false
    }

    fn value_is_void(&self) -> bool {
        false
    }

    fn value_is_src(&self) -> bool {
        true /* is also a source */
    }

    fn value_is_dst(&self) -> bool {
        true /* is also a destination */
    }

    fn value_is_xrc(&self) -> bool {
        true
    }
}

impl WithRelativity for ValueXrcs {
    fn get_relativity(&self) -> Relativity {
        match self {
            Self::Sink(_) => Relativity::Abs,
            Self::Dynamic(d) => d.get_relativity(),
        }
    }
}

impl WithDeviceControlMatcherRef for ValueXrcs {
    fn get_device_control_matcher_ref(&self) -> Option<&DeviceControlMatcherRef> {
        match self {
            Self::Dynamic(d) => d.get_device_control_matcher_ref(),
            Self::Sink(_) => None,
        }
    }
}

impl WithNumericValueSanitizerStatic for ValueXrcs {
    fn sanitize_numeric_value_static(value: Self::ValueT) -> Self::ValueT {
        value
    }
}

impl Default for ValueDsts {
    fn default() -> Self {
        Self::Void(None)
    }
}

impl From<DynValueRefs> for ValueDsts {
    fn from(value: DynValueRefs) -> Self {
        ValueDsts::Dynamic(value)
    }
}

impl From<DynValueRefs> for ValueSrcs {
    fn from(value: DynValueRefs) -> Self {
        ValueSrcs::Dynamic(value)
    }
}

impl From<ValueXrcs> for ValueDsts {
    fn from(value: ValueXrcs) -> Self {
        match value {
            ValueXrcs::Dynamic(d) => ValueDsts::Dynamic(d),
            ValueXrcs::Sink(_) => ValueDsts::Void(None),
        }
    }
}

impl From<XrcSink> for StaticValueCfg {
    fn from(value: XrcSink) -> Self {
        Self {
            value: value.get_numeric_value().into(),
            interval: AutoOrManual::Auto(value.get_interval()),
        }
    }
}

impl From<ValueXrcs> for ValueSrcs {
    fn from(value: ValueXrcs) -> Self {
        match value {
            ValueXrcs::Dynamic(d) => ValueSrcs::Dynamic(d),
            ValueXrcs::Sink(x) => ValueSrcs::Static(x.into()),
        }
    }
}

// impl WithDeviceControlMatcherKey for ValueDsts {
//     fn _get_device_control_matcher_key(&self) -> Option<DeviceControlMatcherKey<'_>> {
//         if let Self::Dynamic(DynValueRefs::DeviceControlMatcher(d)) = self {
//             Some((&d.device_matcher_key, &d.control_matcher_key))
//         } else {
//             None
//         }
//     }
// }

impl ValueEndpointIface for ValueDsts {
    fn value_is_xrc_sink(&self) -> bool {
        false
    }

    fn value_identity(&self) -> String {
        match self {
            #[cfg(feature = "gui")]
            Self::Void(_) => egui_phosphor::bold::EMPTY.into(),
            #[cfg(not(feature = "gui"))]
            Self::Void(_) => "Void".into(),
            Self::Dynamic(d) => format!(
                "Dst({}({}))",
                if d._is_device_control_matcher() { "CTL:" } else { "VAR:" },
                d.to_string()
            ),
        }
    }

    fn value_is_static(&self) -> bool {
        self.value_is_void()
    }

    fn value_is_void(&self) -> bool {
        matches!(self, Self::Void(..))
    }

    fn value_is_src(&self) -> bool {
        false
    }

    fn value_is_dst(&self) -> bool {
        true
    }

    fn value_is_xrc(&self) -> bool {
        false
    }
}

impl WithRelativity for ValueDsts {
    fn get_relativity(&self) -> Relativity {
        match self {
            Self::Dynamic(d) => d.get_relativity(),
            Self::Void(_) => Relativity::Abs,
        }
    }
}

impl WithNumInterval for ValueDsts
where
    ValueDsts: WithNumericValue<ValueT = <DynValueRefs as WithNumericValue>::ValueT>,
{
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        match self {
            Self::Dynamic(d) => d.get_interval(),
            Self::Void(_) => crate::num_interval::ZERO_INTERVAL,
        }
    }
}

impl WithNumIntervalSettable for ValueDsts {
    fn set_interval(&mut self, _: NumInterval<Self::ValueT>) {
        #[cfg(debug_assertions)]
        {
            panic!("Can't set interval on dynamic value ref.");
        }
    }
}

impl WithNumericValue for ValueDsts {
    type ValueT = BaseNumT;
    fn get_numeric_value(&self) -> Self::ValueT {
        match self {
            Self::Dynamic(d) => d.get_numeric_value(),
            Self::Void(_) => Self::ValueT::default(),
        }
    }
}

impl WithNumericValueSettable for ValueDsts {
    fn set_numeric_value(&self, value: Self::ValueT) {
        match self {
            Self::Dynamic(d) => d.set_numeric_value(value),
            Self::Void(_) => {}
        }
    }
}

impl ValueDsts {
    #[allow(unused)]
    pub(crate) fn is_static(&self) -> bool {
        matches!(self, Self::Void(..))
    }

    pub(crate) fn _get_id(&self) -> Option<ObjId> {
        match self {
            ValueDsts::Void(..) => None,
            ValueDsts::Dynamic(d) => match d {
                DynValueRefs::DeviceControlMatcher(d) => Some(d.control_matcher.get_id()),
                DynValueRefs::Variable(v) => Some(v.variable.get_id()),
            },
        }
    }

    pub(crate) fn _get_interval(&self) -> NumInterval<BaseNumT> {
        match self {
            ValueDsts::Void(..) => ZERO_INTERVAL,
            Self::Dynamic(d) => match d {
                DynValueRefs::DeviceControlMatcher(d) => d.control_matcher.get_interval().cast::<_>().unwrap(),
                DynValueRefs::Variable(v) => v.variable.get_interval(),
            },
        }
    }

    pub(crate) fn _get_relativity(&self) -> Relativity {
        match self {
            ValueDsts::Void(..) => Relativity::Abs,
            Self::Dynamic(d) => match d {
                DynValueRefs::DeviceControlMatcher(d) => d.control_matcher.get_relativity(),
                DynValueRefs::Variable(_) => Relativity::Abs, // TODO: Variables support: always Abs or not ?
            },
        }
    }

    pub(crate) fn _is_void(&self) -> bool {
        matches!(*self, Self::Void(..))
    }

    pub(crate) fn _is_dynamic(&self) -> bool {
        matches!(*self, Self::Dynamic(..))
    }

    pub(crate) fn _is_device_control_matcher(&self) -> bool {
        matches!(*self, Self::Dynamic(DynValueRefs::DeviceControlMatcher(..)))
    }
}

impl std::hash::Hash for DynValueRefs {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
        match self {
            Self::DeviceControlMatcher(d) => {
                d.device_matcher_key.hash(state);
                d.control_matcher_key.hash(state);
            }
            Self::Variable(v) => v.variable_key.hash(state),
        }
    }
}

impl std::hash::Hash for ValueSrcs {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match &self {
            Self::Static(_) => {
                (self as *const _ as usize).hash(state);
            }
            Self::Dynamic(dynamic_value_ref_rt) => dynamic_value_ref_rt.hash(state),
        }
    }
}

impl std::hash::Hash for ValueDsts {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match &self {
            ValueDsts::Void(..) => std::mem::discriminant(self).hash(state),
            Self::Dynamic(dynamic_value_ref_rt) => dynamic_value_ref_rt.hash(state),
        }
    }
}

// #[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) enum ValueTargets {
    Src(ValueSrcs),
    Dst(ValueDsts),
    Xrc(ValueXrcs),
}

impl TryFrom<ValueTargets> for DynValueRefs {
    type Error = String;

    fn try_from(value: ValueTargets) -> Result<Self, Self::Error> {
        value.try_into()
    }
}

//---------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub(crate) enum AutoOrManual<T: Default> {
    #[serde(skip)]
    Auto(T),
    Manual(T),
}

impl<T: Default + PartialOrd> PartialOrd for AutoOrManual<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.deref().partial_cmp(other.deref())
    }
}

#[test]
fn auto_or_manual_check_serialization() {
    assert!(
        !serde_saphyr::to_string(&AutoOrManual::Manual(1.0))
            .unwrap_or_default()
            .is_empty()
    );
    assert!(
        serde_saphyr::to_string(&AutoOrManual::Auto(1.0))
            .unwrap_or_default()
            .is_empty()
    );
}

impl<T: Default + Display> Display for AutoOrManual<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&match self {
            AutoOrManual::Manual(m) => format!("Manual({})", m),
            AutoOrManual::Auto(a) => format!("Auto({})", a),
        })
    }
}

impl<T: Default> From<T> for AutoOrManual<T> {
    fn from(value: T) -> Self {
        Self::Auto(value)
    }
}

impl<T: Copy + Default> Copy for AutoOrManual<T> {}

impl<T: Default> AutoOrManual<T> {
    #[allow(unused)]
    pub(crate) fn inner_ref(&self) -> &T {
        match self {
            Self::Manual(m) => m,
            Self::Auto(a) => a,
        }
    }

    #[allow(unused)]
    pub(crate) fn inner_mut(&mut self) -> &mut T {
        match self {
            Self::Manual(m) => m,
            Self::Auto(a) => a,
        }
    }

    #[allow(unused)]
    #[must_use]
    pub(crate) fn make_auto(self) -> AutoOrManual<T> {
        match self {
            Self::Manual(m) => Self::Auto(m),
            Self::Auto(_) => self,
        }
    }

    #[allow(unused)]
    #[must_use]
    pub(crate) fn make_manual(self) -> AutoOrManual<T> {
        match self {
            Self::Manual(_) => self,
            Self::Auto(a) => Self::Manual(a),
        }
    }

    pub(crate) fn is_auto(&self) -> bool {
        matches!(self, Self::Auto(_))
    }

    #[allow(unused)]
    pub(crate) fn is_manual(&self) -> bool {
        matches!(self, Self::Manual(_))
    }

    #[allow(unused)]
    pub(crate) fn set_inner(&mut self, other: T) {
        match self {
            AutoOrManual::Manual(v) => *v = other,
            AutoOrManual::Auto(v) => *v = other,
        }
    }
}

impl<T: Default> Deref for AutoOrManual<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        match self {
            AutoOrManual::Manual(v) => v,
            AutoOrManual::Auto(v) => v,
        }
    }
}

impl<T: Default> DerefMut for AutoOrManual<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            AutoOrManual::Manual(v) => v,
            AutoOrManual::Auto(v) => v,
        }
    }
}

impl<T: Default> Default for AutoOrManual<T> {
    fn default() -> Self {
        Self::Auto(Default::default())
    }
}

// ---------------

impl WithNumericValueSanitizerStatic for ValueSrcs {
    fn sanitize_numeric_value_static(value: Self::ValueT) -> Self::ValueT {
        value
    }
}

impl WithNumIntervalSanitizerStatic for ValueSrcs {
    fn sanitize_interval_static(interval: NumInterval<Self::ValueT>) -> NumInterval<Self::ValueT> {
        interval
    }
}

impl WithNumIntervalSanitizerStatic for ValueXrcs {
    fn sanitize_interval_static(interval: NumInterval<Self::ValueT>) -> NumInterval<Self::ValueT> {
        interval
    }
}

impl WithNumericValueSanitizerStatic for ValueDsts {
    fn sanitize_numeric_value_static(value: Self::ValueT) -> Self::ValueT {
        value
    }
}

impl WithNumIntervalSanitizerStatic for ValueDsts {
    fn sanitize_interval_static(interval: NumInterval<Self::ValueT>) -> NumInterval<Self::ValueT> {
        interval
    }
}

impl From<ValueTargets> for ValueXrcs {
    fn from(value: ValueTargets) -> Self {
        match value {
            ValueTargets::Src(s) => match s {
                ValueSrcs::Static(s) => Self::Sink(XrcSink::from(s.value.get())),
                ValueSrcs::Dynamic(d) => Self::Dynamic(d),
            },
            ValueTargets::Dst(d) => match d {
                ValueDsts::Dynamic(d) => Self::Dynamic(d),
                ValueDsts::Void(_) => Self::Sink(Default::default()),
            },
            ValueTargets::Xrc(x) => x,
        }
    }
}
impl From<ValueTargets> for ValueSrcs {
    fn from(value: ValueTargets) -> Self {
        match value {
            ValueTargets::Src(s) => s,
            ValueTargets::Dst(d) => match d {
                ValueDsts::Dynamic(d) => d.into(),
                ValueDsts::Void(_) => Self::Static(Default::default()),
            },
            ValueTargets::Xrc(x) => match x {
                ValueXrcs::Sink(_) => Self::Static(Default::default()),
                ValueXrcs::Dynamic(d) => Self::Dynamic(d),
            },
        }
    }
}
impl From<ValueTargets> for ValueDsts {
    fn from(value: ValueTargets) -> Self {
        match value {
            ValueTargets::Src(s) => match s {
                ValueSrcs::Static(_) => Self::Void(None),
                ValueSrcs::Dynamic(d) => Self::Dynamic(d),
            },
            ValueTargets::Dst(d) => d,
            ValueTargets::Xrc(x) => match x {
                ValueXrcs::Sink(_) => Self::Void(None),
                ValueXrcs::Dynamic(d) => Self::Dynamic(d),
            },
        }
    }
}

// ----------------------

impl WithSelfSanitize for ValueDsts {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
        // TODO?: move mapping trigger predicate on upper level so that dynmic
        // value refs in XRC context would always be
        if let Some(p) = self.triggers_mapping_pred_mut() {
            *p = MappingTriggerPredicate::Never;
        }
    }
}

impl WithSelfSanitize for ValueXrcs {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
        // TODO?: move mapping trigger predicate on upper level so that dynmic
        // value refs in XRC context would always be
        if let Some(p) = self.triggers_mapping_pred_mut() {
            *p = MappingTriggerPredicate::Never;
        }
    }
}

impl WithLastKnownIO for ValueSrcs {
    type LastKnownIOValueT = BaseNumT;

    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        match self {
            ValueSrcs::Static(s) => s.value.get(),
            ValueSrcs::Dynamic(d) => d.get_last_known_io(),
        }
    }
}

impl WithLastKnownIOSettable for ValueSrcs {
    type LastKnownIOSettableValueT = BaseNumT;

    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        match self {
            ValueSrcs::Static(_) => {}
            ValueSrcs::Dynamic(d) => d.set_last_known_io(value),
        }
    }
}

impl WithSelfSanitize for ValueSrcs {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {}
}

// impl TryFrom<ValueTargets> for ValueXrcs {
//     type Error = String;
//     fn try_from(value: ValueTargets) -> Result<Self, Self::Error> {
//         match value {
//             ValueTargets::Src(s) => match s {
//                 ValueSrcs::Static(s) => Err("Can't convert a static value to a source-destination".into()),
//                 ValueSrcs::Dynamic(d) => Ok(Self::Dynamic(d)),
//             },
//             ValueTargets::Dst(d) => match d {
//                 ValueDsts::Dynamic(d) => Ok(Self::Dynamic(d)),
//                 ValueDsts::Void(_) => Err("Can't convert void to a source-detination".into()),
//             },
//             ValueTargets::Xrc(x) => Ok(x),
//         }
//     }
// }

// impl TryFrom<ValueTargets> for ValueDsts {
//     type Error = String;

//     fn try_from(value: ValueTargets) -> Result<Self, Self::Error> {
//         match value {
//             ValueTargets::Src(s) => match s {
//                 ValueSrcs::Static(_) => Err("Can't convert from a static source value target to a detination".into()),
//                 ValueSrcs::Dynamic(d) => Ok(ValueDsts::Dynamic(d)),
//             },
//             ValueTargets::Dst(d) => Ok(d),
//             ValueTargets::Xrc(x) => Ok(x.into()),
//         }
//     }
// }

// impl TryFrom<ValueTargets> for ValueSrcs {
//     type Error = String;

//     fn try_from(value: ValueTargets) -> Result<Self, Self::Error> {
//         match value {
//             ValueTargets::Src(s) => Ok(s),
//             ValueTargets::Dst(d) => match d {
//                 ValueDsts::Dynamic(d) => Ok(ValueSrcs::Dynamic(d)),
//                 ValueDsts::Void(_) => Err("Can't convert from a stvoidatic source value target to a source".into()),
//             },
//             ValueTargets::Xrc(x) => Ok(x.into()),
//         }
//     }
// }
