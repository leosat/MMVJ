use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use crate::base_num::{BaseAtomicT, base_num_to_base_int};
use crate::num_interval::NumIntervalValue;
use crate::schemas_common::{ObjId, WithRuntimeId};
use crate::schemas_mapping::{MappingTriggerPredicate, WithMappingTriggerPredicateMut};
use crate::schemas_transform::TfmSeqCfg;
use crate::schemas_value::{
    AutoOrManual, InputValueMetadata, TfmValueData, ValueDsts, ValueEndpointIface, ValueSrcs, ValueXrcs, VariableRef,
    WithDeviceControlMatcherRef, WithLastKnownIO, WithLastKnownIOSettable, WithVariableRef,
};
use crate::tfm_exec::{TfmExecCtx, WithTfmExec, get_out_of_range_policy};
use crate::{config::WithSelfSanitize, schemas_value::WithRelativity};
use crate::{relativity::Relativity, schemas_value::WithNumericValue};
use garde::rules::range::Bounds;
use num_traits::{ToPrimitive, Zero};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use traversable::{Traversable, TraversableMut};

use crate::{base_num::BaseNumT, num_interval::NumInterval};

// -------------------------------------------------

impl<InnerT, SanT, RemapT, TfmT> WithLastKnownIO for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    type LastKnownIOValueT = BaseNumT;

    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        self.last_known_io.load(Relaxed)
        // {
        //     // if let Some(tfm) = self.port_transformation_ref() {
        //     //     tfm.get_last_known_io().0.into()
        //     // } else {
        //     //     self.inner.get_last_known_io().into()
        //     // }
        // }
    }
}

impl<InnerT, SanT, RemapT, TfmT> WithLastKnownIOSettable for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    type LastKnownIOSettableValueT = BaseNumT;

    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        self.last_known_io.store(value, Relaxed);
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PortWriteMode {
    /// For static or xrc sink set the value in-place,
    /// for variable and device control matcher targets -
    /// report the new value to execution context,
    /// but skip updating value in-place.
    ///
    /// This mode is primarily useful for relative targets:
    /// the delta is reported to the executor, which accumulates and clears it
    /// according to execution and data flow requirements.
    ExeCtxCoop,
    /// Do not emit device control or variable update event, set port value immediately.
    /// This mode will not trigger mapping due to no event emitted.
    #[allow(unused)]
    Standalone,
    /// For any absolute target set value immediately and report to execution context.
    /// For relative targets - act as in ExeCtxCoopative.
    #[allow(unused)]
    Mixed,
}

impl PortWriteMode {
    pub(crate) fn is_exe_ctx_cooperative(&self) -> bool {
        matches!(self, Self::ExeCtxCoop)
    }

    pub(crate) fn is_standalone(&self) -> bool {
        matches!(self, Self::Standalone)
    }

    #[allow(unused)]
    pub(crate) fn is_mixed(&self) -> bool {
        matches!(self, Self::Mixed)
    }
}

// --------------------------------------------------------
pub(crate) trait ValuePortIface: WithSelfSanitize + WithDeviceControlMatcherRef // + WithMappingTriggerPredicateMut
{
    type InnerT: ValueEndpointIface;
    type RemapT: PortRemapPolicy<<Self::InnerT as WithNumericValue>::ValueT>;
    type SanT: PortSanPolicy<Self::InnerT>;

    fn port_is_transformable(&self) -> bool;

    fn port_transformation_ref(&self) -> Option<&TfmSeqCfg>;
    fn port_transformation_mut(&mut self) -> Option<&mut TfmSeqCfg>;

    fn port_transformation_on(&mut self);
    fn port_transformation_off(&mut self);

    fn port_get_numeric_value(&self, ctx: Option<&impl TfmExecCtx>) -> <Self::InnerT as WithNumericValue>::ValueT
    where
        BaseNumT: From<<Self::InnerT as WithNumericValue>::ValueT>,
        <Self::InnerT as WithNumericValue>::ValueT: From<BaseNumT>;

    fn port_get_interval(&self) -> NumInterval<<Self::InnerT as WithNumericValue>::ValueT>;
    fn port_get_relativity(&self) -> Relativity;

    fn port_get_default_interval_from_inner(&self) -> NumInterval<<Self::InnerT as WithNumericValue>::ValueT>;
    fn port_get_identity_str(&self) -> &str;

    fn port_tfm_value_write(&self, value: TfmValueData<BaseNumT>, kind: PortWriteMode, ctx: &impl TfmExecCtx)
    where
        BaseNumT: From<<Self::InnerT as WithNumericValue>::ValueT>,
        <Self::InnerT as WithNumericValue>::ValueT: From<BaseNumT>,
        <Self::InnerT as WithNumericValue>::ValueT: num_traits::ToPrimitive;

    fn port_numeric_value_write(
        &self,
        value: <Self::InnerT as WithNumericValue>::ValueT,
        mode: PortWriteMode,
        ctx: &impl TfmExecCtx,
    ) where
        BaseNumT: From<<Self::InnerT as WithNumericValue>::ValueT>,
        <Self::InnerT as WithNumericValue>::ValueT: From<BaseNumT>,
        <Self::InnerT as WithNumericValue>::ValueT: num_traits::ToPrimitive;

    fn port_flush_numeric_value(&self, value: BaseNumT, ctx: &impl TfmExecCtx)
    where
        BaseNumT: From<<Self::InnerT as WithNumericValue>::ValueT>,
        <Self::InnerT as WithNumericValue>::ValueT: From<BaseNumT>;

    fn port_set_remap_off(&mut self);
    fn port_set_remap_from_inner_default(&mut self);
    fn port_user_defined_remapping_allowed(&self) -> bool;
    fn port_get_remap_interval(&self) -> Option<NumInterval<<Self::InnerT as WithNumericValue>::ValueT>>;
    fn port_set_remap_interval(&mut self, ri: NumInterval<<Self::InnerT as WithNumericValue>::ValueT>);

    fn port_inner_ref(&self) -> &Self::InnerT;
    fn port_inner_mut(&mut self) -> &mut Self::InnerT;
}

impl<InnerT, SanT, RemapT, TfmT> WithVariableRef for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn get_variable_ref(&self) -> Option<&VariableRef> {
        self.inner.get_variable_ref()
    }
}

impl<InnerT, SanT, RemapT, TfmT> WithDeviceControlMatcherRef for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn get_device_control_matcher_ref(&self) -> Option<&crate::schemas_value::DeviceControlMatcherRef> {
        self.inner.get_device_control_matcher_ref()
    }
}

// ---------------------------------

#[derive(JsonSchema, Debug, Clone, PartialOrd, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
#[serde(deny_unknown_fields)]
#[serde(bound(serialize = "InnerT: ValueEndpointIface, <InnerT as WithNumericValue>::ValueT: serde::Serialize"))]
#[serde(bound(
    deserialize = "InnerT: ValueEndpointIface, <InnerT as WithNumericValue>::ValueT: serde::Deserialize<'de>"
))]
enum ValuePortSerdeHelper<InnerT: ValueEndpointIface> {
    AsPort {
        //#[serde(flatten)] // Fails when inner is serialized to a single number.
        #[serde(alias = "source", alias = "destination", alias = "target")]
        value: InnerT,
        #[serde(skip_serializing_if = "Option::is_none", rename = "tfm", alias = "transformation")]
        transformation: Option<TfmSeqCfg>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[serde(alias = "remap_from_interval", alias = "remap_to_interval")]
        remap: Option<NumInterval<InnerT::ValueT>>,
    },
    AsInner(InnerT),
}

impl<InnerT, SanT, RemapT, TfmT> From<ValuePortSerdeHelper<InnerT>> for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface, //<TfmPolicyT = TfmT>,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn from(value: ValuePortSerdeHelper<InnerT>) -> Self {
        let mut port = match value {
            ValuePortSerdeHelper::AsInner(i) => i.into(),
            ValuePortSerdeHelper::AsPort {
                remap,
                value,
                transformation,
            } => Self {
                inner: value,
                remap_policy: RemapT::new(remap),
                tfm_policy: {
                    let mut tfm_pol: TfmT = Default::default();
                    if let Some(tfm_cfg) = transformation {
                        tfm_pol.transformation_on();
                        if let Some(tfm) = tfm_pol.transformation_mut() {
                            *tfm = tfm_cfg;
                        };
                    }
                    tfm_pol.into()
                },
                ..Default::default()
            },
        };
        port.sanitize_inplace(());
        port
    }
}

