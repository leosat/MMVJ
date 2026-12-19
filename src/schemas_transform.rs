use serde::de::IntoDeserializer;
use with_doc_str::with_doc_str;

use crate::base_num::{BaseAtomicT, BaseNumT};
use crate::config::WithSelfSanitize;
use crate::filters::OneEuroFilter;
use crate::make_input_port_inner_nutype;
use crate::relativity::Relativity;
use crate::schemas_cfg::{_WithDescriptionMut, DescriptionCfg};
use crate::schemas_value::{
    AutoOrManual, InputValueMetadata, ValueEndpointIface, ValueXrcs, WithLastKnownIO, WithLastKnownIOSettable,
    WithNumericValue, make_static_value_src,
};
use crate::schemas_value::{
    DeviceControlMatcherRef, DynValueRefs, ValueDsts, VariableRef, WithNumInterval, WithRelativityRef,
    serialize_value_src_rt_ignore_interval,
};
use crate::schemas_value_port::{
    PortRemapPolicy, RemapPolicyUserDefined, SanPolicyNone, SanPolicyUseFromPortInner, TfmPolicyDisabled, ValuePort,
    ValuePortIface,
};
use crate::status::{Status, StatusHayShared, StatusHaySharedAccessor, WithStatus, WithStatusAccessor};
use crate::tfm_exec::{RaiseFallExeState, SteeringExeState, TfmExeState};

#[cfg(feature = "scripting")]
use crate::tfm_exec::ScriptExeState;
use crate::{
    num_interval::NumInterval,
    num_interval::{SYMM_UNIT_INTERVAL, UNIT_INTERVAL},
    schemas_common::*,
    schemas_value::{StaticValueCfg, ValueSrcs},
    tracing::TraceChannel,
};
use bitflags::bitflags;
use crossbeam_utils::CachePadded;
use garde::Validate;
use mmvj_derive::WithSelfSanitize;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
#[cfg(feature = "gui")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;
use strum_macros::{Display, EnumIter, EnumString};
use traversable::Traversable;
use traversable::TraversableMut;

// =================================================
fn is_value_port_to_xrc_sink(port: &impl ValuePortIface) -> bool {
    use crate::schemas_value::ValueEndpointIface;
    port.port_inner_ref().value_is_xrc_sink()
}

// =================================================
const fn default_ff_gain() -> ValueSrcs {
    make_static_value_src(1.0, UNIT_INTERVAL)
}

pub(crate) const fn default_1euro_beta() -> ValueSrcs {
    make_static_value_src(0.007, NumInterval { from: 1e-4, to: 2.0 })
}

pub(crate) const fn default_1euro_d_cutoff_hz() -> ValueSrcs {
    make_static_value_src(1.0, NumInterval { from: 1e-4, to: 30.0 })
}

pub(crate) const fn default_1euro_min_cutoff_hz() -> ValueSrcs {
    make_static_value_src(1.0, NumInterval { from: 1e-4, to: 30.0 })
}

const fn default_clamp_transform_override_interval() -> bool {
    true
}

const fn default_steering_gain() -> ValueSrcs {
    make_static_value_src(0.33, UNIT_INTERVAL)
}

const fn default_steering_auto_center_halflife() -> ValueSrcs {
    make_static_value_src(0.3, UNIT_INTERVAL)
}

const fn default_smoothing_alpha() -> BaseNumT {
    1.0
}

const fn default_linear_slope() -> BaseNumT {
    1.0
}

const fn default_scurve_steepness() -> BaseNumT {
    10.
}

pub(crate) const fn default_norm_exp_base() -> BaseNumT {
    1.001
}

pub(crate) fn default_filter_tau() -> ValueSrcs {
    make_static_value_src(0.04, NumInterval { from: 1e-4, to: 2.0 })
}

/// This trait ensures that we do not forget to
/// handle creation of separate state when
/// tfm steps are duplicated interactively.
pub(crate) trait TfmCfgDuplicateWithNewState
where
    Self: Clone,
{
    #[must_use]
    fn duplicate_with_new_state(&self) -> Self;
}

impl<T: TfmCfgDuplicateWithNewState> TfmCfgDuplicateWithNewState for Box<T> {
    fn duplicate_with_new_state(&self) -> Self {
        Box::new(self.as_ref().duplicate_with_new_state())
    }
}

pub(crate) trait TfmCfgDuplicateTreeWithNewState
where
    Self: Clone + TraversableMut + WithRuntimeId,
{
    fn duplicate_tree_with_new_state(&self) -> Self {
        struct CreateNewStateVisitor {}
        impl traversable::VisitorMut for CreateNewStateVisitor {
            type Break = ();
            fn enter_mut(&mut self, this: &mut dyn core::any::Any) -> std::ops::ControlFlow<Self::Break> {
                if let Some(s) = this.downcast_mut::<TfmStepCfg>() {
                    *s = s.duplicate_with_new_state();
                } else if let Some(s) = this.downcast_mut::<TfmSeqCfg>() {
                    s.assign_new_id();
                }
                std::ops::ControlFlow::Continue(())
            }
        }
        let mut cloned = self.clone();
        let _ = cloned.traverse_mut(&mut CreateNewStateVisitor {});
        cloned
    }
}

impl TfmCfgDuplicateTreeWithNewState for TfmStepCfg {}
impl TfmCfgDuplicateTreeWithNewState for TfmSeqCfg {}

// ============================================================
#[derive(Clone)]
pub(crate) struct TfmStepCommonState {
    id: ObjId,
    intervals: (NumInterval<BaseNumT>, NumInterval<BaseNumT>),
    relativity: (Relativity, Relativity),
    last_in: Arc<CachePadded<BaseAtomicT>>,
    last_out: Arc<CachePadded<BaseAtomicT>>,
    #[cfg(feature = "gui")]
    pub(crate) gui_trace_graph_opened: Arc<AtomicBool>,
    pub(crate) trace_channel: Option<Arc<TraceChannel>>,
    status: StatusHayShared,
}

implement_status_for!(TfmStepCommonState, .status);
implement_status_for!(TfmStepCfg, .common_state_ref().status);

impl WithLastKnownIO for TfmStepCommonState {
    type LastKnownIOValueT = (BaseNumT, BaseNumT);
    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        (self.last_in.load(Relaxed), self.last_out.load(Relaxed))
    }
}

impl WithLastKnownIOSettable for TfmStepCommonState {
    type LastKnownIOSettableValueT = (Option<BaseNumT>, Option<BaseNumT>);

    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        if let Some(v) = value.0 {
            self.last_in.store(v, Relaxed)
        }
        if let Some(v) = value.1 {
            self.last_out.store(v, Relaxed)
        }
    }
}

impl Default for TfmStepCommonState {
    fn default() -> Self {
        Self {
            id: Default::default(),
            intervals: (NumInterval::default(), NumInterval::default()),
            relativity: (Relativity::Abs, Relativity::Abs),
            #[cfg(feature = "gui")]
            gui_trace_graph_opened: Default::default(),
            trace_channel: None,
            last_in: Default::default(),
            last_out: Default::default(),
            status: Default::default(),
        }
    }
}

impl WithRuntimeId for TfmStepCommonState {
    fn get_id(&self) -> ObjId {
        self.id
    }

    fn assign_new_id(&mut self) {
        self.id = Default::default()
    }
}

// ===========================================================
impl TfmStepCommonState {
    #[allow(unused)]
    pub(crate) fn is_in_relative(&self) -> bool {
        self.relativity.0.is_relative()
    }

    pub(crate) fn is_out_relative(&self) -> bool {
        self.relativity.1.is_relative()
    }

    pub(crate) fn set_in_relativity(&mut self, is_relative: Relativity) -> &mut Self {
        self.relativity.0 = is_relative;
        self
    }

    pub(crate) fn set_out_relativity(&mut self, is_relative: Relativity) -> &mut Self {
        self.relativity.1 = is_relative;
        self
    }

    pub(crate) fn set_in_interval(&mut self, interval: NumInterval<BaseNumT>) -> &mut Self {
        self.intervals.0 = interval;
        self
    }

    pub(crate) fn set_out_interval(&mut self, interval: NumInterval<BaseNumT>) -> &mut Self {
        self.intervals.1 = interval;
        self
    }

    pub(crate) fn get_in_interval(&self) -> NumInterval<BaseNumT> {
        self.intervals.0
    }

    pub(crate) fn get_in_relativity(&self) -> Relativity {
        self.relativity.0
    }

    pub(crate) fn get_out_interval(&self) -> NumInterval<BaseNumT> {
        self.intervals.1
    }

    pub(crate) fn get_out_relativity(&self) -> Relativity {
        self.relativity.1
    }

    #[allow(unused)]
    pub(crate) fn make_with_io_intervals(
        in_interval: NumInterval<BaseNumT>,
        out_interval: NumInterval<BaseNumT>,
    ) -> Self {
        Self {
            intervals: (in_interval, out_interval),
            ..Default::default()
        }
    }
}

impl std::fmt::Debug for TfmStepCommonState {
    #[cfg(feature = "gui")]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TfmStepState")
            .field("trace_graph_opened", &self.gui_trace_graph_opened)
            .field("id", &self.id)
            // .field("trace_channel", &self.trace_channel)
            .finish()
    }
    #[cfg(not(feature = "gui"))]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TfmStepState").finish()
    }
}

// ============================================================
impl Default for TfmStepCfg {
    fn default() -> Self {
        TfmStepCfg::Nop(Default::default())
    }
}

impl PartialEq for TfmStepCommonState {
    fn eq(&self, other: &Self) -> bool {
        self.get_id() == other.get_id()
    }
}

#[derive(JsonSchema, PartialEq, Default, Debug, Clone, Serialize, Deserialize)]
pub(crate) enum ArithOpType {
    #[default]
    Sum,
    Sub,
    Mul,
    Div,
}

#[derive(
    JsonSchema,
    PartialEq,
    Default,
    Debug,
    Clone,
    Serialize,
    Deserialize,
    Validate,
    Traversable,
    TraversableMut,
    WithSelfSanitize,
)]
#[serde(deny_unknown_fields)]
#[sanitize_inplace_with_epilogue]
#[with_doc_str]
/// An arithmetic operation (operands are evaluated with left-to-right associativity)
pub(crate) struct ArithCfg {
    /// ...
    #[traverse(skip)]
    #[serde(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    // #[traverse(skip)]
    // #[serde(skip)]
    // #[garde(skip)]
    // #[sanitize_inplace(skip)]
    // opcode: ArithOpType,
    #[traverse(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// ...
    pub(crate) desc: DescriptionCfg,
    #[traverse(skip)]
    #[serde(default)]
    #[garde(skip)]
    /// ...
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default, rename = "srcs", alias = "sources")]
    #[garde(skip)]
    pub(crate) sources: Vec<ValuePort<ValueSrcs, SanPolicyNone>>,
    #[traverse(skip)]
    #[serde(
        default,
        // default = "default_symm_unit_interval",
        skip_serializing_if = "AutoOrManual::is_auto",
        alias = "output_interval",
        alias = "output_range",
        alias = "out_interval",
        rename = "out_range"
    )]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) out_interval: AutoOrManual<NumInterval<BaseNumT>>,
    #[garde(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "AutoOrManual::is_auto", default)]
    pub(crate) out_relativity: AutoOrManual<Relativity>,
}

impl ArithCfg {
    fn sanitize_inplace_epilogue(&mut self) {
        if self.out_relativity.is_auto() {
            self.out_relativity = AutoOrManual::Auto(
                if self.common_state_ref().is_in_relative()
                    || self.sources.iter().any(|src| src.port_get_relativity().is_relative())
                {
                    Relativity::Rel
                } else {
                    Relativity::Abs
                },
            );
        }

        let out_relativity = *self.out_relativity;
        let out_interval = self.out_interval;
        let in_interval = self.common_state.get_in_interval();

        self.common_state_mut().set_out_relativity(out_relativity);
        self.common_state_mut().set_out_interval(if out_interval.is_manual() {
            *out_interval
        } else {
            in_interval
        });
        if out_interval.is_auto() {
            *self.out_interval = in_interval;
        }
    }
}

impl TfmCfgDuplicateWithNewState for ArithCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

#[derive(JsonSchema, PartialEq, Debug, Clone, Serialize, Deserialize, Validate, Traversable, TraversableMut)]
#[serde(deny_unknown_fields)]
#[with_doc_str]
/// Given input as speed vector scales it based on dt and a custom multiplier
pub(crate) struct VelocityToDisplacementCfg {
    /// ...
    #[traverse(skip)]
    #[serde(skip)]
    #[garde(skip)]
    common_state: TfmStepCommonState,
    /// ...
    #[traverse(skip)]
    #[garde(skip)]
    #[schemars(skip)]
    #[serde(skip)]
    #[serde(default = "default_cell_instant_now")]
    pub(crate) last_time: Cell<std::time::Instant>,
    #[traverse(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    /// ...
    pub(crate) desc: DescriptionCfg,
    #[traverse(skip)]
    #[serde(default)]
    #[garde(skip)]
    /// ...
    #[traverse(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default)]
    #[garde(skip)]
    pub(crate) multiplier: ValuePort<V2DMultiplier, SanPolicyNone, RemapPolicyUserDefined, TfmPolicyDisabled>,
    #[traverse(skip)]
    #[serde(
        default = "default_velocity_to_displacement_out_interval",
        skip_serializing_if = "AutoOrManual::is_auto",
        alias = "output_interval",
        alias = "output_range",
        alias = "out_interval",
        rename = "out_range"
    )]
    #[garde(skip)]
    pub(crate) out_interval: AutoOrManual<NumInterval<BaseNumT>>,
}

fn default_velocity_to_displacement_out_interval() -> AutoOrManual<NumInterval<BaseNumT>> {
    SYMM_UNIT_INTERVAL.into()
}

make_input_port_inner_nutype!(
    V2DMultiplier,
    default: velocity_to_displacement_default_multiplier(),
    san-doc: "",
    san-exe: |v: BaseNumT| { v }
);

fn velocity_to_displacement_default_multiplier() -> ValueSrcs {
    make_static_value_src(1.0, num_interval!(-100.0, 100.0))
}

fn default_cell_instant_now() -> Cell<std::time::Instant> {
    std::time::Instant::now().into()
}

impl Default for VelocityToDisplacementCfg {
    fn default() -> Self {
        Self {
            common_state: Default::default(),
            last_time: Instant::now().into(),
            desc: Default::default(),
            enabled: Default::default(),
            multiplier: Default::default(),
            out_interval: Default::default(),
        }
    }
}

impl WithSelfSanitize for VelocityToDisplacementCfg {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
        if self.out_interval.is_auto() {
            *self.out_interval = *default_velocity_to_displacement_out_interval();
        }
        let out_interval = *self.out_interval;
        self.common_state_mut().set_out_interval(out_interval);
        self.common_state_mut().set_out_relativity(Relativity::Rel);
    }
}

#[allow(unused)]
const fn default_symm_unit_interval() -> NumInterval<BaseNumT> {
    SYMM_UNIT_INTERVAL
}

impl TfmCfgDuplicateWithNewState for VelocityToDisplacementCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