impl<InnerT, SanT, RemapT, TfmT> From<ValuePort<InnerT, SanT, RemapT, TfmT>> for ValuePortSerdeHelper<InnerT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn from(port: ValuePort<InnerT, SanT, RemapT, TfmT>) -> Self {
        if port.inner.value_is_static()
            || ((port.port_get_remap_interval().is_none() || !port.remap_policy.remap_pol_user_defined_allowed())
                && port.tfm_policy.transformation_ref().is_none())
        {
            ValuePortSerdeHelper::AsInner(port.inner)
        } else {
            ValuePortSerdeHelper::AsPort {
                remap: port.remap_policy.remap_pol_get_interval(),
                value: port.inner,
                transformation: port.tfm_policy.transformation_ref().cloned(),
            }
        }
    }
}

// -------------------------------------------
pub(crate) trait PortSanPolicy<SanProviderT>:
    std::fmt::Debug + Copy + Clone + PartialOrd + PartialEq + 'static
{
    #[allow(unused)]
    fn san_policy_doc_str() -> &'static str;
    fn san_policy_sanitize_numeric_value(value: SanProviderT::ValueT) -> SanProviderT::ValueT
    where
        SanProviderT: WithNumericValueSanitizerStatic;
    fn san_policy_sanitize_interval(interval: NumInterval<SanProviderT::ValueT>) -> NumInterval<SanProviderT::ValueT>
    where
        SanProviderT: WithNumIntervalSanitizerStatic;
}

#[derive(Copy, Clone, PartialEq, PartialOrd, Debug)]
pub(crate) struct SanPolicyUseFromPortInner;
#[derive(Copy, Clone, PartialEq, PartialOrd, Debug)]
pub(crate) struct SanPolicyNone;

impl<SanProviderT> PortSanPolicy<SanProviderT> for SanPolicyUseFromPortInner {
    fn san_policy_sanitize_numeric_value(value: SanProviderT::ValueT) -> SanProviderT::ValueT
    where
        SanProviderT: WithNumericValueSanitizerStatic,
    {
        SanProviderT::sanitize_numeric_value_static(value)
    }

    fn san_policy_doc_str() -> &'static str {
        "Values read from this port are strictly sanitized for particular parameter"
    }

    fn san_policy_sanitize_interval(
        interval: NumInterval<<SanProviderT>::ValueT>,
    ) -> NumInterval<<SanProviderT>::ValueT>
    where
        SanProviderT: WithNumIntervalSanitizerStatic,
    {
        SanProviderT::sanitize_interval_static(interval)
    }
}

impl<SanProviderT> PortSanPolicy<SanProviderT> for SanPolicyNone {
    fn san_policy_sanitize_numeric_value(value: SanProviderT::ValueT) -> SanProviderT::ValueT
    where
        SanProviderT: WithNumericValue,
    {
        value
    }

    fn san_policy_doc_str() -> &'static str {
        "No predefined sanitization logic applied to value read from this port!"
    }

    fn san_policy_sanitize_interval(
        interval: NumInterval<<SanProviderT>::ValueT>,
    ) -> NumInterval<<SanProviderT>::ValueT>
    where
        SanProviderT: WithNumIntervalSanitizerStatic,
    {
        interval
    }
}

// -------------------------------------------
pub(crate) trait PortRemapPolicy<ValueT: NumIntervalValue>:
    std::fmt::Debug + Clone + PartialOrd + PartialEq + 'static + Default
{
    fn new(interval: Option<NumInterval<ValueT>>) -> Self;
    fn remap_pol_user_defined_allowed(&self) -> bool;
    fn remap_pol_off(&self);
    fn remap_pol_get_interval(&self) -> Option<NumInterval<ValueT>>;
    fn remap_pol_set_interval(&self, interval: NumInterval<ValueT>) -> Option<NumInterval<ValueT>>;
}

#[derive(Clone, PartialEq, PartialOrd, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub(crate) struct RemapPolicyUserDefined {
    remap: std::cell::Cell<Option<NumInterval<BaseNumT>>>,
}

impl<ValueT: NumIntervalValue> PortRemapPolicy<ValueT> for RemapPolicyUserDefined {
    fn new(interval: Option<NumInterval<ValueT>>) -> Self {
        Self {
            remap: std::cell::Cell::new(interval.and_then(|interval| interval.cast::<BaseNumT>())),
        }
    }

    fn remap_pol_off(&self) {
        self.remap.set(None);
    }

    fn remap_pol_get_interval(&self) -> Option<NumInterval<ValueT>> {
        self.remap.get().map(|interval| interval.cast::<ValueT>().unwrap())
    }

    fn remap_pol_set_interval(&self, interval: NumInterval<ValueT>) -> Option<NumInterval<ValueT>> {
        self.remap.set(Some(interval.cast::<BaseNumT>().unwrap()));
        Some(interval)
    }

    fn remap_pol_user_defined_allowed(&self) -> bool {
        true
    }
}

#[derive(Copy, Clone, PartialEq, PartialOrd, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub(crate) struct RemapPolicyNone;
impl<ValueT: NumIntervalValue> PortRemapPolicy<ValueT> for RemapPolicyNone {
    fn remap_pol_off(&self) {}

    fn remap_pol_get_interval(&self) -> Option<NumInterval<ValueT>> {
        None
    }

    fn remap_pol_set_interval(&self, _interval: NumInterval<ValueT>) -> Option<NumInterval<ValueT>> {
        None
    }

    fn new(_interval: Option<NumInterval<ValueT>>) -> Self {
        Self {}
    }

    fn remap_pol_user_defined_allowed(&self) -> bool {
        false
    }
}

// -------------------------------------------
pub(crate) trait TfmPolicyIface:
    Clone + Traversable + TraversableMut + JsonSchema + Default + PartialOrd
{
    fn is_transformable() -> bool;
    fn transformation_ref(&self) -> Option<&TfmSeqCfg>;
    fn transformation_mut(&mut self) -> Option<&mut TfmSeqCfg>;
    fn transformation_on(&mut self);
    fn transformation_off(&mut self);
}

pub(crate) trait TfmPolicyDefaultChoice {
    type TfmPolicyT: TfmPolicyIface + std::fmt::Debug + Clone + Traversable + TraversableMut + PartialOrd + Default;
}

#[derive(Default, Copy, Clone, PartialEq, PartialOrd, Debug, Traversable, TraversableMut, JsonSchema)]
pub(crate) struct TfmPolicyDisabled {}
impl TfmPolicyIface for TfmPolicyDisabled {
    fn transformation_ref(&self) -> Option<&TfmSeqCfg> {
        None
    }

    fn transformation_mut(&mut self) -> Option<&mut TfmSeqCfg> {
        None
    }

    fn transformation_on(&mut self) { /* NOP */
    }

    fn transformation_off(&mut self) { /* NOP */
    }

    fn is_transformable() -> bool {
        false
    }
}

#[derive(Default, Clone, PartialEq, PartialOrd, Debug, Traversable, TraversableMut, JsonSchema)]
pub(crate) struct TfmPolicyEnabled {
    transformation: Option<TfmSeqCfg>,
}

impl TfmPolicyIface for TfmPolicyEnabled {
    fn transformation_ref(&self) -> Option<&TfmSeqCfg> {
        self.transformation.as_ref()
    }

    fn transformation_mut(&mut self) -> Option<&mut TfmSeqCfg> {
        self.transformation.as_mut()
    }

    fn transformation_on(&mut self) {
        self.transformation = Some(Default::default())
    }

    fn transformation_off(&mut self) {
        self.transformation = None
    }

    fn is_transformable() -> bool {
        true
    }
}

impl TfmPolicyDefaultChoice for ValueSrcs {
    type TfmPolicyT = TfmPolicyEnabled;
}