#[derive(
    JsonSchema,
    Display,
    Debug,
    Serialize,
    Deserialize,
    EnumString,
    EnumIter,
    Traversable,
    TraversableMut,
    Clone,
    PartialEq,
    Validate,
)]
#[strum(serialize_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub(crate) enum TfmStepCfg {
    Sum(#[garde(dive)] ArithCfg),
    Sub(#[garde(dive)] ArithCfg),
    Mul(#[garde(dive)] ArithCfg),
    Div(#[garde(dive)] ArithCfg),
    VelocityToDisplacement(#[garde(skip)] VelocityToDisplacementCfg),
    #[traverse(skip)]
    Nop(#[garde(skip)] NopCfg),
    #[traverse(skip)]
    Invert(#[garde(skip)] InvertCfg),
    Integrate(#[garde(skip)] IntegrateCfg),
    Steering(#[garde(skip)] Box<SteeringCfg>),
    #[traverse(skip)]
    Clamp(#[garde(skip)] ClampCfg),
    RaiseFall(#[garde(skip)] Box<RaiseFallCfg>),
    Ema(#[garde(dive)] EmaCfg),
    #[traverse(skip)]
    Linear(#[garde(skip)] LinearCfg),
    #[traverse(skip)]
    Smoothstep(#[garde(skip)] SmoothstepCfg),
    #[traverse(skip)]
    #[serde(alias = "s_curve")]
    SCurve(#[garde(skip)] SCurveCfg),
    #[traverse(skip)]
    Exp(#[garde(skip)] NormExpCfg),
    #[traverse(skip)]
    SignedPower(#[garde(skip)] SignedPowerCfg),
    OneEuro(#[garde(dive)] Box<OneEuroFilterCfg>),
    #[cfg(feature = "scripting")]
    Script(#[garde(skip)] ScriptCfg),
    // #[strum(disabled)]
    // #[traverse(skip)]
    // _HighPass(#[garde(skip)] HighPassCfg),
    // #[strum(disabled)]
    // #[traverse(skip)]
    // _ForceFeedback(#[garde(skip)] Box<ForceFeedbackCfg>),
}

impl WithSelfSanitize for TfmStepCfg {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, input: Self::SanInputT) {
        match self {
            TfmStepCfg::Sum(s) | TfmStepCfg::Sub(s) | TfmStepCfg::Div(s) | TfmStepCfg::Mul(s) => {
                s.sanitize_inplace(input)
            }
            TfmStepCfg::VelocityToDisplacement(s) => s.sanitize_inplace(input),
            TfmStepCfg::Nop(s) => s.sanitize_inplace(input),
            TfmStepCfg::Invert(s) => s.sanitize_inplace(input),
            TfmStepCfg::Integrate(s) => s.sanitize_inplace(input),
            TfmStepCfg::Steering(s) => s.sanitize_inplace(input),
            TfmStepCfg::Clamp(s) => s.sanitize_inplace(input),
            TfmStepCfg::RaiseFall(s) => s.sanitize_inplace(input),
            TfmStepCfg::Ema(s) => s.sanitize_inplace(input),
            TfmStepCfg::Linear(s) => s.sanitize_inplace(input),
            TfmStepCfg::Smoothstep(s) => s.sanitize_inplace(input),
            TfmStepCfg::SCurve(s) => s.sanitize_inplace(input),
            TfmStepCfg::Exp(s) => s.sanitize_inplace(input),
            TfmStepCfg::SignedPower(s) => s.sanitize_inplace(input),
            TfmStepCfg::OneEuro(s) => s.sanitize_inplace(input),
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => s.sanitize_inplace(input),
        }
    }
}

impl WithCommonState for TfmStepCfg {
    fn common_state_ref(&self) -> &TfmStepCommonState {
        match self {
            TfmStepCfg::Sum(s) | TfmStepCfg::Sub(s) | TfmStepCfg::Mul(s) | TfmStepCfg::Div(s) => s.common_state_ref(),
            TfmStepCfg::VelocityToDisplacement(s) => s.common_state_ref(),
            TfmStepCfg::Nop(s) => s.common_state_ref(),
            TfmStepCfg::Invert(s) => s.common_state_ref(),
            TfmStepCfg::Integrate(s) => s.common_state_ref(),
            TfmStepCfg::Steering(s) => s.common_state_ref(),
            TfmStepCfg::Clamp(s) => s.common_state_ref(),
            TfmStepCfg::RaiseFall(s) => s.common_state_ref(),
            TfmStepCfg::Ema(s) => s.common_state_ref(),
            TfmStepCfg::Linear(s) => s.common_state_ref(),
            TfmStepCfg::Smoothstep(s) => s.common_state_ref(),
            TfmStepCfg::SCurve(s) => s.common_state_ref(),
            TfmStepCfg::Exp(s) => s.common_state_ref(),
            TfmStepCfg::SignedPower(s) => s.common_state_ref(),
            TfmStepCfg::OneEuro(s) => s.common_state_ref(),
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => s.common_state_ref(),
        }
    }
}

impl WithCommonStateMut for TfmStepCfg {
    fn common_state_mut(&mut self) -> &mut TfmStepCommonState {
        match self {
            TfmStepCfg::Sum(s) | TfmStepCfg::Sub(s) | TfmStepCfg::Mul(s) | TfmStepCfg::Div(s) => s.common_state_mut(),
            TfmStepCfg::VelocityToDisplacement(s) => s.common_state_mut(),
            TfmStepCfg::Nop(s) => s.common_state_mut(),
            TfmStepCfg::Invert(s) => s.common_state_mut(),
            TfmStepCfg::Integrate(s) => s.common_state_mut(),
            TfmStepCfg::Steering(s) => s.common_state_mut(),
            TfmStepCfg::Clamp(s) => s.common_state_mut(),
            TfmStepCfg::RaiseFall(s) => s.common_state_mut(),
            TfmStepCfg::Ema(s) => s.common_state_mut(),
            TfmStepCfg::Linear(s) => s.common_state_mut(),
            TfmStepCfg::Smoothstep(s) => s.common_state_mut(),
            TfmStepCfg::SCurve(s) => s.common_state_mut(),
            TfmStepCfg::Exp(s) => s.common_state_mut(),
            TfmStepCfg::SignedPower(s) => s.common_state_mut(),
            TfmStepCfg::OneEuro(s) => s.common_state_mut(),
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => s.common_state_mut(),
        }
    }
}

impl TfmCfgDuplicateWithNewState for TfmStepCfg {
    fn duplicate_with_new_state(&self) -> Self {
        match self {
            TfmStepCfg::Sub(s) => TfmStepCfg::Sub(s.duplicate_with_new_state()),
            TfmStepCfg::Sum(s) => TfmStepCfg::Sum(s.duplicate_with_new_state()),
            TfmStepCfg::Mul(s) => TfmStepCfg::Mul(s.duplicate_with_new_state()),
            TfmStepCfg::Div(s) => TfmStepCfg::Div(s.duplicate_with_new_state()),
            TfmStepCfg::VelocityToDisplacement(s) => TfmStepCfg::VelocityToDisplacement(s.duplicate_with_new_state()),
            TfmStepCfg::Nop(s) => TfmStepCfg::Nop(s.duplicate_with_new_state()),
            TfmStepCfg::Invert(s) => TfmStepCfg::Invert(s.duplicate_with_new_state()),
            TfmStepCfg::Integrate(s) => TfmStepCfg::Integrate(s.duplicate_with_new_state()),
            TfmStepCfg::Steering(s) => TfmStepCfg::Steering(s.duplicate_with_new_state()),
            TfmStepCfg::Clamp(s) => TfmStepCfg::Clamp(s.duplicate_with_new_state()),
            TfmStepCfg::RaiseFall(s) => TfmStepCfg::RaiseFall(s.duplicate_with_new_state()),
            TfmStepCfg::Ema(s) => TfmStepCfg::Ema(s.duplicate_with_new_state()),
            TfmStepCfg::Linear(s) => TfmStepCfg::Linear(s.duplicate_with_new_state()),
            TfmStepCfg::Smoothstep(s) => TfmStepCfg::Smoothstep(s.duplicate_with_new_state()),
            TfmStepCfg::SCurve(s) => TfmStepCfg::SCurve(s.duplicate_with_new_state()),
            TfmStepCfg::Exp(s) => TfmStepCfg::Exp(s.duplicate_with_new_state()),
            TfmStepCfg::SignedPower(s) => TfmStepCfg::SignedPower(s.duplicate_with_new_state()),
            TfmStepCfg::OneEuro(s) => TfmStepCfg::OneEuro(s.duplicate_with_new_state()),
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => TfmStepCfg::Script(s.duplicate_with_new_state()),
        }
    }
}

pub(crate) const DEFAULT_TRANSFORM_DESCRIPTION: &str = "No transform description available... yet.";

//#[derive(JsonSchema, Display, Debug, Serialize, Deserialize, EnumString, EnumIter, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[derive(Display, Debug, EnumString, EnumIter, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[strum(serialize_all = "PascalCase")]
//#[serde(rename_all = "PascalCase")]
pub(crate) enum TfmClassification {
    Arithmetic, // TODO: n-th root and general exponentiation.
    Logic,      // TODO: add boolean ops for predication purposes.
    Physics,    // TODO: add inertia, damper, friction, spring, exp decay.
    Filters,    // TODO: add more filters (e.g. highpass).
    Curves,     // TODO: add more curves (e.g. user-defined ones).
    #[cfg(feature = "scripting")]
    Scripting,
    Util, // TODO: add steps grouping (with inter-pipelines reusability by auto-cloning).
          // TODO: add audio-like compressor.
}

#[allow(unused)]
pub(crate) enum TfmStepFilterEntry {
    Classification(TfmClassification),
    TfmStepKindDiscriminant(usize),
}

#[allow(unused)]
pub(crate) struct TfmStepFilter {
    pub(crate) include: Option<&'static [TfmStepFilterEntry]>,
    pub(crate) exclude: Option<&'static [TfmStepFilterEntry]>,
}

impl TfmStepCfg {
    pub(crate) const fn get_operation_classification(&self) -> &'static [TfmClassification] {
        match self {
            TfmStepCfg::Sum(..) => &[TfmClassification::Arithmetic],
            TfmStepCfg::Sub(..) => &[TfmClassification::Arithmetic],
            TfmStepCfg::Mul(..) => &[TfmClassification::Arithmetic],
            TfmStepCfg::Div(..) => &[TfmClassification::Arithmetic],
            TfmStepCfg::VelocityToDisplacement(..) => &[TfmClassification::Physics],
            TfmStepCfg::Nop(..) => &[TfmClassification::Util],
            TfmStepCfg::Invert(..) => &[TfmClassification::Logic],
            TfmStepCfg::Integrate(..) => &[TfmClassification::Arithmetic, TfmClassification::Util],
            TfmStepCfg::Steering(..) => &[TfmClassification::Physics, TfmClassification::Util],
            TfmStepCfg::Clamp(..) => &[TfmClassification::Arithmetic, TfmClassification::Util],
            TfmStepCfg::RaiseFall(..) => &[
                TfmClassification::Physics,
                TfmClassification::Curves,
                TfmClassification::Filters,
            ],
            TfmStepCfg::Ema(..) => &[TfmClassification::Filters],
            TfmStepCfg::Linear(..) => &[TfmClassification::Curves],
            TfmStepCfg::Smoothstep(..) => &[TfmClassification::Curves],
            TfmStepCfg::SCurve(..) => &[TfmClassification::Curves],
            TfmStepCfg::Exp(..) => &[TfmClassification::Curves],
            TfmStepCfg::SignedPower(..) => &[TfmClassification::Curves],
            TfmStepCfg::OneEuro(..) => &[TfmClassification::Filters],
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(..) => &[TfmClassification::Scripting],
        }
    }

    pub(crate) fn _get_out_interval(&self) -> NumInterval<BaseNumT> {
        <Self as WithCommonState>::common_state_ref(self).get_out_interval()
    }

    pub(crate) const fn doc_str(&self) -> &'static str {
        match self {
            TfmStepCfg::Sum(s) |
            TfmStepCfg::Sub(s) |
            TfmStepCfg::Mul(s) |
            TfmStepCfg::Div(s) => s.doc_str(),
            TfmStepCfg::Steering(s) => s.doc_str(),
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => s.doc_str(),
            TfmStepCfg::OneEuro(s) => s.doc_str(),
            TfmStepCfg::Ema(s) => s.doc_str(),
            TfmStepCfg::VelocityToDisplacement(s) => s.doc_str(),
            TfmStepCfg::Nop(_)
            | TfmStepCfg::Invert(_)
            | TfmStepCfg::Integrate(_)
            | TfmStepCfg::Clamp(_)
            | TfmStepCfg::RaiseFall(_)
            | TfmStepCfg::Linear(_)
            | TfmStepCfg::Smoothstep(_)
            | TfmStepCfg::SCurve(_)
            | TfmStepCfg::Exp(_)
            | TfmStepCfg::SignedPower(_)
            // | TfmStepCfg::_HighPass(_)
            // | TfmStepCfg::_ForceFeedback(_)
            => DEFAULT_TRANSFORM_DESCRIPTION,
        }
    }
}

impl TfmStepCfg {
    pub(crate) fn requires_base_tick(&self) -> bool {
        match self {
            TfmStepCfg::Sum(..)
            | TfmStepCfg::Sub(..)
            | TfmStepCfg::Mul(..)
            | TfmStepCfg::Div(..)
            | TfmStepCfg::VelocityToDisplacement(..)
            | TfmStepCfg::Nop(..)
            | TfmStepCfg::Invert(..)
            | TfmStepCfg::Integrate(..)
            | TfmStepCfg::Clamp(..)
            | TfmStepCfg::Linear(..)
            | TfmStepCfg::Smoothstep(..)
            | TfmStepCfg::SCurve(..)
            | TfmStepCfg::Exp(..)
            | TfmStepCfg::SignedPower(..) => false,
            // ---
            TfmStepCfg::Steering(s) => s.requires_base_tick(),
            TfmStepCfg::Ema(s) => s.requires_base_tick(),
            TfmStepCfg::OneEuro(s) => s.requires_base_tick(),
            TfmStepCfg::RaiseFall(..) => true,
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(..) => true,
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        *(match self {
            TfmStepCfg::Sum(s) | TfmStepCfg::Sub(s) | TfmStepCfg::Mul(s) | TfmStepCfg::Div(s) => s.enabled,
            TfmStepCfg::VelocityToDisplacement(s) => s.enabled,
            TfmStepCfg::Nop(s) => s.enabled,
            TfmStepCfg::Invert(s) => s.enabled,
            TfmStepCfg::Integrate(s) => s.enabled,
            TfmStepCfg::Steering(s) => s.enabled,
            TfmStepCfg::Clamp(s) => s.enabled,
            TfmStepCfg::RaiseFall(s) => s.enabled,
            TfmStepCfg::Ema(s) => s.enabled,
            TfmStepCfg::Linear(s) => s.enabled,
            TfmStepCfg::Smoothstep(s) => s.enabled,
            TfmStepCfg::SCurve(s) => s.enabled,
            TfmStepCfg::Exp(s) => s.enabled,
            TfmStepCfg::SignedPower(s) => s.enabled,
            TfmStepCfg::OneEuro(s) => s.enabled,
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => s.enabled,
        })
    }

    pub(crate) fn get_enabled_ref_mut(&mut self) -> &mut bool {
        match self {
            TfmStepCfg::Sum(s) | TfmStepCfg::Sub(s) | TfmStepCfg::Mul(s) | TfmStepCfg::Div(s) => &mut s.enabled,
            TfmStepCfg::VelocityToDisplacement(s) => &mut s.enabled,
            TfmStepCfg::Nop(s) => &mut s.enabled,
            TfmStepCfg::Invert(s) => &mut s.enabled,
            TfmStepCfg::Integrate(s) => &mut s.enabled,
            TfmStepCfg::Steering(s) => &mut s.enabled,
            TfmStepCfg::Clamp(s) => &mut s.enabled,
            TfmStepCfg::RaiseFall(s) => &mut s.enabled,
            TfmStepCfg::Ema(s) => &mut s.enabled,
            TfmStepCfg::Linear(s) => &mut s.enabled,
            TfmStepCfg::Smoothstep(s) => &mut s.enabled,
            TfmStepCfg::SCurve(s) => &mut s.enabled,
            TfmStepCfg::Exp(s) => &mut s.enabled,
            TfmStepCfg::SignedPower(s) => &mut s.enabled,
            TfmStepCfg::OneEuro(s) => &mut s.enabled,
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => &mut s.enabled,
            // TfmStepCfg::_HighPass(s) => &mut s.enabled,
            // TfmStepCfg::_ForceFeedback(s) => &mut s.enabled,
        }
    }
}

impl _WithDescriptionMut for TfmStepCfg {
    fn description_mut(&mut self) -> Option<&mut DescriptionCfg> {
        match self {
            TfmStepCfg::Sum(_s) | TfmStepCfg::Sub(_s) | TfmStepCfg::Mul(_s) | TfmStepCfg::Div(_s) => None,
            TfmStepCfg::Nop(_) => None,
            TfmStepCfg::Invert(_) => None,
            TfmStepCfg::VelocityToDisplacement(s) => Some(&mut s.desc),
            TfmStepCfg::Integrate(s) => Some(&mut s.desc),
            TfmStepCfg::Steering(s) => Some(&mut s.desc),
            TfmStepCfg::Clamp(s) => Some(&mut s.desc),
            TfmStepCfg::RaiseFall(s) => Some(&mut s.desc),
            TfmStepCfg::Ema(s) => Some(&mut s.desc),
            TfmStepCfg::Linear(s) => Some(&mut s.desc),
            TfmStepCfg::Smoothstep(s) => Some(&mut s.desc),
            TfmStepCfg::SCurve(s) => Some(&mut s.desc),
            TfmStepCfg::Exp(s) => Some(&mut s.desc),
            TfmStepCfg::SignedPower(s) => Some(&mut s.desc),
            TfmStepCfg::OneEuro(s) => Some(&mut s.desc),
            #[cfg(feature = "scripting")]
            TfmStepCfg::Script(s) => Some(&mut s.desc),
            // TfmStepCfg::_HighPass(highpass) => Some(&mut highpass.desc),
            // TfmStepCfg::_ForceFeedback(force_feedback) => Some(&mut force_feedback.desc),
        }
    }
}

// ===========================================================
#[derive(
    JsonSchema,
    Display,
    EnumIter,
    Debug,
    Copy,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Default,
    Traversable,
    TraversableMut,
)]
#[strum(serialize_all = "snake_case")]
pub(crate) enum ForceFeedbackComponent {
    #[default]
    X,
    Y,
    // XY,
}

/// Force-feedback configuration for the steering transform.
///
/// Controls how FFB forces from the game (read via the virtual HID device)
/// are filtered, scaled, and applied as positional offsets to the emulated
/// steering wheel.
#[derive(
    // Documented,
    // DocumentedFields,
    JsonSchema,
    Debug,
    Clone,
    Traversable,
    TraversableMut,
    Serialize,
    Deserialize,
    PartialEq,
    Default,
    Validate,
    WithSelfSanitize,
)]
#[serde(deny_unknown_fields)]
#[sanitize_inplace_with_epilogue]
#[with_doc_str]
pub(crate) struct ForceFeedbackCfg {
    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// Internal state
    common_state: TfmStepCommonState,

    /// Optional human-readable description.
    #[traverse(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,

    /// Enable/disable FFB processing. When `false`, no force is applied.
    #[serde(default)]
    #[garde(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,

    /// Multiplier applied to the (optionally filtered) FFB force.
    ///
    /// - `1.0` (default): force applied as-is.
    /// - `> 1.0`: amplifies FFB effect.
    /// - `< 1.0`: dampens FFB effect.
    /// - `0.0`: effectively disables FFB without removing the config block.
    #[serde(default)]
    #[garde(range(min = 0.0))]
    pub(crate) gain: ValuePort<FfbGainCfg, SanPolicyUseFromPortInner, RemapPolicyUserDefined>,

    /// Flips the sign of the FFB force.
    ///
    /// Use when the wheel turns the wrong way in response to game forces
    /// (e.g. assists the turn instead of resisting it).
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) invert: bool,

    /// Selects which FFB axis to read from the virtual device.
    ///
    /// - `X` (default): primary steering axis.
    /// - `Y`: secondary axis / separate effect channel.
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) component: ForceFeedbackComponent,

    /// Sub-pipeline applied to the raw FFB signal **before** `gain` and
    /// `invert`.
    ///
    /// Receives the force in [-1, +1] with relative semantics.
    /// Typical uses: `ema`/`one_euro` smoothing, `clamp` for peak
    /// limiting, curves for reshaping the force response.
    #[serde(default, rename = "tfm", alias = "transformation")]
    #[garde(skip)]
    #[serde(skip_serializing_if = "TfmSeqCfg::skip_serializing")]
    pub(crate) transformation: TfmSeqCfg,

    /// Overrides the default FFB source.
    ///
    /// Instead of reading force from the destination virtual device's
    /// internal FFB state, reads from this arbitrary `ValueSrc` (variable,
    /// device control, etc.). The value is mapped from the source's
    /// interval to [-1, +1].
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub(crate) custom_source: Option<ValuePort<ValueSrcs, SanPolicyNone, RemapPolicySymmUnit, TfmPolicyDisabled>>,
}

make_input_port_inner_nutype!(
    FfbGainCfg,
    default: default_ff_gain(),
    san-doc: "Gain is ensured to be >= 0.0",
    san-exe: |v: BaseNumT| {v.max(0.0)}
);

impl ForceFeedbackCfg {
    fn sanitize_inplace_epilogue(&mut self) {
        self.transformation.recompute_metadata_and_sanitize_recursive(
            AutoOrManual::Auto(InputValueMetadata {
                interval: SYMM_UNIT_INTERVAL,
                relativity: Relativity::Abs,
            })
            .into(),
        );
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClampCfgCompat__ {
    #[serde(skip)]
    #[garde(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default)]
    pub(crate) range: Option<NumInterval<BaseNumT>>,
    #[serde(skip_serializing)]
    #[serde(rename = "from")]
    from_deprecated__: Option<BaseNumT>,
    #[serde(skip_serializing)]
    #[serde(rename = "to")]
    to_deprecated__: Option<BaseNumT>,
    #[serde(default = "default_clamp_transform_override_interval")]
    pub(crate) override_range: bool,
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
#[serde(from = "ClampCfgCompat__")]
pub(crate) struct ClampCfg {
    #[serde(skip)]
    #[garde(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default, alias = "interval", rename = "range")]
    pub(crate) range: NumInterval<BaseNumT>,
    #[serde(default = "default_clamp_transform_override_interval")]
    pub(crate) override_range: bool,
}

impl TfmCfgDuplicateWithNewState for ClampCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

impl From<ClampCfgCompat__> for ClampCfg {
    fn from(value: ClampCfgCompat__) -> Self {
        let err =
            "Clamp transform parse error: full range must be specified either with range: ... or from: ... and to: ...";
        Self {
            common_state: value.common_state,
            desc: value.desc,
            enabled: value.enabled,
            range: NumInterval::new(
                value.from_deprecated__.unwrap_or_else(|| value.range.expect(err).from),
                value.to_deprecated__.unwrap_or_else(|| value.range.expect(err).to),
            ),
            override_range: value.override_range,
        }
    }
}

impl WithSelfSanitize for ClampCfg {
    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
        let mut clamping_interval = self.get_clamping_interval();
        let in_interval = self.common_state_ref().get_in_interval();
        let clamping_interval_saved = clamping_interval;
        clamping_interval.from = in_interval.clamp(clamping_interval.from);
        clamping_interval.to = in_interval.clamp(clamping_interval.to);
        if clamping_interval_saved != clamping_interval {
            log::warn!(
                "Sanitizing clamp transform: clamping interval {clamping_interval_saved:?} \
                was not fully contained within input interval {in_interval:?}, converted it to {clamping_interval:?}"
            );
            self.range = clamping_interval;
        }

        if self.override_range {
            self.common_state_mut().set_out_interval(clamping_interval);
        }
    }

    type SanInputT = ();
}

impl ClampCfg {
    pub(crate) fn get_clamping_interval(&self) -> NumInterval<BaseNumT> {
        self.range
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
#[serde(from = "bool", into = "bool")]
pub(crate) struct NopCfg {
    #[serde(skip)]
    #[garde(skip)]
    common_state: TfmStepCommonState,
    #[garde(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
}

impl WithSelfSanitize for NopCfg {
    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {}
    type SanInputT = ();
}

impl TfmCfgDuplicateWithNewState for NopCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

impl From<NopCfg> for bool {
    fn from(value: NopCfg) -> Self {
        *value.enabled
    }
}

impl From<bool> for NopCfg {
    fn from(value: bool) -> Self {
        Self {
            common_state: Default::default(),
            enabled: EnabledFlagCfg(value),
        }
    }
}

// ------------------------------

#[derive(JsonSchema, Default, Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) enum InvertModeCfg {
    #[default]
    ValueOnly,
    IntervalOnly,
    ValueAndInterval,
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct InvertCfg {
    #[serde(skip)]
    #[garde(skip)]
    common_state: TfmStepCommonState,
    #[garde(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(skip)]
    #[garde(skip)]
    pub(crate) mode: InvertModeCfg,
}

impl WithSelfSanitize for InvertCfg {
    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {}
    type SanInputT = ();
}

impl TfmCfgDuplicateWithNewState for InvertCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

#[derive(JsonSchema, Default, Debug, Clone, PartialEq, Serialize, Deserialize, EnumString)]
pub(crate) enum FilterGatingModes {
    #[default]
    GateOnRelativeIdle,
}

pub(crate) trait WithGatingParams
where
    Self: WithCommonState,
{
    fn gating_mode_ref(&self) -> Option<&FilterGatingModes>;
    fn is_gated(&self, value: impl num_traits::Zero) -> bool {
        self.gating_mode_ref().is_some_and(|gating_mode| {
            value.is_zero() && gating_mode.is_gated_on_relative_idle() && self.common_state_ref().is_in_relative()
        })
    }
}

impl WithGatingParams for OneEuroFilterCfg {
    fn gating_mode_ref(&self) -> Option<&FilterGatingModes> {
        self.gating.as_ref()
    }
}

impl WithGatingParams for EmaCfg {
    fn gating_mode_ref(&self) -> Option<&FilterGatingModes> {
        self.gating.as_ref()
    }
}

impl std::fmt::Display for FilterGatingModes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FilterGatingModes::GateOnRelativeIdle => "Filter is gated on base tick for relative input ",
        })
    }
}

impl FilterGatingModes {
    fn is_gated_on_relative_idle(&self) -> bool {
        matches!(self, Self::GateOnRelativeIdle)
    }

    pub(crate) fn get_desc(&self) -> &str {
        match self {
            FilterGatingModes::GateOnRelativeIdle => "Filter does not execute on base tick in case of relative input",
        }
    }
}

impl From<FilterGatingCfgSerdeHelper> for FilterGatingCfg {
    fn from(value: FilterGatingCfgSerdeHelper) -> Self {
        match value {
            FilterGatingCfgSerdeHelper::Old {
                on_relative_input_feed_on_idle,
                on_relative_input_reset_on_idle: _,
            } => Self(FilterGatingCfgInner {
                gating: if on_relative_input_feed_on_idle {
                    AutoOrManual::Manual(None)
                } else {
                    AutoOrManual::Auto(Some(FilterGatingModes::GateOnRelativeIdle))
                },
            }),
            FilterGatingCfgSerdeHelper::New(inner) => Self(inner),
        }
    }
}

#[derive(JsonSchema, Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "FilterGatingCfgSerdeHelper")]
pub(crate) struct FilterGatingCfg(#[garde(skip)] pub(crate) FilterGatingCfgInner);

impl DerefMut for FilterGatingCfg {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Deref for FilterGatingCfg {
    type Target = FilterGatingCfgInner;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for FilterGatingCfgInner {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.gating
    }
}

impl Deref for FilterGatingCfgInner {
    type Target = AutoOrManual<Option<FilterGatingModes>>;

    fn deref(&self) -> &Self::Target {
        &self.gating
    }
}

#[derive(JsonSchema, Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FilterGatingCfgInner {
    #[garde(skip)]
    #[serde(skip_serializing_if = "AutoOrManual::is_auto")]
    pub(crate) gating: AutoOrManual<Option<FilterGatingModes>>,
}

#[derive(JsonSchema, Debug, Clone, Deserialize)]
#[serde(untagged)]
#[serde(deny_unknown_fields)]
pub(crate) enum FilterGatingCfgSerdeHelper {
    Old {
        #[serde(default = "default_false", alias = "on_relative_input_feed_on_base")]
        // #[serde(skip_serializing_if = "is_false")]
        on_relative_input_feed_on_idle: bool,
        #[serde(default = "default_false")]
        // #[serde(skip_serializing_if = "is_false")]
        #[allow(unused)]
        on_relative_input_reset_on_idle: bool,
    },
    New(#[garde(skip)] FilterGatingCfgInner),
}

impl FilterGatingCfg {
    fn skip_serializing(&self) -> bool {
        self.is_auto()
    }
}

impl WithSelfSanitize for FilterGatingCfg {
    type SanInputT = ();

    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
        if self.is_auto() {
            *self.0.gating = Some(Default::default())
        }
    }
}

#[derive(
    Default, JsonSchema, Debug, Clone, Serialize, Deserialize, Validate, Traversable, TraversableMut, WithSelfSanitize,
)]
//#[serde(deny_unknown_fields)]
#[with_doc_str]
/// An Exponential Moving Average (EMA) filter is a recursive lowpass filter.
/// It reduces noise in real-time data by giving more weight to recent data points.
/// It reacts faster to sudden changes than a standard moving average
/// while smoothing out minor fluctuations.
///
/// a = 1 - (-dt / tau).exp()
/// y[i] = a * x[i] + (1 - a) * y[i-1]
pub(crate) struct EmaCfg {
    /// ...
    #[traverse(skip)]
    #[serde(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    #[traverse(skip)]
    #[serde(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// ...
    pub(super) exe_state: Arc<std::sync::Mutex<crate::filters::EmaFilter>>,
    #[traverse(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// ...
    pub(crate) desc: DescriptionCfg,
    #[traverse(skip)]
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// ...
    #[traverse(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[traverse(skip)]
    #[serde(default, flatten, skip_serializing_if = "FilterGatingCfg::skip_serializing")]
    #[garde(skip)]
    /// Gating predicate
    pub(crate) gating: FilterGatingCfg,
    #[serde(default)]
    #[garde(range(min = BaseNumT::EPSILON))]
    /// The time constant
    /// Defines the duration required for the filter's step response
    /// to reach about 63.2% (1 - 1/e) of its final steady-state value.
    pub(crate) tau: ValuePort<TauCfg>,
}

make_input_port_inner_nutype!(
    TauCfg,
    default: default_filter_tau(),
    san-doc: "Tau is ensured to be > 0.0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::EPSILON)}
);

//+++++++++++++++++++++++++++++++++++++++++++++++++++++
impl EmaCfg {
    pub(crate) fn requires_base_tick(&self) -> bool {
        !self
            .gating_mode_ref()
            .is_some_and(|g| self.common_state_ref().is_in_relative() && g.is_gated_on_relative_idle())
    }
}

impl TfmCfgDuplicateWithNewState for EmaCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.exe_state = Default::default();
        s.common_state = Default::default();
        s
    }
}

impl PartialEq for EmaCfg {
    fn eq(&self, other: &Self) -> bool {
        self.desc == other.desc && self.enabled == other.enabled && self.gating == other.gating && self.tau == other.tau
    }
}

/// Adaptive 1€ (One-Euro) low-pass filter transform step.
///
/// Implements the [1€ Filter](https://cristal.univ-lille.fr/~casiez/1euro/)
/// algorithm — a speed-adaptive low-pass filter that dynamically adjusts
/// its cutoff frequency based on the rate of change of the input signal.
///
/// - **Slow / stationary input** -> cutoff ~= `min_cutoff_hz` -> heavy
///   smoothing, jitter suppressed.
/// - **Fast input** -> cutoff ramps up via `β · |dx|` -> light smoothing,
///   low latency.
///
/// Ideal for smoothing noisy relative inputs (mouse,
/// trackball) before a steering step, as a final output smoother
/// after steering, or inside a force-feedback sub-pipeline.
#[derive(
    Default, JsonSchema, Debug, Clone, Serialize, Deserialize, Validate, Traversable, TraversableMut, WithSelfSanitize,
)]
#[serde(deny_unknown_fields)]
#[with_doc_str]
pub(crate) struct OneEuroFilterCfg {
    #[serde(skip)]
    #[garde(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,

    #[serde(skip)]
    #[garde(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    pub(super) exe_state: Arc<std::sync::Mutex<OneEuroFilter>>,

    /// Optional human-readable description shown in the GUI.
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,

    /// Master on/off switch for the entire one-euro step. When `false`,
    /// the input value passes through unchanged and no filter state is updated.
    #[serde(default)]
    #[garde(skip)]
    #[traverse(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,

    #[traverse(skip)]
    #[garde(skip)]
    #[serde(default, flatten, skip_serializing_if = "FilterGatingCfg::skip_serializing")]
    /// Gating predicate
    pub(crate) gating: FilterGatingCfg,

    /// Velocity coefficient (β). Controls how much the cutoff frequency
    /// increases in response to fast input movement.
    ///
    /// Adaptive cutoff formula: `cutoff = min_cutoff_hz + β · |dx̂|`
    ///
    /// - `0.0` — fixed-cutoff filter (no speed adaptation).
    /// - `0.001 – 0.01` — gentle adaptation (recommended starting range).
    /// - `0.1 – 10.0` — aggressive adaptation; near-passthrough during
    ///   fast sweeps, may re-introduce jitter.
    ///
    /// **Tuning heuristic:** start at `0.0`, increase until fast
    /// movements feel responsive, then back off slightly.
    #[serde(default)]
    #[garde(range(min = BaseNumT::EPSILON))]
    pub(crate) beta: ValuePort<OneEuroBeta>,

    /// Minimum cutoff frequency in Hz. The cutoff used when the input
    /// is stationary or moving very slowly.
    ///
    /// - `0.1 – 0.5` — very heavy smoothing at rest (strong jitter
    ///   suppression, noticeable lag onset).
    /// - `1.0` *(default)* — moderate smoothing; good starting point.
    /// - `5.0 – 50.0` — light smoothing; use when input is already
    ///   clean or minimal latency is critical.
    ///
    /// Think of this as the **noise floor** of the filter.
    #[serde(default)]
    #[garde(range(min = BaseNumT::EPSILON))]
    pub(crate) min_cutoff_hz: ValuePort<OneEuroMinCutOffHz>,

    /// Cutoff frequency in Hz for the derivative (speed) low-pass
    /// filter.
    ///
    /// The raw derivative `(x - x̂_prev) / dt` amplifies sensor jitter.
    /// This secondary filter smooths the derivative so the adaptive
    /// cutoff does not oscillate.
    ///
    /// - `0.01 – 0.1` — very smooth derivative; stable but slow to
    ///   react to speed changes.
    /// - `1.0` *(default)* — balanced; works well for most devices.
    /// - `10.0 – 100.0` — barely filtered derivative; fast tracking
    ///   but may oscillate on noisy inputs.
    ///
    /// Rarely needs adjustment from the default.
    #[serde(default)]
    #[garde(range(min = BaseNumT::EPSILON))]
    pub(crate) d_cutoff_hz: ValuePort<OneEuroDCutOffHz>,
}

make_input_port_inner_nutype!(
    OneEuroMinCutOffHz,
    default: default_1euro_min_cutoff_hz(),
    san-doc: "Low pass cut off is ensured to be > 0.0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::EPSILON)}
);

make_input_port_inner_nutype!(
    OneEuroBeta,
    default: default_1euro_beta(),
    san-doc: "Beta is ensured to be > 0.0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::EPSILON)}
);

make_input_port_inner_nutype!(
    OneEuroDCutOffHz,
    default: default_1euro_d_cutoff_hz(),
    san-doc: "Velocity cut off is ensured to be > 0.0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::EPSILON)}
);

impl OneEuroFilterCfg {
    pub(crate) fn requires_base_tick(&self) -> bool {
        !self
            .gating_mode_ref()
            .is_some_and(|g| self.common_state_ref().is_in_relative() && g.is_gated_on_relative_idle())
    }
}

impl TfmCfgDuplicateWithNewState for OneEuroFilterCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.exe_state = Default::default();
        s.common_state = Default::default();
        s
    }
}

impl PartialEq for OneEuroFilterCfg {
    fn eq(&self, other: &Self) -> bool {
        self.desc == other.desc
            && self.common_state == other.common_state
            && self.enabled == other.enabled
            && self.gating == other.gating
            && self.beta == other.beta
            && self.min_cutoff_hz == other.min_cutoff_hz
            && self.d_cutoff_hz == other.d_cutoff_hz
    }
}

macro_rules! sanitize_center_symmetric {
    ($self:ident) => {{
        let input_interval = $self.common_state_ref().get_in_interval();
        let is_symm_around_zero = input_interval.is_symm_around_zero();
        if $self.center_symmetric.is_auto() {
            *$self.center_symmetric = is_symm_around_zero;
        } else if is_symm_around_zero && !*$self.center_symmetric {
            log::warn!(
                "Curve input interval {} is symmetric around 0, but the manually \
            set handling mode is not center-symmetric",
                input_interval
            );
        }
    }};
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, WithSelfSanitize)]
#[serde(deny_unknown_fields)]
#[sanitize_inplace_with_epilogue]
pub(crate) struct LinearCfg {
    #[serde(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default = "default_linear_slope")]
    #[sanitize_inplace(skip)]
    pub(crate) slope: BaseNumT,
    #[serde(default)]
    #[sanitize_inplace(skip)]
    pub(crate) shift_x: BaseNumT,
    #[serde(default)]
    #[sanitize_inplace(skip)]
    pub(crate) shift_y: BaseNumT,
    #[garde(skip)]
    #[serde(default, skip_serializing_if = "AutoOrManual::is_auto")]
    #[sanitize_inplace(skip)]
    pub(crate) center_symmetric: AutoOrManual<bool>,
}

impl LinearCfg {
    fn sanitize_inplace_epilogue(&mut self) {
        sanitize_center_symmetric!(self);
    }
}

impl TfmCfgDuplicateWithNewState for LinearCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}
impl Default for LinearCfg {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            slope: default_linear_slope(),
            shift_x: Default::default(),
            shift_y: Default::default(),
            center_symmetric: Default::default(),
            desc: Default::default(),
            common_state: Default::default(),
        }
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, WithSelfSanitize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct SmoothstepCfg {
    #[serde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
}

impl TfmCfgDuplicateWithNewState for SmoothstepCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Validate, WithSelfSanitize)]
#[serde(deny_unknown_fields)]
#[sanitize_inplace_with_epilogue]
pub(crate) struct SCurveCfg {
    #[serde(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default = "default_scurve_steepness")]
    #[garde(range(min = 0.0))]
    #[sanitize_inplace(skip)]
    pub(crate) steepness: BaseNumT,
    #[garde(skip)]
    #[serde(default, skip_serializing_if = "AutoOrManual::is_auto")]
    #[sanitize_inplace(skip)]
    pub(crate) center_symmetric: AutoOrManual<bool>,
}

impl SCurveCfg {
    fn sanitize_inplace_epilogue(&mut self) {
        sanitize_center_symmetric!(self)
    }
}

impl TfmCfgDuplicateWithNewState for SCurveCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}
impl Default for SCurveCfg {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            steepness: default_scurve_steepness(),
            desc: Default::default(),
            common_state: Default::default(),
            center_symmetric: Default::default(),
        }
    }
}

// #[nutype(
//     derive(Debug, Clone, Serialize, Deserialize),
//     validate(greater = 1.0, less = 40.0)
// )]
// pub(crate) struct NormExpBase(BaseNumericT);
#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Validate, WithSelfSanitize)]
#[serde(deny_unknown_fields)]
#[sanitize_inplace_with_epilogue]
pub(crate) struct NormExpCfg {
    #[serde(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default = "default_norm_exp_base")]
    /// Base must be positive
    #[garde(range(min = 0.0))]
    #[sanitize_inplace(skip)]
    pub(crate) base: BaseNumT,
    #[garde(skip)]
    #[serde(default, skip_serializing_if = "AutoOrManual::is_auto")]
    #[sanitize_inplace(skip)]
    pub(crate) center_symmetric: AutoOrManual<bool>,
}

impl NormExpCfg {
    fn sanitize_inplace_epilogue(&mut self) {
        sanitize_center_symmetric!(self);
    }
}