impl TfmPolicyDefaultChoice for ValueDsts {
    type TfmPolicyT = TfmPolicyDisabled;
}

impl TfmPolicyDefaultChoice for ValueXrcs {
    type TfmPolicyT = TfmPolicyDisabled;
}

// -------------------------------------------
#[derive(JsonSchema, Debug, Clone, Deserialize, Serialize, Traversable, TraversableMut)]
#[serde(from = "ValuePortSerdeHelper<InnerT>", into = "ValuePortSerdeHelper<InnerT>")]
#[serde(bound(serialize = "
    TfmT: TfmPolicyIface,
    InnerT: ValueEndpointIface,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    <InnerT as WithNumericValue>::ValueT: serde::Serialize
"))] // <TfmPolicyT = TfmT>
#[serde(bound(deserialize = "
    TfmT: TfmPolicyIface,
    InnerT: ValueEndpointIface,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    <InnerT as WithNumericValue>::ValueT: for<'q> serde::Deserialize<'q>
"))] // <TfmPolicyT = TfmT>
pub(crate) struct ValuePort<
    InnerT,
    SanT = SanPolicyUseFromPortInner,
    RemapT = RemapPolicyUserDefined,
    TfmT = <InnerT as TfmPolicyDefaultChoice>::TfmPolicyT,
> where
    TfmT: TfmPolicyIface,
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
{
    #[serde(skip)]
    #[traverse(skip)]
    id: ObjId,
    #[serde(skip)]
    #[traverse(skip)]
    _acc: std::cell::Cell<Option<BaseNumT>>,
    #[serde(skip)]
    #[traverse(skip)]
    last_known_io: Arc<BaseAtomicT>,
    inner: InnerT,
    #[serde(skip)]
    #[traverse(skip)]
    san_policy: PhantomData<SanT>,
    #[serde(flatten)]
    #[traverse(skip)]
    remap_policy: RemapT,
    tfm_policy: Box<TfmT>,
    #[serde(skip)]
    #[traverse(skip)]
    _port_effective_interval: NumInterval<<InnerT as WithNumericValue>::ValueT>,
    #[serde(skip)]
    #[traverse(skip)]
    _port_effective_relativity: Relativity,
    #[serde(skip)]
    #[traverse(skip)]
    _port_identity_string: String,
}

impl<InnerT, SanT, RemapT, TfmT> ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
    BaseNumT: From<<InnerT as WithNumericValue>::ValueT>,
{
    fn _must_set_inner_numeric_value(&self, mode: PortWriteMode) -> bool {
        !mode.is_exe_ctx_cooperative()
            || self.inner.value_is_static()
            || self.inner.value_is_xrc_sink()
            || (mode.is_mixed() && self.inner.get_relativity().is_absolute())
    }

    fn _tfm_value_writeback_praelude(&self, input: &mut TfmValueData<BaseNumT>, exe_ctx: &impl TfmExecCtx) {
        let dcm = self.get_device_control_matcher_ref();
        let tgt_interval_lp = self.inner.get_interval();
        let tgt_interval_hp = tgt_interval_lp.cast_nofail();
        let tgt_rel = self.inner.get_relativity();
        let oorp = get_out_of_range_policy(input.relativity, exe_ctx.is_reactive_mode());
        let tgt_is_lower_precision = dcm.is_some(); // TODO: dyn interval: #203

        // ----------- saturate non-zero to interval max for button target
        // TODO: deprecate or make explicitly configurable this auto-saturation behavior.
        if !input.value.is_zero()
            && let Some(dcm_ref) = dcm
            && (dcm_ref.control_matcher.get_type().is_button() || dcm_ref.control_matcher.get_type().is_key())
        {
            input.value = input.interval.to();
        } else {
            match input.relativity {
                Relativity::Rel => match tgt_rel {
                    Relativity::Rel if tgt_is_lower_precision => {
                        // Rel to Rel may require accumulation if
                        // target is of lower precision and keeping the
                        // unmapped(precision-truncated) remainder in accumulator.
                        input.value = self._acc.get().unwrap_or(BaseNumT::zero()) + input.value;
                        self._acc.set(Some(if exe_ctx.is_reactive_mode() {
                            input.interval.clamp(input.value)
                        } else {
                            input.value
                        }));
                        let mut new_tgt_lp: BaseNumT =
                            tgt_interval_lp.map_from(input.value, &input.interval, oorp).into();
                        if tgt_is_lower_precision {
                            new_tgt_lp = new_tgt_lp.trunc();
                        }
                        if !new_tgt_lp.is_zero() {
                            self._acc.set(Some(
                                input.value
                                    - input.interval.map_from(
                                        new_tgt_lp,
                                        &self.inner.get_interval().cast_nofail(),
                                        oorp,
                                    ),
                            ));
                        }
                    }
                    Relativity::Rel => { /* Other case of Rel to Rel do not require accumulation */ }
                    Relativity::Abs => {
                        // Rel to Abs requires accumulating delta
                        // emitting it as potentially lower_precision output and
                        // keeping the truncated remainder in accumulator.
                        let cur_tgt_lp: BaseNumT = self.inner.get_numeric_value().into();
                        let cur_tgt_hp = input
                            .interval
                            .map_from(cur_tgt_lp, &tgt_interval_lp.cast_nofail(), oorp);

                        self._acc
                            .set(Some(self._acc.get().unwrap_or(BaseNumT::zero()) + input.value));

                        let new_tgt_hp = cur_tgt_hp + self._acc.get().unwrap();

                        let mut new_tgt_lp: BaseNumT =
                            tgt_interval_lp.map_from(new_tgt_hp, &input.interval, oorp).into();

                        if tgt_is_lower_precision {
                            new_tgt_lp = new_tgt_lp.trunc();
                        }

                        if new_tgt_lp == <_ as Into<BaseNumT>>::into(tgt_interval_lp.to())
                            || new_tgt_lp == <_ as Into<BaseNumT>>::into(tgt_interval_lp.from())
                        {
                            self._acc.set(Some(BaseNumT::zero()));
                        } else if new_tgt_lp != cur_tgt_lp {
                            if tgt_is_lower_precision {
                                self._acc.set(Some(
                                    new_tgt_hp
                                        - input
                                            .interval
                                            .map_from(new_tgt_lp, &tgt_interval_lp.cast_nofail(), oorp),
                                ));
                            } else {
                                self._acc.set(Some(BaseNumT::zero()));
                            }
                        }

                        input.value = new_tgt_lp;
                    }
                },
                Relativity::Abs => match self.inner.get_relativity() {
                    Relativity::Rel => {
                        // Abs to Rel requires storing previous Abs position,
                        // getting difference with current one, remapping
                        // to a potentially lower precision Rel target and
                        // keeping the truncated remainder along
                        // with current position within the accumulator.
                        let prev_abs = self._acc.get().unwrap_or_else(|| {
                            self._acc.set(Some(input.value));
                            input.value
                        });
                        let tgt_domain_lp_unsigned = NumInterval {
                            from: InnerT::ValueT::zero(),
                            to: self.inner.get_interval().to(),
                        };
                        let diff_src_domain_hp_signed = input.value - prev_abs;
                        let src_domain_unsigned = NumInterval::<BaseNumT>::new(BaseNumT::zero(), input.interval.span());
                        let mut diff_lp_unsigned: BaseNumT = tgt_domain_lp_unsigned
                            .map_from(diff_src_domain_hp_signed.abs(), &src_domain_unsigned, oorp)
                            .into();
                        if tgt_is_lower_precision {
                            diff_lp_unsigned = diff_lp_unsigned.trunc()
                        }
                        if !diff_lp_unsigned.is_zero() {
                            let delivered_src_domain_signed = diff_src_domain_hp_signed.signum()
                                * src_domain_unsigned.map_from(
                                    diff_lp_unsigned,
                                    &tgt_domain_lp_unsigned.cast_nofail(),
                                    oorp,
                                );
                            // dbg!(diff_lp_unsigned,
                            //      diff_src_domain_hp_signed,
                            //      delivered_src_domain_signed);
                            self._acc.set(Some(
                                input.value - (diff_src_domain_hp_signed - delivered_src_domain_signed),
                            ));
                        }
                        input.value = diff_lp_unsigned.into();
                        input.value *= diff_src_domain_hp_signed.signum(); // TODO?: gain
                    }
                    Relativity::Abs => { /* Abs to Abs is no-op here. */ }
                },
            }
        }

        // ------------ remap to output interval if not already remapped above
        if input.relativity == self.inner.get_relativity() && input.interval != tgt_interval_hp {
            input.value = tgt_interval_hp.map_from(input.value, &input.interval, oorp);
        }

        // ------------ clamp abs value to target interval in non-reactive mode
        if !exe_ctx.is_reactive_mode() && input.relativity.is_relative() && self.inner.get_relativity().is_absolute() {
            input.value = tgt_interval_hp.clamp(input.value);
        }

        input.interval = tgt_interval_hp;
        input.relativity = tgt_rel;
    }
}