impl TfmCfgDuplicateWithNewState for NormExpCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

impl Default for NormExpCfg {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            base: default_norm_exp_base(),
            center_symmetric: Default::default(),
            desc: Default::default(),
            common_state: Default::default(),
        }
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Validate, WithSelfSanitize)]
#[serde(deny_unknown_fields)]
#[sanitize_inplace_with_epilogue]
pub(crate) struct SignedPowerCfg {
    #[serde(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[serde(default = "default_one")]
    #[garde(range(min = 0.0))]
    /// Power must be positive
    #[sanitize_inplace(skip)]
    pub(crate) power: BaseNumT,
    #[garde(skip)]
    #[serde(default, skip_serializing_if = "AutoOrManual::is_auto")]
    #[sanitize_inplace(skip)]
    pub(crate) center_symmetric: AutoOrManual<bool>,
}

impl SignedPowerCfg {
    fn sanitize_inplace_epilogue(&mut self) {
        sanitize_center_symmetric!(self);
    }
}

impl TfmCfgDuplicateWithNewState for SignedPowerCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

impl Default for SignedPowerCfg {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            power: 1.0,
            center_symmetric: Default::default(),
            desc: Default::default(),
            common_state: Default::default(),
        }
    }
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, PartialEq, Default, Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct _HighPassCfg {
    #[serde(skip)]
    #[garde(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[garde(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[garde(range(min = 0.0))]
    pub(crate) cutoff: BaseNumT,
}

#[derive(JsonSchema, Debug, Clone, Serialize, Deserialize, Validate, Traversable, TraversableMut)]
#[serde(deny_unknown_fields)]
pub(crate) struct IntegrateCfg {
    #[serde(skip)]
    #[garde(skip)]
    #[traverse(skip)]
    common_state: TfmStepCommonState,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[traverse(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[garde(skip)]
    #[traverse(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[garde(skip)]
    #[serde(
        alias = "range",
        alias = "output_interval",
        alias = "output_range",
        rename = "out_range"
    )]
    #[traverse(skip)]
    pub(crate) out_interval: NumInterval<BaseNumT>,
    #[serde(default)]
    #[serde(skip_serializing_if = "is_value_port_to_xrc_sink")]
    #[garde(skip)]
    pub(crate) accumulator: ValuePort<ValueXrcs, SanPolicyNone, RemapPolicyUnit>,
    #[serde(default = "default_one")]
    #[serde(alias = "smoothing_alpha", alias = "input_sensitivity", alias = "input_gain")]
    #[garde(range(min = 0.0, max = 1.0))]
    #[traverse(skip)]
    pub(crate) in_gain: BaseNumT,
    #[serde(default)]
    #[serde(skip_serializing)]
    #[garde(range(min = 0.0))]
    pub(crate) deadzone_norm: BaseNumT,
}

impl WithSelfSanitize for IntegrateCfg {
    type SanInputT = ();
    fn sanitize_inplace(&mut self, _: Self::SanInputT) {
        self.accumulator.sanitize_inplace(());

        self.common_state_mut().set_out_relativity(Relativity::Abs);
        let out_interval = self.out_interval;
        self.common_state_mut().set_out_interval(out_interval);
    }
}

impl TfmCfgDuplicateWithNewState for IntegrateCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.common_state = Default::default();
        s
    }
}

impl PartialEq for IntegrateCfg {
    fn eq(&self, other: &Self) -> bool {
        self.common_state == other.common_state
            && self.accumulator == other.accumulator
            && self.desc == other.desc
            && self.enabled == other.enabled
            && self.out_interval == other.out_interval
            && self.in_gain == other.in_gain
    }
}

impl Default for IntegrateCfg {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            out_interval: NumInterval::new(-100.0, 100.0),
            in_gain: default_smoothing_alpha(),
            desc: Default::default(),
            common_state: Default::default(),
            accumulator: Default::default(),
            deadzone_norm: Default::default(),
        }
    }
}

// ==================================================================
impl TfmSeqCfg {
    pub(crate) fn in_meta_mut(&mut self) -> &mut AutoOrManual<InputValueMetadata<BaseNumT>> {
        &mut self.in_meta
    }

    pub(crate) fn new_with_manual_input_params() -> Self {
        let mut tmp: Self = Default::default();
        tmp.switch_input_params_to_manual();
        tmp
    }

    pub(crate) fn switch_input_params_to_manual(&mut self) {
        self.in_meta = self.in_meta.make_manual();
    }

    pub(crate) fn _off(&mut self) {
        self.steps.clear();
        self.recompute_metadata_and_sanitize_recursive(None);
    }

    pub(crate) fn get_in_interval(&self) -> NumInterval<BaseNumT> {
        self.in_meta.interval
    }

    pub(crate) fn get_in_relativity(&self) -> Relativity {
        self.in_meta.relativity
    }

    pub(crate) fn get_out_interval(&self) -> NumInterval<BaseNumT> {
        self.out_meta.0
    }

    pub(crate) fn get_out_relativity(&self) -> Relativity {
        self.out_meta.1
    }

    #[cfg(feature = "gui")]
    pub(crate) fn disable_gui_tracing(&self) {
        use traversable::Visitor;
        struct DisableGuiTracingVisitor;
        impl Visitor for DisableGuiTracingVisitor {
            type Break = ();
            fn enter(&mut self, this: &dyn core::any::Any) -> std::ops::ControlFlow<Self::Break> {
                if let Some(step) = this.downcast_ref::<TfmStepCfg>() {
                    step.common_state_ref().disable_gui_tracing();
                }
                std::ops::ControlFlow::Continue(())
            }
        }
        let _ = self.steps.traverse(&mut DisableGuiTracingVisitor {});
    }

    pub(crate) fn _set_in_interval(&mut self, interval: NumInterval<BaseNumT>) {
        self.recompute_metadata_and_sanitize_recursive(Some(AutoOrManual::Manual(InputValueMetadata {
            interval,
            relativity: self.get_in_relativity(),
        })));
    }

    pub(crate) fn _set_in_relativity(&mut self, relativity: Relativity) {
        self.recompute_metadata_and_sanitize_recursive(Some(AutoOrManual::Manual(InputValueMetadata {
            interval: self.get_in_interval(),
            relativity,
        })));
    }

    pub(crate) fn recompute_metadata_and_sanitize_recursive(
        &mut self,
        input: Option<AutoOrManual<InputValueMetadata<BaseNumT>>>,
    ) {
        // crate::status::set_test_statuses_for(self);

        self.out_meta = {
            self.in_meta = input.unwrap_or(self.in_meta);
            let mut cur_relativity = self.in_meta.relativity;
            let mut cur_interval = self.in_meta.interval;

            for step in &mut self.steps {
                step.common_state_mut()
                    .set_in_relativity(cur_relativity)
                    .set_in_interval(cur_interval);

                step.common_state_mut()
                    .set_out_relativity(cur_relativity)
                    .set_out_interval(cur_interval);

                if step.is_enabled() {
                    step.sanitize_inplace(());
                    cur_interval = step.common_state_ref().get_out_interval();
                    cur_relativity = step.common_state_ref().get_out_relativity();
                }
            }

            (cur_interval, cur_relativity)
        };

        // let _ = self
        //     .steps
        //     .traverse_mut(&mut traversable::function::visitor_mut::<TfmSeqCfg, (), _, _>(
        //         |tfm_seq| {
        //             tfm_seq.recompute_metadata_and_sanitize_recursive(Some(tfm_seq.in_meta));
        //             std::ops::ControlFlow::Break(())
        //         },
        //         |_| std::ops::ControlFlow::Continue(()),
        //     ));
    }
}

bitflags! {
    #[derive(Default, Debug, Clone, Copy)]
    pub struct DynValFilter: u8 {
        const Var = 1;
        const Control = 1 << 1;
        const Src = 1 << 2;
        const Dst = 1 << 3;
    }
}

pub(crate) fn collect_dynamic_value_matchers(
    root: &impl Traversable,
    filter: impl Fn(DynValFilter) -> bool,
    include_disabled: bool,
) -> Vec<DynValueRefs> {
    struct Collect<'a> {
        filter: &'a dyn Fn(DynValFilter) -> bool,
        ctx: DynValFilter,
        collected: Vec<DynValueRefs>,
        include_disabled: bool,
        is_disabled: usize,
    }
    impl traversable::Visitor for Collect<'_> {
        type Break = ();

        fn enter(&mut self, this: &dyn core::any::Any) -> std::ops::ControlFlow<Self::Break> {
            if let Some(s) = this.downcast_ref::<TfmStepCfg>() {
                self.is_disabled = self.is_disabled.wrapping_add((!s.is_enabled()).into());
            } else if self.include_disabled || (!self.include_disabled && self.is_disabled == 0) {
                if this.is::<ValueXrcs>() {
                    self.ctx.insert(DynValFilter::Src | DynValFilter::Dst);
                } else if this.is::<ValueSrcs>() {
                    self.ctx.insert(DynValFilter::Src);
                } else if this.is::<ValueDsts>() {
                    self.ctx.insert(DynValFilter::Dst);
                } else if this.is::<VariableRef>() {
                    self.ctx.insert(DynValFilter::Var);
                } else if this.is::<DeviceControlMatcherRef>() {
                    self.ctx.insert(DynValFilter::Control);
                }
            }

            std::ops::ControlFlow::Continue(())
        }

        fn leave(&mut self, this: &dyn core::any::Any) -> std::ops::ControlFlow<Self::Break> {
            if let Some(s) = this.downcast_ref::<TfmStepCfg>() {
                self.is_disabled = self.is_disabled.wrapping_sub((!s.is_enabled()).into());
            }
            if let Some(dv) = this.downcast_ref::<DynValueRefs>() {
                if (self.filter)(self.ctx) {
                    self.collected.push(dv.clone());
                }
                match dv {
                    DynValueRefs::DeviceControlMatcher(_) => self.ctx.remove(DynValFilter::Control),
                    DynValueRefs::Variable(_) => self.ctx.remove(DynValFilter::Var),
                }
            }
            if this.is::<ValueXrcs>() {
                self.ctx.remove(DynValFilter::Src | DynValFilter::Dst);
            } else if this.is::<ValueSrcs>() {
                self.ctx.remove(DynValFilter::Src);
            } else if this.is::<ValueDsts>() {
                self.ctx.remove(DynValFilter::Dst);
            }
            std::ops::ControlFlow::Continue(())
        }
    }

    let mut state = Collect {
        filter: &filter,
        ctx: Default::default(),
        collected: Vec::new(),
        include_disabled,
        is_disabled: 0,
    };

    let _ = root.traverse(&mut state);
    state.collected.sort();
    state.collected.dedup();
    state.collected
}

// ==================================================================
#[derive(Debug, Clone, Traversable, TraversableMut, JsonSchema, PartialEq, Serialize)]
#[serde(untagged)]
enum TfmSeqVariants {
    Short(Vec<TfmStepCfg>),
    Full(TfmSeqFull),
}

impl<'de> Deserialize<'de> for TfmSeqVariants {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;
        let vv: serde_value::Value = Deserialize::deserialize(deserializer)?;
        match Vec::<_>::deserialize(vv.clone().into_deserializer()) {
            Ok(v) => Ok(Self::Short(v)),
            Err(e1) => match TfmSeqFull::deserialize(vv.into_deserializer()) {
                Ok(v) => Ok(Self::Full(v)),
                Err(e2) => Err(D::Error::custom(format!(
                    "Configuration parse error.\nIf using steps list only: {}\nIf using steps + input spec: {}\n",
                    e1, e2
                ))),
            },
        }
    }
}

impl Default for TfmSeqVariants {
    fn default() -> Self {
        Self::Short(Default::default())
    }
}

impl From<TfmSeqVariants> for TfmSeqCfg {
    fn from(value: TfmSeqVariants) -> Self {
        match value {
            TfmSeqVariants::Short(s) => Self {
                id: Default::default(),
                steps: s,
                in_meta: AutoOrManual::Auto(Default::default()),
                out_meta: Default::default(),
                last_io: Default::default(),
                desc: Default::default(),
                status: Default::default(),
            },
            TfmSeqVariants::Full(f) => Self {
                id: f.id,
                steps: f.steps,
                in_meta: AutoOrManual::Manual(InputValueMetadata {
                    interval: f.in_meta.interval,
                    relativity: f.in_meta.relativity,
                }),
                out_meta: Default::default(),
                last_io: Default::default(),
                desc: f.desc,
                status: Default::default(),
            },
        }
    }
}

impl From<TfmSeqCfg> for TfmSeqVariants {
    fn from(value: TfmSeqCfg) -> Self {
        if let AutoOrManual::Manual(_) = value.in_meta {
            Self::Full(TfmSeqFull {
                id: value.id,
                steps: value.steps,
                in_meta: value.in_meta,
                last_io: Default::default(),
                out_meta: Default::default(),
                desc: value.desc,
                status: Default::default(),
            })
        } else {
            Self::Short(value.steps)
        }
    }
}

macro_rules! tfm_seq_tpl {
    (vis: $v:vis, name: $name:ident, meta: $( $m:meta ),* ) => {
        #[derive(
            Debug, Clone, Traversable, TraversableMut, Deserialize, Serialize, JsonSchema, Default, Validate
        )]
        $( #[$m] )*
        $v struct $name {
            #[serde(default)]
            #[traverse(skip)]
            #[serde(skip_serializing_if = "String::is_empty")]
            #[garde(skip)]
            pub(crate) desc: DescriptionCfg,
            #[traverse(skip)]
            #[serde(skip)]
            #[garde(skip)]
            pub(crate) id: ObjId,
            #[traverse(skip)]
            #[serde(skip)]
            #[garde(skip)]
            #[allow(unused)]
            last_io: (Arc<CachePadded<BaseAtomicT>>,Arc<CachePadded<BaseAtomicT>>),
            #[traverse(skip)]
            #[serde(skip)]
            #[garde(skip)]
            out_meta: (NumInterval<BaseNumT>, Relativity),
            #[traverse(skip)]
            #[serde(skip)]
            #[garde(skip)]
            #[allow(unused)]
            status: StatusHayShared,
            #[traverse(skip)]
            // #[serde(default)]
            #[serde(flatten)]
            #[garde(skip)]
            in_meta: AutoOrManual<InputValueMetadata<BaseNumT>>,
            #[garde(dive)]
            pub(crate) steps: Vec<TfmStepCfg>,
        }
    };
}

tfm_seq_tpl!(vis: , name: TfmSeqFull, meta: );
tfm_seq_tpl!(
    vis: pub(crate),
    name: TfmSeqCfg,
    meta: serde(from = "TfmSeqVariants", into = "TfmSeqVariants")
);

impl PartialEq for TfmSeqFull {
    fn eq(&self, other: &Self) -> bool {
        self.desc == other.desc
            && self.id == other.id
            && self.out_meta == other.out_meta
            && self.in_meta == other.in_meta
            && self.steps == other.steps
    }
}

impl PartialEq for TfmSeqCfg {
    fn eq(&self, other: &Self) -> bool {
        self.desc == other.desc
            && self.id == other.id
            && self.out_meta == other.out_meta
            && self.in_meta == other.in_meta
            && self.steps == other.steps
    }
}

implement_status_for!(TfmSeqCfg, .status);
//implement_status_for!(TfmSeqCfg, crate::status::GLOBAL_STATUS_HAY.0.lock().unwrap());

impl TfmSeqCfg {
    pub(crate) fn requires_base_tick(&self) -> bool {
        self.steps.iter().any(|s| s.is_enabled() && s.requires_base_tick())
    }

    pub(crate) fn skip_serializing(&self) -> bool {
        self.steps.is_empty() && self.in_meta.is_auto()
    }
}

impl WithSelfSanitize for TfmSeqCfg {
    type SanInputT = ();
    fn sanitize_inplace(&mut self, _input: Self::SanInputT) {
        self.recompute_metadata_and_sanitize_recursive(None);
    }
}

impl PartialOrd for TfmSeqCfg {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.id.partial_cmp(&other.id)
    }
}

impl TfmCfgDuplicateWithNewState for TfmSeqCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.duplicate_tree_with_new_state();
        s.assign_new_id();
        s
    }
}

impl _WithDescriptionMut for TfmSeqCfg {
    fn description_mut(&mut self) -> Option<&mut DescriptionCfg> {
        Some(&mut self.desc)
    }
}

impl WithRelativityRef for TfmSeqCfg {
    fn relativity_ref(&self) -> &Relativity {
        &self.in_meta.relativity
    }
}

impl WithLastKnownIOSettable for TfmSeqCfg {
    type LastKnownIOSettableValueT = (Option<BaseNumT>, Option<BaseNumT>);
    fn set_last_known_io(&self, value: Self::LastKnownIOSettableValueT) {
        if let Some(v) = value.0 {
            self.last_io.0.store(v, Relaxed)
        }
        if let Some(v) = value.1 {
            self.last_io.1.store(v, Relaxed)
        }
    }
}

impl WithLastKnownIO for TfmSeqCfg {
    type LastKnownIOValueT = (BaseNumT, BaseNumT);
    fn get_last_known_io(&self) -> (BaseNumT, BaseNumT) {
        (self.last_io.0.load(Relaxed), self.last_io.1.load(Relaxed))
    }
}

impl WithNumericValue for TfmSeqCfg {
    type ValueT = BaseNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        self.get_last_known_io().0
    }
}

impl WithNumInterval for TfmSeqCfg {
    fn get_interval(&self) -> NumInterval<Self::ValueT> {
        self.in_meta.interval
    }
}

impl WithRuntimeId for TfmSeqCfg {
    fn get_id(&self) -> ObjId {
        self.id
    }
    fn assign_new_id(&mut self) {
        self.id = Default::default()
    }
}

// ==================================================================
impl PartialEq for SteeringCfg {
    fn eq(&self, other: &Self) -> bool {
        self.common_state == other.common_state
            && self.desc == other.desc
            && self.enabled == other.enabled
            && self.accumulator == other.accumulator
            && self.deadzone_counts == other.deadzone_counts
            && self.in_gain == other.in_gain
            && self.auto_center_halflife == other.auto_center_halflife
            && self.auto_center_along_force_feedback == other.auto_center_along_force_feedback
            && self.hold_factor == other.hold_factor
            && self.force_feedback == other.force_feedback
            && self.integrated_user_input_transform == other.integrated_user_input_transform
    }
}

pub(crate) trait WithCommonState {
    fn common_state_ref(&self) -> &TfmStepCommonState;
}

impl<T: WithCommonState> WithCommonState for Box<T> {
    fn common_state_ref(&self) -> &TfmStepCommonState {
        self.as_ref().common_state_ref()
    }
}

pub(crate) trait WithCommonStateMut {
    fn common_state_mut(&mut self) -> &mut TfmStepCommonState;
}