// ----------------------------------------

impl<InnerT, SanT, RemapT, TfmT> PartialEq for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.inner == other.inner
            && self.san_policy == other.san_policy
            && self.remap_policy == other.remap_policy
            && self.tfm_policy == other.tfm_policy
            && self._port_effective_interval == other._port_effective_interval
            && self._port_effective_relativity == other._port_effective_relativity
            && self._port_identity_string == other._port_identity_string
    }
}

impl<InnerT, SanT, RemapT, TfmT> PartialOrd for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match self.inner.partial_cmp(&other.inner) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        match self.san_policy.partial_cmp(&other.san_policy) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        match self.remap_policy.partial_cmp(&other.remap_policy) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        match self.tfm_policy.partial_cmp(&other.tfm_policy) {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        match self
            ._port_effective_interval
            .partial_cmp(&other._port_effective_interval)
        {
            Some(core::cmp::Ordering::Equal) => {}
            ord => return ord,
        }
        self._port_effective_relativity
            .partial_cmp(&other._port_effective_relativity)
    }
}

// ----------------------------------------------
impl<InnerT, SanT, RemapT, TfmT> Default for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn default() -> Self {
        let mut tmp = Self {
            san_policy: Default::default(),
            id: Default::default(),
            last_known_io: Default::default(),
            inner: Default::default(),
            remap_policy: Default::default(),
            tfm_policy: Default::default(),
            _port_effective_interval: Default::default(),
            _port_effective_relativity: Default::default(),
            _port_identity_string: Default::default(),
            _acc: Default::default(),
        };
        tmp.sanitize_inplace(());
        tmp
    }
}

// ----------------------------------------------

impl<InnerT, SanT, RemapT, TfmT> From<InnerT> for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn from(value: InnerT) -> Self {
        Self {
            inner: value,
            ..Default::default()
        }
    }
}

impl<InnerT, SanT, RemapT, TfmT> WithRuntimeId for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    fn get_id(&self) -> ObjId {
        self.id
    }

    fn assign_new_id(&mut self) {
        self.id = Default::default()
    }
}

impl<InnerT, SanT, RemapT, TfmT> Bounds for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
    BaseNumT: From<<InnerT as WithNumericValue>::ValueT>,
    <InnerT as WithNumericValue>::ValueT: From<BaseNumT>,
{
    type Size = BaseNumT;
    const MIN: Self::Size = Self::Size::MIN;
    const MAX: Self::Size = Self::Size::MAX;

    fn validate_bounds(
        &self,
        lower_bound: Self::Size,
        upper_bound: Self::Size,
    ) -> Result<(), garde::rules::range::OutOfBounds> {
        let value = self.port_get_numeric_value(None::<&()>);
        if value.to_f64().unwrap() < lower_bound.to_f64().unwrap() {
            Err(garde::rules::range::OutOfBounds::Lower)
        } else if value.to_f64().unwrap() > upper_bound.to_f64().unwrap() {
            Err(garde::rules::range::OutOfBounds::Upper)
        } else {
            Ok(())
        }
    }
}

// -------------------------
pub(crate) fn sanitize_static_src_endpoint<T: ValueEndpointIface>(v: &mut T) {
    let value = T::sanitize_numeric_value_static(v.get_numeric_value());
    let mut interval = T::sanitize_interval_static(v.get_interval());

    if !interval.contains_value_closed(value) {
        interval = crate::interval_grow_to_fit!(interval, value);
    }

    if T::sanitize_interval_static(T::default().get_interval()) == interval {
        v.set_interval_auto(interval);
    } else {
        v.set_interval(interval);
    }
}

// -----------------------------

impl<InnerT, SanT, RemapT, TfmT> WithSelfSanitize for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    type SanInputT = ();
    fn sanitize_inplace(&mut self, _: Self::SanInputT)
    where
        InnerT: for<'a> WithMappingTriggerPredicateMut<PredicateMutT<'a> = Option<&'a mut MappingTriggerPredicate>>,
    {
        self.inner.writeback_shadowing_reset();

        self.inner.sanitize_inplace(());

        self._acc.set(None);

        self._port_identity_string = {
            let mut identity_string = self.port_inner_ref().value_identity();
            if self.port_transformation_ref().is_some() {
                identity_string = format!("Tfm({identity_string})");
            }
            if self.port_get_remap_interval().is_some() {
                identity_string = format!("Remap({identity_string})");
            }
            identity_string
        };

        // TODO?: remapping policy should move to value endpoint definition,
        // TODO?: so that this one would hold automatically.
        if self.inner.value_is_static() {
            self.remap_policy.remap_pol_off();
        }

        if self.inner.value_is_static() && self.inner.value_is_src() {
            sanitize_static_src_endpoint(&mut self.inner);

            if !self.port_user_defined_remapping_allowed()
                && let Some(remap) = self.remap_policy.remap_pol_get_interval()
            {
                self.inner.set_interval_auto(remap);
            }

            self.inner
                .set_numeric_value(self.inner.get_interval().clamp(self.inner.get_numeric_value()));

            self._port_effective_interval = self.inner.get_interval();
            self._port_effective_relativity = self.inner.get_relativity();
        } else {
            if let Some(remap) = self.remap_policy.remap_pol_get_interval() {
                self.remap_policy
                    .remap_pol_set_interval(SanT::san_policy_sanitize_interval(remap));
            }

            let inner_interval = self.port_inner_ref().get_interval();
            let inner_rel = self.port_inner_ref().get_relativity();

            if let Some(ref mut tfm) = self.port_transformation_mut() {
                tfm.recompute_metadata_and_sanitize_recursive(
                    AutoOrManual::Auto(InputValueMetadata {
                        interval: inner_interval.cast().unwrap(),
                        relativity: inner_rel,
                    })
                    .into(),
                );

                self._port_effective_relativity = tfm.get_out_relativity();
            } else {
                self._port_effective_relativity = inner_rel;
            }

            self._port_effective_interval = self
                .port_get_remap_interval()
                .map(|interval| interval.cast().unwrap())
                .or(self
                    .port_transformation_ref()
                    .as_ref()
                    .map(|tfm| tfm.get_out_interval().cast().unwrap()))
                .or(inner_interval.into())
                .unwrap();
        }
    }
}

impl<InnerT, SanT, RemapT, TfmT> WithMappingTriggerPredicateMut for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    type PredicateMutT<'s>
        = <InnerT as WithMappingTriggerPredicateMut>::PredicateMutT<'s>
    where
        Self: 's;

    fn triggers_mapping_pred_mut(&mut self) -> Self::PredicateMutT<'_> {
        self.inner.triggers_mapping_pred_mut()
    }
}

impl<InnerT, SanT, RemapT, TfmT> ValuePortIface for ValuePort<InnerT, SanT, RemapT, TfmT>
where
    InnerT: ValueEndpointIface,
    SanT: PortSanPolicy<InnerT>,
    RemapT: PortRemapPolicy<InnerT::ValueT>,
    TfmT: TfmPolicyIface,
{
    type InnerT = InnerT;
    type RemapT = RemapT;
    type SanT = SanT;

    fn port_is_transformable(&self) -> bool {
        TfmT::is_transformable()
    }

    fn port_transformation_ref(&self) -> Option<&TfmSeqCfg> {
        self.tfm_policy.transformation_ref()
    }

    fn port_transformation_mut(&mut self) -> Option<&mut TfmSeqCfg> {
        self.tfm_policy.transformation_mut()
    }

    fn port_transformation_on(&mut self) {
        self.tfm_policy.transformation_on();
        self.sanitize_inplace(());
    }

    fn port_transformation_off(&mut self) {
        self.tfm_policy.transformation_off();
        self.sanitize_inplace(());
    }

    fn port_get_numeric_value(&self, ctx: Option<&impl TfmExecCtx>) -> InnerT::ValueT
    where
        BaseNumT: From<<InnerT as WithNumericValue>::ValueT>,
        <InnerT as WithNumericValue>::ValueT: From<BaseNumT>,
    {
        let (mut value, interval) = if let Some(tfm) = self.port_transformation_ref() {
            if let Some(ctx) = ctx {
                (
                    tfm.exec(self.inner.get_numeric_value().into(), ctx),
                    tfm.get_out_interval(),
                )
            } else {
                (tfm.get_last_known_io().1, tfm.get_out_interval())
            }
        } else {
            (
                self.inner.get_numeric_value().into(),
                self.inner.get_interval().cast().unwrap(),
            )
        };

        if let Some(remap) = self.port_get_remap_interval() {
            value = remap
                .map_from(
                    value,
                    &interval,
                    get_out_of_range_policy(
                        self.port_get_relativity(),
                        ctx.map(|ctx| ctx.is_reactive_mode()).unwrap_or(false),
                    ),
                )
                .into();
        }

        let value = SanT::san_policy_sanitize_numeric_value(value.into());

        self.set_last_known_io(value.into());

        value
    }

    fn port_get_interval(&self) -> NumInterval<<Self::InnerT as WithNumericValue>::ValueT> {
        self._port_effective_interval
    }

    fn port_get_relativity(&self) -> Relativity {
        self._port_effective_relativity
    }

    fn port_get_default_interval_from_inner(&self) -> NumInterval<InnerT::ValueT> {
        InnerT::default().get_interval()
    }

    fn port_tfm_value_write(&self, mut tfm_value: TfmValueData<BaseNumT>, mode: PortWriteMode, ctx: &impl TfmExecCtx)
    where
        BaseNumT: From<<Self::InnerT as WithNumericValue>::ValueT>,
        <Self::InnerT as WithNumericValue>::ValueT: From<BaseNumT>,
    {
        if self.inner.writeback_is_shadowed(ctx.is_base_tick(), *self.get_id()) {
            return;
        }
        self.inner.writeback_shadowing_set_last_active_input_id(*self.get_id());

        tfm_value.value = SanT::san_policy_sanitize_numeric_value(tfm_value.value.into()).into();

        self.set_last_known_io(tfm_value.value.into());

        if let Some(remap) = self.port_get_remap_interval()
            && tfm_value.interval != remap.cast_nofail()
        {
            tfm_value.value = remap.cast_nofail().map_from(
                tfm_value.value,
                &tfm_value.interval,
                get_out_of_range_policy(tfm_value.relativity, ctx.is_reactive_mode()),
            );
            tfm_value.interval = self.port_get_interval().cast_nofail();
        }

        self._tfm_value_writeback_praelude(&mut tfm_value, ctx);

        if self._must_set_inner_numeric_value(mode) {
            self.inner.set_last_known_io(tfm_value.value);
            self.inner.set_numeric_value(tfm_value.value.into());
        }

        if !mode.is_standalone() {
            self.port_flush_numeric_value(tfm_value.value, ctx);
        }
    }

    fn port_numeric_value_write(&self, mut value: InnerT::ValueT, mode: PortWriteMode, ctx: &impl TfmExecCtx)
    where
        BaseNumT: From<<Self::InnerT as WithNumericValue>::ValueT>,
        <Self::InnerT as WithNumericValue>::ValueT: From<BaseNumT>,
        <Self::InnerT as WithNumericValue>::ValueT: num_traits::ToPrimitive,
    {
        if self.inner.writeback_is_shadowed(ctx.is_base_tick(), *self.get_id()) {
            return;
        }
        self.inner.writeback_shadowing_set_last_active_input_id(*self.get_id());

        value = SanT::san_policy_sanitize_numeric_value(value);

        self.set_last_known_io(value.into());

        value = self.inner.get_interval().map_from(
            value,
            &self.port_get_interval(),
            get_out_of_range_policy(self.port_get_relativity(), ctx.is_reactive_mode()),
        );

        if self._must_set_inner_numeric_value(mode) {
            self.inner.set_last_known_io(value.into());
            self.inner.set_numeric_value(value);
        }

        if !mode.is_standalone() {
            self.port_flush_numeric_value(value.into(), ctx);
        }
    }

    fn port_flush_numeric_value(&self, value: BaseNumT, ctx: &impl TfmExecCtx)
    where
        BaseNumT: From<<Self::InnerT as WithNumericValue>::ValueT>,
        <Self::InnerT as WithNumericValue>::ValueT: From<BaseNumT>,
    {
        if let Some(dcm_ref) = self.get_device_control_matcher_ref() {
            #[allow(deprecated)]
            ctx.device_control_matcher_ref_write(dcm_ref, base_num_to_base_int(value.into()));
        } else if let Some(var_ref) = self.get_variable_ref() {
            ctx.variable_ref_write(var_ref, value.into());
        }
    }

    fn port_set_remap_off(&mut self) {
        self.remap_policy.remap_pol_off();
        self.sanitize_inplace(());
    }

    fn port_set_remap_from_inner_default(&mut self) {
        self.port_set_remap_interval(InnerT::default().get_interval());
        // self.sanitize_inplace(());
    }

    fn port_user_defined_remapping_allowed(&self) -> bool {
        self.remap_policy.remap_pol_user_defined_allowed()
    }

    fn port_get_remap_interval(&self) -> Option<NumInterval<InnerT::ValueT>> {
        self.remap_policy.remap_pol_get_interval()
    }

    fn port_set_remap_interval(&mut self, interval: NumInterval<InnerT::ValueT>) {
        self.remap_policy.remap_pol_set_interval(interval);
        self.sanitize_inplace(());
    }

    fn port_inner_ref(&self) -> &Self::InnerT {
        &self.inner
    }

    fn port_inner_mut(&mut self) -> &mut Self::InnerT {
        &mut self.inner
    }

    fn port_get_identity_str(&self) -> &str {
        &self._port_identity_string
    }
}

// -----------------------------

impl<InnerT: ValueEndpointIface + WithNumIntervalSanitizerStatic + TfmPolicyDefaultChoice>
    WithNumIntervalSanitizerStatic for ValuePort<InnerT, SanPolicyUseFromPortInner>
where
    Self: WithNumIntervalSanitizerStatic,
    Self: WithNumericValue<ValueT = <InnerT as WithNumericValue>::ValueT>,
{
    fn sanitize_interval_static(interval: NumInterval<Self::ValueT>) -> NumInterval<Self::ValueT> {
        InnerT::sanitize_interval_static(interval)
    }
}

// --------------------------------------------
pub(crate) trait _WithRelativitySanitizerStatic: WithRelativity {
    fn sanitize_relativity_static(rel: Relativity) -> Relativity;
}

pub(crate) trait WithNumericValueSanitizerStatic: WithNumericValue {
    fn sanitize_numeric_value_static(value: Self::ValueT) -> Self::ValueT;
    fn get_value_sanitizer_policy_doc_str() -> &'static str {
        "Policy unknown"
    }
}

#[allow(unused)]
pub(crate) trait WithNumIntervalSanitizerStatic: WithNumericValueSanitizerStatic {
    fn sanitize_interval_static(interval: NumInterval<Self::ValueT>) -> NumInterval<Self::ValueT>;
}

// --------------------------------------------
trait _WithNumericValueSanitized: WithNumericValue {
    fn get_numeric_value_sanitized(&self) -> <Self as WithNumericValue>::ValueT;
}