impl<T: WithCommonStateMut> WithCommonStateMut for Box<T> {
    fn common_state_mut(&mut self) -> &mut TfmStepCommonState {
        self.as_mut().common_state_mut()
    }
}

macro_rules! impl_with_common_state {
    (
        $(
            $( #[ cfg( $($cfg:tt)* ) ] )?
            $t:path
        ),*
        $(,)?
    ) => {
        $(
            $( #[ cfg( $($cfg)* ) ] )?
            impl WithCommonState for $t {
                fn common_state_ref(&self) -> &TfmStepCommonState {
                    &self.common_state
                }
            }
            $( #[ cfg( $($cfg)* ) ] )?
            impl WithCommonStateMut for $t {
                fn common_state_mut(&mut self) -> &mut TfmStepCommonState {
                    &mut self.common_state
                }
            }
        )*
    }
}

impl_with_common_state!(
    #[cfg(feature = "scripting")]
    ScriptCfg,
    ArithCfg,
    VelocityToDisplacementCfg,
    ForceFeedbackCfg,
    ClampCfg,
    NopCfg,
    InvertCfg,
    EmaCfg,
    OneEuroFilterCfg,
    LinearCfg,
    SmoothstepCfg,
    SCurveCfg,
    NormExpCfg,
    SignedPowerCfg,
    _HighPassCfg,
    IntegrateCfg,
    SteeringCfg,
    RaiseFallCfg,
);

/// Steering wheel emulation transform.
///
/// Converts relative input (e.g. mouse movement) into an absolute wheel
/// position in [-1, +1], with force-feedback displacement, autocentering,
/// and a configurable "hold factor" simulating grip strength.
///
/// See the doc/steering.md for a full
/// guide, signal-flow diagram, and configuration examples.
#[derive(Debug, Clone, Serialize, Traversable, TraversableMut, Deserialize, JsonSchema, Validate, WithSelfSanitize)]
#[sanitize_inplace_with_epilogue]
#[with_doc_str]
pub(crate) struct SteeringCfg {
    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// Internal state
    common_state: TfmStepCommonState,

    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// Internal state
    pub(super) exe_state: Arc<std::sync::Mutex<SteeringExeState>>,

    /// Optional human-readable description shown in the GUI.
    #[traverse(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,

    /// Master on/off switch. When `false` the input passes through unchanged.
    #[serde(default)]
    #[garde(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,

    /// Accumulator that persists the raw
    /// accumulated wheel angle (`pre_filter`) across ticks.
    ///
    #[serde(default)]
    #[serde(skip_serializing_if = "is_value_port_to_xrc_sink")]
    #[garde(skip)]
    pub(crate) accumulator: ValuePort<ValueXrcs, SanPolicyNone, RemapPolicySymmUnit>,

    /// *(Reserved — currently unused.)*
    ///
    /// Intended deadzone in input counts below which movement is ignored.
    #[allow(dead_code)]
    #[serde(default, skip_serializing_if = "is_zero")]
    #[garde(range(min = 0.0))]
    #[sanitize_inplace(skip)]
    pub(crate) deadzone_counts: BaseNumT,

    /// Multiplier applied to the raw input **before**
    /// accumulation. Mapped from its own interval to [0, 1].
    ///
    /// - Low (0.05–0.15): heavy, slow steering.
    /// - High (0.3–0.5): quick, responsive steering.
    ///
    /// Accepts a static value or a dynamic reference (`var:` / `dev:`)
    /// for runtime adjustment.
    ///
    /// YAML aliases: `smoothing_alpha`, `input_sensitivity`.
    #[garde(skip)]
    #[serde(alias = "smoothing_alpha", alias = "input_sensitivity", alias = "input_gain")]
    pub(crate) in_gain: ValuePort<SteeringInputGainCfg, SanPolicyUseFromPortInner, RemapPolicyUserDefined>,

    /// Simulated grip strength in [0, 1]. Scales both FFB displacement
    /// and autocentering by `(1 - hold_factor)`.
    ///
    /// - `0.0` (default): hands off — FFB and autocentering act freely.
    /// - `0.5`: moderate grip — half effect.
    /// - `1.0`: locked grip — wheel immovable except by direct input.
    ///
    /// Commonly mapped to mouse Y via a separate `integrate` + `clamp`
    /// mapping for dynamic grip control.
    #[serde(default)]
    #[garde(skip)]
    pub(crate) hold_factor: ValuePort<SteeringHoldFactorCfg, SanPolicyNone, RemapPolicyUnit>,

    /// Half-life (in seconds) of the exponential autocentering decay.
    ///
    /// - `0`: autocentering disabled.
    /// - `0.1`: snappy return.
    /// - `0.3` (default): moderate, natural return.
    /// - `1.0+`: slow drift to center.
    ///
    /// Decay per tick: `(1 - 2^(-dt / halflife)) * (1 - hold_factor)`.
    /// Only active when the user is base and (FFB is negligible or
    /// `auto_center_along_force_feedback > 0`).
    #[serde(default)]
    #[garde(skip)]
    pub(crate) auto_center_halflife: SteeringAutocenterHalfLifePort,

    /// Allows autocentering to operate **alongside** active force feedback,
    /// scaled by this factor in [0, 1].
    ///
    /// - `0.0`: autocentering suppressed while FFB is present.
    /// - `1.0`: (default) autocentering at full strength regardless of FFB.
    ///
    /// Accepts a bare `true`/`false` in YAML (converted to 1.0/0.0).
    #[serde(default)]
    #[garde(skip)]
    pub(crate) auto_center_along_force_feedback:
        ValuePort<SteeringAutocenterAlongFfbCfg, SanPolicyNone, RemapPolicyUnit>,

    /// Sub-pipeline applied to the accumulated user input **after**
    /// integration but **before** FFB and autocentering.
    ///
    /// Receives the wheel angle in [-1, +1] (absolute). Use this to
    /// reshape the steering response curve:
    ///
    /// - `exp` with `base > 1, center_symmetric: true` — progressive
    ///   ratio (less sensitive in center).
    /// - `exp` with `base < 1` — inverted progressive (more sensitive
    ///   in center).
    /// - Empty (default) — linear 1:1 passthrough.
    #[serde(
        default,
        rename = "tfm",
        alias = "transformation",
        alias = "integrated_user_input_transform"
    )]
    #[garde(skip)]
    #[serde(skip_serializing_if = "TfmSeqCfg::skip_serializing")]
    pub(crate) integrated_user_input_transform: TfmSeqCfg,

    /// Force-feedback sub-configuration.
    ///
    /// When present and enabled, the step reads FFB forces from the
    /// destination virtual device (or a `custom_source`), optionally
    /// filters them through `transformation`, scales by `gain`, and
    /// applies the result as a positional offset weighted by
    /// `(1 - hold_factor) * dt`.
    ///
    /// Omit or set `enabled: false` to disable FFB entirely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub(crate) force_feedback: Option<ForceFeedbackCfg>,
}

impl SteeringCfg {
    pub(crate) fn requires_base_tick(&self) -> bool {
        (self.auto_center_halflife.port_inner_ref().value_is_static() && self.auto_center_halflife.is_enabled()
            || !self.auto_center_halflife.port_inner_ref().value_is_static())
            || self.integrated_user_input_transform.requires_base_tick()
            || self
                .force_feedback
                .as_ref()
                .is_some_and(|ff| ff.transformation.requires_base_tick())
    }

    fn sanitize_inplace_epilogue(&mut self) {
        self.integrated_user_input_transform
            .recompute_metadata_and_sanitize_recursive(
                AutoOrManual::Auto(InputValueMetadata {
                    interval: SYMM_UNIT_INTERVAL,
                    relativity: Relativity::Abs,
                })
                .into(),
            );

        //if *self.enabled {
        self.common_state.set_out_interval(SYMM_UNIT_INTERVAL);
        self.common_state.set_out_relativity(Relativity::Abs);
        //  }
    }
}

pub(crate) fn default_zero_range_zero_to_one() -> ValueSrcs {
    ValueSrcs::Static(StaticValueCfg {
        value: 0.00.into(),
        interval: AutoOrManual::Auto(NumInterval { from: 0.0, to: 1.0 }),
    })
}

make_input_port_inner_nutype!(
    SteeringAutocenteringHalflife,
    default: default_steering_auto_center_halflife(),
    san-doc: "Autocentering halflife is >= 0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::ZERO)}
);

make_input_port_inner_nutype!(
    SteeringInputGainCfg,
    default: default_steering_gain(),
    san-doc: "Input gain is >= 0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::ZERO)}
);

use num_traits::ConstZero;

make_input_port_inner_nutype!(
    SteeringHoldFactorCfg,
    default: default_zero_range_zero_to_one(),
    san-doc: "Hold factor is >= 0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::ZERO)}
);

make_input_port_inner_nutype!(
    SteeringAutocenterHalfLife,
    default: default_steering_auto_center_halflife(),
    san-doc: "Autocenter halflife must be >= 0 0",
    san-exe: |v: BaseNumT| {v.max(BaseNumT::ZERO)}
);

type SteeringAutocenterHalfLifePort =
    ValuePort<SteeringAutocenterHalfLife, SanPolicyUseFromPortInner, RemapPolicyUserDefined>;

impl SteeringAutocenterHalfLifePort {
    pub(crate) fn is_enabled(&self) -> bool {
        self.port_get_numeric_value(None::<&()>) > 0.0 as BaseNumT
    }
}

make_input_port_inner_nutype!(
    SteeringAutocenterAlongFfbCfg,
    default: default_autocentering_along_ffb(),
    san-doc: "Autocenter along force feedback is in range [0,1]",
    san-exe: |v: BaseNumT| {UNIT_INTERVAL.clamp(v)}
);

pub(crate) fn default_autocentering_along_ffb() -> ValueSrcs {
    ValueSrcs::Static(StaticValueCfg {
        value: 1.00.into(),
        interval: AutoOrManual::Auto(UNIT_INTERVAL),
    })
}

#[derive(
    PartialEq,
    PartialOrd,
    Clone,
    Copy,
    std::fmt::Debug,
    Default,
    Serialize,
    Deserialize,
    TraversableMut,
    Traversable,
    JsonSchema,
)]
pub(crate) struct RemapPolicySymmUnit {}
impl PortRemapPolicy<BaseNumT> for RemapPolicySymmUnit {
    fn remap_pol_off(&self) {}

    fn remap_pol_get_interval(&self) -> Option<NumInterval<BaseNumT>> {
        SYMM_UNIT_INTERVAL.into()
    }

    fn remap_pol_set_interval(&self, _interval: NumInterval<BaseNumT>) -> Option<NumInterval<BaseNumT>> {
        None
    }

    fn new(_interval: Option<NumInterval<BaseNumT>>) -> Self {
        Self {}
    }

    fn remap_pol_user_defined_allowed(&self) -> bool {
        false
    }
}

#[derive(
    PartialEq,
    PartialOrd,
    Clone,
    Copy,
    std::fmt::Debug,
    Default,
    Serialize,
    Deserialize,
    TraversableMut,
    Traversable,
    JsonSchema,
)]
pub(crate) struct RemapPolicyUnit {}
impl PortRemapPolicy<BaseNumT> for RemapPolicyUnit {
    fn remap_pol_off(&self) {}

    fn remap_pol_get_interval(&self) -> Option<NumInterval<BaseNumT>> {
        UNIT_INTERVAL.into()
    }

    fn remap_pol_set_interval(&self, _interval: NumInterval<BaseNumT>) -> Option<NumInterval<BaseNumT>> {
        None
    }

    fn new(_interval: Option<NumInterval<BaseNumT>>) -> Self {
        Self {}
    }

    fn remap_pol_user_defined_allowed(&self) -> bool {
        false
    }
}

impl TfmCfgDuplicateWithNewState for SteeringCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.exe_state = Default::default();
        s.common_state = Default::default();
        s
    }
}

impl TfmExeState for SteeringCfg {
    type StateMutT<'a>
        = std::sync::MutexGuard<'a, SteeringExeState>
    where
        Self: 'a;

    type ResetInput<'b> = Option<SteeringExeState>;

    fn exe_state_mut(&self) -> Self::StateMutT<'_> {
        self.exe_state.lock().unwrap()
    }

    fn exe_state_reset(&self, reset_with: Self::ResetInput<'_>) {
        *self.exe_state_mut() = reset_with.unwrap_or_default()
    }
}