// --------------------------------------------
#[macro_export]
macro_rules! make_port_inner_nutype {
    (
        name:           $name:ident,
        inner:          $inner:ident,
        inner_default:  $inner_default:expr,
        nutype_san:     $nutype_san:stmt,
        value_sanitize: $value_sanitize:expr,
        sandoc:         $sandoc:literal
    ) => {
        #[nutype::nutype(
                                constructor(visibility = pub(crate)),
                                default = $inner_default ,
                                derive( From, Debug, Clone, AsRef, Serialize, Deserialize, PartialEq, PartialOrd),
                                derive_unchecked( derive_more::AsMut ),
                                sanitize(with = $nutype_san)
                                )]
        pub(crate) struct $name($inner);


        impl $crate::config::WithSelfSanitize for $name {
            type SanInputT = ();
            fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
                self.as_mut().sanitize_inplace(())
            }
        }

        impl $crate::schemas_value_port::WithNumericValueSanitizerStatic for $name {
            fn sanitize_numeric_value_static(value: Self::ValueT) -> Self::ValueT {
                $value_sanitize(value)
            }

            fn get_value_sanitizer_policy_doc_str() -> &'static str {
                $sandoc
            }
        }

        impl $crate::schemas_value_port::WithNumIntervalSanitizerStatic for $name {
            fn sanitize_interval_static(mut interval: NumInterval<Self::ValueT>) -> NumInterval<Self::ValueT> {
                use $crate::schemas_value_port::WithNumericValueSanitizerStatic;
                interval.from = Self::sanitize_numeric_value_static(interval.from);
                interval.to = Self::sanitize_numeric_value_static(interval.to);
                interval
            }
        }


        impl $crate::schemas_value_port::TfmPolicyDefaultChoice for $name {
            type TfmPolicyT = $crate::schemas_value_port::TfmPolicyDisabled;
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new($inner_default)
            }
        }

        impl ::traversable::Traversable for $name {
            fn traverse<V: traversable::Visitor>(&self, visitor: &mut V) -> std::ops::ControlFlow<V::Break> {
                self.as_ref().traverse(visitor)
            }
        }

        impl ::traversable::TraversableMut for $name {
            fn traverse_mut<V: traversable::VisitorMut>(&mut self, visitor: &mut V) -> std::ops::ControlFlow<V::Break> {
                let mut tmp = self.clone().into_inner();
                let ret = tmp.traverse_mut(visitor);
                *self = $name::new(tmp);
                ret
            }
        }

        impl $crate::schemas_value::WithVariableRef for $name {
            fn get_variable_ref(&self) -> Option<&$crate::schemas_value::VariableRef> {
                self.as_ref().get_variable_ref()
            }
        }

        impl $crate::schemas_value::WithDeviceControlMatcherRef for $name {
            fn get_device_control_matcher_ref(&self) -> Option<&$crate::schemas_value::DeviceControlMatcherRef> {
                self.as_ref().get_device_control_matcher_ref()
            }
        }

        impl ::core::convert::From<$crate::schemas_value::ValueTargets> for $name  {
            fn from(value: $crate::schemas_value::ValueTargets) -> Self {
                $name::new($inner::from(value))
            }
        }


        impl $crate::schemas_common::WithWritebackShadowing for $name {
            type LastActiveInputIdInT = usize;
            type LastActiveInputIdOutT = Option<usize>;
            fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
                self.as_ref().writeback_shadowing_set_last_active_input_id(active_input_id);
            }
            fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
                self.as_ref().writeback_shadowing_get_last_active_input_id()
            }
            fn writeback_shadowing_reset(&self) {
                self.as_ref().writeback_shadowing_reset();
            }
        }

        impl $crate::schemas_value::ValueEndpointIface for $name {
            fn value_is_xrc_sink(&self) -> bool {
                self.as_ref().value_is_xrc_sink()
            }

            fn value_identity(&self) -> String {
                self.as_ref().value_identity()
            }

            fn value_is_static(&self) -> bool {
                self.as_ref().is_static()
            }

            fn value_is_void(&self) -> bool {
                self.as_ref().value_is_void()
            }

            fn value_is_src(&self) -> bool {
                self.as_ref().value_is_src()
            }

            fn value_is_dst(&self) -> bool {
                self.as_ref().value_is_dst()
            }

            fn value_is_xrc(&self) -> bool {
                self.as_ref().value_is_xrc()
            }

        }

        impl ::schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                $inner::json_schema(generator)
            }
        }

        impl<SanT: $crate::schemas_value_port::PortSanPolicy<$name>> ::core::convert::From<ValuePort<$name, SanT>> for $name {
            fn from(port: ValuePort<$name, SanT>) -> Self {
                use $crate::schemas_value_port::ValuePortIface;
                port.port_inner_ref().clone()
            }
        }

        impl $crate::schemas_value::WithRelativity for $name {
            fn get_relativity(&self) -> $crate::relativity::Relativity {
                self.as_ref().get_relativity()
            }
        }

        impl WithLastKnownIOSettable for $name {
            type LastKnownIOSettableValueT = BaseNumT;

            fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
                self.as_ref().set_last_known_io(value);
            }
        }

        impl $crate::schemas_value::WithLastKnownIO for $name {
            type LastKnownIOValueT = BaseNumT;

            fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
                self.as_ref().get_last_known_io()
            }
        }

        impl $crate::schemas_value::WithNumericValue for $name {
            type ValueT = BaseNumT;

            fn get_numeric_value(&self) -> Self::ValueT {
                self.as_ref().get_numeric_value()
            }
        }

        impl $crate::schemas_value::WithNumInterval for $name {
            fn get_interval(&self) -> NumInterval<Self::ValueT> {
                self.as_ref().get_interval()
            }
        }

        impl $crate::schemas_value::WithNumericValueSettable for $name {
            fn set_numeric_value(&self, value: Self::ValueT) {
                self.as_ref().set_numeric_value(value);
            }
        }

        impl $crate::schemas_value::WithNumIntervalSettable for $name {
            fn set_interval(&mut self, interval: NumInterval<Self::ValueT>) {
                let mut tmp = self.clone().into_inner();
                tmp.set_interval(interval);
                *self = Self::new(tmp)
            }
            fn set_interval_auto(&mut self, interval: NumInterval<Self::ValueT>) {
                self.as_mut().set_interval_auto(interval);
            }
            fn set_interval_manual(&mut self, interval: NumInterval<Self::ValueT>) {
                self.as_mut().set_interval_manual(interval);
            }
        }

        impl $crate::schemas_mapping::WithMappingTriggerPredicateMut for $name {
            type PredicateMutT<'s>
                = Option<&'s mut $crate::schemas_mapping::MappingTriggerPredicate>
            where
                Self: 's;

            fn triggers_mapping_pred_mut(&mut self) -> Self::PredicateMutT<'_> {
                self.as_mut().triggers_mapping_pred_mut()
            }
        }

    };
}

#[macro_export]
macro_rules! make_output_port_inner_nutype {
    (
        $name:ident,
        default:  $inner_default:expr,
        san-doc:  $sandoc:literal,
        san-exe:  $value_sanitize:expr
    ) => {
        $crate::make_port_inner_nutype!(
            name:     $name,
            inner:    ValueDsts,
            inner_default:  $inner_default,
            nutype_san: |s| { s },
            value_sanitize: $value_sanitize,
            sandoc:         $sandoc
        );
    };
}
#[macro_export]
macro_rules! make_input_port_inner_nutype {
    (
        $name:ident,
        default:  $inner_default:expr,
        san-doc:  $sandoc:literal,
        san-exe:  $value_sanitize:expr
    ) => {
        $crate::make_port_inner_nutype!(
            name:     $name,
            inner:    ValueSrcs,
            inner_default:  $inner_default,
            nutype_san: |mut value| {
                use $crate::schemas_value::ValueEndpointIface;
                use $crate::schemas_value_port::WithNumericValueSanitizerStatic;
                use $crate::schemas_value::WithNumericValueSettable;
                if value.value_is_src() && value.value_is_static() {
                    $crate::schemas_value_port::sanitize_static_src_endpoint(&mut value);
                } else {
                    value.set_numeric_value(Self::sanitize_numeric_value_static(value.get_numeric_value()));
                }
                value
            },
            value_sanitize: $value_sanitize,
            sandoc:         $sandoc
        );

        #[cfg(feature = "gui")]
        impl<'s> $crate::gui_common::DrawEgui<'s> for $name {
            type In = $crate::gui_value::GuiInValue<'s>;
            type Out = Option<$crate::gui_common::GuiCmd>;

            fn draw_mut(&mut self, gui_in: Self::In, ui: &mut egui::Ui) -> Self::Out {
                $crate::gui_value::draw_egui_for_a_value(self, gui_in, ui)
            }
        }
    };
}

// =================================================================

#[cfg(test)]
mod testing {
    use super::*;
    use crate::base_num::BaseIntNumT;
    use crate::schemas_value::WithNumInterval;
    use crate::{
        num_interval::{UNIT_INTERVAL, ZERO_INTERVAL},
        schemas_control_matcher::ControlMatchers,
        schemas_value::{DeviceControlMatcherRef, DynValueRefs, ValueDsts, ValueSrcs, VariableRef},
        tfm_exec::TfmExecCtx,
    };
    use num_traits::Zero;

    #[test]
    #[allow(unused)]
    #[allow(non_local_definitions)]
    fn port_to_variable() {
        fn make_variable() -> DynValueRefs {
            DynValueRefs::Variable(VariableRef {
                variable_key: "test".into(),
                variable: Default::default(),
                triggers_mapping: Default::default(),
            })
        };

        fn make_output_port_inner_variable() -> ValueDsts {
            ValueDsts::Dynamic(make_variable())
        };

        fn make_input_port_inner_variable() -> ValueSrcs {
            ValueSrcs::Dynamic(make_variable())
        };
        //--------------------------------------

        make_output_port_inner_nutype!(
            PortInnerSanEpsilonForZero,
            default: ValueDsts::default(),
            san-doc: "Value must not be 0.0",
            san-exe: |v: BaseNumT| { if v.is_zero() {BaseNumT::EPSILON} else {v}}
        );

        let p_san_epsilon_for_zero = ValuePort::<PortInnerSanEpsilonForZero>::default();
        assert!(p_san_epsilon_for_zero.port_get_remap_interval().is_none());
        assert!(p_san_epsilon_for_zero.port_inner_ref().get_interval() == ZERO_INTERVAL); // Values written to [0,0] will be clamped to 0
        p_san_epsilon_for_zero.port_numeric_value_write(100.0, PortWriteMode::Standalone, &());
        assert_eq!(
            p_san_epsilon_for_zero.port_get_numeric_value(None::<&()>),
            BaseNumT::EPSILON
        ); // At port level 0 is sanitized to epsilon
        p_san_epsilon_for_zero.port_numeric_value_write(-100.0, PortWriteMode::Standalone, &());
        assert_eq!(
            p_san_epsilon_for_zero.port_get_numeric_value(None::<&()>),
            BaseNumT::EPSILON
        );

        // --------------------------------------------------

        {
            make_output_port_inner_nutype!(
                PortInnerDeviceSanEpsilonGtZero,
                default: make_output_port_inner_variable(),
                san-doc: "Value must be > 0.0",
                san-exe: |v: BaseNumT| { if v <= BaseNumT::zero() {BaseNumT::EPSILON} else {v}}
            );

            let mut p_san_ge_epsilon = ValuePort::<PortInnerDeviceSanEpsilonGtZero>::default();
            {
                let p = &p_san_ge_epsilon;
                assert!(p.port_get_remap_interval().is_none());
                assert!(p.port_inner_ref().get_interval() == PortInnerDeviceSanEpsilonGtZero::default().get_interval());
                assert!(p.port_inner_ref().get_interval() == UNIT_INTERVAL);
                p.port_numeric_value_write(1.0, PortWriteMode::Mixed, &());
                assert_eq!(p.port_get_numeric_value(None::<&()>), 1.0);
                assert_eq!(p.port_inner_ref().get_numeric_value(), 1.0);
                p.port_numeric_value_write(-1.0, PortWriteMode::Mixed, &());
                assert_eq!(p.port_get_numeric_value(None::<&()>), BaseNumT::EPSILON);
            }

            {
                use std::ops::{Div, Mul};

                use crate::{
                    num_interval::{OutOfRangePolicy, SYMM_UNIT_INTERVAL},
                    test_utils::fp_approx_eq,
                };

                p_san_ge_epsilon.port_set_remap_interval(SYMM_UNIT_INTERVAL);
                // dbg!(&p_san_ge_epsilon.port_get_interval());
                p_san_ge_epsilon.port_numeric_value_write(-100.0, PortWriteMode::Mixed, &());

                assert_eq!(p_san_ge_epsilon.port_get_numeric_value(None::<&()>), BaseNumT::EPSILON);
                assert!(p_san_ge_epsilon.port_get_interval() == (BaseNumT::EPSILON..1.0).into());
                assert!(p_san_ge_epsilon.port_inner_ref().get_interval() == UNIT_INTERVAL);
                assert_eq!(
                    p_san_ge_epsilon.port_inner_ref().get_numeric_value(),
                    UNIT_INTERVAL.map_from(
                        BaseNumT::EPSILON,
                        &(BaseNumT::EPSILON..1.0).into(),
                        OutOfRangePolicy::Clamp
                    )
                );

                let mut p_no_san = ValuePort::<PortInnerDeviceSanEpsilonGtZero, SanPolicyNone>::default();
                p_no_san.port_set_remap_interval(SYMM_UNIT_INTERVAL);
                assert!(p_no_san.port_inner_ref().get_interval() == UNIT_INTERVAL);
                p_no_san.port_numeric_value_write(-0.5, PortWriteMode::Mixed, &());
                assert!(fp_approx_eq(p_no_san.port_get_numeric_value(None::<&()>), -0.5));
                assert!(fp_approx_eq(p_no_san.port_inner_ref().get_numeric_value(), 0.25));
            }
        }
    }

    #[test]
    fn port_to_device() {
        fn make_device_control_matcher() -> DynValueRefs {
            DynValueRefs::DeviceControlMatcher(DeviceControlMatcherRef {
                device_matcher_key: "test".into(),
                control_matcher_key: "test".into(),
                control_matcher: ControlMatchers::Hid(Default::default()),
                triggers_mapping: Default::default(),
            })
        }

        fn make_output_port_inner_dcm() -> ValueDsts {
            ValueDsts::Dynamic(make_device_control_matcher())
        }

        fn _make_input_port_inner_dcm() -> ValueSrcs {
            ValueSrcs::Dynamic(make_device_control_matcher())
        }

        dbg!(make_device_control_matcher());

        // ----------------------------------
        {
            make_output_port_inner_nutype!(
                PortInnerDeviceSanEpsilonGtZero,
                default: make_output_port_inner_dcm(),
                san-doc: "Value must be > 0.0",
                san-exe: |v: BaseNumT| { if v <= BaseNumT::zero() {BaseNumT::EPSILON} else {v}}
            );

            let mut port_to_device_san_gt_zero = ValuePort::<PortInnerDeviceSanEpsilonGtZero>::default();

            struct MockExeCtx {
                device_control_value_received: std::cell::Cell<BaseIntNumT>,
            }

            impl TfmExecCtx for MockExeCtx {
                fn device_control_matcher_ref_write(&self, _dcm_ref: &DeviceControlMatcherRef, value: BaseIntNumT) {
                    self.device_control_value_received.set(value);
                }
            }

            let exe_ctx = MockExeCtx {
                device_control_value_received: Default::default(),
            };

            port_to_device_san_gt_zero.port_numeric_value_write(42.0, PortWriteMode::Standalone, &());
            assert!(exe_ctx.device_control_value_received.get() == BaseIntNumT::default());

            dbg!(&port_to_device_san_gt_zero);
            port_to_device_san_gt_zero.port_numeric_value_write(42.0, PortWriteMode::Mixed, &exe_ctx);
            assert_eq!(
                port_to_device_san_gt_zero.port_get_numeric_value(None::<&()>),
                port_to_device_san_gt_zero.port_inner_ref().get_interval().to()
            );
            assert_eq!(exe_ctx.device_control_value_received.get(), 1);

            port_to_device_san_gt_zero.port_numeric_value_write(-42.0, PortWriteMode::Mixed, &exe_ctx);
            assert_eq!(
                port_to_device_san_gt_zero.port_get_numeric_value(None::<&()>),
                BaseNumT::EPSILON
            );
            assert_eq!(exe_ctx.device_control_value_received.get(), 0);

            port_to_device_san_gt_zero.port_set_remap_interval((-100.0..100.0).into());
            assert_eq!(
                port_to_device_san_gt_zero.port_get_remap_interval().unwrap(),
                (BaseNumT::EPSILON..100.0).into()
            );
            port_to_device_san_gt_zero.port_numeric_value_write(50.0, PortWriteMode::Mixed, &exe_ctx);

            dbg!(&port_to_device_san_gt_zero);
            assert_eq!(
                port_to_device_san_gt_zero.port_get_numeric_value(None::<&()>),
                BaseNumT::EPSILON
            );
            assert_eq!(exe_ctx.device_control_value_received.get(), 0);
        }
    }
}