impl Default for SteeringCfg {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            deadzone_counts: 0.0,
            in_gain: Default::default(),
            auto_center_halflife: Default::default(),
            auto_center_along_force_feedback: Default::default(),
            hold_factor: Default::default(),
            force_feedback: None,
            integrated_user_input_transform: TfmSeqCfg::default(),
            desc: Default::default(),
            accumulator: Default::default(),
            common_state: Default::default(),
            exe_state: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Traversable, TraversableMut, Validate, WithSelfSanitize)]
pub(crate) struct RaiseFallCfg {
    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    common_state: TfmStepCommonState,
    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(super) exe_state: Arc<std::sync::Mutex<RaiseFallExeState>>,
    #[traverse(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,
    #[serde(default)]
    #[garde(skip)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,
    #[garde(range(min = 0.0))] // Rate limits must be positive
    #[sanitize_inplace(skip)]
    pub(crate) raise_rate: BaseNumT,
    #[garde(range(min = 0.0))]
    #[sanitize_inplace(skip)]
    pub(crate) fall_rate: BaseNumT,
    #[serde(default = "default_smoothing_alpha")]
    #[garde(range(min = 0.0, max = 1.0))]
    #[sanitize_inplace(skip)]
    pub(crate) smoothing_alpha: BaseNumT,
    #[serde(default)]
    #[garde(range(min = 0.0))]
    /// Time delay must be positive
    #[sanitize_inplace(skip)]
    pub(crate) fall_delay: BaseNumT,
    #[serde(serialize_with = "serialize_value_src_rt_ignore_interval")]
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) fall_hold_factor: ValueSrcs,
    #[serde(default)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) invert_fall_hold_factor: bool,
}

impl TfmCfgDuplicateWithNewState for RaiseFallCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.exe_state = Default::default();
        s.common_state = Default::default();
        s
    }
}

impl PartialEq for RaiseFallCfg {
    fn eq(&self, other: &Self) -> bool {
        self.desc == other.desc
            && self.enabled == other.enabled
            && self.raise_rate == other.raise_rate
            && self.fall_rate == other.fall_rate
            && self.smoothing_alpha == other.smoothing_alpha
            && self.fall_delay == other.fall_delay
            && self.fall_hold_factor == other.fall_hold_factor
            && self.invert_fall_hold_factor == other.invert_fall_hold_factor
    }
}

impl Default for RaiseFallCfg {
    fn default() -> Self {
        Self {
            enabled: Default::default(),
            raise_rate: Default::default(),
            fall_rate: Default::default(),
            smoothing_alpha: Default::default(),
            fall_delay: Default::default(),
            fall_hold_factor: ValueSrcs::Static(StaticValueCfg {
                value: 1.0.into(),
                interval: UNIT_INTERVAL.into(),
            }),
            invert_fall_hold_factor: false,
            desc: Default::default(),
            common_state: Default::default(),
            exe_state: Default::default(),
        }
    }
}

/// Scripting language selector for the [`ScriptCfg`] transform step.
///
/// Currently only [`Luau`](ScriptLanguage::Luau) is supported.
#[derive(Default, JsonSchema, Display, Debug, Serialize, Deserialize, Clone, PartialEq)]
#[cfg(feature = "scripting")]
pub(crate) enum ScriptLanguage {
    /// Luau — a fast, sandboxed dialect of Lua 5.1 with gradual typing,
    /// executed via the `mlua` crate.
    #[cfg(feature = "lua")]
    #[default]
    Luau,
}

/// User-script transform step.
///
/// Embeds a Luau script that runs on **every tick** of the mapping
/// pipeline, giving full programmatic control over the signal. The script
/// can read the main pipeline input and any number of auxiliary data
/// sources, execute arbitrary logic (with persistent global state across
/// ticks), and write results back to the main pipeline output and/or
/// auxiliary destinations.
///
/// Five global API functions are injected into the Luau environment for
/// the duration of each tick:
///
/// | Function | Purpose |
/// |----------|---------|
/// | `read(key)` | Read the main input (`0`) or an auxiliary source (string / 1-based index). |
/// | `write(key, value)` | Write the main output (`0`) or an auxiliary destination. |
/// | `transform(name, value)` | Invoke a named sub-pipeline from `aux_transformations`. |
/// | `is_base()` | `true` when the tick is an base-clock tick (no user input). |
/// | `base_rate()` | The configured base tick rate in Hz. |
///
/// See `doc/script.md` for a full guide, signal-flow diagram, API
/// reference, and configuration examples.
#[derive(Clone, Serialize, Deserialize, JsonSchema, Debug, TraversableMut, Traversable, WithSelfSanitize)]
#[with_doc_str]
#[sanitize_inplace_with_epilogue]
#[cfg(feature = "scripting")]
pub(crate) struct ScriptCfg {
    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// Internal state
    common_state: TfmStepCommonState,

    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    /// Internal state
    pub(super) exe_state: Arc<std::sync::Mutex<Option<ScriptExeState>>>,

    #[serde(skip)]
    #[traverse(skip)]
    #[garde(skip)]
    #[sanitize_inplace(skip)]
    #[cfg(feature = "gui")]
    /// Internal state
    pub(super) edit_epoch: usize,

    /// Optional human-readable description shown in the GUI.
    #[traverse(skip)]
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    #[sanitize_inplace(skip)]
    pub(crate) desc: DescriptionCfg,

    /// Master on/off switch. When `false` the input passes through
    /// unchanged and the script is **not** executed.
    #[serde(default)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    #[serde(skip_serializing_if = "EnabledFlagCfg::is_default")]
    pub(crate) enabled: EnabledFlagCfg,

    /// Scripting language to use. Currently only `Luau` is supported.
    ///
    /// Defaults to `Luau`; may be omitted entirely.
    #[serde(default)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) lang: ScriptLanguage,

    /// Luau source code executed on every tick.
    ///
    /// Compiled **once** (lazily, on first execution) into a callable
    /// function; subsequent ticks re-use the compiled bytecode. On
    /// compilation failure the error is logged and the step degrades to
    /// a no-op.
    ///
    /// Global variables **persist** between ticks — this is the primary
    /// mechanism for maintaining state (accumulators, timers, flags).
    /// On the first tick, uninitialized globals are `nil`.
    ///
    /// Use YAML block scalars (`|-`) for multi-line scripts.
    #[serde(default)]
    #[traverse(skip)]
    #[sanitize_inplace(skip)]
    pub(crate) script: String,

    /// Overrides the **output interval metadata** of this step.
    ///
    /// When `None` (default), the output interval is inherited from the
    /// input. Set this when the script produces values in a different
    /// range and downstream steps need the correct interval.
    #[traverse(skip)]
    #[serde(
        skip_serializing_if = "Option::is_none",
        rename = "out_range",
        alias = "output_interval"
    )]
    #[sanitize_inplace(skip)]
    pub(crate) output_interval: Option<NumInterval<BaseNumT>>,

    /// Overrides the **output relativity metadata** of this step.
    ///
    /// When `None` (default), the output relativity is inherited from
    /// the input. Set to `Abs` or `Rel` when the script converts
    /// between relative and absolute semantics.
    #[traverse(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sanitize_inplace(skip)]
    pub(crate) output_relativity: Option<Relativity>,

    /// Auxiliary data **sources** readable from the script via
    /// `read("<key>")` or `read(<1-based index>)`.
    ///
    /// Accepts a YAML **map** (explicit string keys) or a **list**
    /// (auto-numbered `"1"`, `"2"`, …).
    ///
    /// YAML alias: `sources`.
    #[serde(default)]
    #[serde(alias = "sources")]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[serde(deserialize_with = "deserialize_btree_or_vec")]
    pub(crate) aux_srcs: BTreeMap<String, ScriptAuxSourceCfg>,

    /// Auxiliary data **destinations** writable from the script via
    /// `write("<key>", value)` or `write(<1-based index>, value)`.
    ///
    /// Accepts a YAML **map** or a **list**, same as [`aux_srcs`](Self::aux_srcs).
    ///
    /// YAML alias: `destinations`.
    #[serde(default)]
    #[serde(alias = "destinations")]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[serde(deserialize_with = "deserialize_btree_or_vec")]
    pub(crate) aux_dsts: BTreeMap<String, ScriptAuxDestinationCfg>,

    /// Named transformation **sub-pipelines** invocable from the script
    /// via `transform("<name>", value)`.
    ///
    /// Each entry is a standard transformation pipeline (list of
    /// transform steps), identical in format to the top-level
    /// `transformation:` field of a mapping. Each sub-pipeline
    /// maintains its own independent execution state.
    ///
    /// Accepts a YAML **map** or a **list**.
    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[serde(deserialize_with = "deserialize_btree_or_vec")]
    pub(crate) aux_transformations: BTreeMap<String, TfmSeqCfg>,
}

#[cfg(feature = "scripting")]
impl ScriptCfg {
    fn sanitize_inplace_epilogue(&mut self) {
        let out_interval = self
            .output_interval
            .unwrap_or(self.common_state_ref().get_in_interval());
        let out_relativity = self
            .output_relativity
            .unwrap_or(self.common_state_ref().get_in_relativity());
        for ref mut tfm in self.aux_transformations.values_mut() {
            *tfm.in_meta_mut() = tfm.in_meta_mut().make_manual();
        }
        self.common_state_mut().set_out_interval(out_interval);
        self.common_state_mut().set_out_relativity(out_relativity);
    }
}

#[cfg(feature = "scripting")]
impl TfmCfgDuplicateWithNewState for ScriptCfg {
    fn duplicate_with_new_state(&self) -> Self {
        let mut s = self.clone();
        s.exe_state = Default::default();
        s.common_state = Default::default();
        s
    }
}

#[cfg(feature = "scripting")]
impl PartialEq for ScriptCfg {
    fn eq(&self, other: &Self) -> bool {
        self.desc == other.desc
            && self.enabled == other.enabled
            && self.lang == other.lang
            && self.script == other.script
            && self.output_interval == other.output_interval
            && self.output_relativity == other.output_relativity
            && self.aux_srcs == other.aux_srcs
            && self.aux_dsts == other.aux_dsts
            && self.aux_transformations == other.aux_transformations
    }
}

#[cfg(feature = "scripting")]
impl Default for ScriptCfg {
    fn default() -> Self {
        let mut tmp = Self {
            desc: Default::default(),
            enabled: Default::default(),
            lang: Default::default(),
            script: Default::default(),
            output_interval: Default::default(),
            output_relativity: Default::default(),
            aux_srcs: Default::default(),
            aux_dsts: Default::default(),
            aux_transformations: Default::default(),
            common_state: Default::default(),
            exe_state: Default::default(),
            #[cfg(feature = "gui")]
            edit_epoch: Default::default(),
        };
        tmp.sanitize_inplace(());
        tmp
    }
}

fn _deserialize_bool_or_value_src<'de, D>(deserializer: D) -> Result<ValueSrcs, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Data {
        Bool(bool),
        ValueSrc(ValueSrcs),
    }
    match Data::deserialize(deserializer)? {
        Data::Bool(b) => Ok(ValueSrcs::Static(StaticValueCfg {
            value: if b { 1.0 } else { 0.0 }.into(),
            interval: UNIT_INTERVAL.into(),
        })),
        Data::ValueSrc(v) => Ok(v),
    }
}

fn deserialize_btree_or_vec<'de, D, T>(deserializer: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum MapOrVec<T> {
        Map(BTreeMap<String, T>),
        Vec(Vec<T>),
    }
    match MapOrVec::deserialize(deserializer)? {
        MapOrVec::Map(m) => Ok(m),
        MapOrVec::Vec(v) => Ok(v
            .into_iter()
            .enumerate()
            .map(|(i, val)| ((i + 1).to_string(), val))
            .collect()),
    }
}

pub(crate) type ScriptAuxSourceCfg = ValuePort<ValueSrcs, SanPolicyNone>;
pub(crate) type ScriptAuxDestinationCfg = ValuePort<ValueDsts, SanPolicyNone>;

impl WithRuntimeId for TfmStepCfg {
    fn get_id(&self) -> ObjId {
        self.common_state_ref().get_id()
    }

    fn assign_new_id(&mut self) {
        self.common_state_mut().assign_new_id();
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused)]
    use super::*;

    #[test]
    fn clamp_cfg_sanitize() {
        let mut clamp_cfg = ClampCfg::default();
        clamp_cfg.common_state_mut().set_in_interval((3.0..4.0).into());

        clamp_cfg.range = (-100.0..-100.0).into();
        clamp_cfg.sanitize_inplace(());
        assert!(clamp_cfg.range.to == 3.0);

        clamp_cfg.range = (100.0..100.0).into();
        clamp_cfg.sanitize_inplace(());
        assert!(clamp_cfg.range.from == 4.0);
    }
}