#[cfg(test)]
mod writeback_praelude_tests {
    use super::*;
    use crate::base_num::BaseIntNumT;
    use crate::mapped_controls::MappedCtls;
    use crate::schemas_control_matcher::ControlMatchers;
    use crate::schemas_hid::HidControlMatcherCfg;
    use crate::schemas_value::{DeviceControlMatcherRef, DynValueRefs, WithNumericValueSettable};

    struct MockCtx {
        written: std::cell::Cell<BaseIntNumT>,
        reactive: bool,
    }
    impl MockCtx {
        fn new(reactive: bool) -> Self {
            Self {
                written: Default::default(),
                reactive,
            }
        }
    }
    impl TfmExecCtx for MockCtx {
        fn is_reactive_mode(&self) -> bool {
            self.reactive
        }
        fn device_control_matcher_ref_write(&self, _dcm: &DeviceControlMatcherRef, value: BaseIntNumT) {
            self.written.set(value);
        }
    }

    fn dcm_port(ctl: MappedCtls, range: NumInterval<BaseIntNumT>) -> ValuePort<ValueDsts, SanPolicyNone> {
        let cm = {
            let mut tmp = HidControlMatcherCfg::default();
            tmp.r#type = ctl;
            tmp.range = range;
            tmp
        };
        let dcm = DeviceControlMatcherRef {
            device_matcher_key: "dev".into(),
            control_matcher_key: "ctl".into(),
            control_matcher: ControlMatchers::Hid(cm),
            triggers_mapping: Default::default(),
        };
        let mut p =
            ValuePort::<ValueDsts, SanPolicyNone>::from(ValueDsts::Dynamic(DynValueRefs::DeviceControlMatcher(dcm)));
        p.sanitize_inplace(());
        p
    }

    fn feed(
        p: &ValuePort<ValueDsts, SanPolicyNone>,
        value: BaseNumT,
        interval: NumInterval<BaseNumT>,
        rel: Relativity,
        ctx: &MockCtx,
    ) -> BaseIntNumT {
        p.port_tfm_value_write(
            TfmValueData {
                value,
                interval,
                relativity: rel,
            },
            PortWriteMode::Mixed,
            ctx,
        );
        ctx.written.get()
    }

    // Abs->Rel: first sample must not jump; sub-device-unit motion must accumulate; sign preserved.
    #[test]
    fn abs_to_rel_bootstrap_subunit_and_sign() {
        let p = dcm_port(MappedCtls::RelX, NumInterval::new(-127, 127));
        let ctx = MockCtx::new(true);
        let src = NumInterval::new(0.0 as BaseNumT, 32767.0); // scale ≈ 258 source-units / count

        assert_eq!(feed(&p, 1000.0, src, Relativity::Abs, &ctx), 0); // baseline, no spurious emit

        let mut emitted = Vec::new();
        for pos in [1100.0, 1200.0, 1300.0, 1400.0, 1500.0, 1600.0, 1700.0] {
            emitted.push(feed(&p, pos, src, Relativity::Abs, &ctx));
        }
        let total: BaseIntNumT = emitted.iter().sum();
        assert!(
            (2..=3).contains(&total),
            "sub-unit motion must accumulate, got {emitted:?}"
        );

        let neg = feed(&p, 1000.0, src, Relativity::Abs, &ctx); // large drop
        assert!(neg < 0, "negative motion must emit negative, got {neg}");
    }

    // Abs->Rel with a symmetric source: no half-scale offset, no spurious first sample.
    #[test]
    fn abs_to_rel_symmetric_source_no_offset() {
        let p = dcm_port(MappedCtls::RelX, NumInterval::new(-127, 127));
        let ctx = MockCtx::new(true);
        let src = NumInterval::new(-8192.0 as BaseNumT, 8191.0); // e.g. MIDI pitch wheel

        assert_eq!(feed(&p, -8192.0, src, Relativity::Abs, &ctx), 0); // baseline
        assert_eq!(feed(&p, -8191.0, src, Relativity::Abs, &ctx), 0); // tiny move: NOT ~63
        assert_eq!(feed(&p, -8192.0, src, Relativity::Abs, &ctx), 0);
        assert_eq!(feed(&p, 8191.0, src, Relativity::Abs, &ctx), 127); // full-span jump
        assert_eq!(feed(&p, -8192.0, src, Relativity::Abs, &ctx), -127);
    }

    // Rel->Abs: integrates deltas; reversal at a saturated boundary responds immediately (no windup).
    #[test]
    fn rel_to_abs_integration_and_anti_windup() {
        let p = dcm_port(MappedCtls::AbsX, NumInterval::new(0, 100));
        p.port_inner_ref().set_numeric_value(99.0); // start near max
        let ctx = MockCtx::new(true); // Reactive
        let src = NumInterval::new(-127.0 as BaseNumT, 127.0);

        assert_eq!(feed(&p, 50.0, src, Relativity::Rel, &ctx), 100); // saturate
        assert_eq!(feed(&p, -10.0, src, Relativity::Rel, &ctx), 96); // immediate reversal
        assert_eq!(feed(&p, -40.0, src, Relativity::Rel, &ctx), 80);
    }

    // Rel->Abs in Capped/Stable: extrapolated output is clamped to the target interval.
    #[test]
    fn rel_to_abs_non_reactive_clamps_output() {
        let p = dcm_port(MappedCtls::AbsX, NumInterval::new(0, 100));
        p.port_inner_ref().set_numeric_value(50.0);
        let ctx = MockCtx::new(false); // non-reactive -> Allow, then clamp
        let src = NumInterval::new(-127.0 as BaseNumT, 127.0);
        assert_eq!(feed(&p, 200.0, src, Relativity::Rel, &ctx), 100);
    }

    // Rel->Rel across different intervals: residue is conserved (not truncation-lossy).
    #[test]
    fn rel_to_rel_residue_conservation() {
        let p = dcm_port(MappedCtls::RelX, NumInterval::new(-1000, 1000));
        let ctx = MockCtx::new(false);
        let src = NumInterval::new(-127.0 as BaseNumT, 127.0);
        let mut total: BaseIntNumT = 0;
        for _ in 0..1000 {
            total += feed(&p, 1.0, src, Relativity::Rel, &ctx);
        }
        let ideal = 1000.0 * 2000.0 / 254.0; // ≈ 7874, NOT 7000 (trunc-only) or 1000 (no remap)
        assert!((total as f64 - ideal).abs() < 5.0, "expected ~{ideal}, got {total}");
    }

    // Button/key target: non-zero saturates to interval max, zero stays zero.
    #[test]
    fn button_saturation() {
        let p = dcm_port(MappedCtls::BtnSouth, NumInterval::new(0, 1));
        let ctx = MockCtx::new(true);
        let src = NumInterval::new(0.0 as BaseNumT, 1.0);
        assert_eq!(feed(&p, 0.0, src, Relativity::Abs, &ctx), 0);
        assert_eq!(feed(&p, 0.5, src, Relativity::Abs, &ctx), 1);
        assert_eq!(feed(&p, 0.0, src, Relativity::Abs, &ctx), 0);
    }
}
